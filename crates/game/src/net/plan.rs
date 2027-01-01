//! Only the components and directions declared here can cross a connection.
use super::messages::{Event, Request, Sender};
use super::{Multiplayer, PeerId, Wire};
use crate::speak::{SpokenLine, speaker};
use agentengine_core::{Fault, Result, closest};
use agentengine_net::stream::malformed;
use agentengine_reflect::{Component, Reflect};
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet};

/// Assigned to one root by the host. Its local entity handles may differ on every machine.
pub type NetId = u64;

/// Who may drive a root. The authoritative game still decides its movement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect, Component)]
#[component(name = "net_owner")]
pub struct Owner(pub PeerId);

pub(super) type Names = BTreeMap<Entity, NetId>;
pub(super) type Local = BTreeMap<NetId, Entity>;
pub(super) type Change = Box<dyn FnOnce(&mut World, Entity, &Local) -> Result>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum When {
    Spawn,
    Change,
    Sample,
}

type Encode = Box<dyn Fn(&World, Entity, &Names) -> Result<Vec<u8>>>;
type Decode = Box<dyn Fn(&[u8]) -> Result<Change>>;
type Target = Box<dyn Fn(&World, Entity) -> Option<Entity>>;

pub(super) struct Field {
    pub name: &'static str,
    pub format: String,
    pub when: When,
    pub private: bool,
    pub encode: Encode,
    pub decode: Decode,
    /// The root that a reference names.
    pub target: Option<Target>,
}

fn component<T: Component + Wire>(when: When, private: bool) -> Field {
    Field {
        name: T::NAME,
        format: T::schema(),
        when,
        private,
        encode: Box::new(|world, entity, _| {
            let mut out = Vec::new();
            let value = world.get::<T>(entity);
            value.is_some().write(&mut out)?;
            if let Some(value) = value {
                value.write(&mut out)?;
            }
            Ok(out)
        }),
        decode: Box::new(|mut bytes| {
            let value = Option::<T>::read(&mut bytes)?;
            if !bytes.is_empty() {
                return Err(malformed());
            }
            Ok(Box::new(move |world, entity, _| {
                if let Some(value) = value {
                    world.insert(entity, value);
                } else {
                    world.remove::<T>(entity);
                }
                Ok(())
            }))
        }),
        target: None,
    }
}

/// A marker component selects roots. Each guest builds the local prefab and fills in just these fields.
pub struct Prefab {
    pub(super) marker: &'static str,
    pub(super) prefab: Option<String>,
    pub(super) collect: fn(&World) -> Vec<Entity>,
    pub(super) mark: fn(&mut World, Entity),
    pub(super) visible: fn(&World, Entity, PeerId) -> bool,
    pub(super) always: bool,
    pub(super) fields: Vec<Field>,
}
impl Prefab {
    /// Filter before sending any part of the root, including its identifier in a reference.
    pub fn visible(&mut self, test: fn(&World, Entity, PeerId) -> bool) -> &mut Self {
        self.visible = test;
        self
    }
    /// Show it at any distance. A guest sees at most 1,024 roots, and of the others the farthest are left out. A root that
    /// a player owns, holds with a joint or a reference, or stands on needs no mark.
    pub fn always(&mut self) -> &mut Self {
        self.always = true;
        self
    }
    /// Set once for each visible lifetime, including late join and re-entry.
    pub fn on_spawn<T: Component + Wire>(&mut self) -> &mut Self {
        self.fields.push(component::<T>(When::Spawn, false));
        self
    }
    /// Send the value, addition or removal reliably when its encoded bytes change.
    pub fn on_change<T: Component + Wire>(&mut self) -> &mut Self {
        self.fields.push(component::<T>(When::Change, false));
        self
    }
    /// Send what the root says with [`Step::say`](crate::Step::say). A guest hears the voice and sees the mouth move, also
    /// when it joins in the middle of a word. The root of a guest needs no figure for the voice.
    pub fn speech(&mut self) -> &mut Self {
        let own = component::<SpokenLine>(When::Change, false);
        self.fields.push(Field {
            encode: Box::new(move |world, root, names| {
                // An animated child that is a root as well sends its own line.
                let who = Some(speaker(world, root)).filter(|who| !names.contains_key(who));
                (own.encode)(world, who.unwrap_or(root), names)
            }),
            ..own
        });
        self
    }
    /// Only the owner receives this component. A change of owner clears the old owner's copy.
    pub fn owner_only<T: Component + Wire>(&mut self) -> &mut Self {
        self.fields.push(component::<T>(When::Change, true));
        self
    }
    /// Frequent absolute updates. Use this for a `Transform` or `Transform2`.
    pub fn sample<T: Component + Wire>(&mut self) -> &mut Self {
        self.fields.push(component::<T>(When::Sample, false));
        self
    }
    /// A component that contains a single local handle. The receiver resolves the id only after all roots exist,
    /// including cycles.
    ///
    /// On a guest the handle can be `None` although the host has a target, so never `unwrap` it there. The target can be
    /// hidden or left out. Or so much has changed in one tick that the target comes some ticks later, and the reference
    /// with it. For as long the handle can also name a root that has just gone, which the world no longer contains.
    pub fn reference<T: Component>(
        &mut self,
        get: fn(&T) -> Option<Entity>,
        make: fn(Option<Entity>) -> T,
    ) -> &mut Self {
        self.fields.push(Field {
            name: T::NAME,
            format: "reference, None on a guest that does not have the target or not yet".into(),
            when: When::Change,
            private: false,
            encode: Box::new(move |world, entity, names| {
                let value = world.get::<T>(entity).map(|c| get(c).and_then(|e| names.get(&e).copied()));
                let mut out = Vec::new();
                value.write(&mut out)?;
                Ok(out)
            }),
            decode: Box::new(move |mut bytes| {
                let value = Option::<Option<NetId>>::read(&mut bytes)?;
                if !bytes.is_empty() {
                    return Err(malformed());
                }
                Ok(Box::new(move |world, entity, local| {
                    if let Some(id) = value {
                        let target = id.map(|id| local.get(&id).copied().ok_or_else(malformed)).transpose()?;
                        world.insert(entity, make(target));
                    } else {
                        world.remove::<T>(entity);
                    }
                    Ok(())
                }))
            }),
            target: Some(Box::new(move |world, entity| world.get::<T>(entity).and_then(get))),
        });
        self
    }
}

