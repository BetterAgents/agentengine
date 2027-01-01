//! State as bytes, and as a hash without making the bytes. Numbers have a fixed size and there are
//! no names, so reading needs exactly the types that wrote it: see `FORMAT` in `shared/look.rs`.
use agentengine_reflect::StateHash;
use serde::Serialize;
use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, Visitor};
use serde::ser;
use std::fmt;

pub(crate) fn encode(state: &impl Serialize) -> Vec<u8> {
    // A growing buffer for a large mesh can leave megabytes resident on every edit on a Mac.
    // Count with the same serializer, including geometry. Most lists have fixed-size elements.
    let mut size = Writer(0_usize);
    state.serialize(&mut size).expect("the state of the physics has a size");
    let mut writer = Writer(Vec::with_capacity(size.0));
    // Fails only for a list of unknown length, which no type here has.
    state.serialize(&mut writer).expect("the state of the physics can be written");
    writer.0
}

/// Starts the tiles in a save, where the option of the groups would have 1.
pub(crate) const TILES: u8 = 2;
/// Starts the changed shapes, in the same way.
pub(crate) const RESHAPED: u8 = 3;

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Broken> {
    decode_with_shapes(bytes, None)
}

/// Rapier serializes its collider arena in the order of ColliderSet::iter. Leave just
/// the indicated shape fields out. In particular, never call set_shape on a restored
/// collider: that would change its flags and invalidate warm contacts.
#[cfg(feature = "space")]
pub(crate) fn encode_with_shapes(state: &impl Serialize, omit: &[bool]) -> Vec<u8> {
    let mut size = Writer(Omitting { sink: 0_usize, omit });
    state.serialize(&mut size).expect("the state of the physics has a size");
    let mut writer = Writer(Omitting { sink: Vec::with_capacity(size.0.sink), omit });
    state.serialize(&mut writer).expect("the state of the physics can be written");
    debug_assert!(writer.0.omit.is_empty());
    writer.0.sink
}

#[cfg(feature = "space")]
pub(crate) fn prefix<T: DeserializeOwned>(bytes: &mut &[u8]) -> Result<T, Broken> {
    let mut input = Input(bytes, None);
    let part = T::deserialize(&mut input)?;
    *bytes = input.0;
    Ok(part)
}

/// One slot per live collider. None in a slot reads the shape from the save itself.
type Shapes<'a> = &'a [Option<&'a [u8]>];

pub(crate) fn decode_with_shapes<T: DeserializeOwned>(bytes: &[u8], shapes: Option<Shapes<'_>>) -> Result<T, Broken> {
    let mut input = Input(bytes, shapes);
    let state = T::deserialize(&mut input)?;
    if input.0.is_empty() && input.1.is_none_or(|shapes| shapes.is_empty()) {
        Ok(state)
    } else {
        Err(Broken("there is more than expected".into()))
    }
}

/// Feed everything to a hash. Points and triangles are left out: the state has a hash of each
/// component that a shape was made from, and a large level would cost milliseconds.
pub(crate) fn hash(state: &impl Serialize, hash: &mut StateHash) {
    let mut writer = Writer(Hashing { hash, half: None });
    state.serialize(&mut writer).expect("the state of the physics can be hashed");
    writer.0.flush();
}

#[derive(Debug)]
pub(crate) struct Broken(String);

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Broken {}
impl ser::Error for Broken {
    fn custom<T: fmt::Display>(text: T) -> Self {
        Self(text.to_string())
    }
}
impl de::Error for Broken {
    fn custom<T: fmt::Display>(text: T) -> Self {
        Self(text.to_string())
    }
}

trait Sink {
    const SKIPS_GEOMETRY: bool;
    /// A number of so many bytes.
    fn number(&mut self, number: u64, size: usize);
    fn bytes(&mut self, bytes: &[u8]);
    fn omit_shape(&mut self) -> bool {
        false
    }
}

#[cfg(feature = "space")]
struct Omitting<'a, S> {
    sink: S,
    omit: &'a [bool],
}

#[cfg(feature = "space")]
impl<S: Sink> Sink for Omitting<'_, S> {
    const SKIPS_GEOMETRY: bool = S::SKIPS_GEOMETRY;
    fn number(&mut self, number: u64, size: usize) {
        self.sink.number(number, size);
    }
    fn bytes(&mut self, bytes: &[u8]) {
        self.sink.bytes(bytes);
    }
    fn omit_shape(&mut self) -> bool {
        self.omit.split_off_first().copied().unwrap_or_default()
    }
}

