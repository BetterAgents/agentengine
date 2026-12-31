//! How many bodies mods bring into play. Each one that they make, move or change costs time in every tick from then on, and
//! far more of it in a heap. So the number of them has a limit, and not how many a mod touches in one tick.
//!
//! Nobody can tell from a write alone what comes of it: a shape that follows a picture, a joint that pulls others. So it is
//! done, the bodies are counted, and what was too much is undone. A recording has both. An entity that was made cannot be
//! undone, for its place in the world stays used. So a prefab is first tried in a world of its own.
//!
//! What grows by itself at the end of a tick is never counted here, so no mod may let prefabs grow.
use super::cells::{CELLS, Ground, SQUARES};
use super::reads;
use super::record::damaged;
use super::rights::Site;
use super::table::{JOINT, PARENT, Row, Wish, is_kept, may, moves, placed, row, unreached};
use crate::any::AnyGame;
use crate::base::Base;
#[cfg(any(feature = "physics", feature = "physics-flat"))]
use crate::physics::BodyKind;
#[cfg(feature = "physics")]
use crate::physics::{Body, Character, Collider, Joint, Shape};
#[cfg(feature = "physics-flat")]
use crate::physics::{Body2, Character2, Collider2, Joint2, Shape2};
use agentengine_core::{Fault, Result};
use agentengine_land::Scatter;
use agentengine_mods::Act;
#[cfg(any(feature = "physics", feature = "physics-flat"))]
use agentengine_reflect::Component;
use agentengine_reflect::{Value, json};
use agentengine_scene::{Changes, for_each_entity};
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::take;

/// Somebody who walks looks around with many rays in each tick, and costs as much as so many boxes.
pub(super) const WALKS: usize = 24;
/// So many triangles the bodies of all mods together may lie in, and each of them is so many steps of the search.
const INSIDE: usize = 4096;
pub(super) const TRIANGLE: usize = 8;
/// To compare a body with triangles in so many steps takes as long as one part.
const STEPS: usize = 64;
/// To look at so many entities takes as long as one part.
const SEEN: usize = 4;
/// Whoever undoes an act is no mod, and has no name.
pub(super) const NOBODY: u8 = u8::MAX;

/// The bodies that mods have made, moved or changed. One stays until it is gone or can touch nothing any more. Otherwise
/// a mod could bring a heap together slowly. Whoever has touched it last has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct InPlay {
    all: BTreeMap<Entity, Own>,
    /// How it was before the last act.
    before: BTreeMap<Entity, Option<Own>>,
    /// After the last act bodies lie in too many triangles, and more than before.
    is_full: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Own {
    who: String,
    weight: Weight,
}

/// For how much an entity counts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Weight {
    bodies: usize,
    /// Of ground, over which it can lie.
    cells: usize,
    /// In which the engine looks for a place for what grows because of it.
    squares: usize,
    /// In how many steps it is compared with triangles, or a mesh with bodies that are not counted.
    inside: usize,
}

impl Weight {
    /// Without what lies in it or around it.
    fn of(world: &World, one: Entity, base: &Base, ground: &Ground) -> Self {
        let bodies = count(world, one, base);
        let cells = if bodies > 0 { ground.under(world, one, base) } else { 0 };
        Self { bodies, cells, squares: ground.squares(world, one), inside: 0 }
    }
    /// For how many parts of a tick the engine has looked around.
    pub fn parts(self) -> usize {
        self.inside / STEPS
    }
    fn is_some(self) -> bool {
        self != Self::default()
    }
}
impl std::iter::Sum for Weight {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), |a, b| Self {
            bodies: a.bodies + b.bodies,
            cells: a.cells.saturating_add(b.cells),
            squares: a.squares.saturating_add(b.squares),
            inside: a.inside.saturating_add(b.inside),
        })
    }
}

/// Entities of a world.
type Among<'a> = (&'a World, &'a BTreeSet<Entity>);

/// A write into a component of the engine, and of which entity.
pub(super) struct Touched {
    pub one: Entity,
    /// What the engine does because of it.
    pub row: &'static Row,
    /// Up to the component.
    path: String,
    /// All of it.
    whole: String,
    /// How it was before the write: on what it hung, and which bodies the joints here have pulled.
    before: (Option<Entity>, BTreeSet<Entity>),
}

