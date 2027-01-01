//! Shows a talk: a box with a face, letters that come with a soft voice, choices, a camera that goes to who speaks, and
//! bubbles over the heads. What is said is in `assets/dialogues`, see `system/story`.
use super::story::{self, Act, At, Choice, Line, Next, Span, Story, Told};
use agentengine_game::canvas::Image;
use agentengine_game::prelude::*;
use agentengine_game::reflect::{Reader, find};
use agentengine_game::ui::{Align, Icon, Key, Length, Pad, Run, Tone};
use agentengine_game::{Spot, math::real};
use std::collections::BTreeMap;

/// Everything about talking. Keep it in the state.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Dialogue {
    /// What the talks remember. Tasks and doors may ask it too.
    pub story: Story,
    /// The talk that goes on now.
    pub now: Option<Talking>,
    /// The last lines, for the page with all that was said.
    pub said: Vec<Said>,
    /// What stands over heads beside a talk.
    pub shouts: Vec<Shout>,
    pub show: Show,
    /// The box has the face of who speaks.
    pub faces: bool,
    /// The camera goes to who speaks. Only in space, and only if a `rig` makes the picture.
    pub films: bool,
    /// The world goes on while somebody talks. The game asks [`holds`](Self::holds).
    pub goes_on: bool,
    /// Who the player is. `null` is whom the camera follows, or the entity `player`.
    pub you: Option<Entity>,
    pub habits: Habits,
    /// The page with all that was said is open.
    pub reads: bool,
    /// Makes the pictures of a talk.
    pub camera: Option<Entity>,
    /// What the game wants, until the next step.
    pub wishes: Vec<Wish>,
    /// What the player wants, in this tick.
    #[reflect(added, wish)]
    pub pressed: Vec<Wish>,
}
impl Default for Dialogue {
    fn default() -> Self {
        Self {
            story: Story::default(),
            now: None,
            said: Vec::new(),
            shouts: Vec::new(),
            show: Show::Box,
            faces: true,
            films: true,
            goes_on: false,
            you: None,
            habits: Habits::default(),
            reads: false,
            camera: None,
            wishes: Vec::new(),
            pressed: Vec::new(),
        }
    }
}

/// How a talk is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Show {
    /// At the lower edge, with a name and a face.
    #[default]
    Box,
    /// Over the head of who speaks, and the choices at the lower edge. For flat games and for talks on the way.
    Bubble,
}

/// How this player likes to read. It is kept for the next game too.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Habits {
    /// Letters in a second.
    #[reflect(min = 10, max = 200)]
    pub speed: f32,
    /// Of the text. 1 is as large as the rest of the interface wants it.
    #[reflect(min = 0.8, max = 1.6)]
    pub size: f32,
    /// Goes on by itself after a line.
    pub auto: bool,
}
impl Default for Habits {
    fn default() -> Self {
        Self { speed: 44., size: 1., auto: false }
    }
}

/// Somebody who can be talked to, or who says something by himself: `speaker = { talk = "mira" }`.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Speaker {
    /// What stands over the text. `null` is the name of the entity: `old-gus` is `Old Gus`.
    pub name: Option<String>,
    /// The talk that begins when somebody comes and wants one: a file of `assets/dialogues`, or `file/place`.
    pub talk: String,
    /// Of the name, and behind the face.
    pub color: Color,
    /// The sound of a syllable: `ui/letter`, `ui/letter-low`, `ui/letter-high` or one of your own. Empty is silent.
    pub voice: String,
    #[reflect(min = 0.25, max = 4)]
    pub pitch: f32,
    /// `null` is the face of the figure itself, alive. Else a picture such as `faces/mira.webp`. For the mood `sad` it is
    /// `faces/mira-sad.webp`, if `moods.sad = "faces/mira-sad.webp"` says so. Empty is none.
    pub portrait: Option<String>,
    /// The movement for a mood that the graph calls otherwise, or a picture: `moods.sad = "no"`.
    pub moods: BTreeMap<String, String>,
    /// The movement while it speaks, of the layer `arms`. A figure without that layer, such as an animal, stands still,
    /// and a mood is a movement of its whole body.
    pub talks: String,
    /// Turns to whoever talks with it.
    pub turns: bool,
    /// How near somebody has to be to talk with it, in metres.
    #[reflect(min = 0)]
    pub reach: f32,
    /// How high over its place a bubble points, in metres.
    pub head: f32,
    /// A place of a talk, whose lines it says now and then over its head: `mira/hums`.
    pub barks: String,
    /// About so many seconds lie between two of them.
    #[reflect(min = 1)]
    pub every: f32,
    /// How near somebody has to be to hear them, in metres.
    #[reflect(min = 0)]
    pub near: f32,
    /// Seconds until the next one.
    #[reflect(live)]
    pub next: f32,
}
impl Default for Speaker {
    fn default() -> Self {
        Self {
            name: None,
            talk: String::new(),
            color: Color::hex(0x3c7d8cff),
            voice: "ui/letter".into(),
            pitch: 1.,
            portrait: None,
            moods: BTreeMap::new(),
            talks: "talk".into(),
            turns: true,
            reach: 2.4,
            head: 1.95,
            barks: String::new(),
            every: 14.,
            near: 7.,
            next: 2.,
        }
    }
}

/// A talk that goes on.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Talking {
    pub at: At,
    /// Whose talk it is, `me` in the file.
    pub with: Option<Entity>,
    /// Who has begun it, `you` in the file.
    pub you: Option<Entity>,
    /// Whose keys, view and camera it has in a split screen, as in `input.player(2)`. 0 is everybody.
    #[reflect(added)]
    pub player: usize,
    /// Who says the line, if they are there.
    pub by: Option<Entity>,
    pub line: Line,
    /// What stands over it.
    pub name: String,
    pub color: Color,
    /// So many can be seen.
    pub letters: f32,
    pub doing: Doing,
    pub choices: Vec<Choice>,
    /// Somebody holds the key to read faster.
    pub fast: bool,
    /// Whom the camera shows, if the talk says so.
    pub looks: Option<String>,
    /// Seconds until the next letter, or the next line.
    hold: f32,
    pace: f32,
    /// The next of the cues of the line.
    cue: u32,
    /// Seconds since the last letter sound. Negative for the rest of a recorded line.
    quiet: f32,
    /// Seconds since the line was finished.
    done: f32,
    /// What the camera shows: who, over whose shoulder, and on which side.
    shot: Option<Shot>,
    /// On which side of the two it stands, seen from who has begun.
    left: Option<bool>,
    /// Who has turned to whom, because the talk said so.
    turned: Vec<(Entity, Entity)>,
    /// How they stood before.
    stood: Vec<Stood>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Doing {
    /// Looks what comes next.
    #[default]
    Goes,
    /// The letters come.
    Says,
    /// The line is there, and waits for the reader.
    Rests,
    Asks,
}

#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
struct Shot {
    of: Entity,
    over: Option<Entity>,
    both: bool,
    left: bool,
}
#[derive(Clone, Debug, PartialEq, Reflect)]
struct Stood {
    part: Entity,
    /// Of its `turns`, if it has them.
    at: Option<Value>,
    /// How fast it turns, in radians per second.
    speed: f32,
}

/// A line that was said.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Said {
    pub name: String,
    pub color: Color,
    pub text: String,
}

/// A line over a head.
#[derive(Clone, Debug, PartialEq, Reflect)]
pub struct Shout {
    pub by: Entity,
    pub text: String,
    pub age: f32,
    /// How long it stays.
    pub seconds: f32,
}

/// What the player wants. Agents and tests send the same.
#[derive(Clone, Debug, PartialEq, Reflect)]
pub enum Wish {
    /// Talk with somebody who has a `speaker`.
    Talk(Entity),
    /// The same by one player of a split screen.
    By {
        player: usize,
        with: Entity,
    },
    /// Begin a talk with nobody in particular: `intro`, or `intro/again`.
    Begin(String),
    /// Show all of the line, and then go on.
    Next,
    /// Take the choice with this number. The first is 0.
    Choose(u32),
    /// The choice that says good-bye, if there is one.
    Leave,
    /// Read fast, for as long as the key is held.
    Fast(bool),
    /// Open or close the page with all that was said.
    Read(bool),
    Habits(Habits),
}

