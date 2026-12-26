//! The versions of `variant!` that this program was started with, see `agentengine_core::variants`.
use agentengine_core::{Fault, Result};
use agentengine_reflect::Value;

/// `name=value`, several with a comma between them. Only a game that `run` starts reads it, and no test.
const CHOICE: &str = "AGENTENGINE_VARIANTS";

#[cfg(not(feature = "variants"))]
fn none() -> Fault {
    Fault::new("this build has only the first version of each `variant!`")
        .fix("build it with the feature `variants` of `agentengine-game`")
}

#[cfg(feature = "variants")]
pub fn choose() -> Result<()> {
    match std::env::var(CHOICE) {
        Ok(text) => agentengine_core::variants::choose(&text),
        Err(std::env::VarError::NotPresent) => Ok(()),
        Err(e) => Err(Fault::new(format!("{CHOICE}: {e}"))),
    }
}
/// It would otherwise be ignored without a word, and somebody would compare a program with itself.
#[cfg(not(feature = "variants"))]
pub fn choose() -> Result<()> {
    if std::env::var_os(CHOICE).is_some_and(|text| !text.is_empty()) { Err(none()) } else { Ok(()) }
}

/// The verb `variants`: all that the program has come to so far, with what each can be and what it is. A choice of what
/// is not there is a fault.
#[cfg(feature = "variants")]
pub fn told() -> Result<Value> {
    agentengine_core::variants::check()?;
    let one = |(name, seen): (&str, agentengine_core::variants::Seen)| {
        (name.to_owned(), agentengine_reflect::json!({"now": seen.values[seen.index], "all": seen.values}))
    };
    Ok(Value::Object(agentengine_core::variants::seen().into_iter().map(one).collect()))
}
#[cfg(not(feature = "variants"))]
pub fn told() -> Result<Value> {
    Err(none())
}
