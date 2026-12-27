use agentengine_core::{Fault, Result, Tick};

/// Including the version, kind and tick.
pub const DATAGRAM: usize = 1000;
const VERSION: u8 = 1;

/// A bounded value in a packet. Only the fields listed in the schema go on the wire.
/// A reader consumes its own bytes, leaving the fields after it alone.
pub trait Wire: Sized + 'static {
    fn write(&self, out: &mut Vec<u8>) -> Result;
    fn read(bytes: &mut &[u8]) -> Result<Self>;
    /// For a type with a custom format, include its version and the order and types of its fields.
    fn schema() -> String {
        std::any::type_name::<Self>().to_owned()
    }
}

fn invalid(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("use the same game and message definitions on both peers")
}

/// Take exactly `count` bytes, also when a custom message is read.
pub fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Result<&'a [u8]> {
    let (head, rest) = bytes.split_at_checked(count).ok_or_else(|| invalid("a network message is cut short"))?;
    *bytes = rest;
    Ok(head)
}

/// One datagram. The connection determines the sender.
pub fn encode<T: Wire>(kind: u8, tick: Tick, value: &T) -> Result<Vec<u8>> {
    let mut bytes = vec![VERSION, kind];
    tick.0.write(&mut bytes)?;
    value.write(&mut bytes)?;
    if bytes.len() > DATAGRAM {
        return Err(Fault::new(format!("the packet for tick {} needs {} bytes", tick.0, bytes.len()))
            .fix(format!("send fewer fields so the packet fits in {DATAGRAM} bytes")));
    }
    Ok(bytes)
}

pub fn decode<T: Wire>(kind: u8, mut bytes: &[u8]) -> Result<(Tick, T)> {
    if bytes.len() > DATAGRAM || take(&mut bytes, 2)? != [VERSION, kind] {
        return Err(invalid("wrong network packet size, version or direction"));
    }
    let tick = Tick(u64::read(&mut bytes)?);
    let value = T::read(&mut bytes)?;
    if !bytes.is_empty() {
        return Err(invalid("unexpected bytes at the end of a network message"));
    }
    Ok((tick, value))
}

macro_rules! number {
    ($($ty:ty $(=> $valid:path)?),*) => {$(
        impl Wire for $ty {
            fn write(&self, out: &mut Vec<u8>) -> Result {
                $(if !$valid(*self) {
                    return Err(invalid("a network number is not finite"));
                })?
                out.extend(self.to_le_bytes());
                Ok(())
            }
            fn read(bytes: &mut &[u8]) -> Result<Self> {
                let (word, rest) = bytes.split_first_chunk().ok_or_else(|| invalid("a network number is cut short"))?;
                let value = Self::from_le_bytes(*word);
                $(if !$valid(value) {
                    return Err(invalid("a network number is not finite"));
                })?
                *bytes = rest;
                Ok(value)
            }
        }
    )*};
}
number!(u8, u16, u32, u64, i8, i16, i32, i64, f32 => f32::is_finite, f64 => f64::is_finite);

impl Wire for bool {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        u8::from(*self).write(out)
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        match u8::read(bytes)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid("a network flag must be 0 or 1")),
        }
    }
}

impl Wire for () {
    fn write(&self, _: &mut Vec<u8>) -> Result {
        Ok(())
    }
    fn read(_: &mut &[u8]) -> Result<Self> {
        Ok(())
    }
}

impl<T: Wire> Wire for Option<T> {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        self.is_some().write(out)?;
        if let Some(item) = self {
            item.write(out)?;
        }
        Ok(())
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        bool::read(bytes)?.then(|| T::read(bytes)).transpose()
    }
    fn schema() -> String {
        format!("Option<{}>", T::schema())
    }
}

impl<T: Wire, const N: usize> Wire for [T; N] {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        for value in self {
            value.write(out)?;
        }
        Ok(())
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        let values = (0..N).map(|_| T::read(bytes)).collect::<Result<Vec<_>>>()?;
        values.try_into().map_err(|_| invalid("wrong network array length"))
    }
    fn schema() -> String {
        format!("[{};{N}]", T::schema())
    }
}

/// Declare a message with public fields. The declaration is also its wire schema.
///
/// ```
/// use agentengine_net::{message, Wire};
/// message! {
///     #[derive(Clone, Default, PartialEq)]
///     pub struct Drive { axis: i8, jump: bool }
/// }
/// assert_eq!(Drive::schema(), "Drive{axis:i8,jump:bool}");
/// ```
#[macro_export]
macro_rules! message {
    ($(#[$meta:meta])* $vis:vis struct $name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty),+ $(,)? }) => {
        $(#[$meta])*
        $vis struct $name { $($(#[$attr])* pub $field: $ty),+ }
        impl $crate::Wire for $name {
            fn write(&self, out: &mut ::std::vec::Vec<u8>) -> $crate::Result<()> {
                $(<$ty as $crate::Wire>::write(&self.$field, out)?;)+
                Ok(())
            }
            fn read(bytes: &mut &[u8]) -> $crate::Result<Self> {
                Ok(Self { $($field: <$ty as $crate::Wire>::read(bytes)?),+ })
            }
            fn schema() -> ::std::string::String {
                let parts = [$(format!("{}:{}", stringify!($field), <$ty as $crate::Wire>::schema())),+];
                format!("{}{{{}}}", stringify!($name), parts.join(","))
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    message! {
        #[derive(Debug, PartialEq)]
        struct Pose { position: [f32; 2], contact: Option<u32> }
    }

    #[test]
    fn only_one_complete_typed_message() -> Result {
        let pose = Pose { position: [0.5, -2.], contact: Some(12) };
        let mut packet = encode(2, Tick(31), &pose)?;
        for at in 0..packet.len() {
            assert!(decode::<Pose>(2, &packet[..at]).is_err());
        }
        assert!(decode::<Pose>(1, &packet).is_err());
        assert_eq!(decode::<Pose>(2, &packet)?, (Tick(31), pose));
        packet.push(0);
        assert!(decode::<Pose>(2, &packet).is_err());
        assert!(encode(2, Tick(1), &[0u8; DATAGRAM]).is_err());
        assert!(encode(2, Tick(1), &f32::NAN).is_err());
        assert!(decode::<f32>(2, &encode(2, Tick(1), &f32::INFINITY.to_bits())?).is_err());
        assert!(decode::<bool>(2, &encode(2, Tick(1), &2u8)?).is_err());
        Ok(())
    }
}