/// So many lines are kept to read them again.
const KEPT: usize = 80;
/// Seconds for a sound of the voice. A faster one would be a buzz.
const SYLLABLE: f32 = 0.085;
/// Seconds before the key that goes on takes a choice.
const SOON: f32 = 0.35;
/// The camera of a talk, and the seconds until it is there.
const LENS: f32 = 36.;
const COMES: f32 = 0.7;
/// How fast somebody turns to another. It takes about four times its inverse in seconds.
const TURNS: f64 = 9.;
const PAPER: Color = Color::rgb(0.985, 0.965, 0.92);
const INK: Color = Color::rgb(0.13, 0.12, 0.16);

pub fn types(types: &mut Types) {
    types.add::<Speaker>();
}

/// Adds the keys that are missing: E talks and goes on, as do Space, Enter and a click, Tab reads fast, and H shows what
/// was said. In a game that has the key `use` already, as after `pickup::keys`, that one talks.
pub fn keys(bindings: &mut Bindings) {
    let has = |bindings: &Bindings, name: &str| bindings.actions().contains_key(name);
    if !has(bindings, "talk") && !has(bindings, "use") {
        bindings.action("talk", ["e", "pad west"]).label("talk", "Talk");
    }
    if !has(bindings, "talk_next") {
        bindings.action("talk_next", ["e", "space", "enter", "mouse left", "pad south", "pad west"]);
        bindings.label("talk_next", "Go on in a talk");
    }
    if !has(bindings, "talk_fast") {
        bindings.action("talk_fast", ["tab", "pad right shoulder"]).label("talk_fast", "Read fast");
    }
    if !has(bindings, "talk_history") {
        bindings.action("talk_history", ["h", "pad select"]).label("talk_history", "What was said");
    }
}

impl Dialogue {
    /// With the habits that this player had before: `dialogue: Dialogue::new(start)`.
    pub fn new(start: &mut Start) -> Self {
        Self { habits: start.kept("dialogue").unwrap_or_default(), ..Self::default() }
    }
    /// Somebody talks. The keys of the game mean the talk now, and the mouse has to be free for the choices.
    pub fn is_open(&self) -> bool {
        self.now.is_some() || self.reads
    }
    /// The rest of the game should wait.
    pub fn holds(&self) -> bool {
        self.reads || self.now.is_some() && !self.goes_on
    }
    /// The same for one player of a split screen, by the number of `input.player(2)`: a talk belongs to whoever has begun
    /// it, and the others go on.
    pub fn holds_player(&self, player: usize) -> bool {
        let owner = self.owner();
        self.holds() && (owner == 0 || owner == player)
    }
    fn owner(&self) -> usize {
        self.now.as_ref().map_or(0, |now| now.player)
    }
    /// There is something to choose, or a page to read: give the mouse free. In a split screen only if
    /// [`holds_player`](Self::holds_player) is true for whoever has the mouse too, or the others could not look around.
    pub fn wants_mouse(&self) -> bool {
        self.reads || self.now.as_ref().is_some_and(|now| now.doing == Doing::Asks)
    }

    /// What the keys and the pad say.
    pub fn read(&self, world: &World, input: &Controls) -> Vec<Wish> {
        let mut out = Vec::new();
        let own = (self.owner() > 0).then(|| input.player(self.owner()));
        let input = own.as_ref().unwrap_or(input);
        if input.pressed("talk_history") && (self.now.is_some() || self.reads) {
            out.push(Wish::Read(!self.reads));
        }
        if self.reads {
            return out;
        }
        let Some(now) = &self.now else {
            let key = if input.bindings().actions().contains_key("talk") { "talk" } else { "use" };
            let players = View::players(world);
            if players.is_empty() && input.pressed(key) {
                out.extend(self.nearest(world).map(Wish::Talk));
            }
            for player in players.into_iter().filter(|player| input.player(*player).pressed(key)) {
                let with = self.nearest_to(world, self.player_of(world, player));
                out.extend(with.map(|with| Wish::By { player, with }));
            }
            return out;
        };
        if input.held("talk_fast") != now.fast {
            out.push(Wish::Fast(!now.fast));
        }
        if now.doing == Doing::Asks {
            let number = input.last_pressed().and_then(|key| key.parse::<u32>().ok());
            out.extend(number.and_then(|number| number.checked_sub(1)).map(Wish::Choose));
        } else if input.pressed("talk_next") {
            out.push(Wish::Next);
        }
        out
    }
    /// Take what the player wants. It happens in [`step`](Self::step).
    pub fn wish(&mut self, wish: &Wish) {
        self.pressed.push(wish.clone());
    }
    /// Begin a talk in the next step, as `mira` or `mira/again`.
    pub fn begin(&mut self, talk: &str) {
        self.wishes.push(Wish::Begin(talk.into()));
    }
    /// Let somebody say something over his head.
    pub fn shout(&mut self, by: Entity, text: &str) {
        let seconds = 1.4 + story::plain(text).chars().count() as f32 * 0.055;
        self.shouts.retain(|one| one.by != by);
        self.shouts.push(Shout { by, text: text.into(), age: 0., seconds });
    }

