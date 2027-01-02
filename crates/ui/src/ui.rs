//! The frame: describe, lay out, look at what the input meant, and draw.
use crate::{
    edit::{Edit, Op},
    icon::Icon,
    input::{Binding, Button, Device, Dir, Event, Key, Pad},
    layout::{Area, Solver},
    node::*,
    route::BAR,
    seats::Seat,
    text::{Faces, Map, Measure, hash, slug},
    theme::{Theme, Tone},
    widgets::covers,
};
use agentengine_canvas::{Canvas, Fonts, Image};
use agentengine_core::{Color, Fault, Rect2, Result, Transform2D, Vec2};
use agentengine_reflect::{Reflect, Value};
use std::{any::Any, collections::VecDeque, ops::Range};

/// The window of one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// Pixels of the window.
    pub size: Vec2,
    /// Seconds on a clock of the program. Animations, repeats and double clicks follow it.
    pub time: f64,
    /// Pixels of the window for one of the interface. `None` keeps the interface as large on every
    /// window as it is on one of 1280 by 720, but never makes it smaller.
    pub scale: Option<f32>,
    /// What a notch or a television hides, in pixels of the window: left, top, right, bottom.
    pub safe: [f32; 4],
}
impl Screen {
    pub fn new(width: u32, height: u32, time: f64) -> Self {
        Self { size: Vec2::new(width as f32, height as f32), time, scale: None, safe: [0.; 4] }
    }
    pub fn scale(&self) -> f32 {
        self.scale.unwrap_or_else(|| (self.size.x / 1280.).min(self.size.y / 720.).max(1.)).clamp(0.1, 16.)
    }
}

/// Something to hear. The program plays a sound for it, or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub enum Cue {
    /// The focus moved.
    Focus,
    Click,
    /// A value changed.
    Change,
    Open,
    Close,
    /// It was disabled, or there was nothing to go to.
    Refuse,
}

/// The shape that the pointer should have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    Text,
    Grab,
}

/// What input meant for one widget. The widget takes it when it is described again.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Told {
    /// How many times in a row.
    Click(u8),
    /// The right button, X on a gamepad or a long press: whoever has a menu opens it.
    Menu,
    Long,
    /// Steps to the right.
    Adjust(i32),
    /// Where on the track the pointer is, from 0 to 1.
    Slide(f32),
    /// Where on a drawing the pointer is, in parts of its size. It can be outside.
    Place([f32; 2]),
    Edit(Op),
    Submit,
    Set(Value),
    /// Something with this number was dropped here.
    Drop(u64),
    Bind(Binding),
    Close,
    Key(Key),
    Sector(u32),
}
impl Told {
    /// The program may show something else afterwards, so later input has to wait for it.
    fn turns(&self) -> bool {
        !matches!(self, Self::Slide(_) | Self::Place(_) | Self::Edit(_))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Queued {
    /// Of this player.
    Event(u8, Event),
    /// On the pages of this seat.
    Repeat(u8, Dir),
    /// From an agent, for this widget.
    Told(u64, Told),
    /// The same, if it has to look where the widget is by then.
    Act(usize, String, crate::Act),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Button(Button),
    Key(Key),
    /// That of this player.
    Pad(u8, Pad),
    Stick,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Grab {
    Widget,
    Slide,
    Text,
    /// The bar of a scroll area, held this far from its start.
    Bar(usize, f32),
}

/// What is held down on a widget.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Press {
    pub id: u64,
    pub source: Source,
    pub grab: Grab,
    pub from: Vec2,
    pub since: f64,
    /// It has already counted, so letting go does nothing.
    pub spent: bool,
}

/// What is dragged, with the pointer or by moving the focus.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Carry {
    pub id: u64,
    pub number: u64,
    pub pointer: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Held {
    pub dir: Dir,
    pub source: Source,
    pub next: f64,
}

/// A small menu that is open.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Popup {
    pub owner: u64,
    pub at: Option<Vec2>,
}

#[derive(Clone, Debug)]
pub(crate) struct Toast {
    pub text: String,
    pub tone: Tone,
    pub icon: Option<Icon>,
    pub since: f64,
}

/// The last step of the focus.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Came {
    pub from: u64,
    pub at: u64,
    pub back: Dir,
}

/// A row that has to be described before something can happen to it.
#[derive(Clone, Debug)]
pub(crate) struct Seek {
    pub list: u64,
    pub row: u64,
    /// By this player.
    pub act: Option<(usize, String, crate::Act)>,
    pub tries: u8,
}

/// The program wants the focus on a widget that may not be there yet.
#[derive(Clone, Debug)]
pub(crate) struct Ask {
    pub path: String,
    pub since: f64,
    /// The frame in which it asked first.
    pub first: u64,
    /// The last frame in which the program asked for it.
    pub frame: u64,
    /// Why it did not work out so far.
    pub fault: Option<Fault>,
}

/// What is kept of a widget from frame to frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct Memory {
    pub seen: u64,
    pub hover: f32,
    pub press: f32,
    pub focus: f32,
    /// A value on its way to the present one.
    pub value: f32,
    pub enter: f32,
    pub offset: [f32; 2],
    pub target: [f32; 2],
    /// The frame in which a scroll area got its bar, 0 without one.
    pub bar: u64,
    pub open: Option<bool>,
    pub edit: Option<Box<Edit>>,
}

#[derive(Default)]
pub(crate) struct Scene {
    pub nodes: Vec<Node>,
    pub text: String,
    pub runs: Vec<Piece>,
    pub options: Vec<Range<u32>>,
    pub images: Vec<Image>,
    pub pictures: Vec<Canvas>,
    /// Nodes from the bottom to the top.
    pub order: Vec<u32>,
    /// Nodes that start a layer, from the bottom to the top.
    pub layers: Vec<u32>,
    pub index: Map<u32>,
    /// See [`Ui::lengthen`].
    pub longer: bool,
}
impl Scene {
    fn clear(&mut self) {
        self.nodes.clear();
        self.text.clear();
        self.runs.clear();
        self.options.clear();
        self.images.clear();
        self.pictures.clear();
        self.order.clear();
        self.layers.clear();
        self.index.clear();
    }
    pub fn say(&mut self, text: &str) -> Range<u32> {
        let start = self.text.len() as u32;
        self.text.push_str(text);
        let letters = text.chars().filter(|c| c.is_alphabetic()).count();
        if self.longer && letters > 2 {
            // Twice as wide as a letter, and no part of a name.
            (0..letters.div_ceil(6)).for_each(|_| self.text.push('—'));
        }
        start..self.text.len() as u32
    }
    pub fn read(&self, range: &Range<u32>) -> &str {
        &self.text[range.start as usize..range.end as usize]
    }
    pub fn find(&self, id: u64) -> Option<usize> {
        self.index.get(&id).map(|i| *i as usize)
    }
    /// The nodes under `i`, with itself.
    pub fn below(&self, i: usize) -> Range<usize> {
        i..self.nodes[i].end as usize
    }
    /// The nearest node around `i`, or itself, with this flag.
    pub fn around(&self, mut i: usize, flag: u32) -> Option<usize> {
        loop {
            if self.nodes[i].is(flag) {
                return Some(i);
            }
            if i == 0 {
                return None;
            }
            i = self.nodes[i].parent as usize;
        }
    }

