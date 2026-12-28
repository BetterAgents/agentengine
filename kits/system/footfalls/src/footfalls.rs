//! The sound, spray and mark of a foot share one contact. Only the rules of the game move the character.
use super::{legs, moves};
use agentengine_game::land::{Mark, TerrainLook, Wind};
use agentengine_game::math::Basis;
use agentengine_game::prelude::*;
use agentengine_game::{Hearing, WaterFlow, WaterOptics};
use std::cmp::Reverse;

/// How a walking character tells when a foot comes down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub enum Cadence {
    /// The figure's `footstep` event. Without a figure, use distance.
    #[default]
    Auto,
    /// Metres actually walked, for a figure without events.
    Distance,
    /// The game calls [`Footfalls::plant`] before [`step`].
    Manual,
}

/// On a `character`. Its `sounds` can still have a jump, hits and other events.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Footfalls {
    pub cadence: Cadence,
    /// Metres between feet for distance. At a run the steps get longer.
    #[reflect(min = 0.1, max = 5)]
    pub stride: f32,
    /// The farthest apart the feet stand without a figure, in metres.
    #[reflect(min = 0, max = 1)]
    pub width: f32,
    /// How deep somebody wades. Above this a foot on the bed makes no surface splash.
    #[reflect(min = 0, max = 3)]
    pub wade: f32,
    /// In a crowd, let the player be heard before the nearest walkers.
    pub priority: i32,
    /// Set to 0 for silence. Movement, wetting and the reports stay the same.
    #[reflect(min = 0, max = 2)]
    pub volume: f32,
    /// Without motion, leave still tracks but no spray, grit or ripples.
    pub motion: bool,
    pub tracks: bool,
    /// From dry to soaked. A wet shoe leaves a few prints even on dry ground.
    #[reflect(live, min = 0, max = 1)]
    pub wet: f32,
    /// Contacts, including those too far away to hear.
    #[reflect(live)]
    pub count: u64,
    #[reflect(memory)]
    pub gait: Gait,
}

impl Default for Footfalls {
    fn default() -> Self {
        Self {
            cadence: Cadence::Auto,
            stride: 0.72,
            width: 0.18,
            wade: 0.78,
            priority: 0,
            volume: 1.,
            motion: true,
            tracks: true,
            wet: 0.,
            count: 0,
            gait: Gait::default(),
        }
    }
}

/// Where a character was after the last step, for a save taken halfway through a stride or a jump.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Gait {
    tick: Option<u64>,
    at: Vec3,
    falling: f32,
    gone: f32,
    right: bool,
    plant: Option<Vec3>,
    last: Option<u64>,
}

impl Footfalls {
    /// With `cadence = "manual"`, give the position of the sole in the world for this tick.
    /// A second call in the same tick corrects it. Blocked and airborne steps still make no sound.
    pub fn plant(&mut self, at: Vec3, right: bool) {
        self.gait.plant = Some(at);
        self.gait.right = right;
    }

    /// Alongside `step.cut` for short teleports. Large jumps in position are recognised on their own.
    pub fn cut(&mut self) {
        self.gait = Gait::default();
    }
}

/// A real strike. `at` is on the water when wading, on the solid surface otherwise.
#[derive(Clone, Debug, PartialEq, Reflect)]
pub struct Contact {
    pub who: Entity,
    pub tick: u64,
    pub ground: Entity,
    pub water: Option<Entity>,
    pub surface: String,
    pub at: Vec3,
    pub normal: Vec3,
    pub forward: Vec3,
    pub right: bool,
    pub landing: bool,
    pub speed: f32,
    pub wet: f32,
}

/// At most this many groups of particles and sounds begin in a rolling second. Four places are for
/// landings and characters with positive priority. The oldest prints go first.
pub const BURSTS: usize = 16;
pub const PRINTS: usize = 32;
const RANGE: f32 = 24.;

#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct FootBudget {
    recent: Vec<u64>,
    prints: Vec<Entity>,
}

pub fn types(types: &mut Types) {
    types.add::<Footfalls>().add::<FootBudget>().add::<Shower>().add::<Rustle>();
}

