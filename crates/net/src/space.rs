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

/// The same rotation with a length of one, and bit for bit the same if it has that already. No turn for one that has no
/// direction. The largest part is divided out first, because the square of 1e30 has no end and that of 1e-30 is zero.
fn unit(turn: Quat) -> Quat {
    if turn.is_normalized() {
        return turn;
    }
    let parts = turn.to_array();
    let most = parts.iter().fold(0_f32, |most, part| most.max(part.abs()));
    if most == 0. || !turn.is_finite() {
        return Quat::IDENTITY;
    }
    let parts = parts.map(|part| part / most);
    let length = parts.iter().map(|part| part * part).sum::<f32>().sqrt();
    Quat::from(parts.map(|part| part / length))
}

impl Wire for Quat {
    /// Every rotation can be sent, or one of the host that has grown a little too long would throw out all its guests.
    fn write(&self, out: &mut Vec<u8>) -> Result {
        unit(*self).to_array().write(out)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(turn: Quat) -> Result<(Vec<u8>, Quat)> {
        let mut bytes = Vec::new();
        turn.write(&mut bytes)?;
        let read = Quat::read(&mut &bytes[..])?;
        Ok((bytes, read))
    }

    #[test]
    fn every_rotation_can_be_sent_and_one_of_length_one_stays_as_it_is() -> Result {
        let half = 0.5_f32.sqrt();
        // The last two are not quite one, and count as that.
        for turn in [[0., 0., 0., 1.], [-0., half, 0., -half], [0., 0., 0., 1.0004], [0.4999, -0.5, 0.5, 0.5]] {
            let (bytes, read) = sent(Quat::from(turn))?;
            assert_eq!(bytes, turn.map(f32::to_le_bytes).concat(), "{turn:?}");
            assert_eq!(read.to_array().map(f32::to_bits), turn.map(f32::to_bits));
        }
        let wide = [0.6, 0., 0., -0.8];
        let cases = [
            ([0., 0., 0., 2.], [0., 0., 0., 1.]),
            ([3e30, 0., 0., -4e30], wide),
            ([3e-30, 0., 0., -4e-30], wide),
            ([0.63, 0., 0., -0.84], wide),
            ([f32::MAX; 4], [0.5; 4]),
            ([0., f32::from_bits(1), 0., 0.], [0., 1., 0., 0.]),
            ([0.; 4], [0., 0., 0., 1.]),
            ([1., f32::NAN, 0., 0.], [0., 0., 0., 1.]),
            ([0., 0., f32::INFINITY, 1.], [0., 0., 0., 1.]),
        ];
        for (turn, wanted) in cases {
            let (bytes, read) = sent(Quat::from(turn))?;
            assert!(read.is_equal_approx(Quat::from(wanted)), "{turn:?} arrives as {read:?}");
            // Whoever sends on what has arrived sends the same.
            assert_eq!(sent(read)?.0, bytes);
        }
        Ok(())
    }

    #[test]
    fn a_rotation_of_another_length_is_refused_when_it_arrives() {
        for turn in [[0., 0., 0., 2.], [0.; 4], [0.63, 0., 0., -0.84]] {
            assert!(Quat::read(&mut &turn.map(f32::to_le_bytes).concat()[..]).is_err(), "{turn:?}");
        }
    }
}
