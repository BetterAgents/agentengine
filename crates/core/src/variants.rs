//! Several versions of one piece of code in one program, to find out which one is faster without a build for each. See
//! [`variant!`](crate::variant).

/// One of several numbers. The first one is what counts:
///
/// ```
/// let alone = agentengine_core::variant!("jobs: alone below", 0, 5, 16);
/// assert_eq!(alone, 0);
/// match agentengine_core::variant!("sort", 0, 1) {
///     0 => (), // As it is.
///     _ => (), // The other way.
/// }
/// ```
///
/// Without the feature `variants` this is the first number and nothing else, so it can stand in a `const`, and the
/// compiler removes the other versions. With it whoever starts the program can `choose` another one. Both ways must
/// give the same state: this is for trying out how fast something is, and goes when that is known. Keep it out of
/// the innermost loops, where a choice costs something itself.
///
/// A name that nobody could choose is not compiled, with the feature or without:
///
/// ```compile_fail
/// agentengine_core::variant!("jobs=alone", 0, 5);
/// ```
/// ```compile_fail
/// agentengine_core::variant!("jobs, alone", 0, 5);
/// ```
#[cfg(not(feature = "variants"))]
#[macro_export]
macro_rules! variant {
    ($name:literal, $first:literal $(, $other:literal)+ $(,)?) => {{
        const _: () = $crate::variants::check_name($name);
        $first
    }};
}
#[cfg(feature = "variants")]
#[macro_export]
macro_rules! variant {
    ($name:literal, $first:literal $(, $other:literal)+ $(,)?) => {{
        const _: () = $crate::variants::check_name($name);
        static PLACE: $crate::variants::Place =
            $crate::variants::Place::new($name, &[stringify!($first) $(, stringify!($other))+]);
        [$first $(, $other)+][PLACE.index()]
    }};
}

/// Whoever chooses writes `name=value, name=value`, and spaces around a name are no part of it.
const fn can_be_chosen(name: &str) -> bool {
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'=' || bytes[i] == b',' {
            return false;
        }
        i += 1;
    }
    name.trim_ascii().len() == name.len() && !name.is_empty()
}
/// For [`variant!`](crate::variant), while it is compiled.
#[doc(hidden)]
pub const fn check_name(name: &str) {
    assert!(
        can_be_chosen(name),
        "the name of a `variant!` has no `=`, no `,` and no space at its ends, and is not empty"
    );
}

#[cfg(feature = "variants")]
mod chosen {
    use crate::{Fault, Result, closest};
    use std::collections::BTreeMap;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    /// A place in the code that has several versions.
    pub struct Place {
        name: &'static str,
        values: &'static [&'static str],
        index: OnceLock<usize>,
    }
    /// What the program has come to so far.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Seen {
        pub values: &'static [&'static str],
        pub index: usize,
    }
    #[derive(Default)]
    struct All {
        chosen: BTreeMap<String, String>,
        seen: BTreeMap<&'static str, Seen>,
    }
    static ALL: Mutex<Option<All>> = Mutex::new(None);

    fn all() -> MutexGuard<'static, Option<All>> {
        ALL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    impl Place {
        pub const fn new(name: &'static str, values: &'static [&'static str]) -> Self {
            Self { name, values, index: OnceLock::new() }
        }
        /// The same for as long as the program runs.
        pub fn index(&self) -> usize {
            *self.index.get_or_init(|| {
                let mut all = all();
                let all = all.get_or_insert_default();
                let wish = all.chosen.get(self.name);
                let index = wish.and_then(|wish| self.values.iter().position(|value| value == wish)).unwrap_or(0);
                all.seen.insert(self.name, Seen { values: self.values, index });
                index
            })
        }
    }

    /// Choose by `name=value`, several with a comma between them. Call it before anything else: what the program has come
    /// to keeps its version.
    pub fn choose(text: &str) -> Result<()> {
        let mut chosen = BTreeMap::new();
        for one in text.split(',').filter(|one| !one.trim().is_empty()) {
            let Some((name, value)) = one.split_once('=') else {
                return Err(Fault::new(format!("`{one}` chooses no variant")).fix("write `name=value`"));
            };
            chosen.insert(name.trim().to_owned(), value.trim().to_owned());
        }
        all().get_or_insert_default().chosen = chosen;
        Ok(())
    }
    /// Everything that the program has come to, by name.
    pub fn seen() -> BTreeMap<&'static str, Seen> {
        all().get_or_insert_default().seen.clone()
    }
    /// What is wrong with the choice, as far as the program has got.
    pub fn check() -> Result<()> {
        let mut all = all();
        let all = all.get_or_insert_default();
        for (name, value) in &all.chosen {
            let Some(seen) = all.seen.get(name.as_str()) else {
                let fault = Fault::new(format!("nothing has asked for the variant `{name}` so far"));
                return Err(fault.fix(closest(name, all.seen.keys().copied())));
            };
            if seen.values[seen.index] != value {
                let fault = Fault::new(format!("the variant `{name}` has no version `{value}`"));
                return Err(fault.fix(format!("it has {}", seen.values.join(", "))));
            }
        }
        Ok(())
    }
}
#[cfg(feature = "variants")]
pub use chosen::{Place, Seen, check, choose, seen};

#[test]
fn a_name_is_one_that_can_be_written() {
    assert!(["jobs: alone below", "few", "größer"].into_iter().all(can_be_chosen));
    assert!(!["a=b", "a,b", "=", " few", "few ", ""].into_iter().any(can_be_chosen));
}
#[cfg(all(test, not(feature = "variants")))]
mod tests {
    /// This is only compiled if it is a constant.
    const FEW: usize = variant!("few", 4, 0, 16);

    #[test]
    fn a_normal_build_has_only_the_first() {
        assert_eq!([(); FEW].len(), 4);
    }
}
#[cfg(all(test, feature = "variants"))]
mod tests {
    use super::*;

    #[test]
    fn whoever_starts_the_program_chooses() {
        choose("few = 16, sort=7,absent=1").unwrap();
        let few = || variant!("few", 4, 0, 16);
        assert_eq!((few(), few()), (16, 16));
        assert_eq!(variant!("other", 2.5, 3.5), 2.5, "nobody has chosen that");
        assert!(check().unwrap_err().to_string().contains("absent"), "it is not there");
        choose("sort=7").unwrap();
        assert_eq!(variant!("sort", 0, 1), 0);
        assert!(check().unwrap_err().to_string().contains("no version `7`"));
        assert_eq!(few(), 16, "it stays as it was");
        assert_eq!(seen()["few"], Seen { values: &["4", "0", "16"], index: 2 });
        assert!(choose("few").is_err());
    }
}