    /// The order in which the nodes are painted: the page, then every layer. `opened` are the layers of the last
    /// picture: what is new lies above them, wherever the program describes it.
    fn arrange(&mut self, opened: &mut Vec<u64>) {
        for (i, node) in self.nodes.iter().enumerate() {
            self.index.insert(node.id, i as u32);
            if node.is(is::LAYER) {
                self.layers.push(i as u32);
            }
        }
        // Messages stay above dialogs, and a tooltip above everything.
        let rank = |i: &u32| {
            let node = &self.nodes[*i as usize];
            let kind = match node.role {
                Role::Tooltip => 2,
                Role::Toast => 1,
                _ => 0,
            };
            (kind, opened.iter().position(|id| *id == node.id).unwrap_or(usize::MAX))
        };
        let mut layers = std::mem::take(&mut self.layers);
        layers.sort_by_key(rank);
        opened.clear();
        opened.extend(layers.iter().map(|i| self.nodes[*i as usize].id));
        self.layers = layers;
        for k in 0..=self.layers.len() {
            let start = if k == 0 { 0 } else { self.layers[k - 1] as usize };
            let Some(first) = self.nodes.get(start) else { return };
            let end = first.end as usize;
            let mut i = start;
            while i < end {
                if i != start && self.nodes[i].is(is::LAYER) {
                    i = self.nodes[i].end as usize;
                    continue;
                }
                self.order.push(i as u32);
                i += 1;
            }
        }
    }
}

/// What the next widget gets, from the methods that are called before it.
#[derive(Clone, Default)]
pub(crate) struct Next {
    pub name: Option<Range<u32>>,
    pub size: [Option<Length>; 2],
    pub min: [Option<f32>; 2],
    pub max: [Option<f32>; 2],
    pub pad: Option<[f32; 4]>,
    pub gap: Option<[f32; 2]>,
    pub align: Option<Align>,
    pub align_self: Option<Align>,
    pub justify: Option<Justify>,
    pub anchor: Option<Anchor>,
    pub offset: Vec2,
    pub wrap: bool,
    pub tone: Tone,
    pub text_size: Option<f32>,
    pub text_align: Option<Align>,
    pub heading: Option<bool>,
    pub strong: Option<bool>,
    pub icon: Option<Icon>,
    pub skin: Option<Skin>,
    pub background: Option<Color>,
    pub radius: Option<f32>,
    pub flags: u32,
    pub open: Option<bool>,
    pub hold: f32,
    pub step: Option<f64>,
    pub mark: Option<f64>,
    pub row_height: Option<f32>,
    pub tip: Range<u32>,
    pub hint: Range<u32>,
    pub unit: Range<u32>,
    pub number: Option<u64>,
    pub letters: Option<f32>,
}

struct Open {
    node: u32,
    /// Children without a name so far.
    count: u64,
}

/// An interface: its state, and what describes it. See the [crate](crate) for an example.
pub struct Ui {
    pub(crate) theme: Theme,
    /// The image of its pictures, if it has one.
    pub(crate) sheet: Option<Image>,
    pub(crate) faces: Faces,
    /// The picture that the player sees, or the one that is being described.
    pub(crate) scene: Scene,
    /// The one before.
    pub(crate) old: Scene,
    pub(crate) measure: Measure,
    solver: Solver,
    pub(crate) memory: Map<Memory>,
    stack: Vec<Open>,
    pub(crate) next: Next,
    taken: Map<u32>,

    pub(crate) told: Vec<(u64, Told)>,
    pub(crate) queue: VecDeque<Queued>,
    /// Input that must not go on before the description has run again.
    pub(crate) again: bool,
    pub(crate) owned: Vec<Source>,
    /// The pages that are being described or used.
    pub(crate) seat: Seat,
    /// Those of everybody else who is there.
    pub(crate) others: Vec<Seat>,
    /// In logical pixels.
    pub(crate) pointer: Option<Vec2>,
    /// Who moved it.
    pub(crate) pointer_by: u8,
    /// Layers from the bottom to the top.
    opened: Vec<u64>,
    pub(crate) hovered: Option<u64>,
    pub(crate) hovered_since: f64,
    /// The space bar was used as a button, and its text is still to come.
    pub(crate) space_used: bool,
    pub(crate) last_click: Option<(u64, f64, Vec2, u8)>,
    longer: bool,
    mirror: bool,
    /// The dialog that is being described shall close.
    pub(crate) closes: bool,
    pub(crate) seek: Option<Seek>,
    /// The container that shall be seen, and how much from its top on.
    pub(crate) shown: Option<(u64, f32)>,
    pub(crate) ask: Option<Ask>,
    /// What the program has asked the focus for in this frame, and in the one before.
    pub(crate) asked: [Vec<String>; 2],

    pub(crate) screen: Screen,
    pub(crate) area: Area,
    /// The parts of the window that belong to one player each, in its pixels.
    pub(crate) views: Vec<(u8, Rect2)>,
    pub(crate) now: f64,
    pub(crate) step: f32,
    still: bool,
    pub(crate) frame: u64,
    pub(crate) toasts: Vec<Toast>,
    pub(crate) clipboard: Option<String>,
    /// Since the last frame has ended: input comes between two of them.
    pub(crate) ringing: Vec<Cue>,
    /// Those of the last frame, and of the input before it.
    cues: Vec<Cue>,
    pub(crate) refused: Vec<Fault>,
    /// The ground under each node, from the last picture, over black and over white.
    pub(crate) ground: Vec<[Color; 2]>,
    /// The colour of the text in each node.
    pub(crate) inks: Vec<Color>,
    /// Kept only for its memory.
    pub(crate) order: Vec<u32>,
    /// Texts that were cut, with the width they need.
    pub(crate) cuts: Vec<(u32, f32)>,
    lent: Option<Box<dyn Any>>,
}

/// How often one frame may describe the interface, if input keeps changing it.
const PASSES: usize = 12;

/// Its parts are named in pixels, so nobody has to know its size.
fn sheet_of(theme: &Theme) -> Option<Image> {
    (!theme.pictures.image.is_empty()).then(|| Image::new(theme.pictures.image.as_str(), 1, 1))
}

impl Ui {
    /// `faces` are fonts of the `Fonts` that every frame gets. [`Faces::bundled`] gives good ones.
    pub fn new(faces: Faces) -> Self {
        Self::with_theme(faces, Theme::default())
    }
    pub fn with_theme(faces: Faces, theme: Theme) -> Self {
        Self {
            sheet: sheet_of(&theme),
            theme,
            faces,
            scene: Scene::default(),
            old: Scene::default(),
            measure: Measure::default(),
            solver: Solver::default(),
            memory: Map::default(),
            stack: Vec::new(),
            next: Next::default(),
            taken: Map::default(),
            told: Vec::new(),
            queue: VecDeque::new(),
            again: false,
            owned: Vec::new(),
            seat: Seat::default(),
            others: Vec::new(),
            pointer: None,
            pointer_by: 0,
            opened: Vec::new(),
            hovered: None,
            hovered_since: 0.,
            space_used: false,
            last_click: None,
            longer: false,
            mirror: true,
            closes: false,
            seek: None,
            shown: None,
            ask: None,
            asked: Default::default(),
            screen: Screen::new(1280, 720, 0.),
            area: Area { size: [1280., 720.], inset: [0.; 4], scale: 1., rtl: false },
            views: Vec::new(),
            now: 0.,
            step: 0.,
            still: false,
            frame: 0,
            toasts: Vec::new(),
            clipboard: None,
            ringing: Vec::new(),
            cues: Vec::new(),
            refused: Vec::new(),
            ground: Vec::new(),
            inks: Vec::new(),
            order: Vec::new(),
            cuts: Vec::new(),
            lent: None,
        }
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }
    /// Another look from the next frame on.
    pub fn set_theme(&mut self, theme: Theme) {
        if theme.pictures.image != self.theme.pictures.image {
            self.sheet = sheet_of(&theme);
        }
        self.theme = theme;
    }

