//! What the engine does because of a component or a resource that a mod writes. One table has all of them, and what is not in
//! it no mod writes.
//!
//! A right for a path is a right to change a value. The engine also makes, moves, removes, plays and shows things because of
//! a value, and that is more than the path says. So each type of the engine has a row here. The types of a game are its own
//! choice: it names them in `settings.mods.does`.
use crate::any::GameKind;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Component, Reflect, Shape, Shapes, TypeKind, Value, fits};
use agentengine_world::{Entity, Types, World};
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

#[cfg(test)]
mod tests;

/// What a mod needs for a type besides the right for its path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Hold {
    /// Nothing, and why: who reads it, and what comes of that at most.
    Free(&'static str),
    /// It makes, moves or changes a body or something that grows, and that has a limit.
    Counted,
    /// It reaches past its entity, so `*` does not stand for it: a right has to name it. The text says to the player what a
    /// mod with that right can do.
    Named(&'static str),
    /// It is heard, so it also needs the right `play`.
    Play,
    /// No mod writes it, and what the engine does because of it.
    Refused(&'static str),
}

/// A type of the engine.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub name: &'static str,
    pub hold: Hold,
    /// It can bring a body into play, or let something grow.
    pub counts: bool,
    /// Fields that no mod changes, whatever else it writes there. One with `?` can be without a value, so 0 is one.
    pub kept: &'static [&'static str],
    /// The engine only remembers them, so whoever takes the component away can write a new one.
    pub begins_anew: bool,
    /// A field that is a number, and the largest that a mod writes there.
    pub most: Option<(&'static str, f64)>,
    /// It is heard, so it needs the right `play` too.
    pub heard: bool,
    /// It names other entities. `Some(true)` if it moves them, so a mod has to have the right to write them.
    pub links: Option<bool>,
    /// What it does follows from where its entity is, so to move that is as much as to write it.
    pub place: Option<Place>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Place {
    pub is_somewhere: fn(&World) -> bool,
    pub is_at: fn(&World, Entity) -> bool,
    /// Also for whoever moves something that carries it. A camera only goes along.
    pub below: bool,
}

impl Row {
    const fn new(name: &'static str, hold: Hold) -> Self {
        let (counts, heard) = (matches!(hold, Hold::Counted), matches!(hold, Hold::Play));
        Self { name, hold, counts, kept: &[], begins_anew: false, most: None, heard, links: None, place: None }
    }
    const fn counts(self) -> Self {
        Self { counts: true, ..self }
    }
    const fn keeps(self, kept: &'static [&'static str]) -> Self {
        Self { kept, ..self }
    }
    const fn remembers(self, kept: &'static [&'static str]) -> Self {
        Self { kept, begins_anew: true, ..self }
    }
    const fn at_most(self, key: &'static str, most: f64) -> Self {
        Self { most: Some((key, most)), ..self }
    }
    const fn heard(self) -> Self {
        Self { heard: true, ..self }
    }
    const fn links(self) -> Self {
        Self { links: Some(false), ..self }
    }
    const fn pulls(self) -> Self {
        Self { links: Some(true), ..self }
    }
    const fn stands<C: Component>(self) -> Self {
        Self { place: Some(Place { is_somewhere: is_somewhere::<C>, is_at: World::has::<C>, below: false }), ..self }
    }
    /// The same wherever it hangs.
    const fn carried<C: Component>(self) -> Self {
        Self { place: Some(Place { is_somewhere: is_somewhere::<C>, is_at: World::has::<C>, below: true }), ..self }
    }
    /// Whether a right has to name it.
    pub fn is_named(&self) -> bool {
        matches!(self.hold, Hold::Named(_))
    }
    /// Whether its values say more than that it is there, so somebody has to look at them after a write or in a prefab.
    pub fn is_watched(&self) -> bool {
        self.counts || self.is_read()
    }
    /// Whether not each value is right for it.
    pub fn is_read(&self) -> bool {
        !self.kept.is_empty() || self.most.is_some() || self.links.is_some() || !self.notes().is_empty()
    }
    /// What the engine has marked as a note for itself, and how a new one looks. It takes its notes as they are.
    fn notes(&self) -> &'static [(&'static str, Value)] {
        static NOTES: OnceLock<BTreeMap<&'static str, Vec<(&'static str, Value)>>> = OnceLock::new();
        let all = || {
            let mut shapes = Shapes::default();
            let types = known().shapes(&mut shapes);
            let notes = |shape: &Shape| -> Vec<_> {
                let Shape::Named(name) = shape else { return Vec::new() };
                let Some(TypeKind::Struct { fields, .. }) = shapes.get(name).map(|shape| &shape.kind) else {
                    return Vec::new();
                };
                let fields = fields.iter().filter(|field| shapes.remembers(name, field.name));
                fields.map(|field| (field.name, field.default.clone().unwrap_or_default())).collect()
            };
            types.iter().map(|(name, shape)| (*name, notes(shape))).collect()
        };
        NOTES.get_or_init(all).get(self.name).map_or(&[], Vec::as_slice)
    }
}

