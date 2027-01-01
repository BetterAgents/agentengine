//! What stands still, as triangles: for a mesh to walk on, or whatever else has to know the level.
use super::Physics;
use super::dim::*;
use super::physics::{Link, Outfit};
use super::posts::{Post, posts};
use agentengine_core::Vec3;
use agentengine_reflect::StateHash;
use agentengine_world::Entity;
use rapier::parry::shape::TypedShape;

/// A collider that stands still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scenery {
    pub entity: Entity,
    /// Which one of its tiles, see [`add_tiles`](Physics::add_tiles).
    pub tile: Option<[i32; 3]>,
    /// Another number when its shape or its place is another one.
    pub hash: u64,
}

/// The surface of a collider in the world. Seen from outside, the corners go against the clock.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    /// Whether it encloses something and is convex. Ground from heights and meshes are not.
    pub solid: bool,
}

/// How many corners a round shape gets.
const ROUND: u32 = 12;

impl Physics {
    /// All colliders that stand still and stop others, in the order of their entities: those without a [`Body`],
    /// those of a fixed one, and those of any other one while it rests. Sensors and characters are left out. As of the
    /// last step, or of [`sync`](Self::sync).
    ///
    /// [`Body`]: super::Body
    pub fn scenery(&self) -> Vec<Scenery> {
        let links = self.state.links.iter().flatten();
        let parts = links.flat_map(|link| {
            let own = link.collider.iter().filter_map(|outfit| Some((None, outfit.shape, outfit.handle?)));
            let tiles = self.state.tiles.of(link.entity).into_iter().flatten();
            own.chain(tiles.map(|(id, laid)| (Some(*id), laid.shape, laid.handle))).map(move |part| (link, part))
        });
        parts.filter_map(|(link, (tile, shape, handle))| self.still(link, tile, shape, handle)).collect()
    }
    /// The same for one tile of an entity. `None` if it is gone.
    pub fn tile_scenery(&self, entity: Entity, tile: [i32; 3]) -> Option<Scenery> {
        let laid = self.state.tiles.of(entity.to_bits())?.get(&tile)?;
        self.still(self.link(entity)?, Some(tile), laid.shape, laid.handle)
    }
    fn still(&self, link: &Link, tile: Option<[i32; 3]>, shape: u64, handle: ColliderHandle) -> Option<Scenery> {
        let outfit = link.collider.as_ref()?;
        let solid = self.state.colliders.get(handle)?;
        let body = solid.parent().and_then(|body| self.state.bodies.get(body));
        if solid.is_sensor() || body.is_some_and(|body| !rests(body)) || self.walks(outfit) {
            return None;
        }
        let mut hash = StateHash::new();
        hash.word(shape);
        let pose = solid.position();
        let place = pose.translation.to_array().into_iter().chain(pose.rotation.to_array());
        place.chain(outfit.scale.to_array()).for_each(|number| hash.float32(number));
        Some(Scenery { entity: Entity::from_bits(link.entity), tile, hash: hash.finish() })
    }

    /// The bodies that move with not more than `fastest`, and all characters, also those that stand. It is what
    /// [`scenery`](Self::scenery) leaves out: who goes somewhere has to go around it.
    pub fn moving(&self, fastest: f32) -> Vec<Post> {
        let mut all = Vec::new();
        for link in self.state.links.iter().flatten() {
            let Some(outfit) = &link.collider else { continue };
            let Some(solid) = outfit.handle.and_then(|handle| self.state.colliders.get(handle)) else { continue };
            let (Some(carrier), Some(body)) =
                (outfit.carrier, solid.parent().and_then(|body| self.state.bodies.get(body)))
            else {
                continue;
            };
            let walks = self.walks(outfit);
            let velocity = body.linvel();
            if solid.is_sensor() || (rests(body) && !walks) || velocity.length_squared() > fastest * fastest {
                continue;
            }
            posts(solid.shape(), solid.position(), &mut |middle, radius, half| {
                all.push(Post {
                    entity: Entity::from_bits(carrier),
                    at: outward(middle - Vector::Y * half),
                    radius,
                    height: 2. * half,
                    velocity: outward(velocity),
                });
            });
        }
        all
    }