    /// Describe, lay out and draw one frame. `describe` runs once more in a frame in which a widget was used,
    /// so that the picture already shows what came of it. A click is told only once.
    ///
    /// The widgets are added to `canvas` in logical pixels: tessellate it with [`view`](Self::view).
    pub fn frame(
        &mut self,
        screen: &Screen,
        fonts: &mut Fonts,
        canvas: &mut Canvas,
        mut describe: impl FnMut(&mut Ui),
    ) -> Result<()> {
        self.start(screen, fonts.rtl() && self.mirror);
        self.measure.trim(fonts);
        let mut looked = false;
        for pass in 1.. {
            let told = !self.told.is_empty() || self.again;
            self.begin_pass();
            describe(self);
            let more = self.end_pass(fonts)?;
            // A click on a widget that is gone.
            self.told.clear();
            self.again = false;
            if pass >= PASSES {
                break;
            }
            self.go_on();
            // The program hears in this frame what the pointer is over now. Once, because a page that changes under the
            // pointer could go on for ever.
            let other = !looked && self.look_under_pointer();
            looked |= other;
            if self.told.is_empty() && !self.again && !told && !more && !other {
                break;
            }
        }
        self.paint(fonts, canvas)?;
        self.finish();
        Ok(())
    }

    fn start(&mut self, screen: &Screen, rtl: bool) {
        let time = if screen.time.is_finite() { screen.time } else { self.now };
        self.step = if self.frame == 0 { 0. } else { (time - self.now).clamp(0., 1e6) as f32 };
        if std::mem::take(&mut self.still) {
            self.step = 1e6;
        }
        self.now = time;
        self.frame += 1;
        self.screen = screen.clone();
        let scale = screen.scale();
        // It stays at its pixel of the window when that gets another size.
        self.pointer = self.pointer.map(|at| at * f64::from(self.area.scale / scale));
        let margin = self.theme.space.margin;
        self.area = Area {
            size: [screen.size.x / scale, screen.size.y / scale],
            inset: screen.safe.map(|edge| edge / scale + margin),
            scale,
            rtl,
        };
        self.asked.swap(0, 1);
        self.asked[0].clear();
        self.pass_time();
    }

    fn begin_pass(&mut self) {
        std::mem::swap(&mut self.scene, &mut self.old);
        self.scene.clear();
        self.scene.longer = self.longer;
        self.stack.clear();
        self.taken.clear();
        self.next = Next::default();
        self.each_seat(|ui| {
            ui.seat.asks_back = false;
            ui.seat.asks_keys.clear();
        });
        let layout = Layout {
            pad: self.area.inset,
            gap: [self.theme.space.gap; 2],
            align: Some(Align::Start),
            ..Layout::default()
        };
        self.scene.nodes.push(Node { id: 1, end: 1, flags: is::CONTAINER, layout, ..Node::default() });
        self.stack.push(Open { node: 0, count: 0 });
    }

    /// `true` if the description has to run again, because it could not know what the layout found.
    fn end_pass(&mut self, fonts: &mut Fonts) -> Result<bool> {
        self.area.rtl = fonts.rtl() && self.mirror;
        self.describe_toasts();
        self.each_seat(Self::describe_tip);
        // A container that a panic or an early return left open would be a bug of this crate.
        while let Some(open) = self.stack.pop() {
            self.scene.nodes[open.node as usize].end = self.scene.nodes.len() as u32;
        }
        self.lay_out(fonts)?;
        self.scene.arrange(&mut self.opened);
        let more = self.lists_need_more() | self.bars_change();
        self.each_seat(Self::settle_focus);
        self.find_homes();
        let more = self.follow_ask() || more;
        self.each_seat(|ui| {
            if std::mem::take(&mut ui.seat.reveal) {
                ui.reveal_focus();
            }
        });
        if let Some((id, room)) = self.shown.take()
            && let Some(i) = self.scene.find(id)
        {
            self.scroll_to(i, room, true);
        }
        self.rearrange();
        let more = self.finish_seek() || more;
        self.keep_offsets();
        Ok(more)
    }

    /// A scroll area has room for its bar only while it needs one. `true` if that has just changed.
    fn bars_change(&mut self) -> bool {
        let mut changed = false;
        for node in self.scene.nodes.iter().filter(|node| node.layout.scroll[1]) {
            let memory = self.memory.entry(node.id).or_default();
            let needed = node.content[1] > node.size[1] + 0.5;
            // The room for the bar can be what makes the content too high. Then the bar stays.
            if needed != (memory.bar > 0) && (needed || memory.bar != self.frame) {
                memory.bar = if needed { self.frame } else { 0 };
                changed = true;
            }
        }
        changed
    }
    /// What a scroll area leaves free at the right.
    pub(crate) fn bar_room(&self, id: u64) -> f32 {
        if self.memory.get(&id).is_some_and(|memory| memory.bar > 0) { BAR + 2. } else { 0. }
    }

    /// The layout has kept the offsets inside of the content.
    fn keep_offsets(&mut self) {
        for node in &self.scene.nodes {
            if node.layout.scroll[0] || node.layout.scroll[1] {
                let memory = self.memory.entry(node.id).or_default();
                memory.offset = node.offset;
                memory.seen = self.frame;
                for axis in 0..2 {
                    memory.target[axis] = memory.target[axis].clamp(0., (node.content[axis] - node.size[axis]).max(0.));
                }
            }
        }
    }