fn is_somewhere<C: Component>(world: &World) -> bool {
    world.first::<C>().is_some()
}

const fn free(name: &'static str, why: &'static str) -> Row {
    Row::new(name, Hold::Free(why))
}
const fn counted(name: &'static str) -> Row {
    Row::new(name, Hold::Counted)
}
const fn named(name: &'static str, says: &'static str) -> Row {
    Row::new(name, Hold::Named(says))
}
const fn play(name: &'static str) -> Row {
    Row::new(name, Hold::Play)
}
const fn refused(name: &'static str, why: &'static str) -> Row {
    Row::new(name, Hold::Refused(why))
}

const PICTURE: &str = "It can take over the picture";
const LIGHT: &str = "It can change the light and the air of the whole picture";
const GROUND: &str = "It can change the ground and all that grows on it";
const WAYS: &str = "It can open, close and change the ways that others walk";
const WATER: &str = "It can put water anywhere, and change how high it stands and where it flows";
/// The same for a mod that can only write into what it has made.
const OWN_WATER: &str = "It can put water into the world";
const HIDE: &str = "It can hide things";
const PULL: &str = "It can change how all bodies fall and touch";

/// Not a component, but written like one. It moves all that is below.
pub(super) const PARENT: Row =
    named("parent", "It can hang one thing on another, which moves and removes it with that").counts().links();
/// It pulls the bodies at both of its ends, and each can be the one above what it names.
pub(super) const JOINT: Row = counted("joint").pulls();
/// For a type of the engine that nobody has thought about yet.
const UNKNOWN: Row = refused("", "nobody has said yet what the engine does because of it");

