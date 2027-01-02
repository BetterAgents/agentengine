//! Restore just one character on static scenery. The query uses the same casts, filters,
//! crouch test and walking code as a normal step. No rigid-body pipeline or effects run here.
use super::dim::{Around, ColliderHandle, Place, Point, inward, outward};
use super::walk::Walker;
use super::{Body, Character, Collider, Joint, Physics};
use crate::BodyKind;
use agentengine_core::{Fault, Result};
use agentengine_world::{Entity, World};

/// The complete state of one step on static scenery. A support is the name of the entity holding
/// the collider, including a named part on a larger floor. Never copy a physics handle between worlds.
#[derive(Clone, Debug, PartialEq)]
pub struct Stride {
    pub place: Place,
    /// `ground` in the component is cleared. `install` fills it with the local entity.
    pub character: Character,
    pub collider: Collider,
    pub ground: Option<String>,
    pub normal: Point,
    pub through: Option<String>,
}

fn support(name: &str) -> Fault {
    Fault::new(format!("the character needs a static collider named `{name}`"))
        .fix("give each floor and platform part the same unique name in both worlds")
}
fn missing(world: &World, entity: Entity) -> Fault {
    Fault::new(format!("{} has no ready character", world.label(entity)))
        .fix("add a character and step or sync the physics before taking a stride")
}

impl Stride {
    /// Copy the pose and the components into a world using that world's own support entity.
    pub fn install(&self, world: &mut World, entity: Entity) -> Result {
        if !world.contains(entity) {
            return Err(missing(world, entity));
        }
        let mut character = self.character.clone();
        character.ground =
            self.ground.as_deref().map(|name| world.find(name).ok_or_else(|| support(name))).transpose()?;
        if character.on_ground != character.ground.is_some() || !self.normal.is_finite() {
            return Err(Fault::new("inconsistent ground in a character stride")
                .fix("take the character and its footing after the same physics step"));
        }
        world.with(entity, self.place).with(entity, self.collider.clone()).with(entity, character);
        Ok(())
    }
}

impl Physics {
    /// Take this after the authoritative step. Characters must be able to walk independently.
    /// Return a reason to use interpolation if another moving body can push or carry this character.
    pub fn stride(&self, world: &World, entity: Entity) -> Result<Stride> {
        let absent = || missing(world, entity);
        let link = self.link(entity).filter(|link| link.walks).ok_or_else(absent)?;
        let handle = link.collider.as_ref().and_then(|c| c.handle).ok_or_else(absent)?;
        let groups = self.state.colliders.get(handle).ok_or_else(absent)?.collision_groups();
        if world.parent(entity).is_some()
            || self.state.bodies.iter().any(|(rigid, body)| {
                Some(rigid) != link.rigid
                    && !body.is_fixed()
                    && body.colliders().iter().any(|h| {
                        self.state
                            .colliders
                            .get(*h)
                            .is_some_and(|c| !c.is_sensor() && groups.test(c.collision_groups()))
                    })
            })
        {
            return Err(Fault::new(format!("{} can move with another body", world.label(entity)))
                .fix("use a root character that hits only scenery, or interpolate this pose"));
        }
        if super::dim::is_busy(world, entity) {
            return Err(Fault::new(format!("{} swims or holds on to something", world.label(entity)))
                .fix("interpolate this pose until it walks again"));
        }
        let name = |handle: ColliderHandle| -> Result<String> {
            let solid = self.state.colliders.get(handle).ok_or_else(absent)?;
            let e = Entity::from_bits(solid.user_data as u64);
            world.name(e).map(str::to_owned).ok_or_else(|| support(&world.label(e)))
        };
        let walker = &link.walker;
        let mut character = world.get::<Character>(entity).cloned().ok_or_else(absent)?;
        character.ground = None;
        Ok(Stride {
            place: *world.get::<Place>(entity).ok_or_else(absent)?,
            character,
            collider: world.get::<Collider>(entity).cloned().ok_or_else(absent)?,
            ground: walker.ground.map(name).transpose()?,
            normal: outward(walker.normal),
            through: walker.through.map(name).transpose()?,
        })
    }

