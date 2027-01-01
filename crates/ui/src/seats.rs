//! Several people before one picture. A page can belong to one of them: then only their gamepad or keyboard moves in it,
//! and each has a focus of their own.
use crate::{
    input::{Device, Dir, Event, Key, Pad},
    node::{Align, Layout, Node, Place, Role, is},
    ui::{Came, Carry, Held, Popup, Press, Source, Ui},
};
use agentengine_core::{Rect2, Vec2};

/// What the pages of one player know of them. Seat 0 has the pages that are for anybody.
#[derive(Clone, Debug)]
pub(crate) struct Seat {
    pub who: u8,
    pub device: Device,
    pub focus: Option<u64>,
    pub focus_visible: bool,
    /// The player knows where the focus is although it is not shown, because they have just clicked there.
    pub focus_known: bool,
    /// Where the focus was, for when its widget is gone.
    pub focus_rect: Rect2,
    pub focus_parent: u64,
    pub focused_since: f64,
    pub history: Vec<u64>,
    pub came: Option<Came>,
    /// Scroll to the focus.
    pub reveal: bool,
    pub scope: u64,
    /// Dialogs and menus that are open, with the focus below each.
    pub returns: Vec<(u64, Option<u64>)>,
    /// A dialog of somebody else lies over these pages.
    pub blocked: bool,
    pub press: Option<Press>,
    pub carry: Option<Carry>,
    pub held: Option<Held>,
    /// Where the sticks of whoever uses these pages are. The left one is for a radial menu.
    pub stick: Option<Dir>,
    pub stick_at: Vec2,
    pub right_stick: Vec2,
    pub listens: Option<u64>,
    pub popup: Option<Popup>,
    pub asks_back: bool,
    /// The keys of [`Ui::pressed_key`] on these pages.
    pub asks_keys: Vec<Key>,
    /// The left and the right stick in the hands of this player, whichever page hears them.
    pub sticks: [Vec2; 2],
    /// They have just come in, and the sticks are what somebody without a place had pushed: mostly the same person.
    pub lent: [bool; 2],
    /// What somebody without a place held then, which will come up under this number.
    pub came_with: Vec<Pad>,
    /// They have a page that hears their sticks.
    pub own: bool,
}
impl Default for Seat {
    fn default() -> Self {
        Self {
            who: 0,
            device: Device::default(),
            focus: None,
            focus_visible: true,
            focus_known: true,
            focus_rect: Rect2::default(),
            focus_parent: 0,
            focused_since: 0.,
            history: Vec::new(),
            came: None,
            reveal: false,
            scope: 1,
            returns: Vec::new(),
            blocked: false,
            press: None,
            carry: None,
            held: None,
            stick: None,
            stick_at: Vec2::ZERO,
            right_stick: Vec2::ZERO,
            listens: None,
            popup: None,
            asks_back: false,
            asks_keys: Vec::new(),
            sticks: [Vec2::ZERO; 2],
            lent: [false; 2],
            came_with: Vec::new(),
            own: false,
        }
    }
}
impl Seat {
    /// To whom `back` is told. No widget has such a small number.
    pub fn back_id(&self) -> u64 {
        u64::from(self.who) << 8
    }
    /// To whom a key is told that the page asks for.
    pub fn key_id(&self) -> u64 {
        self.back_id() | 2
    }
}