const ROWS: &[Row] = &[
    counted("transform"),
    counted("transform2"),
    refused("origin", "it says which entities go when a scene does"),
    refused("anchor", "it loads and unloads the cells of a map"),
    refused("stays", "it keeps an entity when its cell of the map goes"),
    counted("animator").keeps(&["fired", "open", "down", "moved"]),
    free("feet", "only the pose of the feet of its own figure"),
    counted("attached"),
    // Whoever spans nothing is not seen.
    named("spans", HIDE).counts(),
    // A figure that its clip moves goes further with longer legs.
    named("build", "It can change how large figures are, and how far they go").counts(),
    refused("doll", "it makes and removes the limbs of a figure that falls"),
    refused("limb", "it is removed with its figure"),
    free("face", "only the pose of the face of its own figure"),
    free("emitter", "only drawn, with a limit on all particles").keeps(&["remove_at?"]),
    // Many bodies in one place are solved so many times more often for one that asks for it.
    counted("body").keeps(&["group?"]).at_most("iterations", 8.),
    counted("body2"),
    counted("collider"),
    counted("collider2"),
    JOINT,
    counted("joint2").pulls(),
    // On whom it stands.
    counted("character").links(),
    counted("character2").links(),
    // What it holds on to.
    counted("agile").links(),
    #[cfg(feature = "physics")]
    named("ladder", WAYS).stands::<crate::physics::Ladder>(),
    #[cfg(feature = "physics")]
    named("climbable", WAYS).stands::<crate::physics::Climbable>(),
    counted("walker").links(),
    // Whoever has it as their goal goes where it says, wherever it is itself.
    named("group", "It can send others where they walk together").links(),
    named("obstacle", WAYS).stands::<agentengine_nav::Obstacle>(),
    named("terrain", GROUND).counts().carried::<agentengine_land::Terrain>(),
    named("terrain_look", GROUND),
    named("stamp", GROUND).carried::<agentengine_land::Stamp>(),
    counted("scatter"),
    // Only drawn, but it has a place looked for on all of its ground.
    counted("grass"),
    named("clearing", GROUND).carried::<agentengine_land::Clearing>(),
    named("wind", "It can change the wind of the whole scene").stands::<agentengine_land::Wind>(),
    counted("on_ground"),
    refused("planted", "it makes prefabs grow anew"),
    // Its end can take away the whole entity.
    free("decal", "only drawn, and it stays until somebody removes it").keeps(&["life", "fade", "since?"]),
    refused("played", "it removes its entity"),
    named("terrain_tile", GROUND).counts().carried::<agentengine_land::TerrainTile>(),
    free("sprite", "only drawn"),
    free(
        "sprite_animation",
        "it plays clips of its own sheet, whose events the game hears as when it plays them itself",
    )
    // Each frame that begins on the way can have an event.
    .remembers(&["time", "started", "finished"])
    .at_most("speed", 8.),
    counted("shape2"),
    free("text2", "only drawn"),
    counted("tilemap"),
    free("parallax", "only where its own sprite is drawn"),
    named("camera2", PICTURE).counts().links().stands::<agentengine_sprite::Camera2>(),
    free("light2", "only drawn"),
    named("ambient2", LIGHT),
    free("occluder2", "only drawn, as a shadow"),
    counted("solid"),
    counted("turns").links(),
    play("sound"),
    play("sounds"),
    named("area", WAYS).stands::<crate::WalkArea>(),
    named("link", WAYS).stands::<crate::WalkLink>(),
    free("look", "only drawn, on its own entity and below"),
    free("flash", "only drawn, and its end takes away nothing but itself").remembers(&["passed"]),
    refused("freeze", "it stops the whole world, and removes its entity in the end"),
    named("rig", PICTURE).counts().links().stands::<crate::Rig>(),
    play("room"),
    named("hearing", "It can change what the player hears, and from where").heard().links(),
    free("surface", "only which sound a step on it has, that is heard anyway"),
    named("music", "It can change the music").heard(),
    named("opening", "It can hide rooms and open and close the way of sound").stands::<crate::Opening>(),
    refused("spoken_line", "it speaks with the voice of a figure"),
    counted("mesh"),
    refused("blocks", "it changes the ground, and nobody counts yet how many triangles bodies then lie on"),
    free("material", "only drawn"),
    free("light", "only drawn"),
    named("camera", PICTURE).links().stands::<crate::Camera>(),
    named("sky", LIGHT),
    // The first one counts, wherever it is.
    named("post_process", PICTURE),
    named("hidden", HIDE),
    free("no_reflection", "only drawn"),
    free("light_channels", "only drawn"),
    free("sway", "only drawn"),
    named("water", WATER).carried::<crate::Water>(),
    free("water_optics", "only drawn"),
    named("water_flow", WATER).carried::<crate::WaterFlow>(),
    free("fades", "only how its own entity and what is below are drawn"),
    free("trail", "only drawn, up to a number of places").remembers(&["past", "carried", "ticks", "held"]),
    named("air", LIGHT).stands::<crate::Air>(),
    named("probes", LIGHT).stands::<crate::Probes>(),
    // The stored light is worked out again without it and all below it.
    named("movable", "It can change the light on all that is around a thing"),
    named("mirror_room", LIGHT).stands::<crate::MirrorRoom>(),
    free("blocks_light", "only drawn, as a shadow"),
    refused("net_owner", "it says which player drives something"),
];