/// Once after `step.physics`. All contacts come back even when a crowd is too large to show them all.
#[track_caller]
pub fn step<C>(world: &mut World, step: &mut Step<C>, physics: &Physics) -> Vec<Contact> {
    step.system(world, "footfalls").after(&["physics"]);
    let mut contacts = Vec::new();
    if step.is_frozen(world) {
        return contacts;
    }
    let walkers = world.having::<(&Character, &Footfalls)>();
    let ear = world
        .first::<Hearing>()
        .and_then(|(_, hearing)| hearing.ear)
        .filter(|ear| world.contains(*ear))
        .map(|ear| world.global(ear).origin)
        .or_else(|| Eye::of(world).map(|eye| eye.place.origin));
    weather(world, step, ear);
    if walkers.is_empty() {
        return contacts;
    }
    // Ask for this tick's markers. With planted feet the physics has already done this.
    if walkers.iter().any(|who| moves::figure(world, *who).is_some()) {
        step.animate(world);
    }
    for who in walkers {
        let Some(mut feet) = world.get::<Footfalls>(who).copied() else { continue };
        if let Some(hit) = feet.contact(world, step, physics, who) {
            contacts.push(hit);
        }
        world.insert(who, feet);
    }
    if !contacts.is_empty() {
        show(world, step, ear, &contacts);
    }
    contacts
}

fn level(v: Vec3) -> Vec3 {
    Vec3 { y: 0., ..v }
}

impl Footfalls {
    fn contact<C>(&mut self, world: &World, step: &Step<C>, physics: &Physics, who: Entity) -> Option<Contact> {
        let body = world.get::<Character>(who)?;
        let at = legs::feet(world, who);
        let tick = step.tick.0;
        let gait = &mut self.gait;
        let plant = gait.plant.take();
        if gait.tick == Some(tick) {
            return None;
        }
        let was = *gait;
        gait.at = at;
        gait.tick = Some(tick);
        gait.falling = if body.on_ground { 0. } else { -body.velocity.y };
        self.wet = (self.wet - step.seconds as f32 / 8.).max(0.);
        let delta = at - was.at;
        // No stored-up stride on respawn, resume or a change of place.
        if !body.on_ground || was.tick.and_then(|old| old.checked_add(1)) != Some(tick) || delta.length() > 0.8 {
            gait.gone = 0.;
            return None;
        }
        let ground = body.ground?;
        let moved = level(delta - physics.velocity_at(ground, at) * step.seconds);
        let landing = was.falling > 1.5;
        let speed = if landing { was.falling } else { (moved.length() / step.seconds) as f32 };
        let figure = moves::figure(world, who);
        let mut right = gait.right;
        let (sole, forward) = if landing {
            (at, legs::front(world, who))
        } else {
            // Motion into a wall, riding a platform and turning on the spot do not count.
            if speed < 0.1 || moved.dot(level(body.walk)) <= 0. || level(body.velocity).length() < 0.1 {
                return None;
            }
            let forward = moved.normalized();
            let stride = self.stride.max(0.1) * (speed * 0.15 + 0.73).clamp(0.8, 1.8);
            let distance = self.cadence == Cadence::Distance || self.cadence == Cadence::Auto && figure.is_none();
            if distance {
                gait.gone = (gait.gone + moved.length() as f32).min(stride * 2.);
            }
            // Keep one contact through a clip blend or the end of a jump.
            if was.last.is_some_and(|last| tick.saturating_sub(last) < 6) {
                return None;
            }
            let offset = forward.cross(Vec3::UP) * f64::from(self.width * if right { 0.5 } else { -0.5 });
            let mut sole = at + offset;
            match (self.cadence, figure) {
                (Cadence::Manual, _) => sole = plant?,
                (Cadence::Auto, Some(figure)) => {
                    if !world.get::<Animator>(figure)?.has_fired("footstep") {
                        return None;
                    }
                    // Of the two ankles, the one reaching forward is about to carry the weight.
                    if let (Some(left), Some(other)) =
                        (step.bone(world, figure, "foot.l"), step.bone(world, figure, "foot.r"))
                    {
                        right = (other.origin - left.origin).dot(forward) > 0.;
                        sole = if right { other.origin } else { left.origin };
                    }
                }
                _ if gait.gone < stride => return None,
                _ => gait.gone %= stride,
            }
            (sole, forward)
        };
        if landing || self.cadence == Cadence::Manual || self.cadence == Cadence::Auto && figure.is_some() {
            gait.gone = 0.;
        }
        if !sole.is_finite() {
            return None;
        }
        // A ray under the sole can find a different material from the one under the body's centre.
        let from = Vec3 { y: at.y + 0.35, ..sole };
        let hit = physics.ray(from, Vec3::DOWN, 0.72, &Filter::all().without(who))?;
        if hit.normal.y < 0.2 || world.has::<Character>(hit.entity) {
            return None;
        }
        let mut point = hit.point;
        let mut normal = hit.normal;
        let water = step.water(world, point).filter(|water| water.height > point.y() + 0.002);
        let (surface, wet) = if let Some(water) = water {
            self.wet = 1.;
            if water.height - point.y() > f64::from(self.wade) {
                return None;
            }
            point.y = water.height as f32;
            normal = water.normal;
            ("water", 1.)
        } else {
            ground_at(world, hit.entity, point)
        };
        self.wet = self.wet.max(wet);
        let contact = Contact {
            who,
            tick,
            ground: hit.entity,
            water: water.map(|water| water.entity),
            surface: surface.to_owned(),
            at: point,
            normal,
            forward,
            right,
            landing,
            speed,
            wet: self.wet,
        };
        self.wet *= if wet > 0.5 { 1. } else { 0.58 };
        self.count = self.count.saturating_add(1);
        gait.right = !right;
        gait.last = Some(tick);
        Some(contact)
    }
}