    /// The player, as far as talks know.
    pub fn player(&self, world: &World) -> Option<Entity> {
        let known = self.you.filter(|you| world.contains(*you));
        let followed = || {
            let rigs = world.all::<Rig>().filter(|(entity, _)| Some(*entity) != self.camera);
            let seen = rigs.max_by_key(|(entity, _)| world.get::<Camera>(*entity).map(|camera| camera.priority));
            seen.and_then(|(_, rig)| rig.target).filter(|target| world.contains(*target))
        };
        let flat = || world.all::<Camera2>().find_map(|(_, camera)| camera.follow.filter(|who| world.contains(*who)));
        known.or_else(followed).or_else(flat).or_else(|| world.find("player"))
    }
    /// The same for one player of a split screen: whom their camera follows, apart from that of a talk.
    pub fn player_of(&self, world: &World, player: usize) -> Option<Entity> {
        if player == 0 {
            return self.player(world);
        }
        let space = world.all::<Camera>().filter(|(one, own)| {
            usize::from(own.player) == player && Some(*one) != self.camera && !world.has::<Hidden>(*one)
        });
        // The first of two alike, as in the picture.
        let space = space.min_by_key(|(_, camera)| std::cmp::Reverse(camera.priority)).map(|(camera, _)| camera);
        let target = |camera: Entity| world.get::<Rig>(camera).and_then(|rig| rig.target);
        let space = space.and_then(|camera| target(camera).or_else(|| world.parent(camera)));
        let flat = || world.all::<Camera2>().find(|(_, own)| own.active && usize::from(own.player) == player)?.1.follow;
        space.or_else(flat).filter(|who| world.contains(*who))
    }
    /// With whom one would talk now: the nearest who can and has something to say. Whoever is `usable`, see
    /// `system/pickup`, is not meant: there the player finds them as all other things.
    pub fn nearest(&self, world: &World) -> Option<Entity> {
        self.nearest_to(world, self.player(world))
    }
    fn nearest_to(&self, world: &World, you: Option<Entity>) -> Option<Entity> {
        let you = you?;
        let all = world.all::<Speaker>().filter(|(who, own)| *who != you && !own.talk.is_empty());
        let all = all.filter(|(who, _)| world.component(*who, "usable").is_none());
        let near = all.filter_map(|(who, own)| Some((who, apart(world, you, who).filter(|far| *far <= own.reach)?)));
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(who, _)| who)
    }

    /// Once in each step, after `step.physics` or `step.physics2`. What comes back is for the rest of the game:
    /// things to give and to take, tasks, and commands, see [`story::command`].
    #[track_caller]
    pub fn step<C>(&mut self, world: &mut World, step: &mut Step<C>) -> Vec<Told> {
        step.system(world, "dialogue").after(&["physics", "physics2"]);
        let mut told = Vec::new();
        self.leave_view(world);
        for wish in std::mem::take(&mut self.wishes).into_iter().chain(std::mem::take(&mut self.pressed)) {
            self.do_wish(world, step, wish, &mut told);
        }
        if self.now.is_none()
            && let Some((with, by)) = used(world)
        {
            // A camera can follow a part of the player, such as the head.
            let is_by = |who: &usize| {
                let you = self.player_of(world, *who);
                by.is_some() && std::iter::successors(you, |one| world.parent(*one)).any(|one| Some(one) == by)
            };
            let player = View::players(world).into_iter().find(is_by);
            let wish = player.map_or(Wish::Talk(with), |player| Wish::By { player, with });
            self.do_wish(world, step, wish, &mut told);
        }
        let seconds = step.seconds as f32;
        self.shouts.iter_mut().for_each(|one| one.age += seconds);
        self.shouts.retain(|one| one.age < one.seconds && world.contains(one.by));
        self.barks(world, step);
        // Whoever has left the game talks no more, and reads no more.
        let has_left = |now: &Talking| now.player > 0 && !now.you.is_some_and(|you| world.contains(you));
        let has_left = self.now.as_ref().is_some_and(has_left);
        self.reads &= !has_left;
        if self.reads {
            return told;
        }
        if let Some(mut now) = self.now.take() {
            if !has_left && self.advance(world, step, &mut now, &mut told) {
                self.act_out(world, step, &mut now);
                self.now = Some(now);
            } else {
                self.end(world, step, now, &mut told);
            }
        }
        told
    }

    fn do_wish<C>(&mut self, world: &mut World, step: &mut Step<C>, wish: Wish, told: &mut Vec<Told>) {
        match wish {
            Wish::Talk(_) | Wish::By { .. } => {
                let (player, with) = match wish {
                    Wish::By { player, with } => (player, with),
                    Wish::Talk(with) => (0, with),
                    _ => return,
                };
                // Nobody takes the word from another player.
                if player > 0 && self.now.as_ref().is_some_and(|now| now.player != player) {
                    return;
                }
                let talk = world.get::<Speaker>(with).map(|own| own.talk.clone()).filter(|talk| !talk.is_empty());
                if let Some(talk) = talk {
                    self.open(world, step, &talk, (player, Some(with)), told);
                }
            }
            Wish::Begin(talk) => self.open(world, step, &talk, (0, None), told),
            Wish::Read(open) => self.reads = open,
            Wish::Habits(habits) => {
                step.keep("dialogue", habits.clone());
                self.habits = habits;
            }
            Wish::Fast(fast) => self.now.iter_mut().for_each(|now| now.fast = fast),
            Wish::Next => {
                let Some(mut now) = self.now.take() else { return };
                match now.doing {
                    Doing::Says => {
                        while (now.cue as usize) < now.line.cues.len() {
                            self.cue(world, step, &mut now, told);
                        }
                        (now.letters, now.hold) = (count(&now.line.text), 0.);
                    }
                    Doing::Rests => {
                        now.doing = Doing::Goes;
                        step.sound("ui/tick", ()).volume = 0.25;
                    }
                    Doing::Goes | Doing::Asks => {}
                }
                self.now = Some(now);
            }
            Wish::Choose(_) | Wish::Leave => {
                let Some(mut now) = self.now.take() else { return };
                let taken = match wish {
                    Wish::Choose(number) => now.choices.get(number as usize),
                    _ => now.choices.iter().find(|one| one.bye),
                };
                if let Some(one) = taken.filter(|one| one.locked.is_none()).cloned() {
                    step.sound("ui/select", ()).volume = 0.5;
                    let (name, color) = now.you.map_or_else(|| ("You".into(), INK), |you| title(world, you));
                    self.note(Said { name, color, text: one.text.clone() });
                    self.story.choose(&mut now.at, &one);
                    now.choices.clear();
                    now.doing = Doing::Goes;
                }
                self.now = Some(now);
            }
        }
    }

    fn open<C>(
        &mut self,
        world: &mut World,
        step: &mut Step<C>,
        talk: &str,
        (player, with): (usize, Option<Entity>),
        told: &mut Vec<Told>,
    ) {
        if let Some(before) = self.now.take() {
            self.end(world, step, before, told);
        }
        let you = self.player_of(world, player);
        self.story.tell("you", you.map_or("You".into(), |you| title(world, you).0));
        self.story.tell("me", with.map_or(String::new(), |with| title(world, with).0));
        match self.story.begin(world, talk) {
            Ok(at) => {
                told.push(Told::Began { talk: talk.into(), with });
                self.shouts.retain(|one| Some(one.by) != with);
                self.now = Some(Talking { at, with, you, player, pace: 1., ..Talking::default() });
            }
            Err(fault) => step.fault(fault),
        }
    }
    fn end<C>(&mut self, world: &mut World, step: &mut Step<C>, now: Talking, told: &mut Vec<Told>) {
        leave(world, step, &now);
        for stood in now.stood {
            if let Some(at) = &stood.at {
                write_part(world, stood.part, "turns", "at", at);
            }
        }
        // The camera of the game takes over again, and its rig goes there softly.
        if let Some(camera) = self.camera.and_then(|camera| world.get_mut::<Camera>(camera)) {
            camera.priority = i32::MIN;
            // One that was for all would be the last quarter beside three players, until it goes.
            if now.player == 0
                && !View::players(world).is_empty()
                && let Some(camera) = self.camera
            {
                world.insert(camera, Hidden);
            }
        }
        told.push(Told::Ended { talk: now.at.talk, with: now.with });
    }
    /// The camera of a talk that is over takes no part of a divided picture: not that of a player who has left, and not
    /// the last quarter beside three of them.
    fn leave_view(&mut self, world: &mut World) {
        let Some(camera) = self.camera.filter(|_| self.now.is_none()) else { return };
        let player = world.get::<Camera>(camera).map_or(0, |own| own.player);
        if player > 0 || !View::players(world).is_empty() {
            world.despawn(camera);
            self.camera = None;
        }
    }
    fn note(&mut self, said: Said) {
        self.said.push(said);
        let over = self.said.len().saturating_sub(KEPT);
        self.said.drain(..over);
    }

    /// Whom a name in a talk means.
    fn whom(world: &World, now: &Talking, name: &str) -> Option<Entity> {
        match name {
            "" => now.by,
            "you" => now.you,
            "me" => now.with,
            name => world.find(name),
        }
    }

    /// One step of the talk. `false` at its end.
    fn advance<C>(&mut self, world: &mut World, step: &mut Step<C>, now: &mut Talking, told: &mut Vec<Told>) -> bool {
        let seconds = step.seconds as f32 * if now.fast { 6. } else { 1. };
        match now.doing {
            Doing::Goes => {
                now.hold -= seconds;
                while now.hold <= 0. {
                    match self.story.next(world, &mut now.at) {
                        Next::Say(line) => {
                            self.say(world, step, now, line);
                            break;
                        }
                        Next::Ask(choices) => {
                            (now.choices, now.doing, now.done) = (choices, Doing::Asks, 0.);
                            break;
                        }
                        Next::Do(act) => {
                            let before = told.len();
                            self.act(world, step, now, act, told);
                            // The bag and the tasks answer first, before the talk asks them something.
                            if told.len() > before {
                                break;
                            }
                        }
                        Next::End => return false,
                        Next::Lost(fault) => {
                            step.fault(fault);
                            return false;
                        }
                    }
                }
            }
            Doing::Says => {
                if now.quiet >= 0. {
                    now.quiet += step.seconds as f32;
                }
                self.letters(world, step, now, seconds, told);
                if now.letters >= count(&now.line.text) && now.hold <= 0. {
                    (now.doing, now.done) = (Doing::Rests, 0.);
                    if let Some(by) = now.by {
                        calm(world, by);
                    }
                }
            }
            Doing::Rests => {
                now.done += seconds;
                let reads = 1.1 + count(&now.line.text) * 0.03;
                // The last mouth key may come long before the end of the recording.
                // A reader can still ask to skip ahead.
                let advance = self.habits.auto
                    && now.done > reads
                    && !(now.quiet < 0. && now.by.is_some_and(|who| step.speaking(world, who)));
                if self.story.asks(world, &now.at) || advance || now.fast && now.done > 1. {
                    (now.doing, now.hold) = (Doing::Goes, 0.);
                }
            }
            Doing::Asks => now.done += step.seconds as f32,
        }
        true
    }

    fn say<C>(&mut self, world: &mut World, step: &mut Step<C>, now: &mut Talking, line: Line) {
        leave(world, step, now);
        let named = Self::whom(world, now, &line.who).filter(|_| !line.who.is_empty());
        (now.name, now.color) = match named {
            Some(who) => title(world, who),
            None => (words(&line.who), Speaker::default().color),
        };
        if line.who == "you" && named.is_none() {
            now.name = "You".into();
        }
        now.by = named;
        self.note(Said { name: now.name.clone(), color: now.color, text: line.text.clone() });
        if let Some(own) = named.and_then(|who| world.get::<Speaker>(who)).filter(|_| !line.mood.is_empty()) {
            let mood = own.moods.get(&line.mood).cloned().unwrap_or(line.mood.clone());
            if !mood.contains(['/', '.']) {
                play(world, step, named, &mood);
            }
        }
        (now.line, now.letters, now.cue, now.hold, now.pace) = (line, 0., 0, 0.12, 1.);
        (now.doing, now.quiet) = (Doing::Says, 1.);
    }

    /// Letters, pauses, sounds, and what happens on the way.
    fn letters<C>(
        &mut self,
        world: &mut World,
        step: &mut Step<C>,
        now: &mut Talking,
        mut seconds: f32,
        told: &mut Vec<Told>,
    ) {
        let text: Vec<char> = story::plain(&now.line.text).chars().collect();
        let voice = now.by.and_then(|who| world.get::<Speaker>(who)).map(|own| (own.voice.clone(), own.pitch));
        loop {
            if now.hold > 0. {
                let part = now.hold.min(seconds);
                now.hold -= part;
                seconds -= part;
                if now.hold > 0. {
                    return;
                }
            }
            let at = now.letters as usize;
            if now.line.cues.get(now.cue as usize).is_some_and(|cue| cue.at as usize <= at) {
                self.cue(world, step, now, told);
                continue;
            }
            let Some(letter) = text.get(at) else { return };
            let rate = (self.habits.speed * now.pace).max(1.);
            let rest = (at as f32 + 1. - now.letters) / rate;
            if rest > seconds {
                now.letters += seconds * rate;
                return;
            }
            seconds -= rest;
            now.letters = at as f32 + 1.;
            now.hold = pause(*letter, text.get(at + 1).copied()) * 44. / self.habits.speed.max(10.);
            let (sound, pitch) = voice.as_ref().map_or(("ui/letter", 0.8), |(sound, pitch)| (sound, *pitch));
            if letter.is_alphanumeric() && now.quiet >= SYLLABLE && !sound.is_empty() {
                now.quiet = 0.;
                // Up and down as in a sentence, and up at the end of a question.
                let turn = (at * 7 + now.line.text.len()) % 5;
                let asks = text.last() == Some(&'?') && at + 8 > text.len();
                let sound = step.sound(sound, ());
                sound.pitch = pitch * (0.93 + turn as f32 * 0.035) * if asks { 1.18 } else { 1. };
                sound.volume = 0.4;
            }
        }
    }

    /// The next thing that happens in the middle of the line.
    fn cue<C>(&mut self, world: &mut World, step: &mut Step<C>, now: &mut Talking, told: &mut Vec<Told>) {
        let cue = now.line.cues.get(now.cue as usize).cloned();
        now.cue += 1;
        let act = cue.and_then(|cue| Act::read(&cue.what).ok());
        let act = act.and_then(|act| self.story.act(world, &now.at.talk, &act));
        if let (Some(Act::Sound(name)), Some(who)) = (&act, now.by)
            && step.has_mouth(name)
        {
            step.say(world, who, name);
            now.quiet = -1.;
        } else if let Some(act) = act {
            self.act(world, step, now, act, told);
        }
    }

    fn act<C>(&mut self, world: &mut World, step: &mut Step<C>, now: &mut Talking, act: Act, told: &mut Vec<Told>) {
        let talk = now.at.talk.clone();
        match act {
            Act::Set { name, .. } => {
                let why = find(world, &name).err().unwrap_or_else(|| Fault::new("it takes no such value"));
                let cause = format!("`{name}` cannot be set: {}", why.cause);
                step.fault(Fault::new(cause).fix(why.fix).at(format!("assets/dialogues/{talk}.txt"), 0));
            }
            Act::Give { item, count } => told.push(Told::Give { item, count: self.story.count(world, &talk, &count) }),
            Act::Take { item, count } => told.push(Told::Take { item, count: self.story.count(world, &talk, &count) }),
            Act::Quest { name, what } => told.push(Told::Quest { name, what }),
            Act::Send { name, with } => told.push(Told::Send(self.story.send(world, &talk, &name, &with))),
            Act::Play { who, what } => {
                let who = Self::whom(world, now, &who).or(now.with);
                play(world, step, who, &what);
            }
            Act::Sound(name) => {
                step.sound(&name, ());
            }
            Act::Music(name) if name == "off" => step.silence(),
            Act::Music(name) => step.music(&name),
            Act::Stinger(name) => step.stinger(&name),
            Act::Effect { name, who } => {
                let at = Self::whom(world, now, &who).or(now.with).and_then(|who| top(world, who));
                if let Some(at) = at {
                    step.effect(world, &name, at);
                }
            }
            Act::Shake(trauma) => step.shake(world, trauma as f32, ()),
            Act::Wait(seconds) => now.hold = now.hold.max(0.) + seconds as f32,
            Act::Pace(pace) => now.pace = (pace as f32).max(0.05),
            Act::Look(who) => now.looks = Some(who),
            Act::Turn { who, to } => {
                if let (Some(who), Some(to)) = (Self::whom(world, now, &who), Self::whom(world, now, &to)) {
                    now.turned.retain(|(one, _)| *one != who);
                    now.turned.push((who, to));
                }
            }
            Act::Shout(place) => {
                let place = if place.contains('/') { place } else { format!("{talk}/{place}") };
                self.shout_place(world, step, &place, now.with);
            }
        }
    }

    /// The first line of a place, over the head of who says it.
    fn shout_place<C>(&mut self, world: &mut World, step: &mut Step<C>, place: &str, me: Option<Entity>) {
        let mut at = match self.story.begin(world, place) {
            Ok(at) => at,
            Err(fault) => return step.fault(fault),
        };
        for _ in 0..20 {
            match self.story.next(world, &mut at) {
                Next::Say(line) => {
                    let by = if line.who == "me" { me } else { world.find(&line.who) };
                    return by.into_iter().for_each(|by| self.shout(by, &line.text));
                }
                Next::Do(_) => {}
                _ => return,
            }
        }
    }
    /// What people say by themselves when somebody is near.
    fn barks<C>(&mut self, world: &mut World, step: &mut Step<C>) {
        let players = View::players(world);
        let players = if players.is_empty() { vec![0] } else { players };
        let all: Vec<Entity> = players.into_iter().filter_map(|player| self.player_of(world, player)).collect();
        if all.is_empty() || self.now.is_some() {
            return;
        }
        for who in world.having::<&Speaker>() {
            let Some(own) = world.get::<Speaker>(who).filter(|own| !own.barks.is_empty()) else { continue };
            // Where the words with the key stand over the head of who is `usable`, there is no place for others.
            let from = if world.component(who, "usable").is_some() { own.reach } else { 0. };
            let far = all.iter().filter_map(|you| apart(world, *you, who)).min_by(f32::total_cmp);
            let near = far.is_some_and(|far| far >= from && far <= own.near);
            if !near || self.shouts.iter().any(|one| one.by == who) {
                continue;
            }
            let (place, every, next) = (own.barks.clone(), own.every, own.next - step.seconds as f32);
            let next = if next <= 0. {
                self.shout_place(world, step, &place, Some(who));
                every * self.story.random.range(0.75, 1.35) as f32
            } else {
                next
            };
            world.get_mut::<Speaker>(who).into_iter().for_each(|own| own.next = next);
        }
    }

    /// Bodies and the camera.
    fn act_out<C>(&mut self, world: &mut World, step: &mut Step<C>, now: &mut Talking) {
        let turns = |who: &Entity| world.get::<Speaker>(*who).is_none_or(|own| own.turns);
        let pair = now.you.zip(now.with).map_or(Vec::new(), |(you, with)| vec![(you, with), (with, you)]);
        let pair = pair.into_iter().filter(|(who, _)| turns(who) && now.turned.iter().all(|(one, _)| one != who));
        for (who, to) in pair.chain(now.turned.iter().copied()).collect::<Vec<_>>() {
            if world.contains(who) && world.contains(to) {
                turn(world, who, to, &mut now.stood);
            }
        }
        let talks = now.by.filter(|_| now.doing == Doing::Says && now.hold < 0.25);
        if let Some(who) = talks
            && let Some(what) = world.get::<Speaker>(who).map(|own| own.talks.clone()).filter(|what| !what.is_empty())
            && let Some(figure) = figure(world, who)
            // What its graph does not have is left out.
            && step.movement(world, figure, &what).is_some()
            && let Some(animator) = world.get_mut::<Animator>(figure)
            // A mood goes before.
            && animator.layers.get("arms").is_some_and(|track| track.state.is_empty())
        {
            animator.play_on("arms", &what, 0.2);
        }
        if self.films {
            self.film(world, step, now);
        }
    }

    /// Over the shoulder of who listens, at the face of who speaks, always from the same side of the two.
    fn film<C>(&mut self, world: &mut World, step: &mut Step<C>, now: &mut Talking) {
        let whose = |entity: Entity| world.get::<Camera>(entity).map(|camera| usize::from(camera.player));
        let is_game = |entity: Entity| {
            Some(entity) != self.camera && whose(entity).is_some_and(|own| now.player == 0 || own == now.player)
        };
        let seen = world.all::<Rig>().filter(|(entity, _)| is_game(*entity));
        let seen = seen.max_by_key(|(entity, _)| world.get::<Camera>(*entity).map(|camera| camera.priority));
        let Some((game, _)) = seen else { return };
        let in_space = |who: &Entity| world.has::<Transform>(*who);
        let named = now.looks.as_deref().filter(|name| *name != "all").and_then(|name| Self::whom(world, now, name));
        let of = named.or(now.by).or(now.with).or(now.you).filter(in_space);
        let Some(of) = of else { return };
        let over = [now.you, now.with].into_iter().flatten().find(|who| *who != of && in_space(who));
        let both = over.is_some() && (now.looks.as_deref() == Some("all") || now.line.who.is_empty());
        // Whoever stands on the left stays there.
        let left = over.is_some_and(|over| {
            let (me, other) = now.you.zip(now.with).unwrap_or((over, of));
            let from = world.global(me).origin;
            let way = world.global(other).origin - from;
            let side = *now.left.get_or_insert_with(|| way.cross(Vec3::UP).dot(world.global(game).origin - from) < 0.);
            side != ((world.global(of).origin - world.global(over).origin).dot(way) < 0.)
        });
        let shot = Shot { of, over, both, left };
        // Somebody else may stand in the way. Then it is the other side, or the one alone.
        let others =
            [Shot { left: !left, ..shot }, Shot { over: None, ..shot }, Shot { over: None, left: !left, ..shot }];
        let shot = std::iter::once(shot).chain(others).find(|shot| shot.is_free(world)).unwrap_or(shot);
        let old = now.shot.replace(shot);
        if old == Some(shot) {
            return;
        }
        let rig = shot.rig(world);
        // That of a talk of somebody else shows another part of the picture.
        let fits = |camera: &Entity| whose(*camera) == Some(now.player) && !world.has::<Hidden>(*camera);
        let kept = self.camera.filter(fits);
        if kept.is_none()
            && let Some(before) = self.camera.filter(|camera| world.contains(*camera))
        {
            world.despawn(before);
        }
        let camera = kept.unwrap_or_else(|| {
            let camera = world.spawn("dialogue-camera");
            let own = Camera { priority: i32::MIN, player: now.player as u8, ..Camera::fov(LENS) };
            world.with(camera, Transform::default()).with(camera, own);
            camera
        });
        self.camera = Some(camera);
        if let Some(own) = world.get_mut::<Rig>(camera) {
            (own.target, own.distance, own.height) = (rig.target, rig.distance, rig.height);
            (own.side, own.yaw, own.pitch) = (rig.side, rig.yaw, rig.pitch);
        } else {
            world.insert(camera, rig);
        }
        // From the game it goes there, and between two faces it is a cut, as in a film.
        match old {
            None => step.camera(world, camera, COMES),
            Some(_) => step.cut(camera),
        }
    }
}