    fn lay_out(&mut self, fonts: &mut Fonts) -> Result<()> {
        let Self { scene, measure, solver, area, theme, .. } = self;
        let mut fault = None;
        for i in 0..scene.nodes.len() {
            let node = &scene.nodes[i];
            let text = |range: &Range<u32>| &scene.text[range.start as usize..range.end as usize];
            let own = match &node.look {
                Look::Line(range, ink) => {
                    let width =
                        measure.width(fonts, ink.font, ink.size, text(range))? + f32::from(u8::from(ink.strong));
                    // It can be cut, but not to nothing. The name of a setting stays longer than its control is wide.
                    let named = node.is(is::PART) && scene.nodes[node.parent as usize].is(is::ACTIVE);
                    let least = ink.size as f32 * if named { 12. } else { 1.5 };
                    Some(([width, measure.height(fonts, ink.font, ink.size)?], width.min(least)))
                }
                Look::Paragraph(range, ink) => {
                    let width = text(range).lines().try_fold(0., |most: f32, line| {
                        Ok::<_, Fault>(most.max(measure.width(fonts, ink.font, ink.size, line)?))
                    })?;
                    Some(([width, 0.], width.min(ink.size as f32 * 6.)))
                }
                Look::Rich(range, ..) => {
                    let runs = &scene.runs[range.start as usize..range.end as usize];
                    let [width, _] =
                        flow_runs(measure, fonts, &scene.text, runs, f32::INFINITY, 1., Align::Start, &mut |_| ())?;
                    Some(([width, 0.], width.min(80.)))
                }
                _ => None,
            };
            if let Some((own, least)) = own {
                scene.nodes[i].own = own;
                scene.nodes[i].own_least = least;
            }
        }
        let (text, runs, images) = (&scene.text, &scene.runs, &scene.images);
        solver.solve(&mut scene.nodes, *area, |_, node, width| {
            let result = match &node.look {
                Look::Paragraph(range, ink) => {
                    let text = &text[range.start as usize..range.end as usize];
                    measure.lines(fonts, ink.font, ink.size, text, width.max(2.)).and_then(|lines| {
                        let height = measure.height(fonts, ink.font, ink.size)?;
                        Ok(height * (1. + (lines.len() as f32 - 1.).max(0.) * theme.text.line_height))
                    })
                }
                Look::Rich(range, align, _) => {
                    let runs = &runs[range.start as usize..range.end as usize];
                    flow_runs(measure, fonts, text, runs, width, theme.text.line_height, *align, &mut |_| ())
                        .map(|size| size[1])
                }
                Look::Image(image, _) => {
                    let size = images[*image as usize].size;
                    let free = node.layout.size[1] == Length::Auto && size[0] > 0;
                    return free.then(|| width * size[1] as f32 / size[0] as f32);
                }
                _ => return None,
            };
            result.map_err(|e| fault = Some(e)).ok()
        });
        fault.map_or(Ok(()), Err)
    }

    /// Input that waited for the description.
    fn go_on(&mut self) {
        while !self.turning() {
            match self.queue.pop_front() {
                Some(Queued::Event(by, event)) => {
                    self.route(by, &event);
                    // What somebody began who has gone since never comes up.
                    if self.present(by.into()) != by {
                        self.let_all_go(by);
                    }
                }
                Some(Queued::Repeat(who, dir)) if self.present(who.into()) == who => {
                    self.sit(who);
                    self.steer(dir, true);
                    self.sit(0);
                }
                Some(Queued::Repeat(..)) => {}
                Some(Queued::Told(id, told)) => self.tell(id, told),
                Some(Queued::Act(by, path, act)) => self.act_in_turn(by, &path, act),
                None => break,
            }
        }
    }
    /// Whether something happened that the program has to see first.
    pub(crate) fn turning(&self) -> bool {
        self.again || self.seek.is_some() || self.told.iter().any(|(_, told)| told.turns())
    }
    pub(crate) fn tell(&mut self, id: u64, told: Told) {
        match told {
            Told::Click(_) | Told::Submit | Told::Sector(_) | Told::Drop(_) => self.cue(Cue::Click),
            Told::Adjust(_) => self.cue(Cue::Change),
            Told::Close => self.cue(Cue::Close),
            _ => {}
        }
        // Only the last place of the pointer counts.
        let moves = |told: &Told| matches!(told, Told::Slide(_) | Told::Place(_));
        if moves(&told)
            && let Some((last, before)) = self.told.last_mut()
            && *last == id
            && moves(before)
        {
            *before = told;
            return;
        }
        self.told.push((id, told));
    }
    pub(crate) fn cue(&mut self, cue: Cue) {
        if !self.ringing.contains(&cue) {
            self.ringing.push(cue);
        }
    }

    fn finish(&mut self) {
        self.cues = std::mem::take(&mut self.ringing);
        let (frame, now, stay) = (self.frame, self.now, f64::from(self.theme.motion.toast));
        self.toasts.retain(|toast| now - toast.since < stay);
        // Where a page was scrolled is kept while other pages are open, but not without end.
        if self.memory.len() > 4096 {
            self.memory.retain(|_, memory| memory.seen + 600 > frame);
        }
        let gone = |id: u64| self.scene.find(id).is_none();
        // A row that is scrolled away can still be carried, but not on a page where it can go nowhere.
        let nowhere = !self.scene.nodes.iter().any(|node| node.is(is::DROP));
        for seat in std::iter::once(&mut self.seat).chain(&mut self.others) {
            seat.popup = seat.popup.filter(|popup| !gone(popup.owner));
            seat.carry = seat.carry.filter(|carry| !(nowhere && gone(carry.id)));
            seat.listens = seat.listens.filter(|id| !gone(*id));
        }
    }

    // For widgets that somebody else writes.

    /// Lend something of the program to widgets that are not in this crate, such as the keys of the player, so that
    /// whoever describes the page need not hand it through. There is one place for it.
    pub fn lend(&mut self, what: impl Any) {
        self.lent = Some(Box::new(what));
    }
    /// Take it back, or give it to a widget that lends it again. `None` if there is nothing of this type.
    pub fn take_lent<T: Any>(&mut self) -> Option<T> {
        let lent = self.lent.take()?.downcast::<T>();
        lent.map(|lent| *lent).map_err(|other| self.lent = Some(other)).ok()
    }
    pub fn lent<T: Any>(&self) -> Option<&T> {
        self.lent.as_ref()?.downcast_ref()
    }

    // What the program asks after a frame.

    /// A [`binding`](Self::binding) waits for the next key. Tell it the key by its place and not by what is written on
    /// it, or an action would be somewhere else in another layout.
    pub fn waits_for_key(&self) -> bool {
        self.all_seats().any(|seat| seat.listens.is_some())
    }