/// All types of the engine, also those that only some games have.
fn known() -> &'static Types {
    static KNOWN: OnceLock<Types> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let mut types = Types::new();
        crate::look::types(&mut types);
        agentengine_scene::map::types(&mut types);
        #[cfg(feature = "multiplayer")]
        types.add::<crate::net::Owner>();
        types
    })
}

/// What stands here of this component. `None` if it is one that the game has made, also under the name of one of the engine.
pub(super) fn row(types: &Types, name: &str) -> Option<&'static Row> {
    if name == PARENT.name {
        return Some(&PARENT);
    }
    let is_ours = known().agree(types, name);
    is_ours.then(|| ROWS.iter().find(|row| row.name == name).unwrap_or(&UNKNOWN))
}

/// Those whose place counts.
pub(super) fn placed() -> impl Iterator<Item = (&'static Row, Place)> {
    ROWS.iter().filter_map(|row| Some((row, row.place?)))
}

/// Those that a `*` in a right does not stand for.
#[cfg(test)]
pub(super) fn held() -> impl Iterator<Item = &'static str> {
    let held = |row: &&Row| !matches!(row.hold, Hold::Free(_) | Hold::Counted);
    ROWS.iter().chain([&PARENT]).filter(held).map(|row| row.name)
}

/// Those that a mod can write, whether a right has to name them, and the fields that not every value may have.
#[cfg(test)]
pub(super) fn written() -> impl Iterator<Item = (&'static str, bool, Vec<&'static str>)> {
    let kept = |row: &Row| {
        let kept = row.kept.iter().map(|key| key.trim_end_matches('?')).chain(row.most.map(|(key, _)| key));
        kept.chain(row.notes().iter().map(|(key, _)| *key))
    };
    let rows = ROWS.iter().chain([&PARENT]).filter(|row| !matches!(row.hold, Hold::Refused(_)));
    rows.map(move |row| (row.name, row.is_named(), kept(row).collect()))
}

/// A resource of the engine in the state of a game. Only these parts of it can be written, each with a right that names it.
/// Without a name the whole is one part.
struct Resource {
    shape: fn(&mut Shapes) -> Shape,
    parts: &'static [(&'static [&'static str], &'static str)],
    /// What the engine does with the rest of it.
    why: &'static str,
}

const PHYSICS: &[(&[&str], &str)] = &[(&["gravity"], PULL), (&["unit"], PULL), (&["iterations"], PULL)];
const BUILT: &str = "the engine remembers there what it has built";

const RESOURCES: &[Resource] = &[
    #[cfg(feature = "physics")]
    Resource { shape: crate::physics::Physics::describe, parts: PHYSICS, why: BUILT },
    #[cfg(feature = "physics-flat")]
    Resource { shape: crate::physics::Physics2::describe, parts: PHYSICS, why: BUILT },
    #[cfg(feature = "physics")]
    Resource {
        shape: crate::Navigation::describe,
        parts: &[(&["mesh", "links"], WAYS), (&["mesh", "settings", "areas"], WAYS)],
        why: BUILT,
    },
    Resource {
        shape: agentengine_nav::NavMesh::describe,
        parts: &[(&["links"], WAYS), (&["settings", "areas"], WAYS)],
        why: BUILT,
    },
    Resource { shape: crate::Navigation2::describe, parts: &[(&["grid"], WAYS)], why: BUILT },
    Resource { shape: agentengine_nav::Grid::describe, parts: &[(&[], WAYS)], why: BUILT },
    Resource { shape: agentengine_world::Random::describe, parts: &[], why: "the chance of the game follows from it" },
];

/// What a game consists of, by its types. So it is known what a path leads to before anything is there.
#[derive(Clone, Default)]
pub(super) struct Known(Option<Arc<Parts>>);