/// # Several players
impl Ui {
    /// What `describe` shows belongs to this player, by the number of their place from 1 on. Only they move the focus,
    /// press and go back in it, and [`back`](Self::back), [`device`](Self::device) and the hints in it are theirs. Several
    /// such pages can be open at once, each with its own focus:
    ///
    /// ```
    /// # use agentengine_ui::*;
    /// # fn page(ui: &mut Ui, colors: &mut [usize; 4]) {
    /// ui.row(|ui| {
    ///     for (at, color) in colors.iter_mut().enumerate() {
    ///         ui.for_player(at + 1, |ui| {
    ///             ui.id(format!("player-{}", at + 1)).panel(|ui| {
    ///                 ui.dropdown("Colour", color, &["Red", "Blue", "Green", "White"]);
    ///             });
    ///         });
    ///     }
    /// });
    /// # }
    /// ```
    ///
    /// While this player is not [there](Self::players), because nobody has the place or their gamepad is away, anybody can
    /// use the page, so that it never gets stuck. Number 0 is anybody too. A player with a page of their own can use what is
    /// for anybody only with the buttons that their page has no use for, and with the mouse. That is in the hands of whoever
    /// has the keyboard, and if nobody has, it can use all pages.
    ///
    /// A [`modal`](Self::modal) of one player lies over what is for anybody, and not over the pages of others. One that is for
    /// anybody can have pages of several players in it.
    pub fn for_player<R>(&mut self, number: usize, describe: impl FnOnce(&mut Ui) -> R) -> R {
        let (outer, own) = (self.seat.who, self.present(number));
        self.sit(own);
        let result = describe(self);
        self.sit(outer);
        result
    }
    /// A page in the part of the window that this player has for themselves, with a split screen. Everything in it takes
    /// that part for the window: an [`anchor`](Self::anchor), a [`modal`](Self::modal), [`at`](Self::at) and
    /// [`size`](Self::size). It is also theirs as with [`for_player`](Self::for_player).
    ///
    /// ```
    /// # use agentengine_ui::*;
    /// # fn hud(ui: &mut Ui, health: &[f64]) {
    /// for (at, health) in health.iter().enumerate() {
    ///     ui.in_view(at + 1, |ui| {
    ///         ui.anchor(Anchor::BottomLeft).width(180).progress("Health", *health);
    ///     });
    /// }
    /// # }
    /// ```
    ///
    /// A second one for the same player in the same frame, such as that of a menu beside that of a game, needs a name of
    /// its own before it: `ui.id("bag")`. A [`toast`](Self::toast) is for all, over the middle of the window.
    ///
    /// While the window is not divided, such as alone or in a scene that all see together, it is the whole window. `None`
    /// if it is divided, and this player has no part of it.
    pub fn in_view<R>(&mut self, number: usize, describe: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let scale = self.area.scale;
        let whole = Rect2 { position: Vec2::ZERO, size: Vec2::from(self.area.size) * f64::from(scale) };
        let of = |view: &&(u8, Rect2)| usize::from(view.0) == number;
        let part = match self.views.iter().find(of) {
            Some((_, part)) => *part,
            None if self.views.is_empty() => whole,
            None => return None,
        };
        let logical = |at: Vec2| Vec2::new(at.x / scale, at.y / scale);
        let view = Rect2 { position: logical(part.position), size: logical(part.size) };
        // The edge of the screen counts only where the view reaches it.
        let margin = self.theme.space.margin;
        let far = Vec2::from(self.area.size) - view.end();
        let within = [view.position.x, view.position.y, far.x, far.y];
        let pad = std::array::from_fn(|side| (self.area.inset[side] - margin - within[side].max(0.)).max(0.) + margin);
        let layout = Layout {
            place: Place::At(view),
            pad,
            gap: [self.theme.space.gap; 2],
            align: Some(Align::Start),
            ..Layout::default()
        };
        let next = std::mem::take(&mut self.next);
        let name = next.name.unwrap_or_else(|| self.scene.say(&format!("view-{number}")));
        Some(self.for_player(number, |ui| {
            let flags = is::NAMED | is::CONTAINER;
            let index = ui.push(Node { role: Role::Group, name, flags, layout, ..Node::default() });
            let result = describe(ui);
            ui.end(index);
            result
        }))
    }
    /// How the window is divided between players, in its pixels. Say it before each frame, and nothing if it is not.
    pub fn views(&mut self, views: &[(usize, Rect2)]) {
        self.views.clear();
        self.views.extend(views.iter().filter_map(|(number, part)| Some((u8::try_from(*number).ok()?, *part))));
    }
    /// Whose page is being described: the number of [`for_player`](Self::for_player), or 0 if anybody can use it, also
    /// because that player is not there.
    pub fn whose(&self) -> usize {
        self.seat.who.into()
    }
    /// Who is there, and what they hold: [`Device::Gamepad`], or [`Device::Keyboard`] with the mouse. Say it before each
    /// frame. Without it nobody has a place, and every page is for anybody.
    pub fn players(&mut self, here: &[(usize, Device)]) {
        let wanted = |who: u8| here.iter().find(|(number, _)| *number == usize::from(who)).map(|(_, device)| *device);
        for who in self.seats() {
            if who == 0 || wanted(who).is_some() {
                continue;
            }
            // Their pages are for anybody now, who goes on where they were. Nothing that they held comes up any more, and
            // what they have pressed already counts.
            self.let_all_go(who);
            self.sit(who);
            let gone = std::mem::take(&mut self.seat);
            let heirs = [(gone.back_id(), self.seat.back_id()), (gone.key_id(), self.seat.key_id())];
            for (from, to) in heirs {
                self.told.iter_mut().filter(|(id, _)| *id == from).for_each(|(id, _)| *id = to);
            }
            self.seat.who = who;
            self.sit(0);
            self.others.retain(|seat| seat.who != who);
            if gone.focus.is_some() {
                self.seat.history.extend(gone.history);
                self.seat.focus = None;
                self.seat.focus_visible |= gone.focus_visible;
            }
        }
        for (number, device) in here {
            let Some(who) = u8::try_from(*number).ok().filter(|who| *who > 0) else { continue };
            if self.present(*number) == 0 {
                // What they hold since then was in the hands of nobody in particular.
                let (history, sticks) = (self.seat.history.clone(), std::mem::take(&mut self.seat.sticks));
                let lent = sticks.map(|stick| stick != Vec2::ZERO);
                let pad = |source: &Source| if let Source::Pad(0, button) = source { Some(*button) } else { None };
                let came_with = self.owned.iter().filter_map(pad).collect();
                self.others.push(Seat { who, history, device: *device, sticks, lent, came_with, ..Seat::default() });
            }
            self.sit(who);
            self.holds(*device);
            self.sit(0);
        }
    }