    /// From logical pixels to those of the window.
    pub fn view(&self) -> Transform2D {
        let scale = self.area.scale;
        Transform2D { x: Vec2::new(scale, 0.), y: Vec2::new(0., scale), origin: Vec2::ZERO }
    }
    /// Size of the window in logical pixels, or of the view that is being [described](Self::in_view).
    pub fn size(&self) -> Vec2 {
        self.room().size
    }
    /// The time of this frame.
    pub fn time(&self) -> f64 {
        self.now
    }
    /// What the player used last: whoever has the page that is being described.
    pub fn device(&self) -> Device {
        self.seat.device
    }
    /// Where the pointer is, in the units of the interface. `None` until it has moved, and while it is outside: of the
    /// window, or of the view that is being [described](Self::in_view).
    pub fn pointer(&self) -> Option<Vec2> {
        let room = self.room();
        self.pointer.filter(|at| self.home() == 0 || room.has_point(*at)).map(|at| at - room.position)
    }
    /// Whether something of the interface lies under the pointer, so that the game behind it is not meant.
    pub fn is_under_pointer(&self) -> bool {
        self.pointer.is_some_and(|at| self.hit(at).is_some())
    }
    /// Where the text cursor is, in pixels of the window, while text is edited. The window needs it for
    /// input methods.
    pub fn caret(&self) -> Option<Rect2> {
        let writes = |seat: &Seat| {
            let i = seat.focus.and_then(|id| self.scene.find(id))?;
            (self.scene.nodes[i].is(is::EDIT) && (seat.focus_visible || seat.device != Device::Gamepad)).then_some(i)
        };
        // Whoever has the keyboard, if several are in a field.
        let writing = self.all_seats().filter(|seat| !seat.blocked).filter_map(|seat| Some((seat, writes(seat)?)));
        let (_, i) = writing.max_by_key(|(seat, _)| (seat.device != Device::Gamepad, seat.who))?;
        let node = &self.scene.nodes[i];
        let field = self.edit_part(i)?;
        let edit = self.memory.get(&node.id)?.edit.as_ref()?;
        let at = self.edit_origin(field) + edit.place(edit.cursor) - edit.scroll;
        let scale = f64::from(self.area.scale);
        Some(Rect2 { position: at * scale, size: Vec2::new(1., edit.row_height) * scale })
    }
    /// Nobody uses the keys here now: no field waits for text and no focus is shown, until a key or a button of a gamepad
    /// comes. For a page beside something else that wants the keys.
    pub fn rest(&mut self) {
        (self.seat.focus, self.seat.focus_parent) = (None, 0);
        (self.seat.focus_visible, self.seat.focus_known) = (false, false);
        self.seat.history.clear();
        self.seat.device = Device::Mouse;
    }
    /// Show where the focus is, for somebody who goes on with keys or a gamepad.
    pub fn wake(&mut self, device: Device) {
        self.seat.device = device;
        self.show_focus();
    }
    /// Put the focus on a widget: `ui.focus("menu/play")`. The path is that of [`act`](Self::act), whose start can be left
    /// out, or that of a page or panel, for the first widget in it. It can be called anywhere in the description, also
    /// before the widget, or between two frames.
    ///
    /// It counts once: while it is called in every frame, the player can move the focus away again, and after a frame
    /// without the call it counts anew. So this moves the focus whenever the page changes to the shop:
    ///
    /// ```
    /// # use agentengine_ui::*;
    /// # fn page(ui: &mut Ui, shop: bool) {
    /// if shop {
    ///     ui.focus("shop/buy");
    /// }
    /// # }
    /// ```
    ///
    /// If the widget is not there yet, or a dialog lies over it, the focus gets there as soon as it can. The program
    /// waits a second for a widget that it asked for only once. [`problems`](Self::problems) names one that never came.
    /// Where a page or dialog starts is simpler with [`autofocus`](Self::autofocus).
    pub fn focus(&mut self, path: &str) {
        let known = self.asked.iter().any(|frame| frame.iter().any(|other| other == path));
        if !self.asked[0].iter().any(|other| other == path) {
            self.asked[0].push(path.to_owned());
        }
        match &mut self.ask {
            Some(ask) if ask.path == path => ask.frame = self.frame,
            _ if known => {}
            ask => {
                *ask = Some(Ask {
                    path: path.to_owned(),
                    since: self.now,
                    first: self.frame,
                    frame: self.frame,
                    fault: None,
                });
            }
        }
    }
    /// Text for the clipboard, once.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }
    /// What could be heard in the last frame, also of the input that came just before it.
    pub fn cues(&self) -> &[Cue] {
        &self.cues
    }
    /// Why an [`act`](Self::act) on a row that first had to be scrolled to did not work out. Empties the list.
    pub fn take_refused(&mut self) -> Vec<Fault> {
        std::mem::take(&mut self.refused)
    }
    pub fn cursor(&self) -> Cursor {
        if self.all_seats().any(|seat| seat.carry.is_some()) {
            return Cursor::Grab;
        }
        let Some(i) = self.hovered.and_then(|id| self.scene.find(id)) else { return Cursor::Arrow };
        let node = &self.scene.nodes[i];
        match node {
            _ if node.is(is::DISABLED) || !self.is_for_pointer(node.who) => Cursor::Arrow,
            _ if node.is(is::EDIT) => Cursor::Text,
            _ => Cursor::Hand,
        }
    }
    /// The next frame shows everything at rest, as if all animations were over. Use it before a picture.
    pub fn finish_animations(&mut self) {
        self.still = true;
    }
    /// From the next frame on every text is about a third longer, as in many a translation. What does not fit then is
    /// in [`problems`](Self::problems).
    pub fn lengthen(&mut self, longer: bool) {
        self.longer = longer;
    }
    /// By default an interface in a right-to-left language mirrors its layout.
    /// Use `ui.mirror(false)` to keep fixed positions over game art.
    /// Text shaping always follows the language and the text.
    pub fn mirror(&mut self, enabled: bool) {
        self.mirror = enabled;
    }
    /// Positions again, after a scroll area was moved.
    pub(crate) fn rearrange(&mut self) {
        self.solver.place(&mut self.scene.nodes, self.area);
    }

    // What widgets use to describe themselves.

    /// The node that is open.
    pub(crate) fn parent(&self) -> usize {
        self.stack.last().map_or(0, |open| open.node as usize)
    }
    /// What is the window for the next node: the root, or the view that is open.
    pub(crate) fn home(&self) -> usize {
        let Some(above) = self.stack.last().map(|open| open.node as usize) else { return 0 };
        let node = &self.scene.nodes[above];
        if matches!(node.layout.place, Place::At(_)) { above } else { node.home as usize }
    }
    /// The window or the view that is being described.
    pub(crate) fn room(&self) -> Rect2 {
        match self.scene.nodes.get(self.home()).map(|node| node.layout.place) {
            Some(Place::At(view)) => view,
            _ => Rect2 { position: Vec2::ZERO, size: self.area.size.into() },
        }
    }
    /// What widgets keep free at its edges.
    pub(crate) fn inset(&self) -> [f32; 4] {
        self.scene.nodes.get(self.home()).map_or(self.area.inset, |node| node.layout.pad)
    }
    pub(crate) fn own_id(&self, node: usize) -> u64 {
        self.scene.nodes[node].id
    }

    /// Start a widget with what was asked for the next one. Every start needs an [`end`](Self::end).
    pub(crate) fn begin(&mut self, role: Role, label: &str, flags: u32, layout: Layout, look: Look) -> usize {
        let next = std::mem::take(&mut self.next);
        self.begin_with(&next, role, label, flags, layout, look)
    }
    pub(crate) fn begin_with(
        &mut self,
        next: &Next,
        role: Role,
        label: &str,
        flags: u32,
        mut layout: Layout,
        look: Look,
    ) -> usize {
        for axis in 0..2 {
            layout.size[axis] = next.size[axis].unwrap_or(layout.size[axis]);
            layout.min[axis] = next.min[axis].unwrap_or(layout.min[axis]);
            layout.max[axis] = next.max[axis].unwrap_or(layout.max[axis]);
        }
        // What is usual for a widget does not hold against a width that somebody has asked for.
        match next.size[0] {
            Some(Length::Px(width)) => {
                layout.min[0] = next.min[0].unwrap_or(layout.min[0].min(width));
                layout.max[0] = next.max[0].unwrap_or(layout.max[0].max(width));
            }
            Some(Length::Part(_)) => layout.max[0] = next.max[0].unwrap_or(f32::INFINITY),
            _ => {}
        }
        layout.pad = next.pad.unwrap_or(layout.pad);
        layout.gap = next.gap.unwrap_or(layout.gap);
        layout.align = next.align.or(layout.align);
        layout.align_self = next.align_self.or(layout.align_self);
        layout.justify = next.justify.unwrap_or(layout.justify);
        layout.wrap |= next.wrap;
        layout.offset += next.offset;
        if let Some(anchor) = next.anchor {
            layout.place = Place::Parent(anchor);
        }
        let mut node = Node { role, layout, look, flags: flags | next.flags, hold: next.hold, ..Node::default() };
        node.tip = next.tip.clone();
        node.tint = next.tone;
        node.number = next.number.unwrap_or(0);
        node.label = self.scene.say(label);
        let named = next.name.clone().filter(|name| !name.is_empty());
        if named.is_some() || flags & is::NAMED != 0 {
            node.name = named.unwrap_or_else(|| {
                let start = self.scene.text.len() as u32;
                slug(&mut self.scene.text, label);
                start..self.scene.text.len() as u32
            });
            if node.name.is_empty() {
                node.name = self.scene.say(role.name());
            }
            node.flags |= is::NAMED;
        }
        self.push(node)
    }

