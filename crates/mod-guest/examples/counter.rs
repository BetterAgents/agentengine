//! The same mod runs as a native test here and as Wasm in agentengine-mods.
use agentengine_mod::*;

#[derive(Default, Keep)]
pub struct Counter {
    made: u32,
    answers: u32,
    sample: Option<f32>,
    #[keep(skip)]
    ticks: u32,
    #[keep(skip)]
    initial_score: Value,
}

impl Mod for Counter {
    fn begin(&mut self, game: &Game) {
        self.initial_score = game.get("score").cloned().unwrap_or_default();
        if let Some(label) = game.settings()["label"].as_str() {
            log(label);
        }
    }

    fn tick(&mut self, game: &Game, act: &mut Acts) {
        self.ticks += 1;
        if game.get("sample").is_some() {
            self.sample = Some(game.f32("sample").sqrt());
        }
        if game.f32("score") > 10. && self.made < game.setting("count") {
            act.spawn("light", &format!("light-{}", self.made), vec3(self.made as f32, 1., 0.));
            self.made += 1;
        }
        if game.get("inspect").is_some() {
            act.send(json!({"set": self.made}));
            act.write("ticks", self.ticks);
            act.remove("old");
            act.play("bell", None);
            act.tell("done");
        }
        // Exercise recovery after changes to both memory and pending requests.
        if game.get("fail").is_some() {
            log("in counter.tick");
            panic!("test trap");
        }
    }

    fn answer(&mut self, game: &Game, question: &str, asked: Value) -> Value {
        self.answers += 1;
        match question {
            "score" => game.get("score").cloned().unwrap_or_default(),
            "initial_score" => self.initial_score.clone(),
            "paths" => Value::Array(game.reads().keys().cloned().map(Value::String).collect()),
            "answers" => self.answers.into(),
            _ => asked,
        }
    }
}

export!(Counter);
