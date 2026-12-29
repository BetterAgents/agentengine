//! A compiled module owns its engine. Recovery replaces only the store,
//! releasing memory and globals without borrowing a sandbox or recompiling.

#[cfg(feature = "mods-fast")]
use crate::Wasmtime;
use crate::{ABI, Call, Fault, Instance, Limits, Module, Result, Sandbox, Spent, Wasmi, module, pack};
use std::ops::Range;
use std::sync::Arc;

const LOG_BYTES: usize = 4096;

fn fault(at: &str, reason: impl std::fmt::Display) -> Fault {
    let mut cause = format!("{at}: {reason:#}");
    cause.truncate(cause.floor_char_boundary(1024));
    let fix = if cause.contains("fuel") {
        "reduce the work in this tick, including its questions"
    } else {
        "check the mod's ABI 1 exports, memory use and last log line"
    };
    Fault::new(cause).fix(fix)
}

fn range(size: usize, ptr: i32, len: usize) -> Result<Range<usize>, &'static str> {
    let start = ptr as u32 as usize;
    let end = start.checked_add(len).filter(|end| *end <= size).ok_or("byte range outside guest memory")?;
    Ok(start..end)
}

struct State<L> {
    limits: L,
    log: String,
    writes: usize,
}

impl<L> State<L> {
    fn record(&mut self, memory: &[u8], ptr: i32, len: i32) -> Result<(), &'static str> {
        let len = len as u32 as usize;
        // Bound host crossings even when the guest writes only empty strings.
        if self.writes >= LOG_BYTES || len > LOG_BYTES - self.log.len() {
            return Err("engine.log exceeds 4096 bytes per tick");
        }
        let bytes = &memory[range(memory.len(), ptr, len)?];
        let text = str::from_utf8(bytes).map_err(|_| "engine.log expects UTF-8")?;
        self.writes += 1;
        self.log.push_str(text);
        Ok(())
    }

    fn startup_error(&self, at: &str, error: impl std::fmt::Display) -> Fault {
        let mut problem = fault(at, error);
        if let Some(line) = self.log.lines().next_back() {
            problem.cause.push_str(&format!("; last log: {line}"));
        }
        problem
    }
}

trait Machine: Send + Sized + 'static {
    type Module: Clone + Send + Sync;
    fn start(module: &Self::Module, limits: Limits) -> Result<Self>;
    fn reset(&mut self, fuel: u64) -> Result<()>;
    fn spent(&self, fuel: u64) -> Spent;
    fn log(&self) -> &str;
    fn space(&mut self, len: i32) -> Result<i32>;
    fn call(&mut self, what: Call, ptr: i32, len: i32) -> Result<i64>;
    fn memory(&mut self) -> &mut [u8];
}

struct Loaded<M: Machine> {
    module: M::Module,
    live: Option<M>,
    limits: Limits,
    names: String,
    prepared: bool,
    failed: bool,
    budget: Budget,
}

// Limit host work too. Even a function that returns a large constant buffer
// without executing much code cannot make the host copy it for every question.
#[derive(Default)]
struct Budget {
    calls: usize,
    sent: usize,
    received: usize,
    /// The fuel of the dearest answer.
    dearest: u64,
}

/// So much of the fuel stays for what the mod keeps after its answers.
const LAST: u64 = 8;

fn stopped() -> Fault {
    Fault::new("the guest store has trapped").fix("restart the mod with its last saved value on the next tick")
}

struct Compiled<M: Machine> {
    module: M::Module,
    names: String,
}

impl<M: Machine> Module for Compiled<M> {
    fn start(&self, limits: Limits) -> Result<Box<dyn Instance>> {
        Loaded::<M>::open(self.module.clone(), limits, self.names.clone())
    }
}

