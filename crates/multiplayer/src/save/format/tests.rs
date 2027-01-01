use super::{save::SECTION_START, *};
use crate::save::components::tests::Furnace;
use bevy::{
    app::App,
    math::{IVec3, dvec3, ivec3},
};
use nice_voxels_base::terrain::Hills;
use nice_voxels_modding::{Game, ModdingPlugin, registered_by};
use nice_voxels_world::{
    ChunkDiffs, EditCommand, EditOp, EditShape, MAX_ID_BYTES, MaterialRegistry, Registry, Voxel,
    replay,
};
use std::sync::{Arc, LazyLock};
use uuid::Uuid;

/// Adds the base blocks and terrain.
pub fn base(app: &mut App) {
    app.add_plugins((
        ModdingPlugin {
            game: Game {
                name: "Test",
                version: "1",
            },
            default_generator: nice_voxels_base::terrain::HILLS,
        },
        nice_voxels_base::blocks::plugin,
        nice_voxels_base::terrain::plugin,
    ));
}

/// The base blocks and terrain. One for all tests, as working out a fingerprint takes a moment.
pub fn registry() -> Arc<Registry> {
    static REGISTRY: LazyLock<Arc<Registry>> = LazyLock::new(|| registered_by(base));
    REGISTRY.clone()
}

pub fn terrain(seed: u64, relief: f32) -> Hills {
    Hills::new(seed, relief, [2, 3, 4, 5].map(Voxel::from_number))
}

pub fn pose(x: f64) -> PlayerPose {
    PlayerPose {
        feet: dvec3(x, 2.0, 3.0),
        yaw: 1.0,
        pitch: -0.5,
        ..PlayerPose::default()
    }
}

pub fn edit(i: i32) -> EditCommand {
    EditCommand {
        shape: EditShape::Voxel(ivec3(i * 7, 200, i % 5)),
        op: EditOp::Place(Voxel::from_number(1 + (i % 8) as u16)),
    }
}

pub fn batch(range: std::ops::Range<i32>) -> Batch {
    Batch {
        owner: (range.start % 2 == 0).then(|| pose(range.start.into())),
        components: furnaces(range.start, |i| (i % 3 > 0).then(|| furnace(i))),
        edits: range.map(edit).collect(),
    }
}

fn furnace(i: i32) -> Vec<u8> {
    to_bytes(&Furnace {
        ore: Voxel::from_number(1 + (i % 8) as u16),
        amount: i as u32,
    })
}

/// What's stored for five entities, which `value` makes from different numbers.
fn furnaces<V>(start: i32, value: fn(i32) -> V) -> BTreeMap<String, ComponentValues<V>> {
    let values = (0..5).map(|i| (SavedEntity(i as u64), value(start + i)));
    let stored = ComponentValues {
        version: 2,
        values: values.collect(),
    };
    BTreeMap::from([("my_mod:furnace".into(), stored)])
}

pub fn save() -> Save {
    let mut chunks = ChunkDiffs::default();
    let edits: Vec<_> = (0..40).map(edit).collect();
    replay(&terrain(3, 30.0), &mut chunks, &edits).unwrap();
    assert!(chunks.len() > 2);
    Save {
        header: Header {
            name: "Tëst".into(),
            seed: 3,
            relief: 30.0,
            generator: "base:hills".into(),
            fingerprint: registry().default_generator().fingerprint(),
            id: Uuid::from_u128(4),
            saved_at: 1_766_500_000,
        },
        materials: registry().materials().ids(),
        chunks,
        owner: Some(pose(1.0)),
        components: furnaces(0, furnace),
    }
}

/// If this fails, the layout has changed and saves that players have can't be loaded any more:
/// raise [`VERSION`], store the new checksum here, and update the docs of `format.rs`.
#[test]
fn the_layout_stays_the_same() {
    let mut save = save();
    // Changes with the terrain, not the layout.
    save.header.fingerprint = 0;
    let journal = [
        start_journal(Uuid::from_u128(4)),
        write_batch(&batch(0..20)),
    ]
    .concat();
    let sums = [write_save(&save), journal].map(|bytes| CRC.checksum(&bytes));
    assert_eq!((VERSION, sums), (4, [2_751_609_449, 223_610_920]));
}

#[test]
fn reads_what_it_wrote() {
    let save = save();
    let bytes = write_save(&save);
    assert_eq!(read_save(&bytes, &registry()).unwrap(), save);
    let part = &bytes[..bytes.len().min(HEADER_BYTES as usize)];
    assert_eq!(read_header(part, &registry()).unwrap(), save.header);
}

/// The longest name must still fit in what's read for a header.
#[test]
fn headers_fit() {
    let mut save = save();
    save.header.name = "\u{1F30B}".repeat(MAX_NAME);
    let bytes = write_save(&save);
    read_header(
        &bytes[..bytes.len().min(HEADER_BYTES as usize)],
        &registry(),
    )
    .unwrap();
    save.header.generator = "x".repeat(MAX_ID_BYTES);
    assert!(START + SECTION_START + to_bytes(&save.header).len() < HEADER_BYTES as usize);
}

#[test]
fn a_changed_or_missing_byte_is_noticed_anywhere() {
    let bytes = write_save(&save());
    for i in 0..bytes.len() {
        let mut changed = bytes.clone();
        changed[i] ^= 1 << (i % 8);
        assert!(read_save(&changed, &registry()).is_err(), "byte {i}");
        assert!(read_save(&bytes[..i], &registry()).is_err(), "cut at {i}");
    }
    assert!(read_save(&[&bytes[..], &[0]].concat(), &registry()).is_err());
}

