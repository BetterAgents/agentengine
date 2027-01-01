//! The room menu runs between ticks. It owns the pending join and preserves the original,
//! offline session while the window is showing the host or a guest.
use super::{Args, Connection, HOST, Host, Invitation, Joining, Multiplayer, Room, Route};
use crate::net::{Lobby, LobbyAction as Action, LobbyStage as Stage, SavedRoom};
use crate::run::LiveStep;
use crate::saves::{Saved, Saves, shared};
use crate::unfinished::Place;
use agentengine_core::{Fault, Result};
use agentengine_net::peer::Path;
use agentengine_ui::Ui;
use std::cell::RefCell;
use std::net::IpAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
#[cfg(all(test, not(feature = "packaged")))]
mod tests;

type Draw = fn(&mut Ui, &Lobby) -> Option<Action>;

/// Start a multiplayer game with a local menu. Supply the menu drawing function and, optionally,
/// a trusted HTTPS relay URL. No network worker runs until a player chooses Host or Join.
/// Use [`Ui::no_focus`] on in-game buttons that should leave movement keys to the player.
/// The development CLI, scripted tests, replays and exports retain their normal entry points.
pub fn lobby<G: Multiplayer>(relay: Option<&str>, draw: Draw) {
    #[cfg(all(feature = "remote", not(feature = "packaged")))]
    if crate::net::trial::program::<G>() {
        return;
    }
    crate::run::program::<G>(
        None,
        Vec::new(),
        || (),
        move |mut host, args| {
            if args.root.is_some()
                || args.hold
                || args.ticks.is_some()
                || args.state.is_some()
                || args.replay.is_some()
                || args.proof.is_some()
                || args.speed != 1.
            {
                return crate::run::play_window(host, args, None);
            }
            let driver = Driver::new(&mut host, args, relay, draw);
            crate::run::play_window(host, args, Some(Box::new(driver)))
        },
    );
}

fn routes(relay: Option<&str>, addresses: Vec<IpAddr>) -> Vec<(String, Route)> {
    let mut routes = vec![("This computer".into(), Route::local())];
    for ip in addresses {
        routes.push((format!("LAN {ip}"), Route::Lan(ip)));
    }
    if let Some(relay) = relay.filter(|r| !r.is_empty()) {
        for (name, relay_only) in [("Internet via relay", true), ("Internet with direct paths", false)] {
            routes.push((name.into(), Route::Internet { relay: relay.into(), relay_only }));
        }
    }
    routes
}

pub(crate) struct Page {
    draw: Draw,
    info: Lobby,
    action: Option<Action>,
}
impl Page {
    pub fn playing(&self) -> bool {
        matches!(self.info.stage, Stage::Solo | Stage::Hosting | Stage::Guest)
    }
    pub fn frame(&mut self, ui: &mut Ui, live: bool) {
        let action = (self.draw)(ui, &self.info);
        // Layout may call the drawing function several times. Consume a click once.
        if live && self.action.is_none() {
            self.action = action;
        }
    }
}

trait Exchange {
    fn addresses(&mut self) -> Vec<IpAddr>;
    fn paste(&mut self) -> Result<Invitation>;
    fn copy(&mut self, pass: &Invitation) -> Result;
}

struct Desktop;
impl Exchange for Desktop {
    fn addresses(&mut self) -> Vec<IpAddr> {
        Route::lan_addresses()
    }
    fn paste(&mut self) -> Result<Invitation> {
        let text = agentengine_platform::Clipboard::new()?.text()?;
        Invitation::parse(&text)
    }
    fn copy(&mut self, pass: &Invitation) -> Result {
        agentengine_platform::Clipboard::new()?.set(pass.text())
    }
}

enum Mode<G: Multiplayer> {
    Menu,
    Solo,
    Joining(Box<Joining<G>>),
    Online { connection: Box<Connection<G>>, saved: Box<Host<G>> },
}

