use crate::Value;

/// What [`Game::setting`](crate::Game::setting) can give.
pub trait Setting: Sized {
    /// `None` if the value is something else.
    fn read(value: &Value) -> Option<Self>;
    /// What it reads, for a message.
    fn kind() -> String;
}

macro_rules! whole {
    ($($kind:ident),*) => {$(
        impl Setting for $kind {
            fn read(value: &Value) -> Option<Self> {
                value.as_i64().map(i128::from).or_else(|| value.as_u64().map(i128::from))?.try_into().ok()
            }
            fn kind() -> String {
                format!("a whole number from {} to {}", $kind::MIN, $kind::MAX)
            }
        }
    )*};
}
whole!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

impl Setting for f64 {
    fn read(value: &Value) -> Option<Self> {
        value.as_f64()
    }
    fn kind() -> String {
        "a number".into()
    }
}

impl Setting for f32 {
    fn read(value: &Value) -> Option<Self> {
        value.as_f64().map(|n| n as f32).filter(|n| n.is_finite())
    }
    fn kind() -> String {
        "a number".into()
    }
}

impl Setting for bool {
    fn read(value: &Value) -> Option<Self> {
        value.as_bool()
    }
    fn kind() -> String {
        "true or false".into()
    }
}

impl Setting for String {
    fn read(value: &Value) -> Option<Self> {
        value.as_str().map(str::to_owned)
    }
    fn kind() -> String {
        "a text".into()
    }
}

pub(crate) fn read<T: Setting>(value: Option<&Value>, name: &str) -> Result<T, String> {
    let value = value.ok_or_else(|| format!("there is no setting `{name}`: write it into `[settings]` of mod.toml"))?;
    T::read(value).ok_or_else(|| format!("the setting `{name}` is {value}, and the mod reads {}", T::kind()))
}