impl Sink for usize {
    const SKIPS_GEOMETRY: bool = false;
    fn number(&mut self, _: u64, size: usize) {
        *self += size;
    }
    fn bytes(&mut self, bytes: &[u8]) {
        *self += 8 + bytes.len();
    }
}

impl Sink for Vec<u8> {
    const SKIPS_GEOMETRY: bool = false;
    #[inline]
    fn number(&mut self, number: u64, size: usize) {
        self.extend_from_slice(&number.to_le_bytes()[..size]);
    }
    fn bytes(&mut self, bytes: &[u8]) {
        self.number(bytes.len() as u64, 8);
        self.extend_from_slice(bytes);
    }
}

struct Hashing<'a> {
    hash: &'a mut StateHash,
    /// Most numbers have four bytes, and two of them make one word.
    half: Option<u64>,
}

impl Hashing<'_> {
    fn flush(&mut self) {
        if let Some(half) = self.half.take() {
            self.hash.word(half);
        }
    }
}

impl Sink for Hashing<'_> {
    const SKIPS_GEOMETRY: bool = true;
    #[inline]
    fn number(&mut self, number: u64, size: usize) {
        if size != 4 {
            self.flush();
            return self.hash.word(number);
        }
        match self.half.take() {
            Some(half) => self.hash.word(half | number << 32),
            None => self.half = Some(number),
        }
    }
    fn bytes(&mut self, bytes: &[u8]) {
        self.flush();
        self.hash.bytes(bytes);
    }
}

struct Writer<S>(S);

macro_rules! numbers {
    ($($name:ident $kind:ty: $size:literal;)*) => {$(
        #[inline]
        fn $name(self, value: $kind) -> Result<(), Broken> {
            self.0.number(value as u64, $size);
            Ok(())
        }
    )*};
}

impl<'a, S: Sink> ser::Serializer for &'a mut Writer<S> {
    type Ok = ();
    type Error = Broken;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Fields<'a, S>;
    type SerializeStructVariant = Self;

