//! One endpoint per room. The transport can make progress between frames. Only the game thread
//! creates replicas, samples input, admits members and advances the simulation.
use super::{
    HOST, InputStats, Multiplayer, NetId, PLAYERS, PeerId, Plan, PredictionStats, Receipt, Timing, Who, Wire, messages,
    room::{Authority, Client, Line, Outgoing, absent},
};
use crate::{args::Args, files::Files, host::Host, session::Session, unfinished::Place};
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::{
    peer::{Invitation, Node, Patience, Pipe, Route, RouteStats},
    stream::malformed,
};
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};
mod baseline;
#[cfg(feature = "voice")]
mod capture;
#[cfg(feature = "voice")]
mod chat;
#[cfg(feature = "voice")]
pub use chat::Chat;
mod guest;
mod identity;
#[cfg(feature = "voice")]
mod media;
mod page;
#[cfg(feature = "voice")]
mod permissions;
mod profile;
mod same_mods;
pub(crate) use page::Page;
pub use page::lobby;
mod server;
use guest::Guest;
pub use guest::Joining;
use server::Server;

const READY: u8 = 30;
const START: u8 = 31;
const ROSTER: u8 = 32;
const TIMEOUT: Duration = Duration::from_secs(10);
const LAST_TICK: u64 = u64::MAX / 2;
const MAX_DELAY: u64 = 12;
// The guest can see at most the current host tick, then add one step, transit time and its lead.
const MAX_INPUT_OFFSET: u64 = 1 + MAX_DELAY + Timing::MAX_LEAD as u64;

fn timed_out() -> Fault {
    Fault::new("the other player stopped responding").fix("check the connection and rejoin with a fresh invitation")
}
fn timing(rtt: Duration) -> Timing {
    Timing::new(rtt.as_millis().min(u128::from(u32::MAX)) as u32)
}
fn one_way(rtt: Duration) -> u64 {
    (rtt.as_micros() * u128::from(Tick::RATE)).div_ceil(2_000_000).min(u128::from(MAX_DELAY)) as u64
}

// Only for scheduling. The receiver still checks the whole packet before applying it.
fn packet_tick(mut bytes: &[u8]) -> Result<u64> {
    agentengine_net::take(&mut bytes, 2)?;
    let tick = u64::read(&mut bytes)?;
    if tick > LAST_TICK {
        return Err(malformed());
    }
    Ok(tick)
}

/// A playing host is player 1. A dedicated host still assigns numbers from 2, without its own pawn.
#[derive(Clone, Debug)]
pub enum Change {
    Joined(PeerId),
    Left {
        id: PeerId,
        reason: Option<Fault>,
    },
    /// A provisional slot was released before the game saw a join.
    Cancelled {
        id: PeerId,
        reason: Option<Fault>,
    },
}
#[derive(Default)]
struct Events(VecDeque<Change>);
impl Events {
    fn push(&mut self, event: Change) {
        if self.0.len() == 64 {
            self.0.pop_front();
        }
        self.0.push_back(event);
    }
}

/// Transport activity is for the remote connection, as it was at the start of the last step.
/// Input counts come from the authority.
/// Prediction counters describe only the local player.
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveStats {
    pub route: RouteStats,
    pub input: InputStats,
    pub prediction: PredictionStats,
    pub confirmed: Tick,
    pub obsolete: u64,
    pub lead: u8,
    pub degraded: bool,
    pub underruns: u64,
    pub resets: u64,
    pub max_correction_milli: u64,
    pub unsupported: bool,
    /// Roots that wait to change or to appear for this guest. Known to the host.
    pub waiting_roots: usize,
    /// Roots that this guest does not see, because others are nearer. Known to the host.
    pub left_out: usize,
}

enum Role<G: Multiplayer> {
    Host(Box<Server<G>>),
    Guest(Box<Guest<G>>),
}