impl Shot {
    /// The point that is looked at, the place of the eye, and where the point is in the picture: the box is below, and
    /// the face stands clear of the shoulder.
    fn sight(&self, world: &World) -> (Vec3, Vec3, [f64; 2]) {
        let flat = |way: Vec3| Vec3::new(way.x, 0., way.z).normalized();
        let side = if self.left { -1. } else { 1. };
        let face = face(world, self.of);
        let Some(other) = self.over.map(|over| self::face(world, over)) else {
            let ahead = flat(world.global(self.of).basis * Vec3::FORWARD);
            let beside = ahead.cross(Vec3::UP) * (0.45 * side);
            return (face, face + (ahead + beside).normalized() * 3.1 + Vec3::UP * 0.1, [0., 0.24]);
        };
        let (way, far) = (flat(face - other), (face - other).length());
        let beside = way.cross(Vec3::UP) * side;
        if self.both {
            let middle = (face + other) * 0.5;
            let eye = middle + (beside + way * 0.12).normalized() * (far * 0.95 + 1.9) + Vec3::UP * 0.25;
            return (middle, eye, [0., 0.22]);
        }
        // The back of a large head would fill the picture of two who stand close.
        let far = far.max(3.5);
        (face, other - way * (far * 0.5) + beside * (far * 0.8) + Vec3::UP * 0.12, [0.34 * side, 0.26])
    }
    /// Nobody else is between the eye and the face.
    fn is_free(&self, world: &World) -> bool {
        let (point, eye, _) = self.sight(world);
        let way = point - eye;
        let mut others = world.all::<Speaker>().filter(|(who, _)| *who != self.of && Some(*who) != self.over);
        !others.any(|(who, _)| {
            let head = face(world, who) - eye;
            let along = head.dot(way) / way.length_squared().max(1e-6);
            along > 0. && along < 0.9 && (head - way * along).length() < 0.6
        })
    }
    /// Where the camera has to stand for it.
    fn rig(&self, world: &World) -> Rig {
        let (point, eye, [x, y]) = self.sight(world);
        let way = point - eye;
        let tall = real::tan(f64::from(LENS).to_radians() * 0.5);
        // A picture of 16 to 9. In a narrower one the shoulder is cut.
        let yaw = real::atan2(-way.x(), -way.z()) + real::atan(x * tall * 1.7);
        let pitch = real::atan2(way.y(), (way.x() * way.x() + way.z() * way.z()).sqrt()) - real::atan(y * tall);
        // The rig counts from whom it stands behind.
        let target = self.over.unwrap_or(self.of);
        let from = eye - world.global(target).origin;
        let (right, back) = (
            Vec3::new(real::cos(yaw) as f32, 0., -real::sin(yaw) as f32),
            Vec3::new(real::sin(yaw) as f32, 0., real::cos(yaw) as f32),
        );
        let arm = from.dot(back) / real::cos(pitch);
        Rig {
            // One of the others would take over where the camera of the game has looked.
            kind: RigKind::Orbit,
            target: Some(target),
            side: Some(from.dot(right) as f32),
            distance: Some(arm as f32),
            height: Some((from.y() + arm * real::sin(pitch)) as f32),
            yaw: Some(yaw.to_degrees() as f32),
            pitch: Some(pitch.to_degrees() as f32),
            // Nothing trembles in a talk, and nobody turns it.
            damping: Some(0.12),
            mouse: 0.,
            change: COMES,
            solid: true,
            ..Rig::default()
        }
    }
}

