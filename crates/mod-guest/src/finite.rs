//! Serde JSON represents nonfinite floats as null. Reject them while Serde
//! still knows the type, including inside containers and optional fields.

use crate::Value;
use serde::ser::{
    Error, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
    SerializeTupleStruct, SerializeTupleVariant, Serializer,
};

/// Serialize a derived field while rejecting nonfinite floats.
pub fn keep_field<T: Serialize + ?Sized>(field: &T) -> serde_json::Result<Value> {
    field.serialize(Finite(serde_json::value::Serializer))
}

// Wrap each nested value as it enters the underlying serializer. This keeps
// Serde JSON's own rules for keys, enums and integer range in a single pass.
struct Finite<T>(T);

impl<T: Serialize + ?Sized> Serialize for Finite<&T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(Finite(serializer))
    }
}

macro_rules! scalar {
    ($method:ident $(, $arg:ident: $ty:ty)*) => {
        fn $method(self, $($arg: $ty),*) -> Result<Self::Ok, Self::Error> {
            self.0.$method($($arg),*)
        }
    };
}

macro_rules! container {
    ($kind:ident, $method:ident $(, $arg:ident: $ty:ty)*) => {
        type $kind = Finite<S::$kind>;

        fn $method(self, $($arg: $ty),*) -> Result<Self::$kind, Self::Error> {
            self.0.$method($($arg),*).map(Finite)
        }
    };
}

impl<S: Serializer> Serializer for Finite<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_f32(self, value: f32) -> Result<Self::Ok, Self::Error> {
        if !value.is_finite() {
            return Err(S::Error::custom("expected a finite f32"));
        }
        self.0.serialize_f32(value)
    }

    fn serialize_f64(self, value: f64) -> Result<Self::Ok, Self::Error> {
        if !value.is_finite() {
            return Err(S::Error::custom("expected a finite f64"));
        }
        self.0.serialize_f64(value)
    }

    scalar!(serialize_bool, value: bool);
    scalar!(serialize_i8, value: i8);
    scalar!(serialize_i16, value: i16);
    scalar!(serialize_i32, value: i32);
    scalar!(serialize_i64, value: i64);
    scalar!(serialize_i128, value: i128);
    scalar!(serialize_u8, value: u8);
    scalar!(serialize_u16, value: u16);
    scalar!(serialize_u32, value: u32);
    scalar!(serialize_u64, value: u64);
    scalar!(serialize_u128, value: u128);
    scalar!(serialize_char, value: char);
    scalar!(serialize_str, value: &str);
    scalar!(serialize_bytes, value: &[u8]);
    scalar!(serialize_none);
    scalar!(serialize_unit);
    scalar!(serialize_unit_struct, name: &'static str);
    scalar!(serialize_unit_variant, name: &'static str, index: u32, variant: &'static str);

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        self.0.serialize_some(&Finite(value))
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.0.serialize_newtype_struct(name, &Finite(value))
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.0.serialize_newtype_variant(name, index, variant, &Finite(value))
    }

    container!(SerializeSeq, serialize_seq, len: Option<usize>);
    container!(SerializeTuple, serialize_tuple, len: usize);
    container!(SerializeTupleStruct, serialize_tuple_struct, name: &'static str, len: usize);
    container!(SerializeTupleVariant, serialize_tuple_variant, name: &'static str, index: u32, variant: &'static str, len: usize);
    container!(SerializeMap, serialize_map, len: Option<usize>);
    container!(SerializeStruct, serialize_struct, name: &'static str, len: usize);
    container!(SerializeStructVariant, serialize_struct_variant, name: &'static str, index: u32, variant: &'static str, len: usize);
}

macro_rules! fields {
    ($kind:ident, $($method:ident($($arg:ident: $ty:ty),*)),+) => {
        impl<S: $kind> $kind for Finite<S> {
            type Ok = S::Ok;
            type Error = S::Error;

            $(
                fn $method<T: Serialize + ?Sized>(&mut self, $($arg: $ty,)* value: &T) -> Result<(), Self::Error> {
                    self.0.$method($($arg,)* &Finite(value))
                }
            )+

            fn end(self) -> Result<Self::Ok, Self::Error> {
                self.0.end()
            }
        }
    };
}

fields!(SerializeSeq, serialize_element());
fields!(SerializeTuple, serialize_element());
fields!(SerializeTupleStruct, serialize_field());
fields!(SerializeTupleVariant, serialize_field());
fields!(SerializeMap, serialize_key(), serialize_value());
fields!(SerializeStruct, serialize_field(key: &'static str));
fields!(SerializeStructVariant, serialize_field(key: &'static str));