/// Local menu actions and diagnostics. This handle is outside the game state and the recording.
pub struct Connection<G: Multiplayer> {
    node: Node,
    role: Role<G>,
    events: Events,
    leaving: bool,
    /// What the player reads about the mods of the host, until the room menu shows it.
    note: Option<String>,
}
impl<G: Multiplayer> Connection<G> {
    fn new(node: Node, role: Role<G>, note: Option<String>) -> Self {
        Self { node, role, events: Events::default(), leaving: false, note }
    }
    pub fn local(&self) -> PeerId {
        match &self.role {
            Role::Host(_) => HOST,
            Role::Guest(g) => g.client.id,
        }
    }
    pub fn is_host(&self) -> bool {
        matches!(self.role, Role::Host(_))
    }
    pub fn is_mine(&self, world: &World, entity: Entity) -> bool {
        world.get::<super::Owner>(entity) == Some(&super::Owner(self.local()))
    }
    pub fn roster(&self) -> Vec<PeerId> {
        match &self.role {
            Role::Host(s) => s.roster(),
            Role::Guest(g) => g.roster.clone(),
        }
    }
    /// Take the oldest of up to 64 recent membership events.
    pub fn change(&mut self) -> Option<Change> {
        self.events.0.pop_front()
    }
    /// False while the host is opening or its configured relay is unavailable.
    /// A direct connection can stay open even when new invitations are paused.
    pub fn can_invite(&self) -> bool {
        self.is_host() && self.node.ready() && !self.leaving
    }
    /// Issue a single-use invitation for at most ten minutes. Share its text privately.
    pub fn invite(&self, lifetime: Duration) -> Result<Invitation> {
        if !self.is_host() {
            return Err(host_only());
        }
        self.node.invite(lifetime)
    }
    pub fn revoke(&self) -> Result {
        if !self.is_host() {
            return Err(host_only());
        }
        self.node.revoke();
        Ok(())
    }
    pub fn remove(&mut self, id: PeerId) -> Result {
        let Role::Host(s) = &mut self.role else { return Err(host_only()) };
        s.disconnect(id, &mut self.events, None)
    }
    /// Close the window or stop the paced loop at this tick.
    pub fn leave(&mut self) {
        #[cfg(feature = "voice")]
        self.stop_voice();
        self.leaving = true;
    }
    pub fn request<T: Wire>(&mut self, value: T) -> Result<u64> {
        match &mut self.role {
            Role::Host(s) => s.request(value),
            Role::Guest(g) => g.request(value),
        }
    }
    pub fn receipt(&self, id: u64) -> Option<Receipt> {
        match &self.role {
            Role::Host(s) => s.room.requests.status(id),
            Role::Guest(g) => g.client.requests.status(id),
        }
    }
    pub fn id(&self, entity: Entity) -> Option<NetId> {
        match &self.role {
            Role::Host(s) => s.room.objects.id(entity),
            Role::Guest(g) => g.client.replica.local.iter().find_map(|(&id, &e)| (e == entity).then_some(id)),
        }
    }
    pub fn entity(&self, id: NetId) -> Option<Entity> {
        match &self.role {
            Role::Host(s) => s.room.objects.entity(id),
            Role::Guest(g) => g.client.replica.local.get(&id).copied(),
        }
    }
    /// The tick of the host from which a guest has the sampled fields of a root.
    #[cfg(all(test, feature = "mods"))]
    pub(in crate::net) fn sampled(&self, id: NetId) -> Option<Tick> {
        match &self.role {
            Role::Host(_) => None,
            Role::Guest(g) => g.client.replica.last.get(&id).copied(),
        }
    }
    /// Ask a host about one guest, or a guest about its connection to the host.
    pub fn stats(&self, peer: PeerId) -> Result<LiveStats> {
        match &self.role {
            Role::Host(s) => {
                let player = s.room.players.get(&peer).ok_or_else(|| absent(peer))?;
                let (waiting_roots, left_out) = player.missing();
                Ok(LiveStats {
                    waiting_roots,
                    left_out,
                    route: s.route(peer).unwrap_or_default(),
                    input: player.inputs.stats(),
                    confirmed: s.room.tick,
                    ..Default::default()
                })
            }
            Role::Guest(g) if peer == HOST || peer == g.client.id => {
                let c = &g.client;
                Ok(LiveStats {
                    route: g.stats,
                    confirmed: c.confirmed.unwrap_or_default(),
                    obsolete: c.obsolete,
                    lead: c.timing.lead(),
                    degraded: c.timing.degraded(),
                    prediction: c.motion.stats(),
                    unsupported: c.motion.unsupported,
                    resets: g.resets,
                    underruns: c.vis.underruns,
                    max_correction_milli: (c.vis.largest * 1000.).round() as u64,
                    ..Default::default()
                })
            }
            Role::Guest(_) => Err(absent(peer)),
        }
    }
    /// The host takes what has come, without a step. Answers whether the newest input of this guest is there and its next one
    /// is for a tick to come. A test that waits for that before a key and before each step of the host has no input that
    /// comes too late, however slow the computer is.
    #[cfg(test)]
    pub(in crate::net) fn has_heard(&mut self, session: &Session<G>, guest: &Self) -> Result<bool> {
        let (Role::Host(server), Role::Guest(guest)) = (&mut self.role, &guest.role) else { return Err(malformed()) };
        #[cfg(feature = "mods")]
        let _tables = session.base().tables();
        let newest = server.hear(guest.client.id, session)?;
        let is_there = guest.client.history.last().is_none_or(|last| newest >= last.0);
        Ok(is_there && guest.next() > server.room.tick.0 + 1)
    }
    /// The host does not mind that its guests are silent. A test in which they rest for a number of ticks needs it after
    /// each of them, for nobody knows how long a tick takes.
    #[cfg(test)]
    pub(in crate::net) fn forgive(&mut self) {
        if let Role::Host(server) = &mut self.role {
            server.forgive();
        }
    }
    /// The tick for which a guest reads its keys next.
    #[cfg(test)]
    pub(in crate::net) fn next_input(&self) -> Option<Tick> {
        let Role::Guest(guest) = &self.role else { return None };
        Some(Tick(guest.next()))
    }
    fn step(&mut self, host: &mut Host<G>) -> Result {
        let result = self.advance(host);
        #[cfg(feature = "voice")]
        if result.is_err() || host.session.quit {
            self.stop_voice();
        }
        result
    }
    fn advance(&mut self, host: &mut Host<G>) -> Result {
        // Inputs, views and prediction read the same tables as the steps of the host.
        #[cfg(feature = "mods")]
        let _tables = host.session.base().tables();
        let session = &mut host.session;
        if let Some(fault) = &session.broken {
            return Err(fault.clone());
        }
        #[cfg(feature = "voice")]
        if let Some(chat) = self.voice() {
            chat.sample(&mut session.controls);
        }
        let actions = session.local_actions();
        session.state.game.local(&session.controls, &actions, self)?;
        // Before it leaves, and a guest runs no step that does it.
        session.answer_controls();
        if self.leaving {
            session.quit = true;
            return Ok(());
        }
        match &mut self.role {
            Role::Host(server) => {
                // A clock drives every room, also one without a window.
                #[cfg(feature = "mods")]
                session.state.mods_watch();
                server.step(host, &mut self.node, &mut self.events)
            }
            Role::Guest(guest) => guest.step(session, &mut self.events),
        }
    }
}
impl<G: Multiplayer> crate::run::LiveStep<G> for Connection<G> {
    fn step(&mut self, host: &mut Host<G>) -> Result {
        self.step(host)
    }
    fn place(&self) -> Place {
        if self.is_host() { Place::Host } else { Place::Guest }
    }
    #[cfg(feature = "voice")]
    fn chat(&mut self) -> Option<&mut Chat> {
        self.chat()
    }
}
fn host_only() -> Fault {
    Fault::new("only the host manages membership").fix("ask the host to invite or remove a player")
}