/// Use the actual receiver. A floor over a damp bank stays dry.
fn ground_at(world: &World, ground: Entity, at: Vec3) -> (&str, f32) {
    let bank = world.get::<TerrainLook>(ground).and_then(|look| look.bank);
    let mut wet = bank.map_or(0., |bank| bank.moisture(at));
    if let Some(material) = world.get::<Material>(ground) {
        wet = wet.max(material.wet);
    }
    for (entity, rain) in world.all::<Shower>() {
        let offset = at - world.global(entity).origin;
        if offset.y.abs() < 0.12 && level(offset).length() <= f64::from(rain.radius) {
            wet = wet.max(rain.wet);
        }
    }
    let surface = legs::surface(world, Some(ground)).unwrap_or("");
    match surface {
        "mud" => ("mud", 1.),
        "water" => ("water", 1.),
        "" | "dirt" | "gravel" if wet >= 0.5 => ("mud", wet),
        "stone" | "tile" | "wood" | "metal" | "dirt" | "gravel" | "sand" | "snow" | "leaves" | "grass" | "carpet" => {
            (surface, wet)
        }
        _ => ("", wet),
    }
}

/// A game may deliberately keep its own `sounds`. Leave those cues to the figure or the physics.
fn already_heard(world: &World, contact: &Contact) -> bool {
    let mut next = if contact.landing { Some(contact.who) } else { moves::figure(world, contact.who) };
    while let Some(id) = next {
        if let Some(sounds) = world.get::<Sounds>(id) {
            return if contact.landing {
                !sounds.land.is_empty()
            } else {
                !sounds.events.get("footstep").unwrap_or(&sounds.footstep).is_empty()
            };
        }
        next = world.parent(id);
    }
    false
}

