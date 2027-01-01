//! A game without its type. What only reads or edits a game takes these, and is then compiled once, and not again for
//! every game. The tests here have more than forty.
use crate::bot::Bot;
use crate::controls::Controls;
use crate::frame::Frame;
use crate::game::{Game, Mouse, Settings, Start, Step};
use crate::player::Preferences;
use crate::session::State;
use crate::view::View;
use agentengine_core::{Result, Tick};
use agentengine_reflect::{Reader, Reflect, Shape, Shapes, Value};
use agentengine_scene::Map;
use agentengine_sim::{Player, Replay};
use agentengine_ui::Ui;
use agentengine_world::{Types, World};
use std::any::{Any, TypeId};

/// What a game says before it has a state.
#[derive(Clone, Copy)]
pub(crate) struct GameKind {
    pub name: &'static str,
    pub id: TypeId,
    pub settings: fn(&mut Settings),
    pub types: fn(&mut Types),
    pub scenes: fn() -> Vec<String>,
    pub shape: fn(&mut Shapes) -> Shape,
    #[cfg(feature = "mods")]
    pub commands: fn(&mut Shapes) -> Shape,
}

impl GameKind {
    pub fn of<G: Game>() -> Self {
        Self {
            name: G::NAME,
            id: TypeId::of::<G>(),
            settings: G::settings,
            types: G::types,
            scenes: G::scenes,
            shape: G::describe,
            #[cfg(feature = "mods")]
            commands: G::Command::describe,
        }
    }
}

/// The state of any game. `&Session<G>` is also a `&Session<dyn AnyGame>`, so a function that takes the second can be
/// called with both.
pub(crate) trait AnyGame: Reflect + Any {
    fn map(&self) -> Option<&Map>;
    fn map_mut(&mut self) -> Option<&mut Map>;
    fn world(&self) -> Option<&World>;
    fn world_mut(&mut self) -> Option<&mut World>;
    fn draw(&self, frame: &mut Frame);
    fn mouse(&self) -> Mouse;
    fn preferences(&self) -> Preferences;
    fn language(&self) -> &str;
    fn view(&self) -> Option<View>;
    fn playtest(&self, bot: &mut Bot);
    /// A copy without the fields that no save has.
    fn copy_with(&self, reader: Reader) -> Result<Box<dyn AnyGame>>;
    /// Another state of the same game.
    fn read(&self, value: &Value, reader: &mut Reader) -> Option<Box<dyn AnyGame>>;
    /// The same from the bytes of a save.
    fn load_with(&self, bytes: &[u8], reader: Reader) -> Result<Box<dyn AnyGame>>;
    /// Go on from a state of the same game.
    fn put(&mut self, other: Box<dyn AnyGame>);
    /// Describe the interface. Like all `commands` here, these are of this game.
    fn ui(&self, ui: &mut Ui, commands: &mut Commands);
    fn controls(&self, input: &Controls, commands: &mut Commands);
    /// `step` has everything but the commands.
    fn step(&mut self, commands: &Commands, step: Step<'_, ()>);
    /// Add a command of a recording. One that this game does not have is left out.
    fn read_command(&self, bytes: &[u8], reader: Reader, commands: &mut Commands);
    /// How many parts this has as a command of the game, see [`held`](agentengine_reflect::held). A fault if it is none.
    #[cfg(feature = "mods")]
    fn check_command(&self, command: &Value, reader: &mut Reader) -> Result<usize>;
    /// What the game wants to remember of this tick.
    fn previous(&self) -> Option<Box<dyn Any>>;
    /// The first state of the same game.
    fn start(&self, start: &mut Start) -> Result<Box<dyn AnyGame>>;
    /// Play a recording up to the tick before `tick`, for as long as `goes_on` says so. Returns its last tick with what the
    /// player has kept and the state.
    fn play_until(
        &self,
        replay: &Replay,
        tick: Tick,
        goes_on: &mut dyn FnMut() -> bool,
    ) -> Option<(Tick, Value, Value)>;
}

/// Commands for one kind of game.
pub(crate) struct Commands(Box<dyn AnyCommands>);

trait AnyCommands: Any {
    fn len(&self) -> usize;
    fn clear(&mut self);
    fn to_values(&self) -> Vec<Value>;
    fn to_bytes(&self) -> Vec<Vec<u8>>;
    fn names(&self) -> Vec<String>;
    /// Take over what `other` has.
    fn append(&mut self, other: Box<dyn Any>);
    fn fresh(&self) -> Box<dyn AnyCommands>;
}

impl<C: Reflect + 'static> AnyCommands for Vec<C> {
    fn len(&self) -> usize {
        self.len()
    }
    fn clear(&mut self) {
        self.clear();
    }
    fn to_values(&self) -> Vec<Value> {
        self.iter().map(Reflect::to_value).collect()
    }
    fn to_bytes(&self) -> Vec<Vec<u8>> {
        self.iter().map(|command| command.to_save().to_string().into_bytes()).collect()
    }
    fn names(&self) -> Vec<String> {
        self.iter().filter_map(|command| agentengine_reflect::variant(command)).collect()
    }
    fn append(&mut self, other: Box<dyn Any>) {
        self.append(&mut other.downcast::<Self>().expect(ONE_GAME));
    }
    fn fresh(&self) -> Box<dyn AnyCommands> {
        Box::new(Self::new())
    }
}

const ONE_GAME: &str = "both belong to one game";