    /// Add a node and open it.
    pub(crate) fn push(&mut self, mut node: Node) -> usize {
        let index = self.scene.nodes.len();
        let parent = self.parent();
        let above = &self.scene.nodes[parent];
        (node.parent, node.who) = (parent as u32, self.seat.who);
        node.home = self.home() as u32;
        if node.scope == 0 {
            let names = above.is(is::NAMED) && !above.is(is::UNSCOPED);
            node.scope = if names { parent as u32 } else { above.scope };
        }
        if !node.is(is::LAYER) {
            // Text on a panel of the HUD needs no dark edge any more.
            let edged = if covers(&above.look) { 0 } else { is::HUD };
            node.flags |= above.flags & (is::DISABLED | is::PASSIVE | edged);
        }
        if node.is(is::NAMED) {
            let scope = self.scene.nodes[node.scope as usize].id;
            node.id = hash(scope, self.scene.read(&node.name).as_bytes());
            if let Some(count) = self.taken.get(&node.id).copied() {
                node.flags |= is::DOUBLE;
                self.rename(&mut node, scope, count);
            }
            self.taken.insert(node.id, 1);
        } else if let Some(open) = self.stack.last_mut() {
            open.count += 1;
            node.id = hash(above.id ^ 0x5bd1, &open.count.to_le_bytes());
        }
        node.end = index as u32 + 1;
        self.scene.nodes.push(node);
        self.stack.push(Open { node: index as u32, count: 0 });
        index
    }
    /// The second `buy` becomes `buy-2`.
    fn rename(&mut self, node: &mut Node, scope: u64, mut count: u32) {
        let first = node.id;
        let base = self.scene.read(&node.name).to_owned();
        while self.taken.contains_key(&node.id) {
            count += 1;
            node.name = self.scene.say(&format!("{base}-{count}"));
            node.id = hash(scope, self.scene.read(&node.name).as_bytes());
        }
        self.taken.insert(first, count);
    }

    pub(crate) fn end(&mut self, index: usize) {
        // A closure cannot leave more open than it found.
        while let Some(open) = self.stack.pop() {
            self.scene.nodes[open.node as usize].end = self.scene.nodes.len() as u32;
            if open.node as usize <= index {
                break;
            }
        }
        // What was asked for a widget that never came.
        self.next = Next::default();
    }

    /// A part of a widget: it has no name, and the tree does not show it.
    pub(crate) fn part(&mut self, look: Look, layout: Layout, own: [f32; 2]) -> usize {
        let index = self.push(Node { look, layout, own, own_least: own[0], flags: is::PART, ..Node::default() });
        self.end(index);
        index
    }

    /// What the input meant for this widget, one after the other.
    pub(crate) fn next_told(&mut self, id: u64) -> Option<Told> {
        let at = self.told.iter().position(|(to, _)| *to == id)?;
        Some(self.told.remove(at).1)
    }

    pub(crate) fn recall(&mut self, id: u64) -> &mut Memory {
        self.memory.entry(id).or_default()
    }
}

/// Room that a key in rich text has around its name.
pub(crate) const KEY_PAD: f32 = 14.;

/// A piece of a line. Adjacent spans of a joining script can share a shape
/// even when one of them has a different color.
pub(crate) struct Placed {
    pub run: usize,
    pub bytes: Range<u32>,
    pub at: Vec2,
    pub rtl: Option<bool>,
}

fn line_start(align: Align, width: f32, used: f32) -> f32 {
    let free = if width.is_finite() { width - used } else { 0. };
    match align {
        Align::Center => free * 0.5,
        Align::End => free,
        _ => 0.,
    }
}

/// Resolve levels across style boundaries before reordering each wrapped line.
/// A badge behaves like one neutral object. Keep its original byte count so
/// that the positions still refer directly to the text stored in the scene.
fn place_directional(
    fonts: &mut Fonts,
    text: &str,
    runs: &[Piece],
    lines: impl Iterator<Item = Range<u32>>,
    width: f32,
    advance: f32,
    align: Align,
    put: &mut dyn FnMut(Placed),
) -> Result<f32> {
    let offset = runs[0].text.start;
    let mut paragraph = std::borrow::Cow::Borrowed(&text[offset as usize..runs.last().unwrap().text.end as usize]);
    for run in runs.iter().filter(|r| r.key) {
        let badge = (run.text.start - offset) as usize..(run.text.end - offset) as usize;
        paragraph.to_mut().replace_range(badge.clone(), &"~".repeat(badge.len()));
    }
    let directions = fonts.directions(&paragraph);
    let mut most = 0_f32;
    let mut placed = Vec::new();
    for (row, bytes) in lines.enumerate() {
        let start = (bytes.start - offset) as usize;
        let line = paragraph[start..(bytes.end - offset) as usize].trim_end();
        let mut x = 0.;
        for (part, rtl) in directions.visual_runs(start..start + line.len()) {
            let mut from = offset + part.start as u32;
            let end = offset + part.end as u32;
            let mut i = runs.partition_point(|run| run.text.end <= from);
            let first = placed.len();
            while from < end {
                let run = &runs[i];
                let mut to = run.text.end.min(end);
                let mut next = i + 1;
                // Color boundaries inside an Arabic word must not disconnect the letters.
                while rtl
                    && !run.key
                    && to < end
                    && !runs[next].key
                    && runs[next].ink.size == run.ink.size
                    && runs[next].ink.font == run.ink.font
                    && !text[..to as usize].ends_with(char::is_whitespace)
                    && !text[to as usize..].starts_with(char::is_whitespace)
                {
                    to = runs[next].text.end.min(end);
                    next += 1;
                }
                let value = &text[from as usize..to as usize];
                let glyphs = if run.key {
                    fonts.shape(run.ink.font, value, run.ink.size)?
                } else {
                    fonts.shape_run(run.ink.font, value, run.ink.size, rtl)?
                };
                let size = glyphs.iter().map(|g| g.advance).sum::<f32>() + if run.key { KEY_PAD } else { 0. };
                let at = Vec2::new(0., row as f32 * advance);
                placed.push((Placed { run: i, bytes: from..to, at, rtl: (!run.key).then_some(rtl) }, size));
                from = to;
                i = next;
            }
            let pieces = &mut placed[first..];
            if rtl {
                pieces.reverse();
            }
            for (piece, size) in pieces {
                piece.at.x = x;
                x += *size;
            }
        }
        let left = line_start(align, width, x);
        // Reveal letters in logical order even though their positions are visual.
        placed.sort_unstable_by_key(|(piece, _)| piece.bytes.start);
        for (mut piece, _) in placed.drain(..) {
            piece.at.x += left;
            put(piece);
        }
        most = most.max(x.ceil());
    }
    Ok(most)
}