struct Parts {
    types: Types,
    state: Shape,
    shapes: Shapes,
    /// The names of the resources of the engine among these shapes.
    resources: Vec<(String, &'static Resource)>,
}

/// It follows from the program alone.
impl PartialEq for Known {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl fmt::Debug for Known {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Known")
    }
}

/// What a path leads to that is no free value.
enum Reached {
    /// The keys at these places have to be named.
    Named(&'static str, Range<usize>),
    Refused(&'static str),
}

impl Known {
    pub fn of(kind: GameKind) -> Self {
        let (mut types, mut shapes) = (Types::new(), Shapes::default());
        crate::look::types(&mut types);
        (kind.types)(&mut types);
        let state = (kind.shape)(&mut shapes);
        let name = |one: &'static Resource, shapes: &mut Shapes| match (one.shape)(shapes) {
            Shape::Named(name) => Some((name, one)),
            _ => None,
        };
        let resources = RESOURCES.iter().filter_map(|one| name(one, &mut shapes)).collect();
        Self(Some(Arc::new(Parts { types, state, shapes, resources })))
    }

    /// Whether a right for this component has to name it.
    pub fn is_named(&self, component: &str) -> bool {
        let own = self.0.as_ref().and_then(|parts| row(&parts.types, component));
        own.map_or(component == PARENT.name, |row| row.is_named())
    }
    /// Why no mod writes this component.
    pub fn is_refused(&self, component: &str) -> Option<&'static str> {
        match row(&self.0.as_ref()?.types, component)?.hold {
            Hold::Refused(why) => Some(why),
            _ => None,
        }
    }

    /// What stands here of this component, see [`row`].
    pub fn row(&self, component: &str) -> Option<&'static Row> {
        row(&self.0.as_ref()?.types, component)
    }

    /// Whether code with these rights of the game can bring this component of the engine into the world. A prefab of a mod
    /// can have each one that needs no name.
    pub fn brings(&self, does: &[&str], name: &str) -> bool {
        let (Some(parts), Some(own)) = (&self.0, row(known(), name)) else { return false };
        let is_named = match own.hold {
            Hold::Refused(_) => return false,
            Hold::Named(_) => true,
            Hold::Free(_) | Hold::Counted | Hold::Play => false,
        };
        does.iter().any(|right| match right.split_once(':') {
            Some(("spawn", _)) => !is_named,
            Some(("write", path)) => {
                let keys: Vec<_> = path.split('/').filter(|key| *key != "**").collect();
                let is_deep = path.split('/').any(|key| key == "**");
                let mut brings = false;
                super::rights::ends(&parts.state, &parts.shapes, &keys, &mut |shape, rest| {
                    brings |= match behind_world(shape, rest).map(|rest| rest.get(1)) {
                        Some(Some(key)) => {
                            if is_named {
                                *key == name
                            } else {
                                fits(key, name)
                            }
                        }
                        Some(None) => !is_named && is_deep,
                        // It can end above the world.
                        None => !is_named && is_deep && rest.is_empty(),
                    };
                    true
                });
                brings
            }
            _ => false,
        })
    }

