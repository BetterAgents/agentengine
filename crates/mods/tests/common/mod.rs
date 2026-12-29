use agentengine_mods::{Sandbox, Wasmi};

pub fn engines() -> impl Iterator<Item = &'static dyn Sandbox> {
    let engines = std::iter::once(&Wasmi as &dyn Sandbox);
    #[cfg(feature = "mods-fast")]
    let engines = engines.chain([&agentengine_mods::Wasmtime as &dyn Sandbox]);
    engines
}