#[test]
fn other_versions_and_generators_are_refused() {
    let mut bytes = write_save(&save());
    for (version, word) in [(0, "older"), (VERSION + 1, "newer")] {
        bytes[8..12].copy_from_slice(&version.to_le_bytes());
        let error = read_save(&bytes, &registry()).unwrap_err();
        assert!(matches!(error, SaveError::Version(v) if v == version));
        assert!(error.to_string().contains(word), "{error}");
    }
    let mut other = save();
    other.header.fingerprint ^= 1;
    let error = read_save(&write_save(&other), &registry()).unwrap_err();
    assert!(matches!(error, SaveError::ChangedGenerator(id) if id == "base:hills"));
    other.header.generator = "my_mod:islands".into();
    let error = read_save(&write_save(&other), &registry()).unwrap_err();
    assert!(matches!(error, SaveError::UnknownGenerator(id) if id == "my_mod:islands"));
}

#[test]
fn impossible_values_are_refused() {
    for change in [
        |s: &mut Save| s.header.relief = f32::NAN,
        |s: &mut Save| s.header.relief = -1.0,
        |s: &mut Save| s.header.generator = "\u{1b}[2J".into(),
        |s: &mut Save| s.header.name = "x".repeat(MAX_NAME + 1),
        |s: &mut Save| s.owner = Some(pose(f64::INFINITY)),
        |s: &mut Save| _ = s.components.insert("\u{1b}[2J".into(), Default::default()),
    ] {
        let mut bad = save();
        change(&mut bad);
        let error = read_save(&write_save(&bad), &registry()).unwrap_err();
        assert!(matches!(error, SaveError::Damaged(_)), "{error}");
    }
}

/// The journal of three batches, and where each ends.
fn journal() -> (Vec<u8>, Vec<usize>) {
    let mut bytes = start_journal(Uuid::from_u128(4));
    let mut ends = vec![bytes.len()];
    for range in [0..3, 3..10, 10..11] {
        bytes.extend(write_batch(&batch(range)));
        ends.push(bytes.len());
    }
    (bytes, ends)
}

#[test]
fn a_journal_cut_anywhere_keeps_its_complete_batches() {
    let (bytes, ends) = journal();
    let counts = [0, 3, 10, 11];
    for cut in ends[0]..=bytes.len() {
        let whole = ends.iter().rposition(|end| *end <= cut).unwrap();
        // What a crash leaves can also be zeros, or old contents of the disk.
        for tail in [0x00, 0xA7] {
            let mut left = bytes[..cut].to_vec();
            let filled = if cut == bytes.len() {
                0
            } else {
                bytes.len() - cut
            };
            left.extend(std::iter::repeat_n(tail, filled));
            // The padding may happen to be what was cut off.
            let next = ends.get(whole + 1).copied().unwrap_or(bytes.len());
            if left[..next] == bytes[..next] {
                continue;
            }
            let read = read_journal(&left).unwrap();
            assert_eq!(read.batch.edits.len(), counts[whole], "cut at {cut}");
            assert_eq!(read.complete, ends[whole]);
        }
        let read = read_journal(&bytes[..cut]).unwrap();
        assert_eq!(
            read.batch.edits,
            (0..counts[whole])
                .map(|i| edit(i as i32))
                .collect::<Vec<_>>()
        );
    }
    assert_eq!(read_journal(&bytes).unwrap().batch.owner, Some(pose(10.0)));
    assert!((0..ends[0]).all(|cut| read_journal(&bytes[..cut]).is_err()));
}

#[test]
fn damage_before_a_good_batch_is_an_error() {
    let (bytes, ends) = journal();
    for i in 0..ends[2] {
        let mut changed = bytes.clone();
        changed[i] ^= 0x10;
        assert!(read_journal(&changed).is_err(), "byte {i}");
    }
    // The last batch can't be told from one that wasn't finished.
    for i in ends[2]..bytes.len() {
        let mut changed = bytes.clone();
        changed[i] ^= 0x10;
        assert_eq!(read_journal(&changed).unwrap().batch.edits.len(), 10);
    }
    // Two damaged batches at the end aren't one that wasn't finished.
    let mut changed = bytes;
    changed[ends[2] - 1] ^= 0x10;
    changed[ends[3] - 1] ^= 0x10;
    assert!(read_journal(&changed).is_err());
}

#[test]
fn impossible_edits_are_refused() {
    let far = EditCommand {
        shape: EditShape::Voxel(IVec3::MAX),
        ..edit(0)
    };
    let batch = Batch {
        edits: vec![far],
        ..Batch::default()
    };
    let bytes = [start_journal(Uuid::from_u128(1)), write_batch(&batch)].concat();
    assert!(matches!(
        check_edits(
            &read_journal(&bytes).unwrap().batch.edits,
            registry().materials()
        ),
        Err(SaveError::Damaged(_))
    ));
}

/// Someone may have placed them when that was still allowed.
#[test]
fn journals_keep_materials_that_players_can_no_longer_place() {
    let mut registry = MaterialRegistry::default();
    for mut material in nice_voxels_base::blocks::materials() {
        material.placeable = false;
        registry.register(material).unwrap();
    }
    let bytes = [start_journal(Uuid::from_u128(1)), write_batch(&batch(0..8))].concat();
    let read = read_journal(&bytes).unwrap().batch;
    assert_eq!(read.edits.len(), 8);
    check_edits(&read.edits, &registry).unwrap();
    let unknown = MaterialRegistry::default();
    assert!(matches!(
        check_edits(&read.edits, &unknown),
        Err(SaveError::Damaged(_))
    ));
}