/// Put the words of rich text into lines. Return the size.
pub(crate) fn flow_runs(
    measure: &mut Measure,
    fonts: &mut Fonts,
    text: &str,
    runs: &[Piece],
    width: f32,
    line_height: f32,
    align: Align,
    put: &mut dyn FnMut(Placed),
) -> Result<[f32; 2]> {
    let align = align.for_text(fonts.rtl());
    let Some(run) = runs.first() else {
        return Ok([0., 0.]);
    };
    let content = &text[run.text.start as usize..runs.last().unwrap().text.end as usize];
    let directional = fonts.rtl() || agentengine_canvas::has_rtl(content);
    if directional
        && runs.iter().all(|other| !other.key && other.ink.font == run.ink.font && other.ink.size == run.ink.size)
    {
        let height = measure.height(fonts, run.ink.font, run.ink.size)?;
        let lines = measure.lines(fonts, run.ink.font, run.ink.size, content, width.max(2.))?;
        let ranges = lines.iter().map(|(r, _)| run.text.start + r.start..run.text.start + r.end);
        let most = if runs.len() == 1 && lines.len() == 1 {
            let used = lines[0].1;
            let at = Vec2::new(line_start(align, width, used), 0.);
            put(Placed { run: 0, bytes: run.text.clone(), at, rtl: None });
            used
        } else {
            place_directional(fonts, text, runs, ranges, width, height * line_height, align, put)?
        };
        return Ok([most, height * (1. + (lines.len() as f32 - 1.).max(0.) * line_height)]);
    }
    struct Word {
        run: usize,
        bytes: Range<u32>,
        width: f32,
        /// Without the space behind it.
        solid: f32,
        joined: bool,
        breaks: bool,
    }
    let mut words: Vec<Word> = Vec::new();
    let mut rise: f32 = 0.;
    let mut joined = false;
    for (i, run) in runs.iter().enumerate() {
        let content = &text[run.text.start as usize..run.text.end as usize];
        rise = rise.max(measure.height(fonts, run.ink.font, run.ink.size)?);
        if run.key {
            let width = measure.width(fonts, run.ink.font, run.ink.size, content)? + KEY_PAD;
            words.push(Word { run: i, bytes: run.text.clone(), width, solid: width, joined, breaks: false });
            joined = true;
            continue;
        }
        for (bytes, _) in measure.lines(fonts, run.ink.font, run.ink.size, content, 1.)?.iter() {
            let word = &content[bytes.start as usize..bytes.end as usize];
            let solid = measure.width(fonts, run.ink.font, run.ink.size, word.trim_end())?;
            let width =
                if word.trim_end() == word { solid } else { measure.width(fonts, run.ink.font, run.ink.size, word)? };
            let bytes = run.text.start + bytes.start..run.text.start + bytes.end;
            words.push(Word { run: i, bytes, width, solid, joined, breaks: word.ends_with('\n') });
            joined = !word.ends_with(char::is_whitespace);
        }
    }
    // Words that hang together go to the next line together.
    let mut lines: Vec<(Range<usize>, f32)> = Vec::new();
    let (mut start, mut x, mut solid) = (0, 0., 0.);
    let mut i = 0;
    while i < words.len() {
        let end = (i + 1..words.len()).find(|&k| !words[k].joined).unwrap_or(words.len());
        let group: f32 = words[i..end].iter().map(|w| w.width).sum();
        let bare = group - words[end - 1].width + words[end - 1].solid;
        if i > start && x + bare > width + 1. {
            lines.push((start..i, solid));
            (start, x) = (i, 0.);
        }
        solid = x + bare;
        x += group;
        i = end;
        if words[end - 1].breaks {
            lines.push((start..end, solid));
            (start, x, solid) = (end, 0., 0.);
        }
    }
    if start < words.len() {
        lines.push((start..words.len(), solid));
    }
    let advance = rise * line_height;
    let most = if directional {
        let ranges = lines.iter().map(|(r, _)| words[r.start].bytes.start..words[r.end - 1].bytes.end);
        place_directional(fonts, text, runs, ranges, width, advance, align, put)?
    } else {
        for (row, (range, used)) in lines.iter().enumerate() {
            let mut x = line_start(align, width, *used);
            for word in &words[range.clone()] {
                let at = Vec2::new(x, row as f32 * advance);
                put(Placed { run: word.run, bytes: word.bytes.clone(), at, rtl: None });
                x += word.width;
            }
        }
        lines.iter().fold(0., |most: f32, line| most.max(line.1))
    };
    Ok([most, rise + advance * (lines.len() as f32 - 1.).max(0.)])
}

#[cfg(test)]
mod rtl_tests {
    use super::*;
    use crate::Run;

