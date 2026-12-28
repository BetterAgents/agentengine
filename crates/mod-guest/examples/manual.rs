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
    fn tick(&mut self, game: &Game, act: &mut Acts) {
        self.0 += 1;
        if game.get("bad_save").is_some() {
            act.tell("discard this action");
            act.keep(f64::NAN);
        }
        // A later valid save cannot hide a serialization failure.
        act.keep(self.0);
    }

    fn answer(&mut self, game: &Game, question: &str, asked: Value) -> Value {
        if question == "score" {
            return game.get("score").cloned().unwrap_or_default();
        }
        if question == "increment" {
            self.0 += 1;
            return self.0.into();
        }
        asked
    }
}

export!(Count);