/// Declared once by [`Multiplayer::network`]. Registration order is part of the protocol.
pub struct Plan<G: Multiplayer> {
    pub(super) kinds: Vec<Prefab>,
    pub(super) requests: Vec<Request<G>>,
    pub(super) events: Vec<Event<G>>,
    pub(super) rules: Vec<super::motion::Rule<G>>,
    pub(super) cues: Vec<super::cue::Cue<G>>,
}
impl<G: Multiplayer> Plan<G> {
    /// Inspect the schema without starting a connection.
    pub fn of() -> Result<Self> {
        let mut plan =
            Self { kinds: Vec::new(), requests: Vec::new(), events: Vec::new(), rules: Vec::new(), cues: Vec::new() };
        G::network(&mut plan);
        let mut names = BTreeSet::new();
        for kind in &plan.kinds {
            unique(&mut names, kind.marker, "root")?;
            let mut fields = BTreeSet::from([Owner::NAME]);
            for field in &kind.fields {
                unique(&mut fields, field.name, kind.marker)?;
            }
        }
        for (what, types) in [
            ("request", plan.requests.iter().map(|r| r.name).collect::<Vec<_>>()),
            ("event", plan.events.iter().map(|e| e.name).collect::<Vec<_>>()),
        ] {
            let mut names = BTreeSet::new();
            for name in types {
                unique(&mut names, name, what)?;
            }
        }
        let mut cues = BTreeSet::new();
        for cue in &plan.cues {
            if !cues.insert(&cue.schema) || cues.len() > u8::MAX as usize {
                return Err(Fault::new(format!("repeated or excess cue `{}`", cue.schema))
                    .fix("register up to 255 distinct cue types"));
            }
        }
        plan.check_rules()?;
        Ok(plan)
    }
    pub(super) fn check(&self, session: &crate::session::Session<G>) -> Result {
        if !self.kinds.is_empty() && session.world().is_none() {
            return Err(Fault::new("networked roots need a world").fix("implement Game::world and Game::world_mut"));
        }
        let scenes = &session.base().scenes;
        for kind in &self.kinds {
            if let Some(name) = &kind.prefab
                && !scenes.prefabs().any(|n| n == name)
            {
                let near = closest(name, scenes.prefabs());
                return Err(Fault::new(format!("unknown prefab `{name}` for network root `{}`", kind.marker)).fix(
                    if near.is_empty() { format!("add assets/prefabs/{name}.toml or use plan.entity") } else { near },
                ));
            }
        }
        Ok(())
    }
    pub(super) fn check_replica(&self, game: &mut G) -> Result {
        if self.kinds.is_empty() {
            return Ok(());
        }
        let world = game.world_mut().ok_or_else(|| {
            Fault::new("a network guest has no mutable world").fix("implement Game::world_mut on the replica")
        })?;
        for kind in &self.kinds {
            if let Some(entity) = (kind.collect)(world).first() {
                return Err(Fault::new(format!(
                    "the replica already contains network root `{}` on {}",
                    kind.marker,
                    world.label(*entity)
                ))
                .fix("build only local scenery in Multiplayer::replica and let the host supply the roots"));
            }
        }
        Ok(())
    }
    /// When the host adds a root with marker T, instantiate this registered local prefab on each guest.
    pub fn prefab<T: Component + Default>(&mut self, name: &str) -> &mut Prefab {
        let kind = self.entity::<T>();
        kind.prefab = Some(name.to_owned());
        kind
    }
    /// As for a prefab, but start with an empty marked entity.
    pub fn entity<T: Component + Default>(&mut self) -> &mut Prefab {
        self.kinds.push(Prefab {
            marker: T::NAME,
            prefab: None,
            collect: |world| world.all::<T>().map(|(e, _)| e).collect(),
            mark: |world, entity| {
                if !world.has::<T>(entity) {
                    world.insert(entity, T::default());
                }
            },
            visible: |_, _, _| true,
            always: false,
            fields: Vec::new(),
        });
        self.kinds.last_mut().expect("just added")
    }
    /// Validate a typed request in host state, then supply a command for the next step.
    pub fn request<T: Wire>(&mut self, check: fn(&G, Sender<'_>, T) -> Result<G::Command>) -> &mut Self {
        self.requests.push(Request::new(check));
        self
    }
    /// A confirmed, one-off cue on a guest. Put lasting effects in replicated state.
    pub fn event<T: Wire>(&mut self, apply: fn(&mut G, T)) -> &mut Self {
        self.events.push(Event::new(apply));
        self
    }
    pub fn describe(&self) -> String {
        let mut lines = vec![
            format!("input {}\nview {}", G::Input::schema(), G::View::schema()),
            "host 1 owns state, net_owner names the player supplying movement".into(),
            "input and view use datagrams, requests to the host and events to guests are reliable".into(),
            "the cells of blocks are sent without registration, as far as they differ from those of the replica".into(),
            "Spawn and Change are ordered, Sample uses absolute datagrams, every third tick while it changes and seldom while it stands".into(),
            "the figure of a root moves by its place, and its state, layers and ground are sent without registration".into(),
            "a figure of a root that goes limp is sent without registration, and its owner predicts nothing while it is down"
                .into(),
            format!(
                "limits {} players, {} visible roots, {} bytes per datagram, {} per reliable frame",
                agentengine_net::PLAYERS,
                super::replicate::ROOTS,
                agentengine_net::DATAGRAM,
                agentengine_net::stream::FRAME
            ),
            "beyond the visible roots the farthest are left out, and beyond a frame the farthest changes come later".into(),
        ];
        for kind in &self.kinds {
            lines.push(format!(
                "root {} from {}{}",
                kind.marker,
                kind.prefab.as_deref().unwrap_or("code"),
                if kind.always { " always" } else { "" }
            ));
            for field in &kind.fields {
                lines.push(format!(
                    "  {:?} {} {}{}",
                    field.when,
                    field.name,
                    field.format,
                    if field.private { " owner only" } else { "" }
                ));
            }
        }
        for rule in &self.rules {
            lines.push(format!("predict {} with {} (owner), sample {} for others", rule.marker, rule.name, rule.pose));
        }
        for request in &self.requests {
            lines.push(format!("request {}", request.schema));
        }
        for event in &self.events {
            lines.push(format!("event {}", event.schema));
        }
        for cue in &self.cues {
            lines.push(format!("predicted cue {}", cue.schema));
        }
        lines.join("\n")
    }
}

fn unique(names: &mut BTreeSet<&'static str>, name: &'static str, context: &str) -> Result {
    if !names.insert(name) {
        return Err(Fault::new(format!("duplicate network field `{name}` in `{context}`"))
            .fix("register each name once in this direction"));
    }
    if names.len() > u8::MAX as usize {
        return Err(Fault::new(format!("too many entries in network `{context}`")).fix("register at most 255 names"));
    }
    Ok(())
}