// Helpers for the world.

/// How far two are from each other.
pub(super) fn apart(world: &World, a: Entity, b: Entity) -> Option<f32> {
    if let Some((a, b)) = world.get::<Transform2>(a).zip(world.get::<Transform2>(b)) {
        return Some((a.position - b.position).length() as f32);
    }
    (world.has::<Transform>(a) && world.has::<Transform>(b))
        .then(|| (world.global(a).origin - world.global(b).origin).length() as f32)
}
/// The middle of a face, more or less.
fn face(world: &World, who: Entity) -> Vec3 {
    let head = world.get::<Speaker>(who).map_or(1.95, |own| own.head);
    world.global(who).origin + Vec3::UP * f64::from(head * 0.72)
}
/// Over the head.
fn top(world: &World, who: Entity) -> Option<Spot> {
    let head = world.get::<Speaker>(who).map_or(1.95, |own| own.head);
    if let Some(place) = world.get::<Transform2>(who) {
        return Some(Spot::Flat(place.position + Vec2::new(0., head)));
    }
    world.has::<Transform>(who).then(|| Spot::Space(world.global(who).origin + Vec3::UP * f64::from(head)))
}
/// `old-gus-2` is `Old Gus`.
pub(super) fn words(name: &str) -> String {
    let parts = name.split(['-', '_']).filter(|part| !part.chars().all(|c| c.is_ascii_digit()));
    let upper = |part: &str| part.chars().take(1).flat_map(char::to_uppercase).chain(part.chars().skip(1)).collect();
    parts.map(upper).collect::<Vec<String>>().join(" ")
}
/// The name and the colour of somebody.
pub fn title(world: &World, who: Entity) -> (String, Color) {
    let own = world.get::<Speaker>(who);
    let name = own.and_then(|own| own.name.clone()).unwrap_or_else(|| words(world.name(who).unwrap_or("")));
    (name, own.map_or(Speaker::default().color, |own| own.color))
}
/// Who has the bones: the entity itself, or one of its parts.
fn figure(world: &World, who: Entity) -> Option<Entity> {
    let parts = std::iter::once(who).chain(world.children(who).iter().copied());
    parts.into_iter().find(|part| world.has::<Animator>(*part))
}
/// Whether the movements of somebody have arms of their own. An animal has none, and the plain `person` neither.
pub(super) fn has_arms(world: &World, who: Entity) -> bool {
    let own = figure(world, who).and_then(|figure| world.get::<Animator>(figure));
    own.is_some_and(|own| own.layers.contains_key("arms"))
}
/// A movement, with the arms if there are some, or with the whole body. A figure that does not have it stands still.
pub(super) fn play<C>(world: &mut World, step: &Step<C>, who: Option<Entity>, what: &str) {
    let has_arms = who.is_some_and(|who| has_arms(world, who));
    let figure = who.and_then(|who| figure(world, who));
    let figure = figure.filter(|figure| step.movement(world, *figure, what).is_some());
    if let Some(animator) = figure.and_then(|figure| world.get_mut::<Animator>(figure)) {
        match has_arms {
            true => animator.play_once_on("arms", what, 0.15),
            false => animator.play(what, 0.2),
        };
    }
}
/// The picture of somebody: one of the game, or the living face.
pub(super) fn portrait(world: &World, who: Entity, mood: &str) -> Option<String> {
    let own = world.get::<Speaker>(who);
    if let Some(picture) = own.and_then(|own| own.portrait.as_ref()) {
        let mood = own.and_then(|own| own.moods.get(mood)).filter(|mood| mood.contains(['/', '.']));
        return Some(mood.unwrap_or(picture).clone()).filter(|picture| !picture.is_empty());
    }
    world.has::<Transform>(who).then(|| format!("face:{}#{}", world.label(who), title(world, who).1.to_html(false)))
}
/// The line is over or skipped: its hands rest, and its recording ends.
fn leave<C>(world: &mut World, step: &mut Step<C>, now: &Talking) {
    let Some(by) = now.by else { return };
    calm(world, by);
    if now.quiet < 0. {
        step.hush(world, by);
    }
}
/// No more talking hands. A mood goes on to its end.
fn calm(world: &mut World, who: Entity) {
    let Some(talks) = world.get::<Speaker>(who).map(|own| own.talks.clone()) else { return };
    let figure = figure(world, who);
    if let Some(animator) = figure.and_then(|figure| world.get_mut::<Animator>(figure))
        && animator.layers.get("arms").is_some_and(|track| track.state == talks && !talks.is_empty())
    {
        animator.stop_on("arms", 0.25);
    }
}
/// Somebody with a talk who was just used, and by whom. It is the word `by` of the component `usable`, which a game may have or not.
fn used(world: &mut World) -> Option<(Entity, Option<Entity>)> {
    let by = |who: Entity| {
        let by = world.component(who, "usable")?.to_value()["by"].clone();
        (!by.is_null()).then_some(by)
    };
    let with = |(who, own): (Entity, &Speaker)| (!own.talk.is_empty()).then(|| Some((who, by(who)?)))?;
    let (who, by) = world.all::<Speaker>().find_map(with)?;
    let by = Entity::from_value(&by, &mut Reader::tolerant());
    write_part(world, who, "usable", "by", &Value::Null);
    Some((who, by))
}
fn write_part(world: &mut World, part: Entity, component: &str, field: &str, to: &Value) {
    if let Some(mut own) = world.copy_component(part, component) {
        own.item_mut().set_at(&[field], to, &mut Reader::tolerant());
        world.put(part, &own);
    }
}
/// Let somebody look at another, softly. A sprite is mirrored.
fn turn(world: &mut World, who: Entity, to: Entity, stood: &mut Vec<Stood>) {
    if let Some((own, other)) = world.get::<Transform2>(who).zip(world.get::<Transform2>(to)) {
        let left = other.position.x() < own.position.x();
        let has_sides = world.component(who, "walks").is_some();
        if let Some(sprite) = world.get_mut::<Sprite>(who).filter(|_| !has_sides) {
            sprite.flip_x = left;
        }
        return;
    }
    let mut parts = std::iter::once(who).chain(world.children(who).iter().copied());
    let turns = parts.find(|part| world.component(*part, "turns").is_some());
    let part = turns.unwrap_or(who);
    let index = stood.iter().position(|one| one.part == part).unwrap_or_else(|| {
        let at = turns.and_then(|part| world.component(part, "turns")).map(|own| own.to_value()["at"].clone());
        if at.is_some() {
            // Whoever stands and looks where it walks keeps the way it looks.
            write_part(world, part, "turns", "at", &json!("walk"));
        }
        stood.push(Stood { part, at, speed: 0. });
        stood.len() - 1
    });
    let way = world.global(to).origin - world.global(part).origin;
    let above = world.parent(part).map(|parent| world.global(parent).basis.inverse() * way);
    let way = above.unwrap_or(way);
    let Some(place) = world.get_mut::<Transform>(part).filter(|_| way.x().abs() + way.z().abs() > 0.01) else { return };
    let ahead = place.rotation * Vec3::FORWARD;
    let (now, want) = (real::atan2(-ahead.x(), -ahead.z()), real::atan2(-way.x(), -way.z()));
    let mut left = want - now;
    left -= (left / std::f64::consts::TAU).round() * std::f64::consts::TAU;
    let speed = &mut stood[index].speed;
    // A spring that does not swing.
    *speed += ((left * TURNS * TURNS - f64::from(*speed) * TURNS * 2.) * Tick::DT) as f32;
    if left.abs() > 1e-4 {
        place.rotation = Quat::from_axis_angle(Vec3::UP, now + f64::from(*speed) * Tick::DT);
    }
}