    numbers! {
        serialize_bool bool: 1;
        serialize_u8 u8: 1;
        serialize_u16 u16: 2;
        serialize_u32 u32: 4;
        serialize_u64 u64: 8;
        serialize_i64 i64: 8;
        serialize_char char: 4;
    }
    fn serialize_i8(self, value: i8) -> Result<(), Broken> {
        self.serialize_u8(value as u8)
    }
    fn serialize_i16(self, value: i16) -> Result<(), Broken> {
        self.serialize_u16(value as u16)
    }
    fn serialize_i32(self, value: i32) -> Result<(), Broken> {
        self.serialize_u32(value as u32)
    }
    fn serialize_u128(self, value: u128) -> Result<(), Broken> {
        self.0.number(value as u64, 8);
        self.0.number((value >> 64) as u64, 8);
        Ok(())
    }
    /// Processors make NaNs with different bits.
    #[inline]
    fn serialize_f32(self, value: f32) -> Result<(), Broken> {
        self.serialize_u32(if value.is_nan() { 0x7fc0_0000 } else { value.to_bits() })
    }
    fn serialize_f64(self, value: f64) -> Result<(), Broken> {
        self.serialize_u64(if value.is_nan() { 0x7ff8_0000_0000_0000 } else { value.to_bits() })
    }
    fn serialize_str(self, value: &str) -> Result<(), Broken> {
        self.serialize_bytes(value.as_bytes())
    }
    fn serialize_bytes(self, value: &[u8]) -> Result<(), Broken> {
        self.0.bytes(value);
        Ok(())
    }
    fn serialize_none(self) -> Result<(), Broken> {
        self.serialize_u8(0)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), Broken> {
        self.0.number(1, 1);
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Broken> {
        Ok(())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Broken> {
        Ok(())
    }
    fn serialize_unit_variant(self, _: &'static str, index: u32, _: &'static str) -> Result<(), Broken> {
        self.serialize_u32(index)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, value: &T) -> Result<(), Broken> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        whole: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), Broken> {
        self.0.number(index.into(), 4);
        let large = ["TriMesh", "Polyline", "HeightField", "Compound", "ConvexPolyhedron", "ConvexPolygon", "Voxels"];
        if S::SKIPS_GEOMETRY && whole == "TypedShape" && large.contains(&variant) {
            return Ok(());
        }
        value.serialize(self)
    }
    fn serialize_seq(self, length: Option<usize>) -> Result<Self, Broken> {
        let length = length.ok_or_else(|| Broken("a list of unknown length".into()))?;
        self.0.number(length as u64, 8);
        Ok(self)
    }
    fn serialize_tuple(self, _: usize) -> Result<Self, Broken> {
        Ok(self)
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Self, Broken> {
        Ok(self)
    }
    fn serialize_tuple_variant(self, _: &'static str, index: u32, _: &'static str, _: usize) -> Result<Self, Broken> {
        self.0.number(index.into(), 4);
        Ok(self)
    }
    fn serialize_map(self, length: Option<usize>) -> Result<Self, Broken> {
        self.serialize_seq(length)
    }
    fn serialize_struct(self, name: &'static str, _: usize) -> Result<Self::SerializeStruct, Broken> {
        let omit_shape = name == "Collider" && self.0.omit_shape();
        Ok(Fields { writer: self, omit_shape })
    }
    fn serialize_struct_variant(
        self,
        whole: &'static str,
        index: u32,
        variant: &'static str,
        length: usize,
    ) -> Result<Self, Broken> {
        self.serialize_tuple_variant(whole, index, variant, length)
    }
    fn is_human_readable(&self) -> bool {
        false
    }
}

macro_rules! parts {
    ($($kind:ident::$name:ident($($key:ident)?);)*) => {$(
        impl<S: Sink> ser::$kind for &mut Writer<S> {
            type Ok = ();
            type Error = Broken;
            #[inline]
            fn $name<T: Serialize + ?Sized>(&mut self, $($key: &'static str,)? value: &T) -> Result<(), Broken> {
                $(let _ = $key;)?
                value.serialize(&mut **self)
            }
            fn end(self) -> Result<(), Broken> { Ok(()) }
        }
    )*};
}
parts! {
    SerializeSeq::serialize_element();
    SerializeTuple::serialize_element();
    SerializeTupleStruct::serialize_field();
    SerializeTupleVariant::serialize_field();
    SerializeStructVariant::serialize_field(key);
}
struct Fields<'a, S> {
    writer: &'a mut Writer<S>,
    omit_shape: bool,
}

impl<S: Sink> ser::SerializeStruct for Fields<'_, S> {
    type Ok = ();
    type Error = Broken;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<(), Broken> {
        if self.omit_shape && key == "shape" { Ok(()) } else { value.serialize(&mut *self.writer) }
    }
    fn end(self) -> Result<(), Broken> {
        Ok(())
    }
}
impl<S: Sink> ser::SerializeMap for &mut Writer<S> {
    type Ok = ();
    type Error = Broken;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Broken> {
        key.serialize(&mut **self)
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Broken> {
        value.serialize(&mut **self)
    }
    fn end(self) -> Result<(), Broken> {
        Ok(())
    }
}

struct Input<'a>(&'a [u8], Option<Shapes<'a>>);

impl<'a> Input<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Broken> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or_else(|| Broken("it ends too early".into()))?;
        self.0 = rest;
        Ok(taken)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Broken> {
        Ok(self.take(N)?.try_into().expect("so many were taken"))
    }
    fn length(&mut self) -> Result<usize, Broken> {
        usize::try_from(u64::from_le_bytes(self.array()?)).map_err(|_| Broken("a length is wrong".into()))
    }
}

macro_rules! read {
    ($($name:ident $visit:ident $kind:ty;)*) => {$(
        #[inline]
        fn $name<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
            visitor.$visit(<$kind>::from_le_bytes(self.array()?))
        }
    )*};
}