    /// The seat of a player who is there, or that of anybody.
    pub(crate) fn present(&self, number: usize) -> u8 {
        let there = |who: u8| self.seat.who == who || self.others.iter().any(|seat| seat.who == who);
        u8::try_from(number).ok().filter(|who| there(*who)).unwrap_or(0)
    }
    /// Everything about pages is about this seat from now on.
    pub(crate) fn sit(&mut self, who: u8) {
        if self.seat.who != who
            && let Some(seat) = self.others.iter_mut().find(|seat| seat.who == who)
        {
            std::mem::swap(&mut self.seat, seat);
        }
    }
    pub(crate) fn seats(&self) -> Vec<u8> {
        std::iter::once(&self.seat).chain(&self.others).map(|seat| seat.who).collect()
    }
    pub(crate) fn all_seats(&self) -> impl Iterator<Item = &Seat> {
        std::iter::once(&self.seat).chain(&self.others)
    }
    /// The seat that has a widget.
    pub(crate) fn seat_of(&self, who: u8) -> &Seat {
        self.all_seats().find(|seat| seat.who == who).unwrap_or(&self.seat)
    }
    /// Do something for each seat.
    pub(crate) fn each_seat(&mut self, mut act: impl FnMut(&mut Self)) {
        if self.others.is_empty() {
            return act(self);
        }
        let now = self.seat.who;
        for who in self.seats() {
            self.sit(who);
            act(self);
        }
        self.sit(now);
    }

