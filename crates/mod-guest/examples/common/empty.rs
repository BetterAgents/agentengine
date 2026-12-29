use agentengine_mod::*;

#[derive(Default, Keep)]
pub struct Empty;

// Tick does no work. Tests can read the complete snapshot back separately.
impl Mod for Empty {
    fn answer(&mut self, game: &Game, question: &str, asked: Value) -> Value {
        if question == "snapshot" { Value::Object(game.reads().clone()) } else { asked }
    }
}