impl Touched {
    pub fn by(act: &Act, game: &dyn AnyGame, site: &Site) -> Option<Self> {
        let (Act::Write { path, .. }, Some(own)) = (act, site.keys()) else { return None };
        let keys: Vec<&str> = path.split('/').filter(|key| !key.is_empty()).collect();
        let (above, below) = keys.split_at_checked(own.len()).filter(|(above, _)| own.iter().eq(*above))?;
        let [name, component, ..] = below else { return None };
        let mut found = None;
        reads::at(game, own, &mut |world| {
            found = super::code::called(world, name).zip(row(world.types(), component));
        });
        let (one, row) = found?;
        let path = [above, &[*name, *component]].concat().join("/");
        Some(Self { one, row, path, whole: keys.join("/"), before: Default::default() })
    }

    /// The component as a save has it. `null` without one.
    fn value(&self, world: &World) -> Value {
        let value = if self.row.name == PARENT.name {
            world.parent(self.one).map(|above| world.label(above).into())
        } else {
            world.component(self.one, self.row.name).map(|item| item.to_save())
        };
        value.unwrap_or(Value::Null)
    }
    /// The write that makes it as it is now.
    pub fn undo(&self, world: &World) -> Act {
        Act::Write { path: self.path.clone(), value: self.value(world) }
    }

    /// Whether all is again as this act of [`undo`](Self::undo) says.
    pub fn is_undone(&self, act: &Act, world: &World) -> bool {
        self.undo(world) == *act
    }