struct Driver<G: Multiplayer> {
    mode: Mode<G>,
    relay: Option<String>,
    choices: Vec<(String, Route)>,
    route: usize,
    folder: PathBuf,
    /// Of the rooms of this player. The room that is shown has them as long as it lasts.
    saves: Rc<RefCell<Saves>>,
    scene: Option<String>,
    seed: u64,
}
impl<G: Multiplayer> LiveStep<G> for Driver<G> {
    fn step(&mut self, host: &mut Host<G>) -> Result {
        self.tick(host, &mut Desktop)
    }
    /// Nobody else waits for somebody who plays alone, so the game does as long as the menu is open.
    fn waits(&self, host: &Host<G>) -> bool {
        matches!(self.mode, Mode::Solo) && host.menu.lobby.as_ref().is_some_and(|page| page.info.controls)
    }
    fn place(&self) -> Place {
        match &self.mode {
            Mode::Menu | Mode::Joining(_) => Place::Menu,
            Mode::Solo => Place::Alone,
            Mode::Online { connection, .. } => connection.place(),
        }
    }
    fn goes_on(&mut self) {
        self.mode = Mode::Solo;
    }
    #[cfg(feature = "voice")]
    fn chat(&mut self) -> Option<&mut super::Chat> {
        match &mut self.mode {
            Mode::Online { connection, .. } => connection.chat(),
            _ => None,
        }
    }
}
impl<G: Multiplayer> Driver<G> {
    fn new(host: &mut Host<G>, args: &Args, relay: Option<&str>, draw: Draw) -> Self {
        let choices = routes(None, Vec::new());
        let info = Lobby { route: choices[0].0.clone(), other_routes: true, ..Lobby::default() };
        host.menu.lobby = Some(Page { draw, info, action: None });
        Self {
            mode: Mode::Menu,
            relay: relay.map(str::to_owned),
            choices,
            route: 0,
            folder: args.folder(),
            saves: shared(host.session.saves.borrow().of_room()),
            scene: args.scene.clone(),
            seed: args.seed,
        }
    }
    fn tick(&mut self, host: &mut Host<G>, exchange: &mut impl Exchange) -> Result {
        let mut page = host.menu.lobby.take().expect("one local menu per window");
        let info = &mut page.info;
        if let Some(action) = page.action.take() {
            info.notice.clear();
            if let Err(fault) = self.action(host, action, exchange, info) {
                info.notice = fault.to_string();
            }
        }
        if !host.session.quit
            && let Err(fault) = self.step(host, info.controls)
        {
            info.notice = self.leave(host).err().unwrap_or(fault).to_string();
        }
        if let Mode::Online { connection, .. } = &mut self.mode
            && let Some(note) = connection.note.take()
        {
            info.notice = note;
        }
        self.status(host, info);
        host.menu.lobby = Some(page);
        Ok(())
    }
    fn begin(&mut self, host: &mut Host<G>, room: Room<G>) {
        room.host.session.saves.swap(&self.saves);
        let saved = Box::new(host.exchange(room.host));
        self.mode = Mode::Online { connection: Box::new(room.connection), saved };
    }
    fn host(&mut self, host: &mut Host<G>, save: Option<&[u8]>) -> Result {
        // A room takes over the mods of the last game, which can be that of the room before.
        host.session.base().keep();
        let player = host.session.player.file().map(PathBuf::as_path);
        let (scene, route) = (self.scene.as_deref(), self.choices[self.route].1.clone());
        let room = Room::host_for(&self.folder, self.seed, scene, route, true, player, save)?;
        self.begin(host, room);
        Ok(())
    }
    fn leave(&mut self, host: &mut Host<G>) -> Result {
        match std::mem::replace(&mut self.mode, Mode::Menu) {
            Mode::Online { saved, .. } => {
                let room = host.exchange(*saved);
                room.session.saves.swap(&self.saves);
                // Nobody else would tell it, because the room takes no more steps.
                let faults = self.saves.borrow_mut().take_faults(true);
                faults.iter().for_each(|fault| host.session.fault(fault));
                faults.into_iter().next().map_or(Ok(()), Err)?;
            }
            Mode::Solo => host.session.restart(self.scene.as_deref())?,
            _ => {}
        }
        Ok(())
    }
    fn action(&mut self, host: &mut Host<G>, action: Action, exchange: &mut impl Exchange, info: &mut Lobby) -> Result {
        let route = &self.choices[self.route].1;
        match (&mut self.mode, action) {
            (_, Action::Quit) => host.session.quit = true,
            (_, Action::Leave) => self.leave(host)?,
            (Mode::Menu, Action::NextRoute) => {
                // Read interfaces only on a request to leave "This computer". A player
                // can connect to Wi-Fi after opening the menu and try again.
                if self.route == 0 {
                    self.choices = routes(self.relay.as_deref(), exchange.addresses());
                    if self.choices.len() == 1 {
                        return Err(Fault::new("only this computer is available").fix(
                            "connect to a private network and try again, or build the game with an internet relay",
                        ));
                    }
                }
                self.route = (self.route + 1) % self.choices.len();
                info.route.clone_from(&self.choices[self.route].0);
                info.shares_address = matches!(self.choices[self.route].1, Route::Internet { relay_only: false, .. });
            }
            (Mode::Solo | Mode::Online { .. }, Action::Controls) => {
                info.controls = !info.controls;
                host.session.controls.let_go();
            }
            (Mode::Menu, Action::Solo) => self.mode = Mode::Solo,
            (Mode::Menu, Action::Host) => self.host(host, None)?,
            (Mode::Menu, Action::Continue(place)) => {
                let gone = || Fault::new("this saved game is gone").fix("choose another one");
                let SavedRoom { saved, solo } = info.saves.get(place).ok_or_else(gone)?;
                let all = if *solo { host.session.saves.clone() } else { self.saves.clone() };
                let (bytes, earlier) = all.borrow_mut().read(&saved.name).ok_or_else(gone)?;
                // A room can also fail because of its network or its mods, so the list says nothing against the file.
                self.host(host, Some(&bytes))?;
                if earlier {
                    host.session.goes_on_earlier(&saved.name);
                }
            }
            (Mode::Menu, Action::Join) => {
                let pass = exchange.paste()?;
                host.session.base().keep();
                self.mode = Mode::Joining(Box::new(Joining::new(
                    &self.folder,
                    self.scene.as_deref(),
                    route.clone(),
                    &pass,
                    host.session.player.file().map(PathBuf::as_path),
                )?));
            }
            (Mode::Online { connection, .. }, Action::Copy) => {
                let pass = connection.invite(Duration::from_secs(120))?;
                exchange.copy(&pass)?;
                info.notice = "Invite copied for one guest. Share privately within two minutes.".into();
            }
            (Mode::Online { connection, .. }, Action::Revoke) => {
                connection.revoke()?;
                info.notice = "Unused invitations cancelled.".into();
            }
            _ => {
                return Err(
                    Fault::new("this room action is unavailable").fix("choose an action for the current connection")
                );
            }
        }
        Ok(())
    }
    fn step(&mut self, host: &mut Host<G>, menu: bool) -> Result {
        match &mut self.mode {
            Mode::Menu => host.session.controls.end_tick(),
            Mode::Solo if menu => host.session.controls.end_tick(),
            Mode::Solo => {
                #[cfg(feature = "mods")]
                host.session.state.mods_watch();
                host.step();
            }
            Mode::Joining(joining) => {
                host.session.controls.end_tick();
                if let Some(room) = joining.poll()? {
                    self.begin(host, room);
                }
            }
            Mode::Online { connection, .. } => {
                connection.step(host)?;
                if connection.leaving {
                    self.leave(host)?;
                }
            }
        }
        Ok(())
    }
    /// Of the rooms and of the game alone, the newest first.
    fn saved(&self, host: &Host<G>) -> Vec<SavedRoom> {
        let rooms = self.saves.borrow_mut().list().into_iter().map(|saved| SavedRoom {
            // The menu shows the pictures of the game alone, which has others under the same names.
            saved: Saved { picture: String::new(), ..saved },
            solo: false,
        });
        let own = host.session.saves.borrow_mut().list().into_iter().map(|saved| SavedRoom { saved, solo: true });
        let mut all: Vec<_> = rooms.chain(own).collect();
        all.sort_by(|a, b| b.saved.when.total_cmp(&a.saved.when));
        all
    }
    fn status(&self, host: &Host<G>, info: &mut Lobby) {
        info.saves = if matches!(self.mode, Mode::Menu) { self.saved(host) } else { Vec::new() };
        info.players.clear();
        info.local = None;
        info.can_invite = false;
        info.latency_ms = None;
        info.relayed = false;
        info.stage = match &self.mode {
            Mode::Menu => {
                info.controls = false;
                Stage::Menu
            }
            Mode::Solo => Stage::Solo,
            Mode::Joining(_) => Stage::Joining,
            Mode::Online { connection, .. } => {
                info.local = Some(connection.local());
                info.players = connection.roster();
                if connection.is_host() {
                    info.can_invite = connection.can_invite() && info.players.len() < crate::net::PLAYERS;
                    Stage::Hosting
                } else {
                    if let Ok(stats) = connection.stats(HOST) {
                        info.latency_ms = Some(stats.route.rtt.as_millis() as u64);
                        info.relayed = stats.route.path == Path::Relay;
                    }
                    Stage::Guest
                }
            }
        };
    }
}
