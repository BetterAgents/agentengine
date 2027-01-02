//! What the player means with a place of the picture, in words and values.
use crate::any::AnyGame;
use crate::host::Host;
use crate::picture::Shot;
use agentengine_core::{Result, Vec2};
use agentengine_reflect::{Value, json};
use agentengine_sprite::Camera2;
use agentengine_ui::{Layer, Role, Widget};
use agentengine_world::{Entity, World};

/// With one of these, something can be run into.
const STOPS: [&str; 8] = ["solid", "collider", "body", "character", "collider2", "body2", "character2", "terrain"];

#[derive(Default)]
pub struct Below {
    pub facts: Value,
    pub name: String,
    /// Whom the player plays who has this part of the picture. That is often who is meant, whatever they point at.
    pub own: Option<Value>,
}

impl Host<dyn AnyGame> {
    /// What the player means with this place. The session is that of the note.
    pub(super) fn below(&mut self, at: Vec2, layers: &[Layer], scale: f32) -> Result<Below> {
        let shot = Shot::new(self.size);
        let all = self.pick(&shot, at)?;
        let mut found = Below { facts: json!({"at": [at.x.round() as i32, at.y.round() as i32]}), ..Below::default() };
        let whole = self.compose(&shot)?;
        let player = whole.panes.iter().find(|pane| pane.area.has(at)).map(|pane| pane.player);
        if let Some(player) = player {
            found.facts["player"] = player.into();
        }
        found.own = self.played_by(player.unwrap_or(0)).map(|name| self.entity_told(&name));
        // What lies over the scene is what they see there.
        if let Some(widget) = widget(layers, at * f64::from(1. / scale)) {
            found.facts["widget"] = widget.path.as_str().into();
            let value = if widget.value.is_null() { String::new() } else { format!(" {}", widget.value) };
            found.facts["widget_text"] = format!("{}{value}", widget.text).trim().into();
            found.name = format!("`{}` of the interface", widget.path);
        }
        let names = all.as_array().into_iter().flatten().filter_map(|one| Some((one, one["entity"].as_str()?)));
        let names: Vec<(&Value, &str)> = names.collect();
        if let Some((one, name)) = names.first() {
            found.facts["entity"] = self.entity_told(name);
            found.facts["entity"]["hit"] = one["at"].clone();
            if found.name.is_empty() {
                found.name = (*name).to_owned();
            }
            let behind: Vec<&str> = names.iter().skip(1).map(|(_, name)| *name).filter(|one| one != name).collect();
            if !behind.is_empty() {
                found.facts["behind"] = json!(behind[..behind.len().min(3)]);
            }
        }
        Ok(found)
    }

    fn played_by(&self, player: usize) -> Option<String> {
        let world = self.session.world()?;
        let own = u8::try_from(player).ok().filter(|player| *player > 0).and_then(|player| {
            let flat = || world.get::<Camera2>(agentengine_sprite::seen(world, player)?)?.follow;
            crate::rig::target(world, player).or_else(flat)
        });
        own.map(|entity| world.label(entity)).or_else(|| self.main_entity())
    }

    /// An entity with its values, and the line of a file that each component comes from.
    fn entity_told(&self, name: &str) -> Value {
        let mut out = json!({"name": name});
        let Some(world) = self.session.world() else { return out };
        let game = &self.session.state.game;
        let path = crate::brief::place(game, world).map(|place| match place.as_str() {
            "" => name.to_owned(),
            place => format!("{place}/{name}"),
        });
        let parts = path.and_then(|path| Some((crate::brief::brief(game, &path, None).ok()?.0, path)));
        let Some((mut parts, path)) = parts.filter(|(parts, _)| !parts.is_empty()) else { return out };
        out["path"] = path.into();
        let values = parts.swap_remove(0).1;
        let line = |path: &str| {
            let source = self.session.base().scenes.where_from(world, path).ok()?;
            source.lines.first().map(|(file, line, _)| format!("assets/{file}:{line}"))
        };
        let keys: Vec<&String> = values.as_object().into_iter().flatten().map(|(key, _)| key).collect();
        let from = keys.iter().filter_map(|key| Some(((*key).clone(), line(&format!("{name}/{key}"))?.into())));
        out["from"] = Value::Object(from.collect());
        let types = &self.session.base().types;
        let own = keys.iter().filter(|key| types.contains(key) && !crate::brief::is_known(types, key));
        out["own"] = own.map(|key| Value::from(key.as_str())).collect();
        if world.find(name).is_some_and(|entity| is_passed(world, entity)) {
            out["passed"] = true.into();
        }
        out["values"] = values;
        out
    }
}

/// Somebody sees this thing, others go through it, and there are some that stop them.
fn is_passed(world: &World, entity: Entity) -> bool {
    let has = |entity: Entity, some: &[&str]| world.component_names(entity).iter().any(|name| some.contains(name));
    fn below(world: &World, entity: Entity, is: &dyn Fn(Entity) -> bool) -> bool {
        is(entity) || world.children(entity).iter().any(|child| below(world, *child, is))
    }
    let stops = |entity| has(entity, &STOPS);
    has(entity, &["mesh", "model"])
        && !below(world, entity, &stops)
        && !std::iter::successors(world.parent(entity), |above| world.parent(*above)).any(stops)
        && world.entities().any(stops)
}

/// What can be seen of the interface at a place and is not only room for others.
fn widget(layers: &[Layer], at: Vec2) -> Option<&Widget> {
    let is_one = |role: &Role| {
        !matches!(role, Role::Group | Role::Panel | Role::Dialog | Role::Scroll | Role::List | Role::Menu)
    };
    let mut here = layers.iter().filter(|layer| layer.widget.rect.has_point(at));
    let first = here.find(|layer| layer.hides || !layer.widget.path.is_empty() && is_one(&layer.widget.role))?;
    Some(&first.widget).filter(|widget| !widget.path.is_empty() && is_one(&widget.role))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_core::Rect2;

    #[test]
    fn a_dialog_hides_what_is_behind_it_and_a_group_does_not() {
        let layer = |path: &str, role: Role, hides: bool, [x, y, w, h]: [f32; 4]| Layer {
            widget: Widget {
                path: path.into(),
                role,
                text: String::new(),
                value: Value::Null,
                state: Vec::new(),
                player: 0,
                rect: Rect2 { position: Vec2::new(x, y), size: Vec2::new(w, h) },
            },
            hides,
        };
        let layers = [
            layer("menu/play", Role::Button, true, [20., 20., 40., 20.]),
            layer("", Role::Panel, true, [10., 10., 80., 80.]),
            layer("hud", Role::Group, false, [0., 0., 200., 30.]),
            layer("hud/fish", Role::Label, false, [0., 0., 100., 30.]),
        ];
        let at = |x: f32, y: f32| widget(&layers, Vec2::new(x, y)).map(|widget| widget.path.as_str());
        assert_eq!(at(30., 30.), Some("menu/play"));
        assert_eq!(at(70., 20.), None, "the panel is in front of the label");
        assert_eq!((at(95., 5.), at(150., 5.)), (Some("hud/fish"), None));
    }
}