    /// Whether this mod may do it at all.
    pub fn may(&mut self, world: &World, asks: &mut dyn FnMut(Wish<'_>) -> bool) -> Result<()> {
        // A right for one field is enough for that one.
        may(self.row, &self.whole, asks)?;
        if self.row.counts {
            let all = moved(world, self.one, usize::MAX);
            self.before = (world.parent(self.one), pulled(world, &all));
            self.moves(world, &all, asks)?;
        }
        Ok(())
    }

    /// Whether what stands there now is something that this mod may have written. `undo` has how it was.
    pub fn is_right(&self, world: &World, undo: &Act, asks: &mut dyn FnMut(Wish<'_>) -> bool) -> Result<()> {
        let Act::Write { value: before, .. } = undo else { return Ok(()) };
        if self.row.counts {
            let all = moved(world, self.one, usize::MAX);
            self.moves(world, &all, asks)?;
            let (above, pulls) = &self.before;
            // Whoever is pulled can be another one than the joint names: the body above it.
            let mut may_reach =
                |one: Entity, moves: bool| asks(Wish::Reaches { label: &world.label(one), moves }) || one == self.one;
            let is_right = pulled(world, &all).difference(pulls).all(|one| may_reach(*one, true))
                && world.parent(self.one).is_none_or(|one| Some(one) == *above || may_reach(one, false));
            if !is_right {
                return Err(unreached(self.row));
            }
        }
        if !self.row.is_read() {
            return Ok(());
        }
        let now = self.value(world);
        is_kept(self.row, before, &now)?;
        if self.row.links.is_some() {
            let mut known = BTreeSet::new();
            for_each_entity(before, &mut |one| _ = known.insert(one));
            reaches(self.row, &now, &known, world, asks)?;
        }
        Ok(())
    }
    /// Whether all of these may go along.
    fn moves(&self, world: &World, all: &BTreeSet<Entity>, asks: &mut dyn FnMut(Wish<'_>) -> bool) -> Result<()> {
        let what = format!("`{}`", world.label(self.one));
        grows(world, all, &what).and_then(|()| hollow(world, all, &what))?;
        let at = self.path.rsplitn(3, '/').nth(2).unwrap_or_default();
        stands(world, all, (at, &what), Some((self.one, self.row)), asks)
    }

    /// Takes from `left` what it costs to look at all that goes along with it.
    pub fn look(&self, world: &World, left: &mut usize) {
        if self.row.counts {
            *left = left.saturating_sub(moved(world, self.one, left.saturating_mul(SEEN)).len() / SEEN);
        }
    }
}

/// Whether the mod may name each entity in this value, but for those that it knows.
fn reaches(
    row: &Row,
    value: &Value,
    known: &BTreeSet<Entity>,
    world: &World,
    asks: &mut dyn FnMut(Wish<'_>) -> bool,
) -> Result<()> {
    let Some(moves) = row.links else { return Ok(()) };
    let mut right = true;
    for_each_entity(value, &mut |one| {
        right &= known.contains(&one) || world.contains(one) && asks(Wish::Reaches { label: &world.label(one), moves });
    });
    if right { Ok(()) } else { Err(unreached(row)) }
}

impl InPlay {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    /// Before the acts of a tick. The game can have changed them.
    pub fn refresh(&mut self, world: &World, base: &Base, ground: &mut Ground) {
        self.before.clear();
        self.is_full = false;
        self.all.retain(|one, own| {
            own.weight = Weight::of(world, *one, base, ground);
            own.weight.is_some()
        });
        let all: Vec<_> = self.all.keys().copied().collect();
        look(&all, world, base, ground);
        for one in all {
            let inside = self.inside(one, world, base, ground, FULL);
            self.all.entry(one).and_modify(|own| own.weight.inside = inside);
        }
    }
    /// In how many steps this one is compared with triangles, or with what lies in its own.
    fn inside(&self, one: Entity, world: &World, base: &Base, ground: &Ground, most: usize) -> usize {
        #[cfg(feature = "physics")]
        {
            let own = ground.inside(&super::shapes::blocks(world, one, base), most);
            own + ground.holds(one, &|one| self.all.contains_key(&one), most - own)
        }
        #[cfg(not(feature = "physics"))]
        {
            _ = (one, world, base, ground, most);
            0
        }
    }
    /// After somebody has removed something.
    pub fn sweep(&mut self, world: &World) {
        self.all.retain(|one, _| world.contains(*one));
    }
    /// After a mod has made, moved or changed this one. `ground` is as it was before. It returns for how many parts it
    /// has looked around.
    pub fn touch(&mut self, who: &str, one: Entity, world: &World, base: &Base, ground: &mut Ground) -> usize {
        self.before.clear();
        self.is_full = false;
        let moved = moved(world, one, usize::MAX);
        let mut all = moved.clone();
        if ground.renew(world, &moved, base) {
            // Those that the act has not touched can lie over more of it now.
            all.extend(self.all.keys());
        }
        for one in &all {
            let old = self.all.get(one).cloned();
            let weight = Weight::of(world, *one, base, ground);
            let inside = old.as_ref().map_or(0, |old| old.weight.inside);
            let who = old.as_ref().filter(|_| !moved.contains(one)).map_or(who, |old| &old.who).to_owned();
            let now = weight.is_some().then_some(Own { who, weight: Weight { inside, ..weight } });
            if now != old {
                self.put(*one, now);
                self.before.insert(*one, old);
            }
        }
        // More than before may only be there up to the limit, and nobody looks further than that.
        let sum = |all: &mut dyn Iterator<Item = &Own>| all.map(|own| own.weight.inside).sum::<usize>();
        let old = sum(&mut all.iter().filter_map(|one| self.all.get(one)));
        let most = old.max((FULL - 1).saturating_sub(sum(&mut self.all.values()) - old));
        let all: Vec<_> = all.into_iter().filter(|one| self.all.contains_key(one)).collect();
        look(&all, world, base, ground);
        let mut steps = 0;
        for one in all {
            let inside = self.inside(one, world, base, ground, (most + 1 - steps).min(FULL));
            steps += inside;
            if let Some(own) = self.all.get_mut(&one).filter(|own| own.weight.inside != inside) {
                self.before.entry(one).or_insert_with(|| Some(own.clone()));
                own.weight.inside = inside;
            }
            if steps > most {
                self.is_full = true;
                break;
            }
        }
        steps / STEPS
    }
    fn put(&mut self, one: Entity, own: Option<Own>) {
        match own {
            Some(own) => drop(self.all.insert(one, own)),
            None => drop(self.all.remove(&one)),
        }
    }
    /// The last act was undone.
    pub fn untouch(&mut self, ground: &mut Ground) {
        ground.undo();
        self.is_full = false;
        for (one, before) in take(&mut self.before) {
            self.put(one, before);
        }
    }

    /// Whether the last act has brought too many into play. All of these mods have code that is on, and `most` is what all
    /// may have together.
    pub fn check(&self, who: &str, names: &[String], most: usize) -> Result<()> {
        let now = || self.before.keys().filter_map(|one| self.all.get(one));
        let old = || self.before.values().flatten();
        let bodies = |own: &Own| if own.who == who { own.weight.bodies } else { 0 };
        if now().map(bodies).sum::<usize>() > old().map(bodies).sum() {
            self.has_place(0, who, names, most)?;
        }
        // These are one number for all mods.
        let (now, old): (Weight, Weight) = (now().map(|own| own.weight).sum(), old().map(|own| own.weight).sum());
        if now.cells > old.cells {
            self.has_ground(0)?;
        }
        if now.squares > old.squares {
            self.has_squares(0)?;
        }
        if self.is_full { Err(too_deep()) } else { Ok(()) }
    }

    /// The same for what is not there yet.
    pub fn has_room(&self, more: Weight, who: &str, names: &[String], most: usize) -> Result<()> {
        self.has_place(more.bodies, who, names, most)?;
        if more.cells > 0 {
            self.has_ground(more.cells)?;
        }
        if more.squares > 0 {
            self.has_squares(more.squares)?;
        }
        let inside = self.all.values().map(|own| own.weight.inside).sum::<usize>();
        if more.inside > 0 && inside + more.inside >= FULL { Err(too_deep()) } else { Ok(()) }
    }

    /// For how much more they count with this ground. It brings no body into play.
    fn grown(&self, world: &World, base: &Base, ground: &Ground) -> Weight {
        let more = |(one, own): (&Entity, &Own)| {
            let now = Weight::of(world, *one, base, ground);
            Weight {
                bodies: 0,
                cells: now.cells.saturating_sub(own.weight.cells),
                squares: now.squares.saturating_sub(own.weight.squares),
                inside: 0,
            }
        };
        self.all.iter().map(more).sum()
    }

    /// In how many steps bodies are compared with triangles because of a prefab. `made` are its entities in a world of
    /// their own, and `along` those that it pulls. `ground` has its meshes.
    fn deeper(&self, made: Among<'_>, along: Among<'_>, base: &Base, ground: &Ground) -> usize {
        #[cfg(feature = "physics")]
        {
            let blocks = |world: &World, one: Entity| super::shapes::blocks(world, one, base);
            let is_counted = |one: Entity| self.all.contains_key(&one) || along.1.contains(&one);
            let mut steps = ground.takes(&is_counted, FULL);
            for one in made.1 {
                steps += ground.inside(&blocks(made.0, *one), FULL - steps);
            }
            for one in along.1.iter().filter(|one| !self.all.contains_key(one)) {
                steps += ground.inside(&blocks(along.0, *one), FULL - steps);
            }
            if ground.has_more() {
                for one in self.all.keys() {
                    steps += ground.inside_more(&blocks(along.0, *one), FULL - steps);
                }
            }
            steps
        }
        #[cfg(not(feature = "physics"))]
        {
            _ = (made, along, base, ground);
            0
        }
    }

    fn has_squares(&self, more: usize) -> Result<()> {
        let all: Weight = self.all.values().map(|own| own.weight).sum();
        if all.squares.saturating_add(more) <= SQUARES {
            return Ok(());
        }
        let cause = format!(
            "for all that grows because of mods the engine may look for a place in {SQUARES} squares, and these are more"
        );
        Err(Fault::new(cause).fix(
            "give the scatter a smaller `density`, or a `radius` or `area` that is smaller or not so long and narrow. \
             Without both it covers all of the ground",
        ))
    }

    fn has_ground(&self, more: usize) -> Result<()> {
        let all: Weight = self.all.values().map(|own| own.weight).sum();
        if all.cells.saturating_add(more) <= CELLS {
            return Ok(());
        }
        let cause =
            format!("the bodies of mods may lie over {CELLS} cells of ground together, and these lie over more");
        Err(Fault::new(cause).fix(
            "make it smaller or of several bodies, or let it stay where it is as a `fixed` body: one counts for all cells \
             below the largest box that it fills when it turns. A terrain with a larger `cell` has fewer of them",
        ))
    }

    /// How many of them this mod may still bring into play.
    pub fn left(&self, who: &str, names: &[String], most: usize) -> usize {
        most.saturating_sub(self.taken(who, names, most))
    }
    /// How many of them are not there for this mod any more, with its own.
    fn taken(&self, who: &str, names: &[String], most: usize) -> usize {
        // One can have what the others leave, but each keeps some for itself.
        let kept = most / 2 / names.len().max(1);
        let mut used: BTreeMap<&str, usize> = BTreeMap::new();
        self.all.values().for_each(|own| *used.entry(&own.who).or_default() += own.weight.bodies);
        for name in names.iter().filter(|name| *name != who) {
            let used = used.entry(name).or_default();
            *used = kept.max(*used);
        }
        used.into_values().sum()
    }

    fn has_place(&self, more: usize, who: &str, names: &[String], most: usize) -> Result<()> {
        if self.taken(who, names, most) + more <= most {
            return Ok(());
        }
        let cause =
            format!("the mods of this game may bring {most} bodies into play together, and this is one too many");
        Err(Fault::new(cause).fix(format!(
            "remove some, or make them of fewer parts: a box, a ball or a capsule counts one, a hull more \
             with each time that its points can be halved, each part of a compound for itself, {WALKS} somebody who walks, and each body of the game that a mod has moved or changed, until it is gone. The game sets the \
             number with `settings.mods.bodies`"
        )))
    }

    #[cfg(test)]
    pub fn used(&self) -> BTreeMap<String, usize> {
        let mut used = BTreeMap::new();
        self.all.values().for_each(|own| *used.entry(own.who.clone()).or_default() += own.weight.bodies);
        used
    }
    /// Each mod with the numbers of its entities.
    pub fn to_value(&self) -> Value {
        let mut all: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        self.all.iter().for_each(|(one, own)| all.entry(&own.who).or_default().push(one.to_bits()));
        json!(all)
    }
    /// The world comes later, so nobody has counted them yet.
    pub fn read(value: &Value) -> Result<Self> {
        let broken = || damaged("`bodies` is no table of entities");
        let mut all = BTreeMap::new();
        for (who, list) in value.as_object().ok_or_else(broken)? {
            for bits in list.as_array().ok_or_else(broken)? {
                let one = Entity::from_bits(bits.as_u64().ok_or_else(broken)?);
                all.insert(one, Own { who: who.clone(), weight: Weight::default() });
            }
        }
        Ok(Self { all, ..Self::default() })
    }
}

/// For how much a prefab counts that a mod wants to make under this name. A fault if it has what no mod may bring.
/// `at` is the path of the world, and `in_play` has what is there already.
pub(super) fn tried(
    (prefab, name, place): (&str, &str, Changes),
    (world, at): (&World, &[String]),
    (base, in_play, ground): (&Base, &InPlay, &mut Ground),
    asks: &mut dyn FnMut(Wish<'_>) -> bool,
) -> Result<Weight> {
    let types = world.types();
    let mut trial = World::with_types(types.clone());
    // What it needs in the world has a place here, so that it can be made without that.
    let outside = base.scenes.outside(types, prefab)?;
    if let Some(name) = outside.iter().find(|name| name.starts_with('#')) {
        // A number means somebody else in each world, and nobody has a right for it.
        let fault = Fault::new(format!("the prefab `{prefab}` needs `{name}`, and a number is no name"));
        return Err(fault.fix("need something with a name"));
    }
    let outside: BTreeMap<Entity, String> = outside.into_iter().map(|name| (trial.spawn(&name), name)).collect();
    let one = base.scenes.spawn(&mut trial, prefab, name, place)?;
    let known: BTreeSet<Entity> = trial.entities().filter(|one| !outside.contains_key(one)).collect();
    // Its joints pull bodies that are there. It hangs on nothing.
    let ends = moved(&trial, one, usize::MAX);
    let pulls: BTreeSet<Entity> = (ends.iter().filter_map(|one| world.find(outside.get(one)?)))
        .flat_map(|one| carriers(world, one).chain([one]))
        .collect();
    let along: BTreeSet<Entity> = pulls.iter().flat_map(|one| moved(world, *one, usize::MAX)).collect();
    let what = format!("the prefab `{prefab}`");
    for (world, all) in [(&trial, &known), (world, &along)] {
        grows(world, all, &what).and_then(|()| hollow(world, all, &what))?;
    }
    // What a prefab of the game has is the choice of the game.
    if base.scenes.is_of_layers(types, prefab) {
        let at = at.join("/");
        let right = has_rights(&trial, &known, &at, asks).and_then(|()| {
            let mut may_pull = |one: &Entity| asks(Wish::Reaches { label: &world.label(*one), moves: true });
            if pulls.iter().all(&mut may_pull) { Ok(()) } else { Err(unreached(&JOINT)) }
        });
        right.map_err(|fault| Fault { cause: format!("{what} of a mod: {}", fault.cause), ..fault })?;
        stands(world, &along, (&at, &what), None, asks)?;
    }
    // What it has of ground lies below all others, and theirs below it.
    let own = Ground::of(&trial, base);
    let is_ground = !own.is_empty();
    if is_ground {
        look_at(world, base, ground);
    }
    let both = is_ground.then(|| ground.with(&own));
    let grown = both.as_ref().map_or_else(Weight::default, |ground| in_play.grown(world, base, ground));
    let ground = both.as_ref().unwrap_or(ground);
    let inside = in_play.deeper((&trial, &known), (world, &along), base, ground);
    let made = known.iter().map(|one| Weight::of(&trial, *one, base, ground));
    let along = along.iter().map(|one| Weight::of(world, *one, base, ground));
    Ok(made.chain(along).chain([grown, Weight { inside, ..Weight::default() }]).sum())
}

/// So many steps are too many.
const FULL: usize = INSIDE * TRIANGLE + 1;
fn too_deep() -> Fault {
    let cause = format!("the bodies of mods may lie in {INSIDE} triangles together, and these lie in more");
    Fault::new(cause).fix(format!(
        "put fewer bodies into a `mesh` or a `model` with many triangles, or beside it. Whoever walks counts {WALKS} times \
         there. The game can give such a thing `hull`, a `box` or a `compound`, and these have none"
    ))
}
/// What moves is only looked for if one of these has triangles.
fn look(all: &[Entity], world: &World, base: &Base, ground: &mut Ground) {
    #[cfg(feature = "physics")]
    if all.iter().any(|one| ground.is_hollow(*one)) {
        look_at(world, base, ground);
    }
    _ = (all, world, base, ground);
}
fn look_at(world: &World, base: &Base, ground: &mut Ground) {
    #[cfg(feature = "physics")]
    ground.look(world, base);
    _ = (world, base, ground);
}

/// How a mod gets the right for this component of what it makes.
fn lacks(label: &str, at: &str, component: &str) -> String {
    // A right for all that has the name of the mod in front is none for one without a name.
    let or = if label.starts_with('#') { "give it a name when you spawn it, or " } else { "" };
    format!("{or}write `write:{at}/*/{component}` into `does` of its mod.toml, if the game allows that")
}

/// Whether a mod may make all of these. They are in a world of their own, and `at` is the path of the real one.
fn has_rights(trial: &World, known: &BTreeSet<Entity>, at: &str, asks: &mut dyn FnMut(Wish<'_>) -> bool) -> Result<()> {
    for one in known {
        let label = trial.label(*one);
        // Where it comes from is written by whoever makes it.
        for component in trial.component_names(*one).into_iter().filter(|component| *component != "origin") {
            let path = [at, &label, component].join("/");
            let Some(item) = trial.component(*one, component) else { continue };
            let Some(row) = row(trial.types(), component) else {
                // One of the game, which can do anything because of it.
                if !asks(Wish::Names(&path)) {
                    let fault = Fault::new(format!("it may not write `{path}`"));
                    return Err(fault.fix(lacks(&label, at, component)));
                }
                continue;
            };
            let value = if row.is_watched() { item.to_save() } else { Value::Null };
            let is_nameless = label.starts_with('#') && row.is_named() && !asks(Wish::Names(&path));
            may(row, &path, asks)
                .map_err(|fault| if is_nameless { fault.fix(lacks(&label, at, component)) } else { fault })?;
            is_kept(row, &Value::Null, &value)?;
            reaches(row, &value, known, trial, asks)?;
        }
    }
    Ok(())
}

/// A fault if one of these lets prefabs grow. Each of them would be an entity that the mod has no right to make, and they
/// grow anew wherever the scatter goes.
fn grows(world: &World, all: &BTreeSet<Entity>, what: &str) -> Result<()> {
    let has = |one: &Entity| world.get::<Scatter>(*one).is_some_and(|scatter| !scatter.prefabs.is_empty());
    if !all.iter().any(has) {
        return Ok(());
    }
    let cause = format!("{what} has or carries a `scatter` with `prefabs`, and only the game lets prefabs grow");
    Err(Fault::new(cause).fix("make each one with `act.spawn`, or take a `plant` or `models` for the scatter"))
}

/// A fault if a body carries one of these that is hollow. Where two of them meet, each triangle of the one is compared with
/// each of the other, so 38 small ones in one place take 0.3 s in each tick.
fn hollow(world: &World, all: &BTreeSet<Entity>, what: &str) -> Result<()> {
    let is_wrong = |one: &Entity| {
        let found: [bool; 2] = [
            #[cfg(feature = "physics")]
            {
                super::shapes::is_hollow(world, *one)
                    && (world.has::<Character>(*one)
                        || carrier::<Body>(world, *one)
                            .and_then(|above| world.get::<Body>(above))
                            .is_some_and(|body| body.kind != BodyKind::Fixed))
            },
            #[cfg(not(feature = "physics"))]
            false,
            #[cfg(feature = "physics-flat")]
            {
                super::shapes::is_hollow2(world, *one)
                    && (world.has::<Character2>(*one)
                        || carrier::<Body2>(world, *one)
                            .and_then(|above| world.get::<Body2>(above))
                            .is_some_and(|body| body.kind != BodyKind::Fixed))
            },
            #[cfg(not(feature = "physics-flat"))]
            false,
        ];
        _ = (world, one);
        found.contains(&true)
    };
    if !all.iter().any(is_wrong) {
        return Ok(());
    }
    let cause = format!("{what} is or carries a moving body with a hollow collider, and no mod may move one");
    Err(Fault::new(cause).fix(
        "give the collider `hull` or a `compound` in place of `mesh`, `heights` or `line`, and a `model` its `hull = true`, or \
         make the body `fixed`",
    ))
}

/// A fault if one of these has a component whose place counts, and the mod has no right that names it. `at` is the path of
/// the world. `written` was moved itself, and that component of it is what the mod writes.
fn stands(
    world: &World,
    all: &BTreeSet<Entity>,
    (at, what): (&str, &str),
    written: Option<(Entity, &Row)>,
    asks: &mut dyn FnMut(Wish<'_>) -> bool,
) -> Result<()> {
    // Those that are moved, and do not only go along with what carries them.
    let is_first = |one: &Entity| {
        written.is_some_and(|(own, _)| own == *one) || world.parent(*one).is_none_or(|above| !all.contains(&above))
    };
    let first: Vec<Entity> = all.iter().copied().filter(is_first).collect();
    for (row, place) in placed().filter(|(_, place)| (place.is_somewhere)(world)) {
        let mut each: Box<dyn Iterator<Item = &Entity>> =
            if place.below { Box::new(all.iter()) } else { Box::new(first.iter()) };
        let is_missing = |one: &Entity| {
            (place.is_at)(world, *one)
                && written.is_none_or(|(own, by)| own != *one || by.name != row.name)
                && !asks(Wish::Names(&[at, &world.label(*one), row.name].join("/")))
        };
        if each.any(is_missing) {
            return Err(moves(what, row));
        }
    }
    Ok(())
}

/// All that goes along with an entity: what is below it, and the body that a joint pulls. It ends after so many.
fn moved(world: &World, one: Entity, most: usize) -> BTreeSet<Entity> {
    let (mut seen, mut next) = (BTreeSet::new(), vec![one]);
    while let Some(one) = next.pop().filter(|_| seen.len() < most) {
        if !seen.insert(one) {
            continue;
        }
        next.extend(world.children(one));
        next.extend(joined(world, one));
    }
    seen
}

/// What a joint at this entity moves: what it names, and the bodies at both of its ends.
fn joined(world: &World, one: Entity) -> impl Iterator<Item = Entity> + '_ {
    let ends: [Option<Option<Entity>>; 2] = [
        #[cfg(feature = "physics")]
        world.get::<Joint>(one).map(|joint| joint.to),
        #[cfg(not(feature = "physics"))]
        None,
        #[cfg(feature = "physics-flat")]
        world.get::<Joint2>(one).map(|joint| joint.to),
        #[cfg(not(feature = "physics-flat"))]
        None,
    ];
    let of = move |to: Option<Entity>| {
        let to = to.filter(|to| world.contains(*to));
        carriers(world, one).chain(to).chain(to.into_iter().flat_map(|to| carriers(world, to)))
    };
    ends.into_iter().flatten().flat_map(of)
}
/// All that joints at these entities move.
fn pulled(world: &World, all: &BTreeSet<Entity>) -> BTreeSet<Entity> {
    all.iter().flat_map(|one| joined(world, *one)).collect()
}

/// The body to which something belongs, which can be itself, in space and in the plane.
fn carriers(world: &World, one: Entity) -> impl Iterator<Item = Entity> {
    let found: [Option<Entity>; 2] = [
        #[cfg(feature = "physics")]
        carrier::<Body>(world, one),
        #[cfg(not(feature = "physics"))]
        None,
        #[cfg(feature = "physics-flat")]
        carrier::<Body2>(world, one),
        #[cfg(not(feature = "physics-flat"))]
        None,
    ];
    _ = (world, one);
    found.into_iter().flatten()
}
#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn carrier<B: Component>(world: &World, one: Entity) -> Option<Entity> {
    std::iter::successors(Some(one), |one| world.parent(*one)).find(|one| world.has::<B>(*one))
}

/// For how many bodies it counts.
fn count(world: &World, one: Entity, base: &Base) -> usize {
    let counts: [usize; 2] = [
        #[cfg(feature = "physics")]
        in_space(world, one, base),
        #[cfg(not(feature = "physics"))]
        0,
        #[cfg(feature = "physics-flat")]
        in_plane(world, one, base),
        #[cfg(not(feature = "physics-flat"))]
        0,
    ];
    _ = (world, one, base);
    counts[0].max(counts[1])
}

#[cfg(feature = "physics")]
fn in_space(world: &World, one: Entity, base: &Base) -> usize {
    if world.has::<Character>(one) {
        return WALKS;
    }
    // The ground gets its collider only at the end of the tick.
    let is_ground = world.get::<agentengine_land::Terrain>(one).is_some_and(|land| land.solid)
        || world.get::<Scatter>(one).is_some_and(Scatter::is_solid);
    let is_one = is_ground || world.has::<Body>(one) || world.has::<Joint>(one) || world.has::<crate::Solid>(one);
    let drawn = super::shapes::drawn(world, one, world.has::<Body>(one));
    let shape = drawn.as_ref().or_else(|| world.get::<Collider>(one).map(|collider| &collider.shape));
    let most = shape.map_or(is_one.into(), |shape| pieces(shape, base));
    most.max(limbs(world, one, base))
}
/// How many limbs a figure has when it falls.
#[cfg(feature = "physics")]
pub(super) fn limbs(world: &World, one: Entity, base: &Base) -> usize {
    // It walks or it falls, and never both.
    let walks = world.has::<Character>(one) || world.parent(one).is_some_and(|above| world.has::<Character>(above));
    let Some(figure) = world.get::<agentengine_animation::Animator>(one).filter(|_| !walks) else { return 0 };
    let figures = base.library.figures_of(world);
    figures.doll_plan(&figure.model, &figure.graph).map_or(0, |plan| plan.limbs.len())
}
#[cfg(feature = "physics")]
fn pieces(shape: &Shape, base: &Base) -> usize {
    match shape {
        Shape::Compound { parts } => parts.iter().map(|part| pieces(&part.shape, base)).sum(),
        shape => super::shapes::field(shape, base),
    }
}

#[cfg(feature = "physics-flat")]
fn in_plane(world: &World, one: Entity, base: &Base) -> usize {
    use agentengine_sprite::{Form, Shape2 as Drawn, Tilemap};
    if world.has::<Character2>(one) {
        return WALKS;
    }
    let solid = world.has::<crate::Solid>(one);
    let collider = world.get::<Collider2>(one);
    if let Some(map) = world.get::<Tilemap>(one).filter(|_| solid || collider.is_some()) {
        // One that stays where it is, is ground. Only what is near anybody costs something there.
        let art = base.library.art();
        let parts = || map.rects(&art, "solid").len() + map.slopes(&art).len();
        let is_ground = carrier::<Body2>(world, one).is_none();
        return if is_ground { super::shapes::tiles(world, one) } else { parts().max(1) };
    }
    if let Some(Form::Line { points, .. }) = world.get::<Drawn>(one).filter(|_| solid).map(|drawn| &drawn.form) {
        return pieces2(&Shape2::Line { points: points.clone() });
    }
    if let Some(Form::Polygon(points)) = world.get::<Drawn>(one).filter(|_| solid).map(|drawn| &drawn.form) {
        // One that is not convex is cut into triangles.
        let is_hull = crate::bodies::is_convex(points);
        return if is_hull { super::shapes::hull2(points) } else { points.len().saturating_sub(2).max(1) };
    }
    let is_one = solid || world.has::<Body2>(one) || world.has::<Joint2>(one);
    collider.map_or(is_one.into(), |collider| pieces2(&collider.shape))
}
#[cfg(feature = "physics-flat")]
fn pieces2(shape: &Shape2) -> usize {
    if let Shape2::Compound { parts } = shape {
        return parts.iter().map(|part| pieces2(&part.shape)).sum();
    }
    super::shapes::field2(shape)
}