fn show<C>(world: &mut World, step: &mut Step<C>, ear: Option<Vec3>, contacts: &[Contact]) {
    let mut near = Vec::new();
    for hit in contacts {
        let away = ear.map_or(0., |ear| (ear - hit.at).length());
        if away < f64::from(RANGE)
            && let Some(feet) = world.get::<Footfalls>(hit.who)
        {
            near.push((feet.priority, away, hit));
        }
    }
    if near.is_empty() {
        return;
    }
    near.sort_by(|a, b| Reverse(a.0).cmp(&Reverse(b.0)).then(b.2.landing.cmp(&a.2.landing)).then(a.1.total_cmp(&b.1)));
    let holder = world.first::<FootBudget>().map(|(entity, _)| entity).unwrap_or_else(|| world.spawn_unnamed());
    let mut budget = world.remove::<FootBudget>(holder).unwrap_or_default();
    budget.recent.retain(|tick| step.tick.0.saturating_sub(*tick) < Tick::RATE.into());
    budget.prints.retain(|id| world.has::<Decal>(*id));
    for (priority, _, hit) in near {
        let limit = if priority > 0 || hit.landing { BURSTS } else { BURSTS - 4 };
        if budget.recent.len() >= limit {
            continue;
        }
        let Some(feet) = world.get::<Footfalls>(hit.who).copied() else { continue };
        let weight = (0.25 + hit.speed * 0.12).min(1.);
        let audible = feet.volume > 0. && !already_heard(world, hit);
        let track = hit.surface != "water" && feet.tracks && hit.wet > 0.08 && !world.has::<Body>(hit.ground);
        if !audible && !feet.motion && !track {
            continue;
        }
        budget.recent.push(hit.tick);
        if audible {
            let mut name = if hit.landing { "land" } else { "step" }.to_owned();
            if !hit.surface.is_empty() {
                name.push('-');
                name.push_str(&hit.surface);
            }
            let sound = step.sound(&name, hit.at);
            sound.volume = feet.volume * weight;
            sound.range = Some(RANGE);
            sound.by = Some(hit.who);
            sound.pitch = if hit.right { 1.035 } else { 0.975 };
        }
        if feet.motion {
            scatter(world, step, hit, weight);
        }
        if track {
            if budget.prints.len() >= PRINTS {
                world.despawn(budget.prints.remove(0));
            }
            budget.prints.push(print(world, step, hit));
        }
    }
    world.insert(holder, budget);
}

fn scatter<C>(world: &mut World, step: &mut Step<C>, hit: &Contact, weight: f32) {
    let effect = match hit.surface.as_str() {
        "water" => {
            if let Some(id) = hit.water.filter(|id| world.has::<WaterOptics>(*id))
                && let Some(flow) = world.get_mut::<WaterFlow>(id)
            {
                flow.splash(hit.at, step.time, weight);
            } else {
                spray(world, step, "footfalls/ripple", hit.at, weight);
            }
            "footfalls/spray"
        }
        "mud" => "footfalls/mud",
        "dirt" | "gravel" | "sand" if hit.wet < 0.5 => "footfalls/grit",
        _ => return,
    };
    spray(world, step, effect, hit.at, weight);
}

fn spray<C>(world: &mut World, step: &mut Step<C>, name: &str, at: Vec3, weight: f32) {
    let entity = step.effect(world, name, at);
    if let Some(emitter) = world.get_mut::<Emitter>(entity) {
        emitter.floor = Some(at.y);
        emitter.scale = 0.64 + weight * 0.57;
        emitter.remove_at = Some(step.tick.0 + u64::from(Tick::RATE));
    }
}

fn print<C>(world: &mut World, step: &mut Step<C>, hit: &Contact) -> Entity {
    let entity = step.decal(world, "footfalls/sole", hit.at, hit.normal, 0.132);
    if let Some(look) = world.get_mut::<Decal>(entity) {
        look.shape = Mark::Foot { right: hit.right };
        let color = look.paint();
        look.color = Some(color.with_alpha(f64::from(color.a * hit.wet)));
    }
    // The sole points along the slope, in the direction of travel.
    let normal = hit.normal;
    let right = hit.forward.cross(normal).normalized();
    if !right.is_zero_approx()
        && let Some(place) = world.get_mut::<Transform>(entity)
    {
        place.rotation = Basis::from_columns(right, normal, right.cross(normal)).get_rotation_quaternion();
    }
    entity
}

/// A local patch of rain. Place the prefab `footfalls/shower` on level ground, outside open water.
/// Its drops and sound stop with the rain. Its puddle and the wet ground dry together.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Shower {
    /// Turn down to 0 to let the ground dry.
    #[reflect(min = 0, max = 1)]
    pub rain: f32,
    /// Time in seconds to soak the ground at full rain, or to dry completely.
    #[reflect(min = 0.1)]
    pub soak: f32,
    #[reflect(min = 0.1)]
    pub dry: f32,
    /// Metres from the centre of the patch.
    #[reflect(min = 0.25, max = 12)]
    pub radius: f32,
    /// How wet it is now.
    #[reflect(live, min = 0, max = 1)]
    pub wet: f32,
    #[reflect(min = 0, max = 2)]
    pub volume: f32,
    pub motion: bool,
    #[reflect(memory)]
    pub tick: Option<u64>,
}