    /// Whether a collider belongs to a character.
    fn walks(&self, outfit: &Outfit) -> bool {
        outfit.carrier.and_then(|carrier| self.link(Entity::from_bits(carrier))).is_some_and(|link| link.walks)
    }

    /// The surface of the collider of an entity, in the world, with all of its tiles.
    pub fn surface(&self, entity: Entity) -> Option<Surface> {
        self.surface_of(self.handles(entity))
    }
    /// The same for one of its tiles.
    pub fn tile_surface(&self, entity: Entity, tile: [i32; 3]) -> Option<Surface> {
        self.surface_of(self.state.tiles.of(entity.to_bits())?.get(&tile).map(|laid| laid.handle))
    }
    fn surface_of(&self, handles: impl IntoIterator<Item = ColliderHandle>) -> Option<Surface> {
        let mut surface = Surface { solid: true, ..Surface::default() };
        let mut solids = handles.into_iter().filter_map(|handle| self.state.colliders.get(handle)).peekable();
        solids.peek()?;
        solids.for_each(|solid| surface.add(solid.shape(), solid.position()));
        Some(surface)
    }

    /// How fast the collider of an entity moves at a place in the world, in metres per second: a lift, a wheel, a
    /// crate. Zero for what stands still, and for what only trembles.
    pub fn velocity_at(&self, entity: Entity, at: Vec3) -> Vec3 {
        let solid = self.handles(entity).next().and_then(|handle| self.state.colliders.get(handle));
        let body = solid.and_then(|solid| self.state.bodies.get(solid.parent()?));
        let velocity = body.map_or(Vector::ZERO, |body| body.velocity_at_point(inward(at)));
        if velocity.length() < 0.01 { Vec3::ZERO } else { outward(velocity) }
    }

    /// Whether [`add_model`](Self::add_model) was called with this name.
    pub fn has_model(&self, name: &str) -> bool {
        self.state.models.contains_key(name)
    }

    /// All names of [`add_model`](Self::add_model), in order.
    pub fn model_names(&self) -> impl Iterator<Item = &str> {
        self.state.models.keys().map(String::as_str)
    }

    /// Of the points and triangles that a name stands for now, to see whether somebody has replaced them.
    pub fn model_hash(&self, name: &str) -> Option<u64> {
        self.state.models.get(name).map(|model| model.hash)
    }
}

/// A body that sleeps has no velocity at all.
fn rests(body: &RigidBody) -> bool {
    body.is_fixed() || (body.linvel() == Vector::ZERO && body.angvel() == AngVector::ZERO)
}

impl Surface {
    fn add(&mut self, shape: &dyn rapier::parry::shape::Shape, pose: &Pose) {
        let (points, triangles) = match shape.as_typed_shape() {
            TypedShape::Cuboid(shape) => shape.to_trimesh(),
            TypedShape::Ball(shape) => shape.to_trimesh(ROUND, ROUND / 2),
            TypedShape::Capsule(shape) => shape.to_trimesh(ROUND, ROUND / 2),
            TypedShape::Cylinder(shape) => shape.to_trimesh(ROUND),
            TypedShape::Cone(shape) => shape.to_trimesh(ROUND),
            TypedShape::ConvexPolyhedron(shape) => shape.to_trimesh(),
            TypedShape::TriMesh(shape) => {
                self.solid = false;
                (shape.vertices().to_vec(), shape.indices().to_vec())
            }
            TypedShape::HeightField(shape) => {
                self.solid = false;
                shape.to_trimesh()
            }
            TypedShape::Compound(shape) => {
                self.solid = false;
                shape.shapes().iter().for_each(|(within, part)| self.add(&**part, &(*pose * *within)));
                return;
            }
            _ => return,
        };
        let first = self.points.len() as u32;
        self.points.extend(points.into_iter().map(|point| outward(pose * point)));
        self.triangles.extend(triangles.into_iter().map(|corners| corners.map(|corner| corner + first)));
    }
}
