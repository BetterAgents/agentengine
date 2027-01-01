//! Fixed-width character fields and short names of local support colliders.
//! The shared prefab supplies layer rules. Refuse a mismatch before applying a checkpoint.
#[cfg(feature = "physics")]
use super::Owner;
use super::motion::{Around, Driver, Rule};
use super::{Multiplayer, Plan, Wire};
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::stream::malformed;
use agentengine_reflect::{Component, state_hash};
use std::cell::RefCell;
use std::rc::Rc;

fn write_floor(out: &mut Vec<u8>, floor: Option<&str>) -> Result {
    let name = floor.unwrap_or_default();
    if name.len() > 96 {
        return Err(Fault::new("a support name exceeds 96 bytes").fix("give the floor a shorter stable name"));
    }
    (name.len() as u8).write(out)?;
    out.extend(name.as_bytes());
    Ok(())
}
fn read_floor(bytes: &mut &[u8]) -> Result<Option<String>> {
    let len = u8::read(bytes)?;
    if len == 0 {
        return Ok(None);
    }
    if len > 96 {
        return Err(malformed());
    }
    let data = agentengine_net::take(bytes, len as usize)?;
    Ok(Some(std::str::from_utf8(data).map_err(|_| malformed())?.to_owned()))
}

macro_rules! dimension{
    ($method:ident, $physics:ident, $character:ident, $collider:ident, $shape:ident, $stride:ident, $place:ident, $v:ident, $angle:ident, $turn:ty, $($extra:ident:$ty:ty),+) => {
        use agentengine_physics::{$physics,$character,$collider,$shape,$stride};
        use agentengine_world::$place;
        use agentengine_core::$v;

        fn encode(stride:&$stride)->Result<Option<Vec<u8>>>{
            let mut bytes=Vec::new();
            let out=&mut bytes;
            let c=&stride.character;
            let shape=&stride.collider;
            stride.place.write(out)?;
            c.walk.write(out)?;c.jump.write(out)?;c.drop.write(out)?;
            c.velocity.write(out)?;c.on_ground.write(out)?;c.wall.write(out)?;
            c.max_slope.write(out)?;c.step_height.write(out)?;c.snap.write(out)?;
            c.acceleration.write(out)?;c.air_acceleration.write(out)?;
            c.gravity_scale.write(out)?;c.gravity.write(out)?;
            c.push.write(out)?;c.mass.write(out)?;c.up.write(out)?;
            $(c.$extra.write(out)?;)+
            match &shape.shape{
                $shape::Capsule{radius,height}=>{0u8.write(out)?;radius.write(out)?;height.write(out)?;}
                $shape::Box{size}=>{1u8.write(out)?;size.write(out)?;}
                $shape::Ball{radius}=>{2u8.write(out)?;radius.write(out)?;}
                _=>return Ok(None),
            }
            shape.offset.write(out)?;
            shape.$angle.write(out)?;
            state_hash(&shape.layers).write(out)?;
            state_hash(&shape.hits).write(out)?;
            write_floor(out,stride.ground.as_deref())?;
            stride.normal.write(out)?;
            write_floor(out,stride.through.as_deref())?;
            Ok(Some(bytes))
        }

        fn decode(mut data:&[u8],template:&$collider)->Result<$stride>{
            let bytes=&mut data;
            let place=$place::read(bytes)?;
            let character=$character{
                walk:$v::read(bytes)?,jump:f32::read(bytes)?,drop:bool::read(bytes)?,
                velocity:$v::read(bytes)?,on_ground:bool::read(bytes)?,ground:None,wall:Option::<$v>::read(bytes)?,
                max_slope:f32::read(bytes)?,step_height:f32::read(bytes)?,snap:f32::read(bytes)?,
                acceleration:f32::read(bytes)?,air_acceleration:f32::read(bytes)?,
                gravity_scale:f32::read(bytes)?,gravity:Option::<f32>::read(bytes)?,
                push:f32::read(bytes)?,mass:f32::read(bytes)?,up:$v::read(bytes)?,
                $($extra:<$ty>::read(bytes)?,)+
            };
            let shape=match u8::read(bytes)?{
                0=>$shape::Capsule{radius:f32::read(bytes)?,height:f32::read(bytes)?},
                1=>$shape::Box{size:$v::read(bytes)?},
                2=>$shape::Ball{radius:f32::read(bytes)?},
                _=>return Err(malformed()),
            };
            let collider=$collider{shape,offset:$v::read(bytes)?,$angle:<$turn>::read(bytes)?,..template.clone()};
            if state_hash(&collider.layers)!=u64::read(bytes)? || state_hash(&collider.hits)!=u64::read(bytes)?{
                return Err(Fault::new("the predicted character has different collision layers")
                    .fix("use the same collider prefab on the host and guest"));
            }
            let ground=read_floor(bytes)?;
            let normal=$v::read(bytes)?;
            let through=read_floor(bytes)?;
            if !bytes.is_empty(){return Err(malformed());}
            Ok($stride{place,character,collider,ground,normal,through})
        }

        impl<G:Multiplayer> Plan<G>{
            /// Predict an independent character using the same function that sets walk, jump and drop
            /// in Game::step. Give it the physics with the same gravity, units and scenery on both sides.
            pub fn $method<P:Component>(&mut self,physics:fn(&G)->&$physics,drive:fn(&mut $character,&G::Input,Tick))->&mut Self{
                self.rules.push(Rule{
                    marker:P::NAME,pose:$place::NAME,cut:1.,
                    name:concat!(stringify!($character)," v1 on named static ground. Interpolate moving supports, interactions and unsupported shapes").into(),
                    capture:Box::new(move|game,e,_|{
                        let world=game.world().ok_or_else(malformed)?;
                        let Ok(stride)=physics(game).stride(world,e) else{return Ok(None)};
                        // On a floor with a very long name, or faster than any number, it is not predicted, like a
                        // shape that has no format. The room goes on.
                        Ok(encode(&stride).unwrap_or_default())
                    }),
                    #[cfg(feature="physics")]
                    act:None,
                    mount:Box::new(move|game,e,base|{
                        let world=game.world().ok_or_else(malformed)?;
                        let template=world.get::<$collider>(e).cloned().unwrap_or_default();
                        let local=template.clone();
                        let ready=ready(world,e,physics(game),base);
                        let (world,physics)=ready.as_ref().map_or((world,physics(game)),|(world,physics)|(world,physics));
                        let query=Rc::new(RefCell::new(physics.walking(world,e)?));
                        #[cfg(feature="physics")]
                        let walking=shared(&query);
                        let mut laid=None;
                        Ok(Driver{
                            clear:|world,e|{world.remove::<$character>(e);},
                            ground:|world,e|world.get::<$character>(e).map(|c|c.on_ground||c.gravity_scale==0.),
                            #[cfg(feature="physics")]
                            walking,
                            step:Box::new(move |bytes,input,tick,around|{
                                let mut stride=decode(bytes,&template)?;
                                drive(&mut stride.character,input,tick);
                                let mut query=query.borrow_mut();
                                lay(&mut query,around,tick,&mut laid);
                                query.advance(&mut stride)?;
                                encode(&stride)?.ok_or_else(malformed)
                            }),
                            install:Box::new(move |bytes,world,e|decode(bytes,&local)?.install(world,e)),
                        })
                    })
                });
                self
            }
        }
    }
}