    /// Whether these rights are enough for a path outside of the world.
    pub fn check<'a>(&self, keys: &[&str], rights: impl Iterator<Item = &'a str> + Clone) -> Result<()> {
        self.reached(keys).into_iter().try_for_each(|one| match one {
            Reached::Refused(why) => Err(no_mod(&keys.join("/"), why)),
            Reached::Named(_, place) => is_named(keys, place, rights.clone()),
        })
    }
    /// Whether a mod can ask for this one, and the game names the same. What stands behind a `*` is left for each write.
    pub fn check_right<'a>(&self, right: &str, rights: impl Iterator<Item = &'a str> + Clone) -> Result<()> {
        let keys: Vec<_> = right.split('/').filter(|key| *key != "**").collect();
        self.reached(&keys).into_iter().try_for_each(|one| match one {
            Reached::Refused(why) if !right.contains('*') => Err(no_mod(right, why)),
            Reached::Named(_, place) if !has_star(&keys[place.clone()]) => {
                is_named(&keys, place, rights.clone()).map_err(|fault| fault.fix(GAME))
            }
            _ => Ok(()),
        })
    }

    /// Whether a mod can write at this path outside of the world because of one right of the game.
    pub fn gives(&self, path: &str, right: &str) -> bool {
        let keys: Vec<_> = path.split('/').collect();
        self.reached(&keys).into_iter().all(|one| match one {
            Reached::Refused(_) => false,
            Reached::Named(_, place) => {
                !has_star(&keys[place.clone()]) && is_named(&keys, place, std::iter::once(right)).is_ok()
            }
        })
    }

    /// Whether anything can come of a right for this path. A mod can have one of which each write is refused: for a field
    /// that belongs to the engine, for what is heard without `plays`, and for a resource whose parts it has to name.
    /// `field` is the component with the key behind it, if the path leads to one.
    pub fn check_use(&self, path: &str, field: Option<(&str, Option<&str>)>, plays: bool) -> Result<()> {
        let Some(parts) = &self.0 else { return Ok(()) };
        if let Some((row, key)) = field.and_then(|(component, key)| Some((self.row(component)?, key))) {
            if row.heard && !plays {
                return Err(unheard(row));
            }
            let kept = row.kept.iter().find(|own| Some(own.trim_end_matches('?')) == key);
            let note = row.notes().iter().find(|(own, _)| Some(*own) == key);
            return match (kept, note) {
                (Some(own), _) => Err(keeps(row, own)),
                (None, Some((own, _))) => Err(remembers(row, own)),
                (None, None) => Ok(()),
            };
        }
        let keys: Vec<_> = path.split('/').filter(|key| *key != "**").collect();
        if has_star(&keys) {
            return Ok(());
        }
        let mut whole = None;
        super::rights::ends(&parts.state, &parts.shapes, &keys, &mut |shape, rest| {
            whole = whole.or_else(|| parts.resource(shape).filter(|_| rest.is_empty()));
            true
        });
        let names = |one: &Resource| one.parts.iter().map(|(own, _)| own.join("/")).collect::<Vec<_>>();
        match whole.map(|one| (one.why, names(one))) {
            Some((why, names)) if names.is_empty() => Err(no_mod(path, why)),
            // The whole is a part.
            Some((_, names)) if !names.contains(&String::new()) => Err(unnamed(path, &names.join("` or `"))),
            _ => Ok(()),
        }
    }

    /// Whether this right for a path is only for what the mod itself makes.
    pub fn is_own(&self, right: &str, who: &str) -> bool {
        let keys: Vec<_> = right.split('/').collect();
        let Some(parts) = &self.0 else { return false };
        let mut is_own = false;
        super::rights::ends(&parts.state, &parts.shapes, &keys, &mut |shape, rest| {
            let name = behind_world(shape, rest).and_then(|rest| rest.first());
            is_own |= name.is_some_and(|name| super::code::is_made_by(who, name));
            true
        });
        is_own
    }

    /// What a mod with this right for a path can do that the path does not say, for the player.
    pub fn says(&self, right: &str, is_own: bool) -> Option<&'static str> {
        let keys: Vec<_> = right.split('/').filter(|key| *key != "**").collect();
        let Some(parts) = &self.0 else { return None };
        let mut says = None;
        super::rights::ends(&parts.state, &parts.shapes, &keys, &mut |shape, rest| {
            if let Some(name) = behind_world(shape, rest).and_then(|rest| rest.get(1))
                && let Some(Hold::Named(own)) = row(&parts.types, name).map(|row| row.hold)
            {
                says = Some(own);
            }
            true
        });
        says.or_else(|| {
            self.reached(&keys).into_iter().find_map(|one| match one {
                Reached::Named(own, place) if !has_star(&keys[place.clone()]) => Some(own),
                _ => None,
            })
        })
        .map(|says| if is_own && says == WATER { OWN_WATER } else { says })
    }

    fn reached(&self, keys: &[&str]) -> Vec<Reached> {
        let mut found = Vec::new();
        let Some(parts) = &self.0 else { return found };
        super::rights::ends(&parts.state, &parts.shapes, keys, &mut |shape, rest| {
            if let Some(one) = parts.resource(shape) {
                let at = keys.len() - rest.len();
                let is_in =
                    |own: &[&str]| own.len() <= rest.len() && own.iter().zip(rest).all(|(own, key)| fits(key, own));
                found.push(match one.parts.iter().find(|(own, _)| is_in(own)) {
                    // Nothing in it has a name, so the key that leads to it counts.
                    Some(([], says)) => Reached::Named(says, at.saturating_sub(1)..at),
                    Some((own, says)) => Reached::Named(says, at..at + own.len()),
                    None => Reached::Refused(one.why),
                });
                return false;
            }
            if rest.is_empty()
                && let Some(one) = parts.holds(shape, &mut Vec::new())
            {
                found.push(Reached::Refused(one.why));
            }
            true
        });
        found
    }
}

