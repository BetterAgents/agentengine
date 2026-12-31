//! Fixed-width character fields and short names of local support colliders.
//! The shared prefab supplies layer rules. Refuse a mismatch before applying a checkpoint.
use super::motion::{Driver, Rule};
use super::{Multiplayer, Plan, Wire};
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::stream::malformed;
use agentengine_reflect::{Component, state_hash};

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
                    mount:Box::new(move|game,e|{
                        let world=game.world().ok_or_else(malformed)?;
                        let template=world.get::<$collider>(e).cloned().unwrap_or_default();
                        let local=template.clone();
                        let mut query=physics(game).walking(world,e)?;
                        Ok(Driver{
                            clear:|world,e|{world.remove::<$character>(e);},
                            ground:|world,e|world.get::<$character>(e).map(|c|c.on_ground||c.gravity_scale==0.),
                            step:Box::new(move |bytes,input,tick|{
                                let mut stride=decode(bytes,&template)?;
                                drive(&mut stride.character,input,tick);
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
mod space {
    use super::*;
    dimension!(character,Physics,Character,Collider,Shape,Stride,Transform,Vec3,rotation,agentengine_core::Quat,
        crouch:Option<f32>,steep:Option<Vec3>,tall:Option<[f32;2]>);
}
#[cfg(feature = "physics-flat")]
mod flat {
    use super::*;
    dimension!(character2,Physics2,Character2,Collider2,Shape2,Stride2,Transform2,Vec2,degrees,f32,
        corner:f32,reach:f32,top_down:bool);
}