#[cfg(feature = "physics")]
pub(super) use space::renew;
#[cfg(feature = "physics")]
mod space {
    use super::*;
    dimension!(character,Physics,Character,Collider,Shape,Stride,Transform,Vec3,rotation,agentengine_core::Quat,
        crouch:Option<f32>,steep:Option<Vec3>,tall:Option<[f32;2]>);
    use crate::base::Base;
    use agentengine_physics::Walking;
    use agentengine_world::{Entity, World};

    fn ready(world: &World, own: Entity, physics: &Physics, base: &Base) -> Option<(World, Physics)> {
        world.first::<crate::Solid>()?;
        let mut physics = physics.clone();
        Some((solid(world, own, &mut physics, base)?, physics))
    }
    /// A copy with the colliders of what is [`Solid`](crate::Solid). They come with the first step, which a guest never takes.
    fn solid(world: &World, own: Entity, physics: &mut Physics, base: &Base) -> Option<World> {
        world.first::<crate::Solid>()?;
        let mut world = world.clone();
        // Where others were once says nothing later.
        for other in world.having::<&Owner>().into_iter().filter(|other| *other != own) {
            world.remove::<Collider>(other);
        }
        crate::game::colliders(&mut world, physics, base, None, false);
        Some(world)
    }
    /// Walk in the scenery as it is now. What has not changed since keeps its shapes, as those of a wide ground take long.
    pub fn renew(query: &RefCell<Walking>, world: &World, own: Entity, base: &Base) -> Result {
        let mut query = query.borrow_mut();
        let solid = solid(world, own, query.scene().1, base);
        query.renew(solid.as_ref().unwrap_or(world))
    }
    #[allow(clippy::unnecessary_wraps, reason = "it is nothing in the plane")]
    fn shared(query: &Rc<RefCell<Walking>>) -> Option<super::super::motion::Walking> {
        Some(query.clone())
    }
    /// The ground of this tick. That of another one is laid only if somebody digs.
    fn lay(query: &mut Walking, around: &Around, tick: Tick, laid: &mut Option<(u64, usize)>) {
        let now = Some(around.ground.state_at(tick));
        if *laid != now {
            let is_first = laid.is_none() && now == Some((0, 0));
            *laid = now;
            if !is_first {
                let (world, physics) = query.scene();
                around.ground.lay(world, tick);
                crate::made::fit(world, &around.base.library);
                crate::bodies::give_models(world, physics, &around.base.library, None, None);
            }
        }
    }
}
#[cfg(feature = "physics-flat")]
mod flat {
    use super::*;
    dimension!(character2,Physics2,Character2,Collider2,Shape2,Stride2,Transform2,Vec2,degrees,f32,
        corner:f32,reach:f32,top_down:bool);
    use crate::base::Base;
    use agentengine_physics::Walking2;
    use agentengine_world::{Entity, World};

    fn ready(_: &World, _: Entity, _: &Physics2, _: &Base) -> Option<(World, Physics2)> {
        None
    }
    #[cfg(feature = "physics")]
    fn shared(_: &Rc<RefCell<Walking2>>) -> Option<super::super::motion::Walking> {
        None
    }
    fn lay(_: &mut Walking2, _: &Around, _: Tick, _: &mut Option<(u64, usize)>) {}
}