/// The keys behind that of a world, if this is how one looks.
fn behind_world<'a, 'k>(shape: &Shape, rest: &'a [&'k str]) -> Option<&'a [&'k str]> {
    match shape {
        Shape::Map(inner) if **inner == Shape::Any => Some(rest),
        // A map of the scenes tells nothing of itself.
        Shape::Any => rest.split_first().filter(|(key, _)| fits(key, "world")).map(|(_, rest)| rest),
        _ => None,
    }
}
fn has_star(keys: &[&str]) -> bool {
    keys.iter().any(|key| key.contains('*'))
}
/// Whether one of these rights has the same keys at this place.
fn is_named<'a>(keys: &[&str], place: Range<usize>, mut rights: impl Iterator<Item = &'a str>) -> Result<()> {
    let own = &keys[place.clone()];
    if rights.any(|right| right.split('/').skip(place.start).take(place.len()).eq(own.iter().copied())) {
        return Ok(());
    }
    Err(unnamed(&keys.join("/"), &own.join("/")))
}

impl Parts {
    fn resource(&self, shape: &Shape) -> Option<&'static Resource> {
        let Shape::Named(name) = shape else { return None };
        self.resources.iter().find(|(own, _)| own == name).map(|(_, one)| *one)
    }
    /// A resource somewhere in this.
    fn holds(&self, shape: &Shape, seen: &mut Vec<String>) -> Option<&'static Resource> {
        if let Some(one) = self.resource(shape) {
            return Some(one);
        }
        if let Shape::Named(name) = shape {
            if seen.contains(name) {
                return None;
            }
            seen.push(name.clone());
        }
        let mut found = None;
        super::rights::inside(shape, &self.shapes, &mut |inner| found = found.or_else(|| self.holds(inner, seen)));
        found
    }
}

/// What a write asks about the rights of its mod.
pub(crate) enum Wish<'a> {
    /// Whether one of them names the component to which this path leads.
    Names(&'a str),
    Plays,
    /// Whether it may let this entity move, or at least know of it.
    Reaches {
        label: &'a str,
        moves: bool,
    },
}