/// Somebody knows which game it is.
pub(crate) fn one_game<G: Game>(game: Box<dyn AnyGame>) -> G {
    *(game as Box<dyn Any>).downcast().expect(ONE_GAME)
}

impl Commands {
    /// What is there, and nothing stays.
    pub fn take(&mut self) -> Self {
        let none = self.fresh();
        std::mem::replace(self, none)
    }
    pub fn from_list<C: Reflect + 'static>(list: Vec<C>) -> Self {
        Self(Box::new(list))
    }
    pub fn of<G: Game>() -> Self {
        Self(Box::new(Vec::<G::Command>::new()))
    }
    /// None yet, for the same game.
    pub fn fresh(&self) -> Self {
        Self(self.0.fresh())
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn to_values(&self) -> Vec<Value> {
        self.0.to_values()
    }
    /// As a recording has them.
    pub fn to_bytes(&self) -> Vec<Vec<u8>> {
        self.0.to_bytes()
    }
    /// Of the variants, for those that have one.
    pub fn names(&self) -> Vec<String> {
        self.0.names()
    }
    pub fn append(&mut self, other: Self) {
        self.0.append(other.0);
    }
    pub fn list<C: 'static>(&self) -> &Vec<C> {
        (&*self.0 as &dyn Any).downcast_ref().expect(ONE_GAME)
    }
    pub fn list_mut<C: 'static>(&mut self) -> &mut Vec<C> {
        (&mut *self.0 as &mut dyn Any).downcast_mut().expect(ONE_GAME)
    }
}

impl<G: Game> AnyGame for G {
    fn map(&self) -> Option<&Map> {
        Game::map(self)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Game::map_mut(self)
    }
    fn world(&self) -> Option<&World> {
        Game::world(self)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Game::world_mut(self)
    }
    fn draw(&self, frame: &mut Frame) {
        Game::draw(self, frame);
    }
    fn mouse(&self) -> Mouse {
        Game::mouse(self)
    }
    fn preferences(&self) -> Preferences {
        Game::preferences(self)
    }
    fn language(&self) -> &str {
        Game::language(self)
    }
    fn view(&self) -> Option<View> {
        Game::view(self)
    }
    fn playtest(&self, bot: &mut Bot) {
        Game::playtest(self, bot);
    }
    fn copy_with(&self, reader: Reader) -> Result<Box<dyn AnyGame>> {
        Ok(Box::new(agentengine_reflect::copy_with(self, reader)?.0))
    }
    fn read(&self, value: &Value, reader: &mut Reader) -> Option<Box<dyn AnyGame>> {
        Some(Box::new(G::from_value(value, reader)?))
    }
    fn load_with(&self, bytes: &[u8], reader: Reader) -> Result<Box<dyn AnyGame>> {
        Ok(Box::new(agentengine_reflect::load_with::<G>(bytes, reader)?.0))
    }
    fn put(&mut self, other: Box<dyn AnyGame>) {
        *self = one_game(other);
    }
    fn ui(&self, ui: &mut Ui, commands: &mut Commands) {
        Game::ui(self, ui, commands.list_mut());
    }
    fn controls(&self, input: &Controls, commands: &mut Commands) {
        Game::controls(self, input, commands.list_mut());
    }
    fn step(&mut self, commands: &Commands, step: Step<'_, ()>) {
        step.run(self, commands.list());
    }
    fn read_command(&self, bytes: &[u8], mut reader: Reader, commands: &mut Commands) {
        commands.list_mut().extend(State::<G>::command(bytes, &mut reader));
    }
    #[cfg(feature = "mods")]
    fn check_command(&self, command: &Value, reader: &mut Reader) -> Result<usize> {
        // From its text, as whoever plays the recording reads it.
        State::<G>::command(command.to_string().as_bytes(), reader).map(|made| agentengine_reflect::held(&made, ""))
    }
    fn previous(&self) -> Option<Box<dyn Any>> {
        Game::previous(self).map(|game| Box::new(game) as Box<dyn Any>)
    }
    fn start(&self, start: &mut Start) -> Result<Box<dyn AnyGame>> {
        Ok(Box::new(G::new(start)?))
    }
    fn play_until(
        &self,
        replay: &Replay,
        tick: Tick,
        goes_on: &mut dyn FnMut() -> bool,
    ) -> Option<(Tick, Value, Value)> {
        let mut player = Player::<State<G>>::new(replay).ok()?;
        while player.tick().next() < tick {
            player.step().ok()?;
            if !goes_on() {
                return None;
            }
        }
        Some((player.tick(), player.sim().kept.to_json(), player.sim().game.to_save()))
    }
}

/// Something that depends on the type of the game, kept by somebody who does not know it.
#[derive(Default)]
pub(crate) struct Held(Option<Box<dyn Any>>);

impl Held {
    pub fn is_some(&self) -> bool {
        self.0.is_some()
    }
    pub fn clear(&mut self) {
        self.0 = None;
    }
    pub fn put<T: 'static>(&mut self, one: Box<T>) {
        self.0 = Some(one);
    }
    pub fn take<T: 'static>(&mut self) -> Option<Box<T>> {
        self.0.take().map(|one| one.downcast().expect(ONE_GAME))
    }
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.0.as_deref().map(|one| one.downcast_ref().expect(ONE_GAME))
    }
    pub fn get_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.0.as_deref_mut().map(|one| one.downcast_mut().expect(ONE_GAME))
    }
}