fn count(text: &str) -> f32 {
    story::plain(text).chars().count() as f32
}
/// Seconds after a letter.
fn pause(letter: char, next: Option<char>) -> f32 {
    // Nothing waits at the end, or within a number, or between two dots.
    if next.is_none_or(|next| !next.is_whitespace() && !"\"'”’)".contains(next)) {
        return if letter == '.' && next == Some('.') || letter == '…' { 0.16 } else { 0. };
    }
    match letter {
        '.' | '!' | '?' | '…' => 0.32,
        ',' | ';' | ':' => 0.15,
        '-' | '–' | '—' => 0.18,
        _ => 0.,
    }
}

// What the player sees.

/// A text with what `*this*` and `~this~` mean in it, and the color for what is strong.
pub(super) fn runs(text: &str, tone: Tone, strong: Tone) -> Vec<Run> {
    let one = |span: Span| {
        let run = Run::new(span.text).color(tone);
        let run = if span.strong { run.color(strong).strong() } else { run };
        match span {
            Span { waves: true, .. } => run.waves(),
            Span { shakes: true, .. } => run.shakes(),
            _ => run,
        }
    };
    story::spans(text).into_iter().map(one).collect()
}
/// Dark or light, whatever can be read on it.
fn on(color: Color) -> Color {
    let light = color.r * 0.3 + color.g * 0.59 + color.b * 0.11;
    if light > 0.62 { INK } else { Color::WHITE }
}