/// Whether a mod may have such a component at this path, before anybody looks into it.
pub(super) fn may(row: &Row, path: &str, asks: &mut dyn FnMut(Wish<'_>) -> bool) -> Result<()> {
    match row.hold {
        Hold::Refused(why) => Err(no_mod(row.name, why)),
        Hold::Named(_) if !asks(Wish::Names(path)) => Err(unnamed(path, row.name)),
        _ if row.heard && !asks(Wish::Plays) => Err(unheard(row)),
        _ => Ok(()),
    }
}

fn unheard(row: &Row) -> Fault {
    Fault::new(format!("`{}` is heard, so it needs the right `play`", row.name))
        .fix("write `play` into `does` of its mod.toml")
}

/// Whether the fields that belong to the engine are as they were, and no number is too large. Without a component they
/// were empty.
pub(super) fn is_kept(row: &Row, before: &Value, now: &Value) -> Result<()> {
    if row.begins_anew && now.is_null() {
        return Ok(());
    }
    let of = |value: &Value, key: &str| {
        let value = match key.strip_suffix('?') {
            Some(key) => value.get(key).filter(|value| !value.is_null()),
            None => value.get(key).filter(|value| !is_blank(value)),
        };
        value.cloned()
    };
    if let Some(key) = row.kept.iter().find(|key| of(before, key) != of(now, key)) {
        return Err(keeps(row, key));
    }
    // Whoever takes the component away takes its notes too.
    let is_note_kept = |(key, new): &&(&str, Value)| match now.get(key) {
        Some(now) => before.get(key).map_or_else(|| is_new(now, new), |before| before == now),
        None => now.is_null() || before.get(key).is_none_or(|before| is_new(before, new)),
    };
    if let Some((key, _)) = row.notes().iter().find(|note| !is_note_kept(note)) {
        return Err(remembers(row, key));
    }
    let Some((key, most)) = row.most else { return Ok(()) };
    let number = |value: &Value| value.get(key).and_then(Value::as_f64);
    if number(now).is_some_and(|number| number > most) && number(before) != number(now) {
        let fault = Fault::new(format!("a mod writes at most {most} into `{}/{key}`", row.name));
        return Err(fault.fix("write a smaller number"));
    }
    Ok(())
}
fn remembers(row: &Row, key: &str) -> Fault {
    let fault = Fault::new(format!("no mod writes `{}/{key}`: the engine remembers something there", row.name));
    fault.fix("write the other fields alone, each by its own path")
}
fn keeps(row: &Row, key: &str) -> Fault {
    let key = key.trim_end_matches('?');
    let fault =
        Fault::new(format!("no mod writes `{}/{key}`: the game and the engine do things because of it", row.name));
    let anew = if row.begins_anew { ", or write `null` first to begin anew" } else { "" };
    fault.fix(format!("write the other fields alone, each by its own path{anew}"))
}
/// Whether a saved value is this one. A save leaves some out that nobody has written.
fn is_new(saved: &Value, new: &Value) -> bool {
    match (saved, new) {
        (Value::Object(saved), Value::Object(new)) => {
            saved.iter().all(|(key, saved)| new.get(key).is_some_and(|new| is_new(saved, new)))
        }
        _ => saved == new || is_blank(saved) && is_blank(new),
    }
}
/// What a field has that nobody has written.
fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Number(number) => number.as_f64() == Some(0.),
        Value::String(text) => text.is_empty(),
        Value::Array(all) => all.iter().all(|one| one.is_number() && is_blank(one)),
        Value::Object(all) => all.is_empty(),
        Value::Bool(true) => false,
    }
}

/// Of a component that names an entity, whether there is none or the mod may not reach it. Nobody can tell from it which.
pub(super) fn unreached(row: &Row) -> Fault {
    let Some(moves) = row.links else {
        return row.kept.first().map_or_else(|| Fault::new("there is no such entity"), |key| keeps(row, key));
    };
    let fault =
        Fault::new(format!("`{}` names an entity that is not there, or that no right of the mod is for", row.name));
    let right = if moves { "that it may write" } else { "of which it may read or write a part" };
    fault.fix(format!("name one that it has made, or one {right}"))
}

/// Of something that a mod wants to move.
pub(super) fn moves(what: &str, row: &Row) -> Fault {
    let name = row.name;
    Fault::new(format!("{what} has or carries a `{name}`, so to move it needs a right that names `{name}`"))
        .fix(format!("write `{name}` in place of `*` into `does` of its mod.toml, if the game allows that"))
}
pub(super) fn no_mod(name: &str, why: &str) -> Fault {
    Fault::new(format!("no mod writes `{name}`: {why}")).fix("let the game do it, with a command of its own")
}
/// If only the game has not named it.
pub(super) const GAME: &str = "the game has to name it in `settings.mods.does` too, because `*` does not stand for it";
pub(super) fn unnamed(path: &str, name: &str) -> Fault {
    Fault::new(format!("`{path}` needs a right that names `{name}`, and `*` does not"))
        .fix(format!("write `{name}` in place of `*` into `does` of its mod.toml, if the game allows that"))
}
