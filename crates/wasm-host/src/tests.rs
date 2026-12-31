//! What happens with modules that misbehave.

use crate::Program;
use nice_voxels_world::{
    AIR, ChunkPos, ChunkSource, Face, Material, MaterialRegistry, SourceFailed, WORLD_LIMIT, ground,
};

/// Bodies of the functions in a module, in WebAssembly's text format.
///
/// By default they make flat ground of one material, with its surface at 10. They keep that material's
/// number at address 0, and a side of a chunk without anything solid at 8.
struct Bodies {
    start: &'static str,
    surface_range: &'static str,
    chunk: &'static str,
    face_mask: &'static str,
    voxel: &'static str,
    any_solid: &'static str,
    /// Anything else in the module.
    more: &'static str,
}

impl Default for Bodies {
    fn default() -> Self {
        Self {
            start: "",
            // From 0 to 20.
            surface_range: "i64.const 0x14_0000_0000",
            // One item at 0.
            chunk: "i64.const 0x1_0000_0000",
            // 62 items at 8.
            face_mask: "i64.const 0x3e_0000_0008",
            voxel: "(select (i32.load (i32.const 0)) (i32.const 0)
                (i32.lt_s (local.get 2) (i32.const 10)))",
            any_solid: "(i32.lt_s (local.get 1) (i32.const 10))",
            more: "",
        }
    }
}

impl Bodies {
    fn program(&self) -> Program {
        let Self {
            start,
            surface_range,
            chunk,
            face_mask,
            voxel,
            any_solid,
            more,
        } = self;
        let text = format!(
            r#"(module
                (import "nice_voxels" "cache_get"
                    (func $cache_get (param i32 i32 i32 i32) (result i32)))
                (import "nice_voxels" "cache_put" (func $cache_put (param i32 i32 i32 i32)))
                (import "nice_voxels" "panicked" (func $panicked (param i32 i32)))
                (memory (export "memory") 1)
                (data (i32.const 1000) "too\nsteep\07")
                (func (export "add_material") (param i32)
                    (i32.store (i32.const 0) (local.get 0)))
                (func (export "start") (param i64 f32) {start})
                (func (export "surface_range") (result i64) {surface_range})
                (func (export "chunk") (param i32 i32 i32 i32) (result i64) {chunk})
                (func (export "face_mask") (param i32 i32 i32 i32 i32) (result i64) {face_mask})
                (func (export "voxel") (param i32 i32 i32 i32) (result i32) {voxel})
                (func (export "any_solid") (param i32 i32 i32 i32 i32 i32) (result i32)
                    {any_solid})
                {more})"#
        );
        Program::new(&wat::parse_str(text).unwrap()).unwrap()
    }

    fn terrain(&self) -> Box<dyn ChunkSource> {
        let mut materials = MaterialRegistry::default();
        for id in ["test:stone", "test:other"] {
            materials.register(Material::new(id, "", [0; 3])).unwrap();
        }
        let generator = self.program().generator("test:flat", ["test:stone"]);
        generator.build(1, 30.0, &materials)
    }

    /// Asks for everything, and returns why it failed. Makes sure that the answers after that are
    /// solid ground.
    #[track_caller]
    fn failure(&self) -> String {
        let terrain = self.terrain();
        terrain.chunk(0, ChunkPos::ZERO);
        terrain.face_mask(0, ChunkPos::ZERO, Face::PosY);
        terrain.voxel(0, [0, 5, 0].into());
        terrain.any_solid([0, 5, 0].into(), [1, 6, 1].into());

        let SourceFailed { generator, reason } = terrain.failure().expect("it fails");
        assert_eq!(generator, "test:flat");
        assert_ne!(terrain.voxel(0, [0, -5, 0].into()), AIR);
        assert!(!terrain.chunk(0, ChunkPos::new(0, -1, 0)).is_all(AIR));
        assert_eq!(ground(&*terrain, 0, 0), terrain.surface_range().end);
        reason
    }
}

#[test]
fn good_modules_work() {
    let terrain = Bodies::default().terrain();
    let stone = terrain.voxel(0, [0, 9, 0].into());
    assert_eq!(stone.number(), 2);
    assert!(terrain.chunk(0, ChunkPos::ZERO).is_all(stone));
    assert_eq!(ground(&*terrain, 3, 4), 10);
    assert!(terrain.any_solid([0, 9, 0].into(), [1, 10, 1].into()));
    assert!(!terrain.any_solid([0, 10, 0].into(), [1, 11, 1].into()));
    assert_eq!(terrain.failure(), None);
}

#[test]
fn endless_loops_are_stopped() {
    let bodies = Bodies {
        voxel: "(loop $again (br $again)) unreachable",
        ..Bodies::default()
    };
    assert_eq!(bodies.failure(), "it took too long");
}

#[test]
fn memory_is_limited() {
    let bodies = Bodies {
        // Asks for more until there is none, then stops.
        start: "(loop $more (br_if $more
            (i32.ne (memory.grow (i32.const 16)) (i32.const -1))))
            (i32.ge_u (memory.size) (i32.const 1025)) (if (then unreachable))",
        ..Bodies::default()
    };
    assert_eq!(bodies.terrain().failure(), None);

    let table = Bodies {
        // The same with a table.
        start: "(loop $more (br_if $more
            (i32.ne (table.grow (ref.null func) (i32.const 1000)) (i32.const -1))))
            (i32.gt_u (table.size) (i32.const 10000)) (if (then unreachable))",
        more: "(table 1 funcref)",
        ..Bodies::default()
    };
    assert_eq!(table.terrain().failure(), None);

    for more in ["(memory 1)", "(table 1 funcref) (table 1 funcref)"] {
        let several = Bodies {
            more,
            ..Bodies::default()
        };
        assert!(several.failure().contains("limit"), "{more}");
    }
}