impl<M: Machine> Loaded<M> {
    fn open(module: M::Module, limits: Limits, names: String) -> Result<Box<dyn Instance>> {
        let live = M::start(&module, limits).map_err(|mut problem| {
            problem.cause.push_str(&format!("; functions: {names}"));
            problem
        })?;
        Ok(Box::new(Self {
            module,
            live: Some(live),
            limits,
            names,
            prepared: false,
            failed: false,
            budget: Budget::default(),
        }))
    }

    fn invoke(&mut self, what: Call, bytes: &[u8]) -> Result<Vec<u8>> {
        let live = self.live.as_mut().ok_or_else(stopped)?;
        // The last call of a tick has no input, and there is one for each tick.
        if what != Call::Keep {
            if self.budget.calls >= pack::MAX_CALLS || bytes.len() > pack::MAX_BYTES - self.budget.sent {
                return Err(fault("mod_call", "too many calls or more than 1 MiB of requests this tick"));
            }
            self.budget.calls += 1;
            self.budget.sent += bytes.len();
        }
        let before = live.spent(self.limits.fuel).fuel;
        let len = bytes.len() as i32;
        let ptr = live.space(len)?;
        let memory = live.memory();
        let input = range(memory.len(), ptr, bytes.len()).map_err(|error| fault("mod_space", error))?;
        memory[input].copy_from_slice(bytes);

        let reply = live.call(what, ptr, len)? as u64;
        let count = reply as u32 as usize;
        let left = if what == Call::Keep { pack::MAX_BYTES } else { pack::MAX_BYTES - self.budget.received };
        if count > self.limits.answer || count > left {
            return Err(fault("mod_call", format!("answer of {count} bytes exceeds the reply budget")));
        }
        if what != Call::Keep {
            self.budget.received += count;
        }
        if what == Call::Answer {
            let cost = live.spent(self.limits.fuel).fuel.saturating_sub(before);
            self.budget.dearest = self.budget.dearest.max(cost);
        }
        // A call may have grown memory, invalidating the previous slice.
        let memory = live.memory();
        let output = range(memory.len(), (reply >> 32) as i32, count).map_err(|error| fault("mod_call", error))?;
        Ok(memory[output].to_vec())
    }
}

impl<M: Machine> Instance for Loaded<M> {
    fn call(&mut self, what: Call, bytes: &[u8]) -> Result<Vec<u8>> {
        if self.failed {
            return Err(stopped());
        }
        if what == Call::Tick {
            self.skip_tick()?;
        }
        let reply = self.invoke(what, bytes);
        self.failed = reply.is_err();
        reply
    }

    fn spent(&self) -> Spent {
        self.live.as_ref().map_or_else(Spent::default, |live| live.spent(self.limits.fuel))
    }

    fn log(&self) -> &str {
        self.live.as_ref().map_or("", Machine::log)
    }

    fn has_room(&self, bytes: usize) -> bool {
        let Budget { calls, sent, received, dearest } = self.budget;
        let left = self.limits.fuel.saturating_sub(self.spent().fuel);
        calls < pack::MAX_CALLS
            && bytes <= pack::MAX_BYTES - sent
            && self.limits.answer.min(pack::MAX_BYTES) <= pack::MAX_BYTES - received
            && left >= dearest.saturating_mul(2).saturating_add(self.limits.fuel / LAST)
    }

    fn functions(&self) -> &str {
        &self.names
    }

    fn prepare_tick(&mut self) -> Result<()> {
        if self.failed {
            return Err(stopped());
        }
        if !self.prepared {
            self.budget = Budget::default();
            self.live.as_mut().ok_or_else(stopped)?.reset(self.limits.fuel)?;
            self.prepared = true;
        }
        Ok(())
    }

    fn skip_tick(&mut self) -> Result<()> {
        self.prepare_tick()?;
        self.prepared = false;
        Ok(())
    }

    fn restart(&mut self) -> Result<()> {
        self.failed = true;
        self.live = None;
        self.live = Some(M::start(&self.module, self.limits)?);
        self.budget = Budget::default();
        self.prepared = true;
        self.failed = false;
        Ok(())
    }
}

