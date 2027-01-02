//! Where the focus is and where it goes. A page or dialog in which something can be used always has one.
use crate::{
    input::{Device, Dir},
    node::{Node, Role, is},
    seats::Seat,
    ui::{Ask, Came, Cue, Press, Seek, Source, Told, Ui},
};
use agentengine_core::{Fault, Rect2, Result, Vec2};

/// So many seconds the focus waits for a widget that the program has asked for once.
const PATIENCE: f64 = 1.;

impl Ui {
    /// The topmost dialog or menu of a seat, or the page.
    pub(crate) fn scope_node(&self, seat: &Seat) -> usize {
        self.topmost_modal(|i| self.is_inside(seat, i)).unwrap_or(0)
    }
    pub(crate) fn scope_is_modal(&self, seat: &Seat) -> bool {
        self.topmost_modal(|i| self.is_inside(seat, i)).is_some()
    }
    fn topmost_modal(&self, is_it: impl Fn(usize) -> bool) -> Option<usize> {
        let layers = self.scene.layers.iter().rev().map(|i| *i as usize);
        layers.filter(|i| self.scene.nodes[*i].is(is::MODAL)).find(|i| is_it(*i))
    }
    /// Whether the pages of a seat go on in this dialog: it is theirs, or for anybody with something of theirs in it.
    fn is_inside(&self, seat: &Seat, modal: usize) -> bool {
        let who = self.scene.nodes[modal].who;
        who == seat.who || who == 0 && self.scene.below(modal).any(|i| self.scene.nodes[i].who == seat.who)
    }
    /// What is for anybody lies below a dialog of somebody, or the other way round. Two players do not stand in the way of
    /// each other.
    fn is_blocked(&self, seat: &Seat) -> bool {
        let counts = |i: usize| seat.who == 0 || [0, seat.who].contains(&self.scene.nodes[i].who);
        self.topmost_modal(counts).is_some_and(|i| !self.is_inside(seat, i))
    }
    pub(crate) fn scope_nodes(&self, seat: &Seat) -> impl Iterator<Item = usize> + '_ {
        let who = seat.who;
        let all = if self.scene.nodes.is_empty() { 0..0 } else { self.scene.below(self.scope_node(seat)) };
        all.filter(move |i| self.scene.nodes[*i].who == who)
    }
    pub(crate) fn is_in_scope(&self, seat: &Seat, i: usize) -> bool {
        self.scene.nodes[i].who == seat.who && self.scene.below(self.scope_node(seat)).contains(&i)
    }
    pub(crate) fn focusable(&self, seat: &Seat) -> impl Iterator<Item = usize> + '_ {
        self.scope_nodes(seat).filter(|i| self.scene.nodes[*i].takes_focus())
    }

    pub(crate) fn set_focus(&mut self, i: usize, visible: bool) {
        let node = &self.scene.nodes[i];
        if !node.takes_focus() {
            return;
        }
        let id = node.id;
        (self.seat.focus_rect, self.seat.focus_parent) = (node.rect(), self.own_id(node.parent as usize));
        (self.seat.focus_visible, self.seat.focus_known) = (visible, true);
        if self.seat.focus != Some(id) {
            if visible {
                self.cue(Cue::Focus);
            }
            self.seat.focused_since = self.now;
            self.seat.history.retain(|other| *other != id);
            self.seat.history.push(id);
            if self.seat.history.len() > 64 {
                self.seat.history.remove(0);
            }
            // Only one at a time listens for a key.
            self.seat.listens = None;
            // Nobody holds a button any more that they have left with the keys.
            self.seat.press =
                self.seat.press.filter(|press| press.id == id || matches!(press.source, Source::Button(_)));
        }
        self.seat.focus = Some(id);
        self.seat.reveal = visible;
    }

    /// `false` if the player cannot know where the focus is: then the first key or button only shows it.
    pub(crate) fn show_focus(&mut self) -> bool {
        let known = self.seat.focus_visible || self.seat.focus_known;
        if !self.seat.focus_visible {
            self.seat.focus_visible = true;
            self.seat.focus_known = true;
            self.seat.reveal = true;
            self.again = true;
        }
        known
    }

    /// After every layout: a new dialog gets the focus, a closed one gives it back, and a widget that is gone
    /// leaves it to the nearest or to the one before.
    pub(crate) fn settle_focus(&mut self) {
        self.seat.blocked = self.is_blocked(&self.seat);
        if self.seat.blocked {
            // What was held lies below it.
            (self.seat.press, self.seat.held) = (None, None);
            return;
        }
        let scope = self.scope_node(&self.seat);
        let id = self.own_id(scope);
        let mut fresh = false;
        if id != self.seat.scope {
            if let Some(at) = self.seat.returns.iter().position(|(open, _)| *open == id) {
                // Back in one that was there before.
                self.seat.focus = self.seat.returns[at].1;
                self.seat.returns.truncate(at);
            } else {
                self.seat.returns.push((self.seat.scope, self.seat.focus));
                self.seat.focus = None;
                fresh = true;
            }
            // What was near belongs to the other one, and what was held lies below it.
            self.seat.focus_parent = 0;
            let inside = |press: &Press| self.scene.find(press.id).is_some_and(|i| self.is_in_scope(&self.seat, i));
            self.seat.press = self.seat.press.filter(inside);
            self.seat.scope = id;
            self.seat.reveal = true;
            self.seat.focus_visible = self.seat.device != Device::Mouse;
        }
        let here = self.seat.focus.and_then(|focus| self.scene.find(focus));
        let inside = |i: &usize| self.is_in_scope(&self.seat, *i);
        if let Some(i) = here.filter(|i| inside(i) && self.scene.nodes[*i].takes_focus()) {
            let node = &self.scene.nodes[i];
            (self.seat.focus_rect, self.seat.focus_parent) = (node.rect(), self.own_id(node.parent as usize));
            return;
        }
        let near = self.scene.find(self.seat.focus_parent).filter(|_| self.seat.focus.is_some()).and_then(|parent| {
            let far =
                |i: &usize| (self.scene.nodes[*i].rect().get_center() - self.seat.focus_rect.get_center()).length();
            // Only what was there before: then one of several is gone. Otherwise this is another page.
            let stayed = |i: &usize| {
                let node = &self.scene.nodes[*i];
                inside(i) && node.takes_focus() && self.old.find(node.id).is_some()
            };
            self.scene.below(parent).filter(stayed).min_by(|a, b| far(a).total_cmp(&far(b)))
        });
        let first = || self.focusable(&self.seat).find(|i| self.scene.nodes[*i].is(is::FIRST));
        let before = || {
            let known = self.seat.history.iter().rev().filter_map(|id| self.scene.find(*id));
            known.into_iter().find(|i| inside(i) && self.scene.nodes[*i].takes_focus())
        };
        let chosen = || self.focusable(&self.seat).find(|i| self.scene.nodes[*i].is(is::SELECTED));
        // A menu starts at what is chosen in it, not at what was used last time.
        let next = if self.scene.nodes[scope].role == Role::Menu {
            first().or_else(chosen)
        } else if fresh {
            first().or_else(before)
        } else {
            near.or_else(before).or_else(first)
        };
        let Some(i) = next.or_else(|| self.focusable(&self.seat).next()) else {
            self.seat.focus = None;
            return;
        };
        let (cues, visible) = (self.ringing.len(), self.seat.device != Device::Mouse);
        self.set_focus(i, visible);
        self.ringing.truncate(cues); // The program changed the page, not the player.
        // Enter takes what a dialog proposes, also after the mouse has opened it.
        self.seat.focus_known = visible || self.scene.nodes[i].is(is::FIRST);
        self.seat.reveal = true;
    }

    /// Put the focus where the program wants it, as soon as that is there. `true` if the description has to run again.
    pub(crate) fn follow_ask(&mut self) -> bool {
        let Some(ask) = self.ask.take() else { return false };
        let i = match self.find_asked(&ask.path) {
            Ok(Some(i)) => i,
            // The list goes there first, or a dialog has to close.
            Ok(None) => {
                self.ask = Some(ask);
                return self.seek.is_some();
            }
            Err(fault) => {
                // Without a window a minute can lie between two frames, and nobody has had a chance to come.
                let late = self.now - ask.since > PATIENCE && self.frame > ask.first + 3;
                if !late || ask.frame + 1 >= self.frame {
                    self.ask = Some(Ask { fault: late.then_some(fault), ..ask });
                }
                return false;
            }
        };
        let outer = self.seat.who;
        self.sit(self.scene.nodes[i].who);
        let (cues, before) = (self.ringing.len(), self.seat.focus);
        self.set_focus(i, self.seat.device != Device::Mouse);
        self.ringing.truncate(cues); // The program has moved it, not the player.
        self.seat.reveal = true;
        // Whoever describes the page may want to know who has the focus.
        let other = self.seat.focus != before;
        self.sit(outer);
        other
    }

    /// `None` as long as it cannot take the focus.
    fn find_asked(&mut self, path: &str) -> Result<Option<usize>> {
        let (path, i) = match self.resolve(path)? {
            Ok(found) => found,
            Err(row) => {
                if self.seek.is_none() {
                    self.seek = Some(Seek { list: row.list, row: row.row, act: None, tries: 0 });
                }
                return Ok(None);
            }
        };
        let able = |i: &usize| self.scene.nodes[*i].takes_focus();
        let first = |i: &usize| self.scene.nodes[*i].is(is::FIRST);
        let inside = || self.scene.below(i).filter(able);
        let Some(i) = Some(i).filter(able).or_else(|| inside().find(first)).or_else(|| inside().next()) else {
            let cause =
                format!("`{path}` cannot have the focus: it is disabled, only shows something, or is part of a HUD");
            return Err(Fault::new(cause).fix("ask for a button, field or other control that can be used"));
        };
        let seat = self.seat_of(self.scene.nodes[i].who);
        Ok(Some(i).filter(|i| !seat.blocked && self.is_in_scope(seat, *i)))
    }

    /// Scroll so that the widget with the focus can be seen.
    pub(crate) fn reveal_focus(&mut self) {
        let Some(i) = self.seat.focus.and_then(|id| self.scene.find(id)) else { return };
        self.scroll_to(i, 0., false);
    }

    /// Move every scroll area around `i` so far that `i` is inside, and `room` pixels from its top
    /// on. `now` skips the animation.
    pub(crate) fn scroll_to(&mut self, i: usize, room: f32, now: bool) {
        let mut rect = self.scene.nodes[i].rect();
        rect.size.y = rect.size.y.max(room);
        let mut k = i;
        while k > 0 && !self.scene.nodes[k].is(is::LAYER) {
            k = self.scene.nodes[k].parent as usize;
            let node = &self.scene.nodes[k];
            if !(node.layout.scroll[0] || node.layout.scroll[1]) {
                continue;
            }
            let (id, view, offset, content) = (node.id, node.rect(), node.offset, node.content);
            let known = self.memory.get(&id).is_some_and(|m| m.seen > 0);
            let memory = self.memory.entry(id).or_default();
            for axis in 0..2 {
                // Some room beside it shows that there is more.
                let edge = 28_f32.min((view.size[axis] - rect.size[axis]).max(0.) * 0.5);
                let start = if axis == 0 && self.area.rtl {
                    view.end().x - rect.end().x
                } else {
                    rect.position[axis] - view.position[axis]
                } + offset[axis];
                let least = start + rect.size[axis] + edge - view.size[axis];
                let to = memory.target[axis]
                    .max(least)
                    .min(start - edge)
                    .clamp(0., (content[axis] - view.size[axis]).max(0.));
                memory.target[axis] = to;
                if now || !known {
                    memory.offset[axis] = to;
                }
            }
            let mut moved = Vec2::from(self.scene.nodes[k].offset) - Vec2::from(memory.offset);
            if self.area.rtl {
                moved.x = -moved.x;
            }
            self.scene.nodes[k].offset = memory.offset;
            rect.position += moved;
            rect = Rect2 { position: rect.position.clamp(view.position, view.end()), ..rect };
        }
    }

    /// Move the focus, or change the value of what has it.
    pub(crate) fn steer(&mut self, dir: Dir, repeat: bool) {
        let Some(i) = self.seat.focus.and_then(|id| self.scene.find(id)) else { return };
        if !self.show_focus() {
            return;
        }
        let node = &self.scene.nodes[i];
        let sideways = dir.axis() == 0;
        let by = if dir.forward() { 1 } else { -1 };
        if sideways && node.is(is::ADJUST) && self.seat.carry.is_none() {
            let reversed = self.area.rtl && node.role != Role::Canvas;
            return self.tell(node.id, Told::Adjust(if reversed { -by } else { by }));
        }
        if sideways && node.is(is::OPEN) && node.is(is::UNFOLDED) != (dir.forward() != self.area.rtl) {
            return self.tell(node.id, Told::Adjust(if self.area.rtl { -by } else { by }));
        }
        if node.role == Role::Radial {
            if self.seat.stick.is_some() {
                return; // The stick points at one.
            }
            return self.tell(node.id, Told::Adjust(if sideways { by } else { 2 * by }));
        }
        // Back the way it came leads to where it was, even if something else is as near.
        let id = node.id;
        let back = self.seat.came.filter(|came| came.at == id && came.back == dir);
        let back = back.and_then(|came| self.focusable(&self.seat).find(|i| self.scene.nodes[*i].id == came.from));
        let Some(next) = back.or_else(|| self.neighbour(&self.seat, i, dir, !repeat)) else {
            if !repeat {
                self.cue(Cue::Refuse);
            }
            return;
        };
        self.seat.came = Some(Came { from: id, at: self.own_id(next), back: dir.opposite() });
        self.set_focus(next, true);
        // The rows beside a row of a list are not there yet, and the area has to scroll first.
        self.again = true;
    }

    /// The next widget in a direction in space.
    pub(crate) fn neighbour(&self, seat: &Seat, from: usize, dir: Dir, wrap: bool) -> Option<usize> {
        let start = self.scene.nodes[from].rect();
        let home = self.scroll_around(from);
        // Inside of the same scroll area everything counts, elsewhere only what can be seen.
        let place = |i: usize| -> Option<Rect2> {
            let node = &self.scene.nodes[i];
            if home.is_some() && self.scroll_around(i) == home {
                Some(node.rect())
            } else {
                Some(node.visible()).filter(|r| r.has_area())
            }
        };
        let candidates = || self.focusable(seat).filter(|i| *i != from).filter_map(|i| Some((i, place(i)?)));
        let best = |list: &mut dyn Iterator<Item = (usize, Rect2)>| {
            list.filter_map(|(i, rect)| Some((i, distance(start, rect, dir)?)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };
        let own = home.and_then(|home| best(&mut candidates().filter(|(i, _)| self.scroll_around(*i) == Some(home))));
        if let Some(next) = own.or_else(|| best(&mut candidates())) {
            return Some(next);
        }
        if !wrap {
            return None;
        }
        // Around the edge, to the farthest that is still in the same row or column.
        let (axis, cross) = (dir.axis(), 1 - dir.axis());
        let far = |rect: &Rect2| if dir.forward() { rect.position[axis] } else { -rect.end()[axis] };
        let lined_up = |rect: &Rect2| {
            rect.position[cross] < start.end()[cross] - 1. && rect.end()[cross] > start.position[cross] + 1.
        };
        let list = candidates().filter(|(_, rect)| lined_up(rect));
        let edge = list.min_by(|a, b| {
            let near = |r: &Rect2| (r.get_center()[cross] - start.get_center()[cross]).abs();
            far(&a.1).total_cmp(&far(&b.1)).then(near(&a.1).total_cmp(&near(&b.1)))
        });
        edge.filter(|(_, rect)| {
            if dir.forward() {
                rect.position[axis] < start.position[axis]
            } else {
                rect.end()[axis] > start.end()[axis]
            }
        })
        .map(|(i, _)| i)
    }

    /// The scroll area around a node, but not beyond its layer.
    fn scroll_around(&self, mut i: usize) -> Option<usize> {
        while i > 0 && !self.scene.nodes[i].is(is::LAYER) {
            i = self.scene.nodes[i].parent as usize;
            let layout = &self.scene.nodes[i].layout;
            if layout.scroll[0] || layout.scroll[1] {
                return Some(i);
            }
        }
        None
    }

    /// In the order of the description, around the end.
    pub(crate) fn tab(&mut self, forward: bool) {
        let list: Vec<usize> = self.focusable(&self.seat).collect();
        let Some(at) = list.iter().position(|i| Some(self.scene.nodes[*i].id) == self.seat.focus) else { return };
        if !self.show_focus() {
            return;
        }
        let next = if forward { (at + 1) % list.len() } else { (at + list.len() - 1) % list.len() };
        self.set_focus(list[next], true);
        self.again = true;
    }

    /// The list around the focus with its rows, and the row of the focus.
    fn list_row(&self) -> Option<(&Node, u64)> {
        let i = self.scene.find(self.seat.focus?)?;
        let row = self.scene.around(i, is::ROW)?;
        let list = &self.scene.nodes[self.scene.nodes[row].parent as usize];
        Some((list, self.scene.nodes[row].number))
    }

    pub(crate) fn page(&mut self, down: bool) {
        self.use_keys();
        if let Some((list, row)) = self.list_row() {
            let (id, rows) = (list.id, list.number);
            let page = ((list.size[1] / list.layout.gap[1].max(1.)) as u64).max(1);
            let to = if down { (row + page).min(rows.saturating_sub(1)) } else { row.saturating_sub(page) };
            self.seek = Some(Seek { list: id, row: to, act: None, tries: 0 });
            self.again = true;
            return;
        }
        let Some(i) = self.seat.focus.and_then(|id| self.scene.find(id)).and_then(|i| self.scroll_around(i)) else {
            return;
        };
        let node = &self.scene.nodes[i];
        let (id, most, by) = (node.id, node.content[1] - node.size[1], node.size[1] * 0.85);
        let target = &mut self.recall(id).target[1];
        *target = (*target + if down { by } else { -by }).clamp(0., most.max(0.));
    }

    /// The first or last row of a list.
    pub(crate) fn far_row(&mut self, last: bool) {
        self.use_keys();
        if let Some((list, _)) = self.list_row() {
            let row = if last { list.number.saturating_sub(1) } else { 0 };
            self.seek = Some(Seek { list: list.id, row, act: None, tries: 0 });
            self.again = true;
        }
    }
    fn use_keys(&mut self) {
        self.seat.device = Device::Keyboard;
        self.seat.focus_visible = true;
    }

    /// The row that was looked for is there now. `true` if the description has to run again.
    pub(crate) fn finish_seek(&mut self) -> bool {
        let Some(mut seek) = self.seek.take() else { return false };
        let row = self.scene.find(seek.list).and_then(|list| {
            self.scene.below(list).find(|i| {
                let node = &self.scene.nodes[*i];
                node.is(is::ROW) && node.number == seek.row && self.own_id(node.parent as usize) == seek.list
            })
        });
        let Some(row) = row else {
            // A list that has just shrunk or gone.
            seek.tries += 1;
            if seek.tries < 3 {
                self.seek = Some(seek);
                return true;
            }
            return false;
        };
        self.scroll_to(row, 0., true);
        if let Some((by, path, act)) = seek.act {
            self.rearrange();
            // The program sees it in its next pass.
            self.again = true;
            self.act_in_turn(by, &path, act);
            return true;
        }
        // What the program has asked for goes to the right widget of the row afterwards.
        if self.ask.is_none()
            && let Some(i) = self.scene.below(row).find(|i| self.scene.nodes[*i].takes_focus())
        {
            let outer = self.seat.who;
            self.sit(self.scene.nodes[i].who);
            self.set_focus(i, true);
            self.sit(outer);
        }
        true
    }
}

/// How far `to` is in a direction. What is only beside it does not count.
pub(crate) fn distance(from: Rect2, to: Rect2, dir: Dir) -> Option<f32> {
    let (axis, cross) = (dir.axis(), 1 - dir.axis());
    let (a, b) = (from.get_center(), to.get_center());
    let ahead = if dir.forward() { b[axis] - a[axis] } else { a[axis] - b[axis] };
    // Things that overlap in this direction are neighbours to the side.
    let overlap = from.end()[axis].min(to.end()[axis]) - from.position[axis].max(to.position[axis]);
    if ahead <= 0.5 || overlap > from.size[axis].min(to.size[axis]) * 0.5 {
        return None;
    }
    let gap = if dir.forward() { to.position[axis] - from.end()[axis] } else { from.position[axis] - to.end()[axis] };
    let beside = (from.position[cross] - to.end()[cross]).max(to.position[cross] - from.end()[cross]).max(0.);
    // From something wide the first of those below it is as good as the middle one.
    let spans = from.position[cross] <= to.position[cross] + 1. && from.end()[cross] >= to.end()[cross] - 1.;
    let off = if spans { 0. } else { (b[cross] - a[cross]).abs() };
    // Straight ahead wins over near but to the side.
    Some(gap.max(0.) + beside * 3. + off * 0.15 + if beside > 0. { 40. } else { 0. })
}
