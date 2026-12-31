//! `motion --why`: why a figure that goes by recordings plays the frame that it plays.
use crate::game::Game;
use crate::host::Host;
use agentengine_animation::{Animator, Choice, Library, Verdict, Why, Wish};
use agentengine_core::{Fault, Result, Vec3};
use agentengine_reflect::{Value, json};
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;

/// A question about one figure. It is no part of the state, and to ask changes nothing.
pub(crate) struct Asked {
    name: String,
    figure: Entity,
    /// The last tick that counts.
    until: u64,
    /// The latest search so far.
    last: Option<(u64, Why)>,
}

impl Asked {
    /// Just before the figures go on.
    pub fn look(&mut self, world: &World, figures: &Library, wishes: &BTreeMap<Entity, (Wish, Entity)>, tick: u64) {
        let wish = wishes.get(&self.figure).map(|(wish, _)| wish);
        if tick <= self.until
            && let Some(why) = figures.why(world, self.figure, wish, wish.is_some(), tick)
        {
            self.last = Some((tick, why));
        }
    }

    pub fn answer(self) -> Result<Value> {
        let Self { name, last, .. } = self;
        let Some((tick, why)) = last else {
            return Err(Fault::new(format!("`{name}` has not looked for a frame in these steps")).fix(format!(
                "`value {name}/animator/state` has to be one with `match` for at least 6 ticks, up to that of `--at`"
            )));
        };
        let row = |choice: &Choice| {
            let [feet, hips, path, heading] = choice.parts;
            json!({"clip": choice.clip, "second": choice.second, "cost": choice.cost(), "feet": feet, "hips": hips,
                "path": path, "heading": heading})
        };
        let verdict = match why.verdict {
            Verdict::Taken => "taken",
            Verdict::Playing => "playing",
            Verdict::Feel => "feel",
            Verdict::Second => "second",
            Verdict::Stopping => "stopping",
        };
        let place = |(at, heading): (Vec3, f64)| json!({"at": at.to_array(), "heading": heading});
        Ok(json!({
            "tick": tick,
            "wish": {"speed": why.wish.speed.to_array(), "heading": why.wish.heading,
                "path": why.wish.path.map(|path| path.map(place))},
            "best": row(&why.best),
            "played": why.playing.as_ref().map(row),
            "verdict": verdict,
            "decided": why.decided(),
            "text": format!("{name} at tick {tick}\n{why}"),
        }))
    }
}

impl<G: Game> Host<G> {
    /// From now on remember why this figure, or the one below this entity, chooses what it plays.
    pub(super) fn ask_why(&mut self, name: &str, at: Option<u64>) -> Result<()> {
        let entity = self.entity(name)?;
        let now = self.session.tick.0;
        if at.is_some_and(|at| at <= now) {
            return Err(Fault::new(format!("this is tick {now}, so tick {} is over", at.unwrap_or_default()))
                .fix("go back before it, for example with `back 5s`, and play the same again"));
        }
        let Some(world) = self.session.world() else { return Ok(()) };
        let figures = self.session.state.base.library.figures_of(world);
        let goes = |one: &Entity| {
            world.get::<Animator>(*one).is_some_and(|animator| crate::matching::matches(&figures, animator))
        };
        let figure = std::iter::once(entity).chain(world.children(entity).iter().copied()).find(goes);
        let Some(figure) = figure else {
            let names: Vec<String> =
                world.all::<Animator>().filter(|(one, _)| goes(one)).take(5).map(|(one, _)| world.label(one)).collect();
            let fix = if names.is_empty() {
                "give a state of its graph a set of recordings with `match`, see `describe graphs`".into()
            } else {
                format!("ask for one that has: {}", names.join(", "))
            };
            return Err(Fault::new(format!("the graph of `{name}` has no state with `match`")).fix(fix));
        };
        let asked = Asked { name: name.into(), figure, until: at.unwrap_or(u64::MAX), last: None };
        drop(figures);
        self.session.state.order.why = Some(Box::new(asked));
        Ok(())
    }
}