// Both engines expose these same typed store, linker and memory APIs. Keep
// the limits, the one import and the order of metering in one place.
macro_rules! adapter {
    ($sandbox:ty, $instantiate:ident, $limiter:expr) => {
        impl Sandbox for $sandbox {
            fn compile(&self, wasm: &[u8], limits: Limits) -> Result<Arc<dyn Module>> {
                let names = module::check(wasm, limits)?;
                Ok(Arc::new(Compiled::<Live> { module: compile(wasm, limits)?, names }))
            }
        }

        type Host = State<vm::StoreLimits>;

        struct Live {
            store: vm::Store<Host>,
            memory: vm::Memory,
            space: vm::TypedFunc<i32, i32>,
            call: vm::TypedFunc<(i32, i32, i32), i64>,
        }

        fn log(mut caller: vm::Caller<'_, Host>, ptr: i32, len: i32) -> Result<(), vm::Error> {
            let memory = caller
                .get_export("memory")
                .and_then(vm::Extern::into_memory)
                .ok_or_else(|| log_error("engine.log needs the memory export"))?;
            let (memory, host) = memory.data_and_store_mut(&mut caller);
            host.record(memory, ptr, len).map_err(log_error)
        }

        impl Machine for Live {
            type Module = vm::Module;

            fn start(module: &vm::Module, limits: Limits) -> Result<Self> {
                let engine = module.engine();
                let resources = vm::StoreLimitsBuilder::new()
                    .instances(1)
                    .memories(1)
                    .tables(1)
                    .memory_size(limits.memory)
                    .table_elements(module::TABLE)
                    .trap_on_grow_failure(true)
                    .build();
                let mut store = vm::Store::new(engine, State { limits: resources, log: String::new(), writes: 0 });
                store.limiter($limiter);
                // Start functions execute during instantiation. Nothing, including
                // mod_abi, mod_space or begin, runs before the limiter and fuel.
                store.set_fuel(limits.fuel).map_err(|e| fault("startup fuel", e))?;
                let mut linker = vm::Linker::<Host>::new(engine);
                linker.func_wrap("engine", "log", log).map_err(|e| fault("engine.log", e))?;
                let guest = linker
                    .$instantiate(&mut store, module)
                    .map_err(|e| store.data().startup_error("link or start", e))?;
                let memory = guest.get_memory(&mut store, "memory").ok_or_else(|| fault("memory", "missing export"))?;
                let abi = guest
                    .get_typed_func::<(), i32>(&mut store, "mod_abi")
                    .map_err(|e| fault("expected mod_abi() -> i32", e))?;
                let space = guest
                    .get_typed_func::<i32, i32>(&mut store, "mod_space")
                    .map_err(|e| fault("expected mod_space(i32) -> i32", e))?;
                let call = guest
                    .get_typed_func::<(i32, i32, i32), i64>(&mut store, "mod_call")
                    .map_err(|e| fault("expected mod_call(i32, i32, i32) -> i64", e))?;
                let abi = abi.call(&mut store, ()).map_err(|e| store.data().startup_error("mod_abi", e))?;
                if abi != ABI {
                    return Err(Fault::new(format!("mod_abi returned {abi}, expected {ABI}"))
                        .fix("rebuild this mod with the matching agentengine-mod crate"));
                }
                Ok(Self { store, memory, space, call })
            }

            fn reset(&mut self, fuel: u64) -> Result<()> {
                self.store.data_mut().log.clear();
                self.store.data_mut().writes = 0;
                self.store.set_fuel(fuel).map_err(|e| fault("tick fuel", e))
            }

            fn spent(&self, fuel: u64) -> Spent {
                Spent {
                    memory: self.memory.data_size(&self.store),
                    fuel: fuel.saturating_sub(self.store.get_fuel().unwrap_or(0)),
                }
            }

            fn log(&self) -> &str {
                &self.store.data().log
            }

            fn space(&mut self, len: i32) -> Result<i32> {
                self.space.call(&mut self.store, len).map_err(|e| fault("mod_space", e))
            }

            fn call(&mut self, what: Call, ptr: i32, len: i32) -> Result<i64> {
                self.call.call(&mut self.store, (what as i32, ptr, len)).map_err(|e| fault("mod_call", e))
            }

            fn memory(&mut self) -> &mut [u8] {
                self.memory.data_mut(&mut self.store)
            }
        }
    };
}

