//! Save a count as a single integer, including on answer-only ticks.
use agentengine_mod::*;

#[derive(Default)]
pub struct Count(u32);

impl Keep for Count {
    fn keep(&self) -> Result<Value, String> {
        Ok(self.0.into())
    }

    fn restore(&mut self, kept: Value) -> Result<(), String> {
        self.0 = serde_json::from_value(kept).map_err(|e| e.to_string())?;
        Ok(())
    }
}

impl Mod for Count {
    fn tick(&mut self, _: &Game, act: &mut Acts) {
        self.0 += 1;
        act.keep(self.0);
    }
}

export!(Count);
