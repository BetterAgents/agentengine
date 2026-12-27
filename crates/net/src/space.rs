//! Fixed-width poses. No scene paths or entity handles cross the connection.
use crate::Wire;
use agentengine_core::{Fault, Quat, Result, Vec2, Vec3};

macro_rules! vector {
    ($ty:ident, $($field:ident),+) => {
        impl Wire for $ty {
            fn write(&self, out:&mut Vec<u8>)->Result {
                $(self.$field.write(out)?;)+
                Ok(())
            }
            fn read(bytes:&mut &[u8])->Result<Self>{
                Ok(Self{$($field: f32::read(bytes)?),+})
            }
        }
    }
}
vector!(Vec2, x, y);
vector!(Vec3, x, y, z);

impl Wire for Quat {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        [self.x, self.y, self.z, self.w].write(out)
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        let [x, y, z, w] = <[f32; 4]>::read(bytes)?;
        let rotation = Self { x, y, z, w };
        if !rotation.is_normalized() {
            return Err(Fault::new("a network rotation is not a unit quaternion")
                .fix("normalize the rotation before sending it"));
        }
        Ok(rotation)
    }
}

#[cfg(feature = "world")]
mod poses {
    use super::*;
    use agentengine_world::{Transform, Transform2};
    impl Wire for Transform {
        fn write(&self, out: &mut Vec<u8>) -> Result {
            self.position.write(out)?;
            self.rotation.write(out)?;
            self.scale.write(out)
        }
        fn read(bytes: &mut &[u8]) -> Result<Self> {
            Ok(Self { position: Vec3::read(bytes)?, rotation: Quat::read(bytes)?, scale: Vec3::read(bytes)? })
        }
    }
    impl Wire for Transform2 {
        fn write(&self, out: &mut Vec<u8>) -> Result {
            self.position.write(out)?;
            self.degrees.write(out)?;
            self.scale.write(out)
        }
        fn read(bytes: &mut &[u8]) -> Result<Self> {
            Ok(Self { position: Vec2::read(bytes)?, degrees: f32::read(bytes)?, scale: Vec2::read(bytes)? })
        }
    }
}