impl<'de> de::Deserializer<'de> for &mut Input<'de> {
    type Error = Broken;
    read! {
        deserialize_u8 visit_u8 u8;
        deserialize_u16 visit_u16 u16;
        deserialize_u32 visit_u32 u32;
        deserialize_u64 visit_u64 u64;
        deserialize_u128 visit_u128 u128;
        deserialize_i8 visit_i8 i8;
        deserialize_i16 visit_i16 i16;
        deserialize_i32 visit_i32 i32;
        deserialize_i64 visit_i64 i64;
        deserialize_f32 visit_f32 f32;
        deserialize_f64 visit_f64 f64;
    }
    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        let [byte] = self.array()?;
        visitor.visit_bool(byte != 0)
    }
    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        let letter = char::from_u32(u32::from_le_bytes(self.array()?));
        visitor.visit_char(letter.ok_or_else(|| Broken("a letter is wrong".into()))?)
    }
    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        let length = self.length()?;
        let text = std::str::from_utf8(self.take(length)?).map_err(|_| Broken("a text is wrong".into()))?;
        visitor.visit_borrowed_str(text)
    }
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        self.deserialize_str(visitor)
    }
    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        let length = self.length()?;
        visitor.visit_borrowed_bytes(self.take(length)?)
    }
    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        self.deserialize_bytes(visitor)
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        match self.array()? {
            [0] => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }
    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        visitor.visit_unit()
    }
    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, Broken> {
        visitor.visit_unit()
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, Broken> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        let length = self.length()?;
        visitor.visit_seq(Items { input: self, left: length, shape: None })
    }
    fn deserialize_tuple<V: Visitor<'de>>(self, length: usize, visitor: V) -> Result<V::Value, Broken> {
        visitor.visit_seq(Items { input: self, left: length, shape: None })
    }
    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        length: usize,
        visitor: V,
    ) -> Result<V::Value, Broken> {
        self.deserialize_tuple(length, visitor)
    }
    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Broken> {
        let length = self.length()?;
        visitor.visit_map(Items { input: self, left: length, shape: None })
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Broken> {
        // Optional extensions live at the very end of a solver save, also after
        // the prepared-model prefix. Older saves end just before these structs.
        // Each of them starts with a number of its own.
        let missing = match name {
            "PhysicsGroups" | "PhysicsJointSteps" => self.0.is_empty(),
            "PhysicsTiles" => self.0.first() != Some(&TILES),
            "PhysicsReshaped" => self.0.first() != Some(&RESHAPED),
            _ => false,
        };
        if missing {
            return self.deserialize_tuple(0, visitor);
        }
        if name == "Collider"
            && let Some(shapes) = &mut self.1
            && let Some(bytes) = shapes.split_off_first().ok_or_else(|| Broken("extra collider".into()))?
        {
            let at = fields.iter().rev().position(|&f| f == "shape").ok_or_else(|| Broken("no shape field".into()))?;
            return visitor.visit_seq(Items { input: self, left: fields.len(), shape: Some((at, bytes)) });
        }
        self.deserialize_tuple(fields.len(), visitor)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Broken> {
        visitor.visit_enum(self)
    }
    fn deserialize_identifier<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Broken> {
        Err(Broken("names are not kept".into()))
    }
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Broken> {
        Err(Broken("types are not kept".into()))
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Broken> {
        Err(Broken("types are not kept".into()))
    }
    fn is_human_readable(&self) -> bool {
        false
    }
}

struct Items<'a, 'de> {
    input: &'a mut Input<'de>,
    left: usize,
    shape: Option<(usize, &'de [u8])>,
}

impl<'de> de::SeqAccess<'de> for Items<'_, 'de> {
    type Error = Broken;
    #[inline]
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Broken> {
        let Some(left) = self.left.checked_sub(1) else { return Ok(None) };
        self.left = left;
        if let Some((at, bytes)) = self.shape
            && left == at
        {
            let mut input = Input(bytes, None);
            let shape = seed.deserialize(&mut input)?;
            if !input.0.is_empty() {
                return Err(Broken("extra data in a collider shape".into()));
            }
            return Ok(Some(shape));
        }
        seed.deserialize(&mut *self.input).map(Some)
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.left)
    }
}

impl<'de> de::MapAccess<'de> for Items<'_, 'de> {
    type Error = Broken;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Broken> {
        de::SeqAccess::next_element_seed(self, seed)
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Broken> {
        seed.deserialize(&mut *self.input)
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.left)
    }
}

impl<'de> de::EnumAccess<'de> for &mut Input<'de> {
    type Error = Broken;
    type Variant = Self;
    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), Broken> {
        let index = u32::from_le_bytes(self.array()?);
        Ok((seed.deserialize(IntoDeserializer::<Broken>::into_deserializer(index))?, self))
    }
}