impl Dialogue {
    /// The box with the choices, the page with all that was said, and whom one can talk to. Call it in `ui`, and send
    /// what comes back.
    pub fn ui(&self, world: &World, ui: &mut Ui) -> Vec<Wish> {
        let mut out = Vec::new();
        let hint = |ui: &mut Ui, who: Entity| {
            let does = format!("Talk to {}", title(world, who).0);
            ui.hud(|ui| {
                ui.anchor(Anchor::Bottom).offset(0., 70.).id("can-talk").panel(|ui| {
                    ui.text_size(18).prompt(Key::Char('e'), Pad::X, does);
                });
            });
        };
        let players = View::players(world);
        if let Some(now) = self.now.as_ref().filter(|now| now.player > 0) {
            ui.id("talk-view").in_view(now.player, |ui| self.talk(world, ui, &mut out));
        } else if self.reads || self.now.is_some() {
            self.talk(world, ui, &mut out);
        } else if players.is_empty() {
            self.nearest(world).into_iter().for_each(|who| hint(ui, who));
        }
        for player in players.into_iter().filter(|_| !self.reads && self.now.is_none()) {
            if let Some(who) = self.nearest_to(world, self.player_of(world, player)) {
                ui.id(format!("talk-view-{player}")).in_view(player, |ui| hint(ui, who));
            }
        }
        out
    }

    fn talk(&self, world: &World, ui: &mut Ui, out: &mut Vec<Wish>) {
        if self.reads {
            return self.page(ui, out);
        }
        let Some(now) = &self.now else { return };
        let (boxed, asks) = (self.show == Show::Box && !now.line.text.is_empty(), now.doing == Doing::Asks);
        if !boxed && !asks {
            return;
        }
        if ui.back() {
            out.push(if asks { Wish::Leave } else { Wish::Next });
        }
        // Over the heads is the text already.
        let wide = (ui.size().x - 32.).min(if self.show == Show::Box { 880. } else { 600. });
        // Only choices take the focus and the keys.
        if !asks {
            ui.no_focus();
        }
        ui.anchor(Anchor::Bottom).offset(0., 22.).width(wide).padding_xy(22, 16).id("talk").panel(|ui| {
            ui.gap(20).align(Align::Start).row(|ui| {
                if let Some(face) = self.face(world, now).filter(|_| boxed) {
                    ui.background(now.color).padding(4).radius(14).id("face").panel(|ui| {
                        ui.width(120).height(120).image(&Image::new(face, 256, 256));
                    });
                }
                ui.grow(1).gap(7).column(|ui| {
                    if boxed {
                        self.words(ui, now);
                    }
                    // The key that goes on in a talk takes the choice with the focus too, but not for somebody who has
                    // only pressed it once too often.
                    let takes = asks && (ui.pressed("use") | ui.pressed("talk")) && now.done > SOON;
                    ui.gap(1).column(|ui| {
                        for (number, one) in now.choices.iter().enumerate() {
                            if self.choice(ui, takes, number, one) {
                                out.push(Wish::Choose(number as u32));
                            }
                        }
                    });
                });
            });
            // A click into the box goes on, as one beside it does.
            if !asks {
                ui.anchor(Anchor::TopLeft).width(Length::Part(1.)).height(Length::Part(1.)).id("next");
                if ui.hotspot("Go on").clicked() {
                    out.push(Wish::Next);
                }
            }
        });
    }

    fn face(&self, world: &World, now: &Talking) -> Option<String> {
        portrait(world, now.by.filter(|_| self.faces)?, &now.line.mood)
    }

    fn words(&self, ui: &mut Ui, now: &Talking) {
        if !now.name.is_empty() {
            ui.background(now.color).radius(8).padding_xy(12, 3).align_self(Align::Start).id("name").panel(|ui| {
                ui.strong().text_size(17).color(on(now.color)).label(&now.name);
            });
        }
        let size = 21. * f64::from(self.habits.size);
        // Always the same height, unless the choices need the room.
        let lines = if now.doing == Doing::Asks { 0. } else { 2.9 };
        ui.text_size(size).min_height(size * lines).letters(now.letters).id("text");
        ui.rich(&runs(&now.line.text, Tone::Plain, Tone::Accent));
        if now.doing == Doing::Rests {
            let bob = real::sin(f64::from(now.done) * 5.) * 2.5;
            ui.anchor(Anchor::BottomRight).offset(-6., -6. + bob).color(Tone::Accent).icon(Icon::Down);
        }
    }

    fn choice(&self, ui: &mut Ui, takes: bool, number: usize, one: &Choice) -> bool {
        let locked = one.locked.is_some();
        let tone = if one.old || locked { Tone::Muted } else { Tone::Plain };
        if number == 0 {
            ui.autofocus();
        }
        let size = 18. * f64::from(self.habits.size);
        ui.quiet().disabled(locked).width(Length::Part(1.)).padding_xy(10, 4).id(format!("choice-{number}"));
        let taken = ui.clickable(story::plain(&one.text), |ui| {
            ui.width(16).caption(format!("{}", number + 1));
            ui.grow(1).text_size(size).rich(&runs(&one.text, tone, Tone::Accent));
            if let Some(why) = one.locked.as_ref().filter(|why| !why.is_empty()) {
                ui.caption(why);
            }
        });
        taken.clicked() || takes && taken.focused() && !locked
    }