    #[test]
    fn row_order_follows_language_and_paths_survive() -> Result<()> {
        let mut fonts = Fonts::new()?;
        let mut ui = Ui::new(Faces::bundled(&mut fonts)?);
        let mut canvas = Canvas::default();
        let mut clicked = false;
        for (language, mirror) in [("en", true), ("ar", true), ("ar", false)] {
            fonts.set_language(language);
            ui.mirror(mirror);
            let mut frame = |ui: &mut Ui, clicked: &mut bool| {
                ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
                    ui.anchor(Anchor::TopLeft).width(360).row(|ui| {
                        let label = if language == "ar" { "مرحبا" } else { "Hello" };
                        *clicked |= ui.default_id("hello").button(label).clicked();
                        let _ = ui.id("back").default_id("different").button("Back").clicked();
                    });
                })
            };
            frame(&mut ui, &mut clicked)?;
            let hello = ui.get("hello")?.rect;
            let back = ui.get("back")?.rect;
            let rtl = language == "ar" && mirror;
            assert_eq!(hello.position.x > back.position.x, rtl);
            assert_eq!(hello.position.x > 640., rtl);
            if rtl {
                ui.input(Event::Pointer(hello.get_center()));
                ui.input(Event::Button { button: Button::Left, down: true });
                ui.input(Event::Button { button: Button::Left, down: false });
                frame(&mut ui, &mut clicked)?;
                assert!(clicked);
            }
        }
        Ok(())
    }

    #[test]
    fn rtl_slider_increases_to_the_left_for_keys_and_pointer() -> Result<()> {
        let mut fonts = Fonts::new()?;
        fonts.set_language("ar");
        let mut ui = Ui::new(Faces::bundled(&mut fonts)?);
        let mut canvas = Canvas::default();
        let mut level = 3_i32;
        let mut draw = |ui: &mut Ui, level: &mut i32| {
            ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
                ui.width(400).track("level", level, 0..=10);
            })
        };
        draw(&mut ui, &mut level)?;
        ui.input(Event::key(Key::Left));
        ui.input(Event::key_up(Key::Left));
        draw(&mut ui, &mut level)?;
        assert_eq!(level, 4);
        let rect = ui.get("level")?.rect;
        ui.input(Event::Pointer(Vec2::new(rect.position.x + 2., rect.get_center().y)));
        ui.input(Event::Button { button: Button::Left, down: true });
        ui.input(Event::Button { button: Button::Left, down: false });
        draw(&mut ui, &mut level)?;
        assert_eq!(level, 10);
        Ok(())
    }

    #[test]
    fn rtl_field_keeps_the_caret_and_pointer_in_the_same_space() -> Result<()> {
        let mut fonts = Fonts::new()?;
        fonts.set_language("ar");
        let mut ui = Ui::new(Faces::bundled(&mut fonts)?);
        let mut canvas = Canvas::default();
        let mut text = "مرحباً".to_owned();
        let mut draw = |ui: &mut Ui, text: &mut String| {
            ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
                ui.id("name").width(400).text_field("", text);
            })
        };
        draw(&mut ui, &mut text)?;
        let rect = ui.get("name")?.rect;
        let end = ui.caret().unwrap().position.x;
        assert!(end > rect.get_center().x);
        ui.input(Event::key(Key::Right));
        ui.input(Event::key_up(Key::Right));
        draw(&mut ui, &mut text)?;
        assert!(ui.caret().unwrap().position.x > end);
        ui.input(Event::Pointer(Vec2::new(rect.end().x - 4., rect.get_center().y)));
        ui.input(Event::Button { button: Button::Left, down: true });
        ui.input(Event::Button { button: Button::Left, down: false });
        draw(&mut ui, &mut text)?;
        ui.input(Event::Text("ABC ".to_owned()));
        draw(&mut ui, &mut text)?;
        assert_eq!(text, "ABC مرحباً");
        Ok(())
    }

    /// Read the visual glyph order from the commands as the renderer would.
    fn visual_text(fonts: &mut Fonts, canvas: &Canvas) -> Result<Vec<String>> {
        let mut letters = Vec::new();
        for command in canvas.resolved() {
            if let agentengine_canvas::Draw::Text { font, size, position, outline: 0, options, .. } = command.draw {
                let mut x = position.x;
                let glyphs = match options.run_rtl {
                    Some(rtl) => fonts.shape_run(font, command.text, size, rtl)?,
                    None => fonts.shape(font, command.text, size)?,
                };
                for g in glyphs {
                    let ch = command.text[g.cluster..].chars().next().unwrap();
                    if ch.is_alphanumeric() {
                        letters.push((position.y, x, ch));
                    }
                    x += g.advance;
                }
            }
        }
        letters.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        Ok(letters.chunk_by(|a, b| a.0 == b.0).map(|row| row.iter().map(|p| p.2).collect()).collect())
    }

    #[test]
    fn rich_spans_resolve_together_before_placing_badges_words_and_digits() -> Result<()> {
        let mut fonts = Fonts::new()?;
        let mut ui = Ui::new(Faces::bundled(&mut fonts)?);
        for (language, runs, expected) in [
            ("ar", vec![Run::new("القطار "), Run::new("New York").strong()], "NewYorkراطقلا"),
            ("ar", vec![Run::new("A"), Run::new("12").strong()], "A12"),
            ("ar", vec![], "NewGameEnter"),
            ("en", vec![Run::new("Train "), Run::new("مرحبا بكم").strong()], "Trainمكبابحرم"),
        ] {
            fonts.set_language(language);
            let mut canvas = Canvas::default();
            ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
                ui.width(400);
                if runs.is_empty() {
                    ui.prompt(Key::Enter, Pad::A, "New Game");
                } else {
                    ui.rich(&runs);
                }
            })?;
            assert_eq!(visual_text(&mut fonts, &canvas)?, [expected]);
        }
        Ok(())
    }

    #[test]
    fn paragraph_keeps_its_base_direction_after_a_soft_break() -> Result<()> {
        let mut fonts = Fonts::new()?;
        let faces = Faces::bundled(&mut fonts)?;
        let mut ui = Ui::new(faces);
        let mut canvas = Canvas::default();
        let size = ui.theme.text.body as u16;
        let mut measure = Measure::default();
        let width = measure.width(&mut fonts, faces.body, size, "مرحبا بكم في")?.max(measure.width(
            &mut fonts,
            faces.body,
            size,
            "Boston العزيزة",
        )?) + 2.;
        ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
            ui.width(width).paragraph("مرحبا بكم في Boston العزيزة");
        })?;
        let expected = ["يفمكبابحرم", "ةزيزعلاBoston"];
        assert_eq!(visual_text(&mut fonts, &canvas)?, expected);
        let mut canvas = Canvas::default();
        let mut draft = "مرحبا بكم في Boston العزيزة".to_owned();
        ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
            ui.id("message").width(width + 24.).text_area("", &mut draft);
        })?;
        assert_eq!(visual_text(&mut fonts, &canvas)?, expected);
        Ok(())
    }

    #[test]
    fn joining_across_a_color_change_preserves_both_tones() -> Result<()> {
        let mut fonts = Fonts::new()?;
        fonts.set_language("ar");
        let mut ui = Ui::new(Faces::bundled(&mut fonts)?);
        let mut canvas = Canvas::default();
        ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
            ui.width(400).rich(&[Run::new("م").color(Tone::Good), Run::new("رحبا").color(Tone::Bad)]);
        })?;
        let colors: Vec<_> = canvas
            .resolved()
            .filter_map(|command| {
                if let agentengine_canvas::Draw::Text { color, outline: 0, .. } = command.draw {
                    assert_eq!(command.text, "مرحبا");
                    Some(color)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(colors, [ui.theme.colors.good, ui.theme.colors.bad]);
        Ok(())
    }

    #[test]
    fn waving_arabic_moves_each_grapheme_and_its_clip_together() -> Result<()> {
        use agentengine_canvas::Draw;
        let mut fonts = Fonts::new()?;
        fonts.set_language("ar");
        let mut ui = Ui::new(Faces::bundled(&mut fonts)?);
        let mut canvas = Canvas::default();
        let word = "مرحباً";
        ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
            ui.width(400).rich(&[Run::new(word).waves()]);
        })?;
        let mut clip = None;
        let mut letters = Vec::new();
        for command in canvas.resolved() {
            match command.draw {
                Draw::Clip(rect) => clip = rect,
                Draw::Text { position, outline: 0, .. } => {
                    assert_eq!(command.text, word);
                    letters.push((position.y, clip.unwrap().position.y));
                }
                _ => {}
            }
        }
        assert_eq!(letters.len(), 5);
        assert_ne!(letters[0].0, letters[1].0);
        let (baseline, top) = letters[0];
        for (y, clip_y) in letters {
            assert!(((y - baseline) - (clip_y - top)).abs() < 0.001);
        }
        Ok(())
    }

    #[test]
    fn rich_text_shapes_a_whole_line_and_reveals_without_splitting_letters() -> Result<()> {
        let mut fonts = Fonts::new()?;
        fonts.set_language("ar");
        let mut ui = Ui::new(Faces::bundled(&mut fonts)?);
        let mut canvas = Canvas::default();
        let line = "مرحبا 12 ABC";
        ui.frame(&Screen::new(1280, 720, 0.), &mut fonts, &mut canvas, |ui| {
            ui.width(400).letters(2.5).rich(&[Run::new(line)]);
        })?;
        assert!(canvas.strings.contains(line));
        Ok(())
    }
}