impl<'de> de::VariantAccess<'de> for &mut Input<'de> {
    type Error = Broken;
    fn unit_variant(self) -> Result<(), Broken> {
        Ok(())
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Broken> {
        seed.deserialize(self)
    }
    fn tuple_variant<V: Visitor<'de>>(self, length: usize, visitor: V) -> Result<V::Value, Broken> {
        de::Deserializer::deserialize_tuple(self, length, visitor)
    }
    fn struct_variant<V: Visitor<'de>>(self, fields: &'static [&'static str], visitor: V) -> Result<V::Value, Broken> {
        de::Deserializer::deserialize_tuple(self, fields.len(), visitor)
    }
}

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Compressed, as text for a save in JSON: base64 without the padding.
pub(crate) fn pack(bytes: &[u8]) -> String {
    // Level 1 halves the size in a tenth of the time of the default. It cannot fail in memory.
    let small = zstd::bulk::compress(bytes, 1).expect("memory for the save");
    let mut text = String::with_capacity(small.len().div_ceil(3) * 4);
    for group in small.chunks(3) {
        let word = group.iter().fold(0, |word, byte| word << 8 | u32::from(*byte)) << (8 * (3 - group.len()));
        for place in 0..=group.len() {
            text.push(LETTERS[(word >> (18 - 6 * place)) as usize & 63].into());
        }
    }
    text
}

/// `None` when it is not what [`pack`] made.
pub(crate) fn unpack(text: &str) -> Option<Vec<u8>> {
    let mut value = [255u8; 256];
    for (i, letter) in LETTERS.iter().enumerate() {
        value[usize::from(*letter)] = i as u8;
    }
    let mut small = Vec::with_capacity(text.len() / 4 * 3 + 2);
    for group in text.as_bytes().chunks(4) {
        let mut word = 0u32;
        for letter in group {
            let six = value[usize::from(*letter)];
            if six == 255 {
                return None;
            }
            word = word << 6 | u32::from(six);
        }
        if group.len() == 1 || (group.len() == 2 && word & 15 != 0) || (group.len() == 3 && word & 3 != 0) {
            return None;
        }
        word <<= 6 * (4 - group.len());
        small.extend_from_slice(&word.to_be_bytes()[1..group.len()]);
    }
    let size = zstd::bulk::Decompressor::upper_bound(&small).filter(|size| *size <= 1 << 30)?;
    zstd::bulk::decompress(&small, size).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    enum Part {
        Nothing,
        One(f32),
        Two(i8, u128),
        Named { text: String, letter: char, maybe: Option<i64> },
    }

    fn parts() -> (Vec<Part>, BTreeMap<u16, [bool; 2]>, f64) {
        let named = Part::Named { text: "ö".into(), letter: 'ß', maybe: Some(-3) };
        (vec![Part::Nothing, Part::One(-0.), Part::Two(-1, u128::MAX - 5), named], [(7, [true, false])].into(), 0.1)
    }

    #[test]
    fn everything_comes_back() {
        for length in 0..9 {
            let bytes: Vec<u8> = (0..length).map(|i: u8| i.wrapping_mul(37)).collect();
            let mut text = pack(&bytes);
            assert_eq!(unpack(&text), Some(bytes));
            // Even changes in unused base64 bits and incomplete groups are damage.
            if text.len().is_multiple_of(4) {
                text.push('A');
            } else {
                let last = text.pop().unwrap() as u8;
                let index = LETTERS.iter().position(|c| *c == last).unwrap();
                text.push(LETTERS[index | 1].into());
            }
            assert!(unpack(&text).is_none());
        }
        let bytes = encode(&parts());
        let mut size = Writer(0_usize);
        parts().serialize(&mut size).unwrap();
        assert_eq!(bytes.len(), size.0);
        type All = (Vec<Part>, BTreeMap<u16, [bool; 2]>, f64);
        assert_eq!(decode::<All>(&bytes).unwrap(), parts());
        // Damage is noticed, whatever it is.
        assert!(decode::<All>(&bytes[..bytes.len() - 1]).is_err());
        assert!(decode::<All>(&[&bytes[..], &[0]].concat()).is_err());
        assert!(unpack("not base64!").is_none() && unpack("AAAA").is_none());
    }

    #[test]
    fn the_hash_notices_every_number() {
        let of = |state: &(f32, f32, u8)| {
            let mut start = StateHash::new();
            hash(state, &mut start);
            start.finish()
        };
        let all = [(1., 2., 3), (2., 1., 3), (1., 2., 4), (0., 2., 3), (-0., 2., 3)].map(|state| of(&state));
        assert!((0..5).all(|i| (0..i).all(|j| all[i] != all[j])), "{all:?}");
    }
}