/// A live player or an unattended authority. For a deterministic test use NetPlay.
pub struct Room<G: Multiplayer> {
    pub(super) host: Host<G>,
    pub connection: Connection<G>,
}
impl<G: Multiplayer> Room<G> {
    pub fn host(seed: u64, route: Route) -> Result<Self> {
        Self::host_in(Args::default().folder(), seed, None, route, true)
    }
    /// Pass false for a dedicated authority with no local player.
    pub fn host_in(
        folder: impl AsRef<std::path::Path>,
        seed: u64,
        scene: Option<&str>,
        route: Route,
        play: bool,
    ) -> Result<Self> {
        Self::host_for(folder.as_ref(), seed, scene, route, play, None, None)
    }
    /// Go on with a saved game, as [`save_bytes`](Self::save_bytes) or [`Step::save`](crate::Step::save) has written it in a room or in
    /// the game alone. Everybody who was in it has left, and the host is told by [`joined_as`](Multiplayer::joined_as) who
    /// comes back. `scene` is the one in which guests start the game, as in [`host_in`](Self::host_in).
    pub fn host_from(
        folder: impl AsRef<std::path::Path>,
        save: &[u8],
        scene: Option<&str>,
        route: Route,
        play: bool,
    ) -> Result<Self> {
        Self::host_for(folder.as_ref(), 0, scene, route, play, None, Some(save))
    }
    /// The world with who is in it, for [`host_from`](Self::host_from). Only the host has all of it.
    pub fn save_bytes(&self) -> Result<Vec<u8>> {
        if !self.connection.is_host() {
            return Err(Fault::new("a guest has only a partial view").fix("save on the host"));
        }
        Ok(self.host.session.save())
    }
    fn host_for(
        folder: &std::path::Path,
        seed: u64,
        scene: Option<&str>,
        route: Route,
        play: bool,
        player: Option<&std::path::Path>,
        save: Option<&[u8]>,
    ) -> Result<Self> {
        let identity::Setup { plain, modded, content } = identity::open::<G>(folder)?;
        // Both sides describe the messages with the tables of the plain game.
        #[cfg(feature = "mods")]
        let _plain = agentengine_core::table::Scope::enter(None);
        let base = modded.transpose()?.unwrap_or(plain);
        let settings = identity::settings::<G>(&base);
        let note = same_mods::for_host(&identity::mods(&base))?;
        // The window brings the settings of the player along, and never what they have chosen or allowed of the mods.
        let mut session =
            Session::<G>::from_base(seed, scene, Default::default(), settings, base, Files::none(), Vec::new())?;
        session.keep_apart();
        // What it saves never replaces a game alone.
        let saves = session.saves.borrow().of_room();
        session.saves = crate::saves::shared(saves);
        #[cfg(feature = "mods")]
        {
            session.mods.borrow_mut().shown = player.and_then(|file| file.parent()).map(Into::into);
            // Here alone. A guest is built around what it gets, and starts none.
            let _tables = session.base().tables();
            (&mut session as &mut Session<dyn crate::any::AnyGame>).start_code(true);
        }
        if let Some(save) = save {
            session.load(save)?;
            // The file of somebody who develops the game can have what a player has kept.
            session.keep_apart();
        }
        if let Some(note) = &note {
            session.note(note);
        }
        // That of a `NetPlay` has no salt.
        let crew = session.room.get_or_insert_default();
        if crew.salt.is_empty() {
            crew.salt = blake3::Hash::from(profile::random()?).to_hex().to_string();
        }
        let salt = crew.salt.clone();
        let plan = Plan::<G>::of()?;
        let identity = identity::of(scene, &plan, content);
        let profile = play.then(|| profile::Profile::enter(G::NAME, folder, player)).transpose()?;
        if let Some((Err(fault), _)) = &profile {
            session.fault(fault);
        }
        let who = profile.as_ref().map(|(_, seed)| Ok::<_, Fault>(Who::of(&salt, &identity.public_key(*seed)?)));
        let room = Authority::open(&session, who.transpose()?)?;
        let server = Server::new(room, profile);
        #[cfg(not(feature = "voice"))]
        let node = Node::listen(route, identity)?;
        #[cfg(feature = "voice")]
        let (node, server) = if session.settings.voice.on {
            let mut server = server;
            let profile = server.profile.take();
            let node = Node::listen_voice(route, identity, profile.as_ref().map(|(_, seed)| *seed), play)?;
            let switch = node.switch().ok_or_else(malformed)?;
            let settings = &session.settings.voice;
            let local = profile.map(|(profile, _)| Chat::new(HOST, settings, profile, switch.voice()));
            server.voice = Some(Box::new(server::Hosting::new(switch, local, settings.line.is_some())));
            (node, server)
        } else {
            (Node::listen(route, identity)?, server)
        };
        let connection = Connection::new(node, Role::Host(Box::new(server)), note);
        Ok(Self { host: Host::new(session), connection })
    }
    pub fn join(route: Route, pass: &Invitation) -> Result<Joining<G>> {
        Self::join_in(Args::default().folder(), None, route, pass)
    }
    pub fn join_in(
        folder: impl AsRef<std::path::Path>,
        scene: Option<&str>,
        route: Route,
        pass: &Invitation,
    ) -> Result<Joining<G>> {
        Joining::new(folder.as_ref(), scene, route, pass, None)
    }
    pub fn game(&self) -> &G {
        &self.host.session.state.game
    }
    pub fn tick(&self) -> Tick {
        self.host.session.tick
    }
    pub fn key(&mut self, name: &str, down: bool) -> Result {
        self.host.key(name, down, None)?;
        Ok(())
    }
    /// Run one fixed update in an existing loop. False means the local player has quit.
    pub fn step(&mut self) -> Result<bool> {
        if self.host.session.quit {
            return Ok(false);
        }
        if let Err(fault) = self.connection.step(&mut self.host) {
            self.host.session.broken = Some(fault.clone());
            return Err(fault);
        }
        Ok(!self.host.session.quit)
    }
    /// Record just the host's initial state and accepted commands. It plays back offline.
    pub fn record(&mut self) -> Result {
        if !self.connection.is_host() {
            return Err(Fault::new("a guest has only a partial view").fix("record on the host"));
        }
        self.host.session.record()
    }
    pub fn finish(&mut self) -> Result<agentengine_sim::Replay> {
        self.host.session.finish()
    }
    /// Use the engine's normal window, input, sound and renderer, with no development socket.
    pub fn window(self) -> Result<bool> {
        self.show(&Args::default())
    }
    pub(super) fn show(self, args: &Args) -> Result<bool> {
        let Self { host, connection } = self;
        crate::run::play_window(host, args, Some(Box::new(connection)))
    }
    /// Run at the simulation rate without a window, GPU or development socket. Stop when
    /// the callback returns false. It can also issue invitations and drain membership events.
    pub fn headless(mut self, mut keep: impl FnMut(&mut Self) -> Result<bool>) -> Result {
        self.host.without_card();
        let mut clock = agentengine_sim::Clock::default();
        let mut last = Instant::now();
        while keep(&mut self)? {
            std::thread::sleep(clock.wait());
            let now = Instant::now();
            for _ in 0..clock.advance(now - last).steps {
                if !self.step()? {
                    return Ok(());
                }
            }
            last = now;
        }
        Ok(())
    }
    /// Finish closing the endpoint outside the update loop.
    pub fn close(self) {
        let Connection { node, role, .. } = self.connection;
        drop(role);
        node.shutdown();
    }
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests {
    use super::*;
    use crate::net::tests::Line;
    use agentengine_platform::Input;

    #[test]
    fn late_sound_and_text_lookups_use_the_files_that_both_peers_checked() -> Result {
        let dir = tempfile::tempdir()?;
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(assets.join("tuning"))?;
        let text = assets.join("tuning/points.toml");
        let sound = assets.join("hit-1.wav");
        let scene = assets.join("scenes/floor.toml");
        std::fs::create_dir(assets.join("scenes"))?;
        std::fs::write(&scene, "[entities.wall]\nat = [0, 0, 0]\n")?;
        std::fs::write(&text, "points = 1")?;
        std::fs::write(&sound, crate::sound::wav(8000, &[0; 80]))?;
        let mut host = Room::<Line>::host_in(dir.path(), 7, None, Route::local(), true)?;
        let guest = crate::net::tests::live::pair(&mut host, dir.path())?;

        // A new room cooks an edit before either peer asks for the sound.
        std::fs::write(&text, "points = 9")?;
        std::fs::rename(sound, assets.join("hit-2.wav"))?;
        std::fs::remove_file(scene)?;
        let fresh = Room::<Line>::host_in(dir.path(), 8, None, Route::local(), true)?;
        assert_eq!(fresh.host.session.base().scenes.scenes().count(), 0);
        let next = &fresh.host.session.base().library;
        assert_eq!(*next.takes("hit"), ["hit-2.wav"]);
        assert_eq!(next.texts("tuning")?[0].2, "points = 9");
        for room in [&host, &guest] {
            let base = room.host.session.base();
            assert_eq!(base.again()?.scenes.scenes().collect::<Vec<_>>(), ["floor"]);
            let library = &base.library;
            assert_eq!(*library.takes("hit"), ["hit-1.wav"]);
            library.sound("hit-1.wav")?;
            assert_eq!(library.texts("tuning")?[0].2, "points = 1");
            library.reload();
            assert_eq!(*library.takes("hit"), ["hit-1.wav"]);
        }
        Ok(())
    }

    #[cfg(feature = "mods")]
    #[test]
    fn a_host_without_mods_has_the_plain_game_and_tells_a_guest_whose_mods_are_on() -> Result {
        use crate::mods::{Choice, Selection};
        let dir = tempfile::tempdir()?;
        std::fs::create_dir_all(dir.path().join("mods/loud/tuning"))?;
        std::fs::write(dir.path().join("mods/loud/mod.toml"), "name = 'loud'\nversion = '1.0.0'\ngame = 'line'")?;
        std::fs::write(dir.path().join("mods/loud/tuning/points.toml"), "points = 9")?;
        for names in [&["loud"][..], &[]] {
            let menu = |names: &[&str]| {
                let choices = Selection { active: names.iter().map(|name| Choice::files(*name)).collect() };
                crate::Play::<Line>::with_mods(dir.path(), 1, None, &choices)
            };
            let _host = menu(&[])?;
            let mut room = Room::<Line>::host_in(dir.path(), 7, None, Route::local(), true)?;
            assert_eq!(menu(names)?.file_mods().len(), names.len());
            let guest = crate::net::tests::live::pair(&mut room, dir.path())?;
            let session = &guest.host.session;
            assert!(session.base().library.texts("tuning")?.is_empty());
            let log = session.log(Tick(0));
            assert_eq!(log.iter().filter(|(_, line)| line.to_string().contains("stay outside")).count(), names.len());
            assert_eq!(session.notice().is_some_and(|text| text.contains("stay outside")), !names.is_empty());
            let next = Room::<Line>::host_in(dir.path(), 8, None, Route::local(), true)?;
            assert_eq!(next.host.session.base().mod_names(), names, "a guest goes on with its own mods");
        }
        Ok(())
    }

    #[test]
    fn a_room_without_assets_stays_empty_when_a_folder_appears() -> Result {
        let dir = tempfile::tempdir()?;
        let room = Room::<Line>::host_in(dir.path(), 7, None, Route::local(), true)?;
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(assets.join("tuning"))?;
        std::fs::write(assets.join("tuning/points.toml"), "points = 1")?;
        std::fs::create_dir(assets.join("scenes"))?;
        std::fs::write(assets.join("scenes/late.toml"), "[entities.wall]\ntransform = {}")?;
        let base = room.host.session.base();
        assert_eq!(base.again()?.scenes.scenes().count(), 0);
        let library = &base.library;
        assert!(library.assets().is_none());
        assert!(library.texts("tuning")?.is_empty());
        Ok(())
    }

    #[test]
    fn losing_focus_releases_controls_without_pausing_or_reloading() -> Result {
        let dir = tempfile::tempdir()?;
        let mut room = Room::<Line>::host_in(dir.path(), 7, None, Route::local(), true)?;
        assert!(!room.host.session.files.is_watching());
        room.key("left", true)?;
        room.step()?;
        room.key("space", true)?;
        room.host.session.controls.input(&Input::Focus(false));
        for _ in 0..10 {
            room.step()?;
        }
        assert_eq!(room.tick(), Tick(11));
        assert_eq!(room.game().view_for(HOST).x[0], -1);
        assert_eq!(room.game().view_for(HOST).edges, 0);
        room.host.session.controls.input(&Input::Focus(true));
        room.step()?;
        assert_eq!(room.game().view_for(HOST).x[0], -1);
        Ok(())
    }

    #[test]
    fn incomplete_baselines_and_data_before_readiness_never_reach_the_game() -> Result {
        let dir = tempfile::tempdir()?;
        let session = Session::<Line>::new(7, None, dir.path().to_owned())?;
        let mut room = Authority::new(&session)?;
        room.reserve(2, Who(2))?;
        assert!(room.receive(2, &[]).is_err());
        assert!(room.request(2, &[]).is_err());
        let view = room.outgoing(&session, 2, true)?;
        // Without a map and mods nothing but the flag of the changes stands before the packets.
        let mut plain = Vec::new();
        PeerId::write(&2, &mut plain)?;
        1_u32.write(&mut plain)?;
        session.seed.write(&mut plain)?;
        session.tick.0.write(&mut plain)?;
        u8::from(!view.reliable.is_empty()).write(&mut plain)?;
        for packet in view.reliable.iter().chain(&view.datagrams) {
            (packet.len() as u32).write(&mut plain)?;
            plain.extend(packet);
        }
        let mut frame = baseline::encode(2, 1, session.seed, session.tick, &[], view)?;
        assert_eq!(frame, plain);
        let own = identity::Own { plain: session.base().clone(), modded: None, folder: dir.path().join("mods") };
        let open = |bytes: &[u8]| baseline::open(bytes, &room.plan, &own, None);
        for n in 0..frame.len() {
            assert!(open(&frame[..n]).is_err());
        }
        assert!(open(&frame).is_ok());
        frame.push(1);
        assert!(open(&frame).is_err());
        room.remove(2)?;
        assert!(room.activate(2, Tick(1)).is_err());
        Ok(())
    }
}

#[cfg(all(test, feature = "mods"))]
mod coded_room;