#[test]
fn crashes_are_explained() {
    let start = Bodies {
        start: "unreachable",
        ..Bodies::default()
    };
    assert!(start.failure().starts_with("it crashed (wasm"));

    let panic = Bodies {
        chunk: "(call $panicked (i32.const 1000) (i32.const 10)) unreachable",
        ..Bodies::default()
    };
    assert_eq!(panic.failure(), "too steep");
}

#[test]
fn impossible_answers_are_refused() {
    for (chunk, reason) in [
        // Other lengths.
        ("i64.const 0", "a chunk of the wrong size"),
        ("i64.const 0x2_0000_0000", "a chunk of the wrong size"),
        // The end of the memory, and past everything.
        (
            "i64.const 0x1_0001_0000",
            "an address outside of its memory",
        ),
        (
            "i64.const 0x1_ffff_ffff",
            "an address outside of its memory",
        ),
        ("i64.const 0xffff_ffff_0000_0000", "too long a list"),
        ("i64.const 0x1_0000_0001", "a crooked address"),
        // There is such a material, but the generator doesn't have it.
        (
            "(i32.store (i32.const 2000) (i32.const 3)) i64.const 0x1_0000_07d0",
            "a material that isn't its own",
        ),
    ] {
        let bodies = Bodies {
            chunk,
            ..Bodies::default()
        };
        assert_eq!(bodies.failure(), format!("it returned {reason}"), "{chunk}");
    }

    for face_mask in [
        "i64.const 0x3d_0000_0008",
        // A bit past the last voxel.
        "(i64.store (i32.const 8) (i64.const -1)) i64.const 0x3e_0000_0008",
    ] {
        let bodies = Bodies {
            face_mask,
            ..Bodies::default()
        };
        assert_eq!(
            bodies.failure(),
            "it returned an impossible side of a chunk"
        );
    }

    for voxel in ["i32.const 3", "i32.const 0x10002"] {
        let bodies = Bodies {
            voxel,
            ..Bodies::default()
        };
        assert_eq!(
            bodies.failure(),
            "it returned a material that isn't its own"
        );
    }

    for surface_range in [
        "i64.const 0",
        "i64.const 0x7fff_ffff_0000_0000",
        // One more than allowed.
        "i64.const 0x4001_0000_0000",
    ] {
        let bodies = Bodies {
            surface_range,
            ..Bodies::default()
        };
        let reason = "it returned an impossible range of heights";
        assert_eq!(bodies.failure(), reason);
    }
}

/// Otherwise looking for the ground would never end.
#[test]
fn there_is_always_ground_below() {
    let bodies = Bodies {
        voxel: "i32.const 0",
        any_solid: "i32.const 0",
        ..Bodies::default()
    };
    let terrain = bodies.terrain();
    let everywhere = |y| terrain.any_solid([0, y, 0].into(), [1, WORLD_LIMIT, 1].into());
    assert!(!everywhere(0));
    assert!(everywhere(-1));
    assert_eq!(terrain.failure(), None);
}

/// Otherwise players could see ground that they fall through.
#[test]
fn there_is_only_air_above() {
    let bodies = Bodies {
        surface_range: "i64.const 0x3e_0000_0000",
        voxel: "(i32.load (i32.const 0))",
        face_mask: "(i64.store (i32.const 8) (i64.const 1)) i64.const 0x3e_0000_0008",
        ..Bodies::default()
    };
    let terrain = bodies.terrain();
    let is_air = |y| {
        let pos = ChunkPos::new(0, y, 0);
        [
            terrain.chunk(0, pos).is_all(AIR),
            terrain.voxel(0, pos.origin()) == AIR,
            *terrain.face_mask(0, pos, Face::PosX).rows() == [0; 62],
        ]
    };
    assert_eq!(is_air(0), [false; 3]);
    assert_eq!(is_air(1), [true; 3]);
    assert_eq!(terrain.failure(), None);
}

/// One thread's instance stores something, and another one's finds it.
#[test]
fn threads_share_the_cache() {
    let bodies = Bodies {
        // The key is the material's number, and the value 8 bytes. Returns its number only if there was
        // a value, which it puts at 500.
        voxel: "(if (result i32)
            (call $cache_get (i32.const 0) (i32.const 4) (i32.const 500) (i32.const 8))
            (then (i32.load (i32.const 500)))
            (else
                (i32.store (i32.const 600) (i32.const 2))
                (call $cache_put (i32.const 0) (i32.const 4) (i32.const 600) (i32.const 8))
                (i32.const 0)))",
        ..Bodies::default()
    };
    let terrain = bodies.terrain();
    let voxel = || terrain.voxel(0, [0, 5, 0].into()).number();
    assert_eq!(voxel(), 0);
    let elsewhere = std::thread::scope(|scope| scope.spawn(voxel).join().unwrap());
    assert_eq!(elsewhere, 2);

    // Each world has a cache of its own.
    let other = bodies.terrain();
    assert_eq!(other.voxel(0, [0, 5, 0].into()), AIR);
}

#[test]
fn modules_cant_have_anything_else() {
    let error = |text: &str| {
        let module = wat::parse_str(text).unwrap();
        Program::new(&module).err().map(|error| error.to_string())
    };
    let needs_files = r#"(module (import "wasi_snapshot_preview1" "fd_write" (func)))"#;
    assert!(error(needs_files).unwrap().contains("fd_write"));
    assert!(Program::new(b"nonsense").is_err());

    // It's a module, but not a mod.
    let program = Program::new(&wat::parse_str("(module)").unwrap()).unwrap();
    let generator = program.generator("test:empty", []);
    assert!(generator.fingerprint().is_err());
}