    /// All that was said, the last line first.
    fn page(&self, ui: &mut Ui, out: &mut Vec<Wish>) {
        let mut open = true;
        ui.id("said").width(720).max_width(720).modal("What was said", &mut open, |ui| {
            if ui.pressed("talk_history") {
                ui.close();
            }
            ui.min_height(180).max_height(430).id("lines").scroll(|ui| {
                ui.gap(12).column(|ui| {
                    for said in self.said.iter().rev() {
                        ui.gap(3).column(|ui| {
                            if !said.name.is_empty() {
                                ui.strong().caption(&said.name);
                            }
                            ui.text_size(17).rich(&runs(&said.text, Tone::Plain, Tone::Accent));
                        });
                    }
                });
            });
            if ui.autofocus().button("Back").clicked() {
                ui.close();
            }
        });
        if !open {
            out.push(Wish::Read(false));
        }
    }

    /// How fast the letters come and how large they are, for a page with settings.
    pub fn settings(&self, ui: &mut Ui) -> Vec<Wish> {
        let mut habits = self.habits.clone();
        ui.step(5.).slider("Speed of talks", &mut habits.speed, 15.0..=120.);
        ui.step(0.1).slider("Size of talks", &mut habits.size, 0.8..=1.6);
        ui.toggle("Talks go on by themselves", &mut habits.auto);
        if habits == self.habits { Vec::new() } else { vec![Wish::Habits(habits)] }
    }

    /// Bubbles over the heads. Call it in `draw`.
    pub fn draw(&self, world: &World, frame: &mut Frame) {
        for one in &self.shouts {
            let age = one.age + (frame.weight as f32 - 1.) * Tick::DT as f32;
            let there = (age / 0.16).min((one.seconds - age) / 0.25).clamp(0., 1.);
            bubble(world, frame, one.by, None, (&one.text, f32::INFINITY), there, 21.);
        }
        if let Some(now) = self.now.as_ref().filter(|_| self.show == Show::Bubble)
            && let Some(by) = now.by.filter(|_| !now.line.text.is_empty())
        {
            // The others in a split screen see it as a shout, if they see who speaks.
            let is_own = now.player == 0 || now.player == frame.player;
            let (name, size) = if is_own { (Some((&*now.name, now.color)), 27.) } else { (None, 21.) };
            bubble(world, frame, by, name, (&now.line.text, now.letters), 1., size * self.habits.size);
        }
    }
}

/// A word of a bubble, with where it stands in its line.
struct Word {
    span: Span,
    x: f32,
    wide: f32,
    /// How many letters come before it.
    first: usize,
}

fn bubble(
    world: &World,
    frame: &mut Frame,
    by: Entity,
    name: Option<(&str, Color)>,
    (text, letters): (&str, f32),
    there: f32,
    size: f32,
) {
    let head = world.get::<Speaker>(by).map_or(1.95, |own| own.head);
    let tip = match world.has::<Transform2>(by) {
        true => frame.at(frame.place2(by).position + Vec2::new(0., head)),
        false => frame.at(frame.place(by).origin + Vec3::UP * f64::from(head)),
    };
    let Some(tip) = tip.filter(|_| there > 0.) else { return };
    let (width, height) = (frame.size.x, frame.size.y);
    // Nobody talks from outside of the picture. In a talk the bubble stays at the edge.
    let outside = tip.x < -40. || tip.y < -40. || tip.x > width + 40. || tip.y > height + 40.;
    if outside && name.is_none() {
        return;
    }
    let size = (size * frame.preferences.interface).round();
    let (lines, wide) = flow(frame, text, size, size * 15.);
    let (pad, step) = (Vec2::new(size * 0.75, size * 0.5), size * 1.28);
    let over = if name.is_some() { size * 0.55 } else { 0. };
    let full = Vec2::new(wide + pad.x * 2., lines.len() as f32 * step + pad.y * 2. + over);
    let grown = 0.8 + 0.2 * there;
    let tail = size * 0.7;
    let left = (tip.x - full.x * 0.5).clamp(12., (width - full.x - 12.).max(12.));
    let up = (tip.y - tail - full.y).clamp(12. + over, (height - full.y - tail - 12.).max(12.));
    // It grows out of the mouth.
    let mouth = Vec2::new(tip.x.clamp(left + size, left + full.x - size), up + full.y + tail);
    let scale = Vec2::new(grown, grown);
    let origin = Vec2::new(mouth.x * (1. - grown), mouth.y * (1. - grown));
    frame.canvas.draw_set_transform(origin, 0., scale);
    frame.canvas.group(Color::WHITE.with_alpha(f64::from(there)), None);
    let rect = Rect2 { position: Vec2::new(left, up), size: full };
    let shade = Rect2 { position: rect.position + Vec2::new(0., size * 0.14), size: full };
    frame.rounded(shade, size * 0.7, Color::new(0., 0., 0., 0.22));
    let foot = up + full.y - 1.;
    let points = [Vec2::new(mouth.x - tail * 0.55, foot), Vec2::new(mouth.x + tail * 0.55, foot), mouth];
    frame.canvas.draw_colored_polygon(&points, PAPER, &[], None);
    frame.rounded(rect, size * 0.7, PAPER);
    if let Some((name, color)) = name.filter(|(name, _)| !name.is_empty()) {
        let small = (size * 0.8).round();
        let wide = frame.text_width(name, small) + small * 1.3;
        let at = Vec2::new(left + size * 0.6, up - small * 0.75);
        frame.rounded(Rect2 { position: at, size: Vec2::new(wide, small * 1.45) }, small * 0.45, color);
        frame.text(name, at + Vec2::new(small * 0.65, small * 0.16), small, on(color));
    }
    for (row, line) in lines.iter().enumerate() {
        let y = up + pad.y + over + row as f32 * step;
        for word in line {
            say(frame, word, Vec2::new(left + pad.x + word.x, y), size, letters);
        }
    }
    frame.canvas.end_group();
    frame.canvas.draw_set_transform(Vec2::ZERO, 0., Vec2::ONE);
}

/// Words in lines that are not longer than `most`, and how long the longest is.
fn flow(frame: &Frame, text: &str, size: f32, most: f32) -> (Vec<Vec<Word>>, f32) {
    let space = frame.text_width("a a", size) - frame.text_width("aa", size);
    let (mut lines, mut x, mut first, mut longest) = (vec![Vec::new()], 0f32, 0, 0f32);
    for span in story::spans(text) {
        for part in span.text.split_inclusive(' ') {
            let word = part.trim_end();
            let wide = if word.is_empty() { 0. } else { frame.text_width(word, size) };
            if x > 0. && x + wide > most {
                lines.push(Vec::new());
                x = 0.;
            }
            let last = lines.len() - 1;
            lines[last].push(Word { span: Span { text: word.into(), ..span.clone() }, x, wide, first });
            longest = longest.max(x + wide);
            x += wide + if part.len() > word.len() { space } else { 0. };
            first += part.chars().count();
        }
    }
    (lines, longest)
}

fn say(frame: &mut Frame, word: &Word, at: Vec2, size: f32, letters: f32) {
    let Word { span, wide, first, .. } = word;
    let color = if span.strong { Color::rgb(0.76, 0.24, 0.14) } else { INK };
    let count = span.text.chars().count();
    if !(span.waves || span.shakes) && (first + count) as f32 <= letters {
        return frame.text(&span.text, at, size, color);
    }
    let mut before = String::new();
    for (i, letter) in span.text.chars().enumerate() {
        let there = (letters - (first + i) as f32).clamp(0., 1.);
        if there <= 0. {
            break;
        }
        let x = frame.text_width(&before, size).min(*wide);
        before.push(letter);
        let turn = frame.time * 5.5 - (first + i) as f64 * 0.6;
        let by = match (span.waves, span.shakes) {
            (true, _) => Vec2::new(0., real::sin(turn) as f32 * size * 0.09),
            (_, true) => {
                let seed = ((frame.time * 22.) as i64 * 31 + i as i64 * 17) as f64;
                Vec2::new(real::sin(seed * 12.9) as f32, real::sin(seed * 78.2) as f32) * f64::from(size * 0.05)
            }
            _ => Vec2::ZERO,
        };
        frame.text(&letter.to_string(), at + Vec2::new(x, 0.) + by, size, color.with_alpha(f64::from(there)));
    }
}
