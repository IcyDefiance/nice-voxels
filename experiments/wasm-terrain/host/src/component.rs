//! Running the hills as a wasm component.

use nice_voxels_world::ChunkPos;
use wasmtime::component::{Component, Linker, TypedFunc, WasmList};
use wasmtime::{Engine, Result, Store};
use wit_component::ComponentEncoder;

use crate::module::read;

type ChunkFn<T> = TypedFunc<(u32, i32, i32, i32), (T,)>;

pub struct ComponentMod {
    store: Store<()>,
    nothing: TypedFunc<(), ()>,
    /// Gives a copy of the voxels.
    copied: ChunkFn<Vec<u16>>,
    /// Gives access to them in the memory of the module.
    borrowed: ChunkFn<WasmList<u16>>,
}

impl ComponentMod {
    pub fn new() -> Result<Self> {
        let bytes = ComponentEncoder::default()
            .validate(true)
            .module(&read("component.wasm"))
            .and_then(|encoder| encoder.encode())
            .expect("the module should follow its interface");
        let engine = Engine::default();
        let component = Component::new(&engine, bytes)?;
        let mut store = Store::new(&engine, ());
        let instance = Linker::new(&engine).instantiate(&mut store, &component)?;

        let start = instance.get_typed_func::<(u64, f32), ()>(&mut store, "start")?;
        start.call(&mut store, (1, 30.0))?;

        Ok(Self {
            nothing: instance.get_typed_func(&mut store, "nothing")?,
            copied: instance.get_typed_func(&mut store, "chunk-dense")?,
            borrowed: instance.get_typed_func(&mut store, "chunk-dense")?,
            store,
        })
    }

    pub fn nothing(&mut self) {
        self.nothing.call(&mut self.store, ()).unwrap();
    }

    pub fn copied(&mut self, level: u32, pos: ChunkPos) -> Vec<u16> {
        let at = (level, pos.x, pos.y, pos.z);
        self.copied.call(&mut self.store, at).unwrap().0
    }

    /// How many voxels there are, without copying them.
    pub fn borrowed(&mut self, level: u32, pos: ChunkPos) -> usize {
        let at = (level, pos.x, pos.y, pos.z);
        let (list,) = self.borrowed.call(&mut self.store, at).unwrap();
        list.as_le_slice(&self.store).len()
    }
}