    /// Prepare a private copy of static collision geometry once per controlled lifetime.
    /// Recreate it if the game changes the units, layers or gravity, and use [`Walking::scene`] for other scenery.
    pub fn walking(&self, world: &World, entity: Entity) -> Result<Walking> {
        let mut world = scenery(world, entity)?;
        super::dim::walks_only(&mut world, entity);
        let mut physics = Self::with_unit(self.unit);
        physics.gravity = self.gravity;
        physics.state.models = self.state.models.clone();
        physics.state.layers = self.state.layers.clone();
        physics.state.tiles = self.state.tiles.clone().without_colliders();
        physics.work.shapes = self.work.shapes.clone();
        physics.sync(&mut world);
        Ok(Walking { physics, world, entity, stood: None })
    }
}

/// A copy of the world with this character and all that stands still.
fn scenery(world: &World, entity: Entity) -> Result<World> {
    if !world.contains(entity) || world.parent(entity).is_some() {
        return Err(missing(world, entity));
    }
    let mut scene = world.clone();
    // A body may own colliders on other entities. Exclude those too, using the unmodified world.
    for e in world.entities() {
        scene.remove::<Joint>(e);
        if e == entity {
            continue;
        }
        let moving = |e| world.has::<Character>(e) || world.get::<Body>(e).is_some_and(|b| b.kind != BodyKind::Fixed);
        let mut carrier = Some(e);
        while let Some(c) = carrier {
            if moving(c) || world.has::<Body>(c) {
                break;
            }
            carrier = world.parent(c);
        }
        if carrier.is_some_and(moving) {
            scene.remove::<Collider>(e);
            scene.remove::<Body>(e);
            scene.remove::<Character>(e);
        }
    }
    Ok(scene)
}

/// A reusable movement query for an independent character. The scratch world and handles are local.
/// Every call starts from the supplied stride, including after a different prediction.
pub struct Walking {
    physics: Physics,
    world: World,
    entity: Entity,
    /// Ground can have many colliders, and a stride only says whose it is. This is the last one.
    stood: Option<ColliderHandle>,
}
impl Walking {
    /// The copy of the static scenery and its physics, to ask who is in the way, or to change the scenery between two
    /// calls of [`advance`](Self::advance).
    pub fn scene(&mut self) -> (&mut World, &mut Physics) {
        (&mut self.world, &mut self.physics)
    }
    /// Take the scenery of this world from now on. Only what is new there costs time.
    pub fn renew(&mut self, world: &World) -> Result {
        self.world = scenery(world, self.entity)?;
        super::dim::walks_only(&mut self.world, self.entity);
        self.physics.sync(&mut self.world);
        Ok(())
    }
    pub fn advance(&mut self, stride: &mut Stride) -> Result {
        let Self { physics, world, entity, stood } = self;
        let entity = *entity;
        stride.install(world, entity)?;
        physics.sync(world);
        let lookup = |name: &str| -> Result<ColliderHandle> {
            let entity = world.find(name).ok_or_else(|| support(name))?;
            let is_of = |handle: &ColliderHandle| {
                let solid = physics.state.colliders.get(*handle);
                solid.is_some_and(|solid| solid.user_data as u64 == entity.to_bits())
            };
            stood.filter(is_of).or_else(|| physics.handles(entity).next()).ok_or_else(|| support(name))
        };
        let walker = Walker {
            ground: stride.ground.as_deref().map(lookup).transpose()?,
            normal: inward(stride.normal),
            through: stride.through.as_deref().map(lookup).transpose()?,
        };
        let link = physics
            .state
            .links
            .get_mut(entity.index())
            .and_then(Option::as_deref_mut)
            .ok_or_else(|| missing(world, entity))?;
        link.walker = walker;
        physics.duck(world);
        physics.sync(world);
        physics.clear_away();
        physics.walk(world, &Around::default());
        *stood = physics.link(entity).and_then(|link| link.walker.ground);
        *stride = physics.stride(world, entity)?;
        Ok(())
    }
}