mod interpreter {
    use super::*;
    use wasmi as vm;

    fn compile(wasm: &[u8], _: Limits) -> Result<vm::Module> {
        // The deterministic feature canonicalizes arithmetic NaNs. Eager
        // translation keeps the fuel bill independent of earlier instances.
        let mut config = vm::Config::default();
        config
            .consume_fuel(true)
            .compilation_mode(vm::CompilationMode::Eager)
            .wasm_multi_memory(false)
            .wasm_tail_call(false)
            .ignore_custom_sections(true)
            .set_max_recursion_depth(512)
            .set_max_stack_height(1024 * 1024);
        vm::Module::new(&vm::Engine::new(&config), wasm).map_err(|e| fault("compile mod", e))
    }

    fn log_error(message: &'static str) -> vm::Error {
        vm::Error::new(message)
    }

    adapter!(Wasmi, instantiate_and_start, |host| &mut host.limits);
}

#[cfg(feature = "mods-fast")]
mod compiled {
    use super::*;
    use wasmtime as vm;
    use wasmtime::ResourceLimiter;

    impl ResourceLimiter for Host {
        fn memory_growing(&mut self, current: usize, desired: usize, maximum: Option<usize>) -> vm::Result<bool> {
            // Wasmi returns -1 before asking its limiter when the resulting
            // page count exceeds the Wasm32 address space. Wasmtime asks first.
            if desired as u64 > 1_u64 << 32 {
                return Ok(false);
            }
            self.limits.memory_growing(current, desired, maximum)
        }

        fn memory_grow_failed(&mut self, error: vm::Error) -> vm::Result<()> {
            self.limits.memory_grow_failed(error)
        }

        fn table_growing(&mut self, current: usize, desired: usize, maximum: Option<usize>) -> vm::Result<bool> {
            // The table size itself must fit in the guest's u32 index type.
            if u32::try_from(desired).is_err() {
                return Ok(false);
            }
            self.limits.table_growing(current, desired, maximum)
        }

        fn table_grow_failed(&mut self, error: vm::Error) -> vm::Result<()> {
            self.limits.table_grow_failed(error)
        }

        fn instances(&self) -> usize {
            self.limits.instances()
        }

        fn tables(&self) -> usize {
            self.limits.tables()
        }

        fn memories(&self) -> usize {
            self.limits.memories()
        }
    }

    fn compile(wasm: &[u8], limits: Limits) -> Result<vm::Module> {
        let mut config = vm::Config::new();
        config
            .consume_fuel(true)
            .cranelift_nan_canonicalization(true)
            .wasm_relaxed_simd(false)
            .wasm_simd(false)
            .wasm_multi_memory(false)
            .wasm_memory64(false)
            .wasm_tail_call(false)
            .memory_reservation(limits.memory as u64)
            .memory_reservation_for_growth(0)
            .memory_guard_size(65_536)
            .memory_init_cow(false)
            .max_wasm_stack(512 * 1024)
            .wasm_backtrace_max_frames(std::num::NonZeroUsize::new(8));
        let engine = vm::Engine::new(&config).map_err(|e| fault("create mod engine", e))?;
        vm::Module::from_binary(&engine, wasm).map_err(|e| fault("compile mod", e))
    }

    fn log_error(message: &'static str) -> vm::Error {
        vm::format_err!("{message}")
    }

    adapter!(Wasmtime, instantiate, |host| host);
}
