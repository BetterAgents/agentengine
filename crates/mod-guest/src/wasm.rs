//! The host only sees offsets in the guest's own memory. No host pointer
//! comes back into Rust. Keep the reply alive until the next mod_space.

use crate::{Act, Call, Game, Mod, Try, Value, pack};

#[allow(unsafe_code)]
pub(crate) fn log(text: &str) {
    #[link(wasm_import_module = "engine")]
    unsafe extern "C" {
        #[link_name = "log"]
        fn write(ptr: *const u8, len: usize);
    }
    // SAFETY: the slice remains live during the synchronous read by the host.
    unsafe { write(text.as_ptr(), text.len()) }
}

fn fail(reason: &str) -> ! {
    log(reason);
    core::arch::wasm32::unreachable()
}

#[derive(Default)]
pub struct Guest<T> {
    buffer: Vec<u8>,
    input: pack::Decoder,
    output: pack::Encoder,
    running: Option<Try<T>>,
}

impl<T: Mod + Default> Guest<T> {
    pub fn space(&mut self, len: i32) -> i32 {
        if len as usize > pack::MAX_BYTES {
            fail("mod_space requested more than 1 MiB");
        }
        self.buffer.resize(len as usize, 0);
        self.buffer.as_mut_ptr() as i32
    }

    pub fn call(&mut self, what: i32, ptr: i32, len: i32) -> i64 {
        if ptr != self.buffer.as_ptr() as i32 || len as usize != self.buffer.len() {
            fail("mod_call did not use the buffer returned by mod_space");
        }
        let value = self.input.decode(&self.buffer).unwrap_or_else(|error| fail(&error.to_string()));
        let reply = self.run(what, value).unwrap_or_else(|error| fail(&error));
        self.buffer = self.output.encode(&reply).unwrap_or_else(|error| fail(&error.to_string()));
        ((self.buffer.as_ptr() as i64) << 32) | self.buffer.len() as i64
    }

    fn run(&mut self, what: i32, value: Value) -> Result<Value, String> {
        if what == Call::Begin as i32 {
            let [kept, settings, reads] = fields(value)?;
            let Value::Object(mut reads) = reads else { return Err("expected an object of reads".into()) };
            if !settings.is_object() || self.running.is_some() {
                return Err("expected one begin with an object of settings".into());
            }
            let mut program = T::default();
            if !kept.is_null() {
                program.restore(kept)?;
            }
            let mut running = Try::new(program);
            reads.sort_keys();
            running.game = Game { reads, settings };
            running.begin();
            self.running = Some(running);
            return Ok(Value::Null);
        }
        let running = self.running.as_mut().ok_or("expected begin before the first tick or question")?;
        let [first, second] = fields(value)?;
        let (answer, kept) = if what == Call::Tick as i32 {
            let (Value::Object(changes), Value::Array(removed)) = (first, second) else {
                return Err("expected changed paths and a list of removed paths".into());
            };
            let reads = &mut running.game.reads;
            for path in removed {
                reads.shift_remove(path.as_str().ok_or("expected a removed path")?);
            }
            let before = reads.len();
            reads.extend(changes);
            if reads.len() != before {
                reads.sort_keys();
            }
            let (acts, kept) = running.run_tick()?;
            (Value::Array(acts.items.into_iter().map(Act::into_value).collect()), kept)
        } else if what == Call::Answer as i32 {
            running.run_answer(first.as_str().ok_or("expected a question name")?, second)?
        } else {
            return Err("unknown mod_call number".into());
        };
        Ok(Value::Array(vec![answer, kept]))
    }
}

fn fields<const N: usize>(value: Value) -> Result<[Value; N], String> {
    if let Value::Array(items) = value {
        if let Ok(array) = items.try_into() {
            return Ok(array);
        }
    }
    Err(format!("expected an array of {N} fields"))
}