impl Default for Shower {
    fn default() -> Self {
        Self { rain: 1., soak: 3., dry: 18., radius: 2., wet: 0., volume: 0.25, motion: true, tick: None }
    }
}

/// Place `footfalls/rustle` among the plants. A gust from the scene's `wind` lifts leaves, then pollen.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Rustle {
    #[reflect(min = 0, max = 2)]
    pub volume: f32,
    pub motion: bool,
    #[reflect(memory)]
    pub blowing: bool,
}

impl Default for Rustle {
    fn default() -> Self {
        Self { volume: 0.35, motion: true, blowing: false }
    }
}

/// At most four nearby patches play. Others still wet and dry at the same rate off screen.
fn weather<C>(world: &mut World, step: &Step<C>, ear: Option<Vec3>) {
    let mut patches = Vec::new();
    let showers = world.all::<Shower>().map(|(id, _)| id);
    let rustles = world.all::<Rustle>().map(|(id, _)| id).filter(|id| !world.has::<Shower>(*id));
    for id in showers.chain(rustles) {
        let at = world.global(id).origin;
        patches.push((id, at, ear.map_or(0., |ear| (at - ear).length())));
    }
    if patches.is_empty() {
        return;
    }
    patches.sort_by(|a, b| a.2.total_cmp(&b.2));
    let wind = world.first::<Wind>().map_or_else(Wind::default, |(_, wind)| *wind);
    for (i, (id, at, away)) in patches.into_iter().enumerate() {
        let near = i < 4 && away < f64::from(RANGE);
        let volume = if let Some(rain) = world.get_mut::<Shower>(id) {
            if rain.tick == Some(step.tick.0) {
                continue;
            }
            rain.tick = Some(step.tick.0);
            let seconds = if rain.rain > rain.wet { rain.soak } else { rain.dry };
            let change = step.seconds as f32 / seconds.max(0.1);
            rain.wet += (rain.rain - rain.wet).clamp(-change, change);
            let rain = *rain;
            if let Some(look) = world.get_mut::<Decal>(id) {
                look.size = Vec2::splat(rain.radius * 2.);
                look.color = Some(look.paint().with_alpha(f64::from(rain.wet) * 0.48));
            }
            if let Some(emitter) = world.get_mut::<Emitter>(id) {
                emitter.on = near && rain.motion && rain.rain > 0.;
                emitter.floor = Some(at.y);
                emitter.scale = rain.radius * 0.5;
                emitter.tint = Color::WHITE.with_alpha(f64::from(rain.rain));
            }
            rain.volume * rain.rain
        } else if let Some(leaves) = world.get_mut::<Rustle>(id) {
            let gust = wind.gust(at, step.time);
            let blowing = gust > 0.82 && wind.strength > 0.1;
            let begin = near && leaves.motion && blowing && !leaves.blowing;
            let motion = leaves.motion;
            leaves.blowing = blowing;
            let volume = leaves.volume * wind.strength * gust;
            if let Some(emitter) = world.get_mut::<Emitter>(id) {
                if begin {
                    emitter.restart(step.tick.0);
                    emitter.seed = id.index() as u32 ^ step.tick.0 as u32;
                    emitter.floor = Some(at.y);
                    emitter.scale = (wind.strength * 1.5).clamp(0.6, 1.5);
                }
                if !near || !motion {
                    emitter.on = false;
                }
            }
            if begin && let Some(place) = world.get_mut::<Transform>(id) {
                *place = place.look_at(place.position + wind.direction());
            }
            volume
        } else {
            continue;
        };
        if let Some(sound) = world.get_mut::<SoundSource>(id) {
            sound.volume = volume;
            sound.on = near && volume > 0.;
        }
    }
}
