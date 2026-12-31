//! Loading a module.

use crate::{
    instance::{self, State},
    terrain::WasmTerrain,
};
use nice_voxels_world::Generator;
use std::{sync::LazyLock, thread, time::Duration};
use thiserror::Error;
use wasmtime::{Config, Engine, InstancePre, Module};

/// How often running modules check whether their time is up.
pub(crate) const TICK: Duration = Duration::from_millis(50);

/// Compiles and runs every module.
static ENGINE: LazyLock<Engine> = LazyLock::new(|| {
    let mut config = Config::new();
    config.epoch_interruption(true);
    // Its results depend on the processor, so clients could get other terrain than the server.
    config.wasm_relaxed_simd(false);
    let engine = Engine::new(&config).expect("the settings don't contradict each other");

    // It runs for as long as the program does.
    let clock = engine.clone();
    let ticking = thread::Builder::new()
        .name("mod time limit".into())
        .spawn(move || {
            loop {
                thread::sleep(TICK);
                clock.increment_epoch();
            }
        });
    ticking.expect("the program can still start threads");
    engine
});

/// Why a module can't be used.
#[derive(Debug, Error)]
#[error("the mod can't be loaded: {0:#}")]
pub struct LoadError(#[from] wasmtime::Error);

/// A mod that's compiled and ready to run. Cloning it is cheap.
#[derive(Clone)]
pub struct Program(InstancePre<State>);

impl Program {
    /// Compiles a module, which takes a moment. Fails if it isn't valid, or needs anything that the
    /// game doesn't have.
    pub fn new(module: &[u8]) -> Result<Self, LoadError> {
        let module = Module::new(&ENGINE, module)?;
        Ok(Self(instance::linker(&ENGINE)?.instantiate_pre(&module)?))
    }

    /// The terrain of this mod, as a generator with this id that uses these materials.
    pub fn generator<const N: usize>(&self, id: &str, materials: [&str; N]) -> Generator {
        let (program, generator) = (self.0.clone(), id.to_owned());
        Generator::new(id, materials, move |seed, relief, materials| {
            WasmTerrain::new(&program, &generator, seed, relief, &materials)
        })
    }
}
