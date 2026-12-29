use crate::{Value, pack};

/// A request that the game checks against the mod's permissions.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Send a command to the game.
    Send(Value),
    /// Change a reflected value.
    Write {
        /// Reflected path to set.
        path: String,
        /// Replacement in the game's reflected format.
        value: Value,
    },
    /// Add an instance of a prefab.
    Spawn {
        /// Prefab to instantiate.
        prefab: String,
        /// Name of the new entity.
        name: String,
        /// Position as three coordinates.
        at: Value,
    },
    /// Remove a named entity.
    Remove {
        /// Name of the entity to remove.
        entity: String,
    },
    /// Play a sound at a point or everywhere.
    Play {
        /// Name of the sound.
        sound: String,
        /// Position as three coordinates, or none for a global sound.
        at: Option<Value>,
    },
    /// Tell the game a message.
    Tell(String),
}

impl Act {
    /// The action as it crosses ABI 1.
    pub fn into_value(self) -> Value {
        Value::Array(match self {
            Self::Send(value) => vec!["send".into(), value],
            Self::Write { path, value } => vec!["write".into(), path.into(), value],
            Self::Spawn { prefab, name, at } => vec!["spawn".into(), prefab.into(), name.into(), at],
            Self::Remove { entity } => vec!["remove".into(), entity.into()],
            Self::Play { sound, at } => vec!["play".into(), sound.into(), at.unwrap_or_default()],
            Self::Tell(text) => vec!["tell".into(), text.into()],
        })
    }
}

/// A point in the same array form as the game's reflected vectors.
pub fn vec3(x: f32, y: f32, z: f32) -> Value {
    Value::Array(vec![x.into(), y.into(), z.into()])
}

/// The requests of one tick, in the order in which the mod made them.
#[derive(Default, Debug)]
pub struct Acts {
    pub(crate) items: Vec<Act>,
    pub(crate) kept: Option<Result<Value, String>>,
}

impl Acts {
    // Native Try receives typed actions. Check the remaining wire constraints
    // and normalize a null sound position as the host does after decoding.
    pub(crate) fn validate(&mut self) -> Result<(), pack::Error> {
        pack::check_action_count(self.items.len())?;
        for action in &mut self.items {
            match action {
                Act::Spawn { at, .. } => pack::check_position(at)?,
                Act::Play { at, .. } if at.as_ref().is_some_and(Value::is_null) => *at = None,
                Act::Play { at: Some(at), .. } => pack::check_position(at)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Send a command, in the form the game describes.
    pub fn send(&mut self, command: impl Into<Value>) {
        self.items.push(Act::Send(command.into()));
    }

    /// Set a reflected path.
    pub fn write(&mut self, path: &str, value: impl Into<Value>) {
        self.items.push(Act::Write { path: path.into(), value: value.into() });
    }

    /// Add a named instance of a prefab at a point.
    pub fn spawn(&mut self, prefab: &str, name: &str, at: Value) {
        self.items.push(Act::Spawn { prefab: prefab.into(), name: name.into(), at });
    }

    /// Remove the named entity.
    pub fn remove(&mut self, entity: &str) {
        self.items.push(Act::Remove { entity: entity.into() });
    }

    /// Play a sound, at a point if given.
    pub fn play(&mut self, sound: &str, at: Option<Value>) {
        self.items.push(Act::Play { sound: sound.into(), at });
    }

    /// Send a message to the game.
    pub fn tell(&mut self, text: &str) {
        self.items.push(Act::Tell(text.into()));
    }

    /// Supply this tick's save. Later answers use [`crate::Keep::keep`] again.
    /// A nonfinite float or other serialization error fails the tick.
    pub fn keep(&mut self, value: impl serde::Serialize) {
        if matches!(self.kept, Some(Err(_))) {
            return;
        }
        self.kept = Some(crate::keep_field(&value).map_err(|e| format!("cannot keep explicit value: {e}")));
    }

    /// All requests for assertions in a native test.
    pub fn all(&self) -> &[Act] {
        &self.items
    }

    /// Names requested by [`Self::spawn`], in order.
    pub fn spawned(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|act| match act {
                Act::Spawn { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect()
    }
}