    /// The page that the mouse is used for when it is on nothing.
    pub(crate) fn home_of_pointer(&self) -> &Seat {
        let own = self.pointer_by > 0 && self.scene.nodes.iter().any(|node| node.who == self.pointer_by);
        self.seat_of(if own { self.pointer_by } else { 0 })
    }
    /// Whether the mouse can use a widget of this seat.
    pub(crate) fn is_for_pointer(&self, who: u8) -> bool {
        self.is_for_hand(self.pointer_by, who)
    }
    /// The same if it is this player who has it. If nobody has a place with it, it is for all pages.
    pub(crate) fn is_for_hand(&self, by: u8, who: u8) -> bool {
        by == 0 || who == 0 || who == by
    }

    /// Nothing that somebody has in the hands is held any more, because they are gone or are somebody else now.
    pub(crate) fn let_all_go(&mut self, by: u8) {
        let leaves = self.others.iter_mut().find(|seat| seat.who == by);
        let came_with = leaves.map(|seat| std::mem::take(&mut seat.came_with)).unwrap_or_default();
        let theirs = |source: Source| match source {
            Source::Pad(who, button) => who == by || who == 0 && came_with.contains(&button),
            _ => false,
        };
        self.owned.retain(|source| !theirs(*source));
        self.each_seat(|ui| {
            ui.seat.held = ui.seat.held.filter(|held| !theirs(held.source));
            ui.seat.press = ui.seat.press.filter(|press| !theirs(press.source));
            if ui.seat.who == by {
                ui.seat.sticks = [Vec2::ZERO; 2];
            }
        });
        self.each_seat(Self::sticks_rest);
    }

    /// Who it was when a button went down that comes up now: somebody without a place can have got one since.
    pub(crate) fn who_pressed(&mut self, by: u8, event: &Event) -> u8 {
        let Event::Pad { button, down } = event else { return by };
        let Some(seat) = self.others.iter_mut().find(|seat| seat.who == by) else { return by };
        let count = seat.came_with.len();
        seat.came_with.retain(|other| other != button);
        if !down && seat.came_with.len() < count { 0 } else { by }
    }
    /// Somebody without a place moves a stick, so it was not that of whoever has just come in.
    pub(crate) fn nobody_has_lent(&mut self, side: usize) {
        for seat in self.others.iter_mut().filter(|seat| seat.lent[side]) {
            (seat.lent[side], seat.sticks[side]) = (false, Vec2::ZERO);
        }
    }

    /// Where a stick is for these pages. One that lies on the table does not hold back the one in the hands.
    pub(crate) fn stick_for_page(&self, side: usize) -> Vec2 {
        let who = self.seat.who;
        let heard = self.all_seats().filter(|seat| if who == 0 { seat.who == 0 || !seat.own } else { seat.who == who });
        let far = |a: &Vec2, b: &Vec2| a.length().total_cmp(&b.length());
        heard.map(|seat| seat.sticks[side]).max_by(far).unwrap_or_default()
    }
    /// The sticks of these pages are in other hands. What is pushed already does not move anything.
    pub(crate) fn sticks_rest(&mut self) {
        let stick = self.stick_for_page(0);
        let dir = Dir::of_stick(stick, self.seat.stick.is_some());
        (self.seat.stick, self.seat.stick_at) = (dir, stick);
        self.seat.held = self.seat.held.filter(|held| held.source != Source::Stick || dir == Some(held.dir));
        let right = self.stick_for_page(1);
        self.seat.right_stick = if right.length() > 0.2 { right } else { Vec2::ZERO };
    }
    /// After a layout: who has a page of their own now.
    pub(crate) fn find_homes(&mut self) {
        let mut other = false;
        let push = Event::Stick(Vec2::new(1., 0.));
        for at in 0..self.others.len() {
            let seat = &self.others[at];
            let own = self.takes_in(seat, &push).is_some();
            other |= std::mem::replace(&mut self.others[at].own, own) != own;
        }
        if other {
            self.each_seat(Self::sticks_rest);
        }
    }
}
