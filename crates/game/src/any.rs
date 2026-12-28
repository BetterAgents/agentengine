//! A game without its type. What only reads or edits a game takes these, and is then compiled once, and not again for
//! every game. The tests here have more than forty.
use crate::bot::Bot;
use crate::frame::Frame;
use crate::game::{Game, Mouse, Settings};
use crate::player::Preferences;
use crate::view::View;
use agentengine_reflect::{Reader, Reflect, Shape, Shapes, Value};
use agentengine_scene::Map;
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
    fn view(&self) -> Option<View>;
    fn playtest(&self, bot: &mut Bot);
    /// A copy without the fields that no save has.
    fn copy_with(&self, reader: Reader) -> agentengine_core::Result<Box<dyn AnyGame>>;
    /// Another state of the same game.
    fn read(&self, value: &Value, reader: &mut Reader) -> Option<Box<dyn AnyGame>>;
    /// Go on from a state of the same game.
    fn put(&mut self, other: Box<dyn AnyGame>);
    /// Describe the interface. `commands` is a [`Commands`] of this game.
    fn ui(&self, ui: &mut Ui, commands: &mut Commands);
}

/// Commands for one kind of game.
pub(crate) struct Commands(Box<dyn AnyCommands>);

trait AnyCommands: Any {
    fn len(&self) -> usize;
    fn clear(&mut self);
    fn to_values(&self) -> Vec<Value>;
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
    fn append(&mut self, other: Box<dyn Any>) {
        self.append(&mut other.downcast::<Self>().expect(ONE_GAME));
    }
    fn fresh(&self) -> Box<dyn AnyCommands> {
        Box::new(Self::new())
    }
}

const ONE_GAME: &str = "both belong to one game";

impl Commands {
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
    fn view(&self) -> Option<View> {
        Game::view(self)
    }
    fn playtest(&self, bot: &mut Bot) {
        Game::playtest(self, bot);
    }
    fn copy_with(&self, reader: Reader) -> agentengine_core::Result<Box<dyn AnyGame>> {
        Ok(Box::new(agentengine_reflect::copy_with(self, reader)?.0))
    }
    fn read(&self, value: &Value, reader: &mut Reader) -> Option<Box<dyn AnyGame>> {
        Some(Box::new(G::from_value(value, reader)?))
    }
    fn put(&mut self, other: Box<dyn AnyGame>) {
        *self = *(other as Box<dyn Any>).downcast().expect(ONE_GAME);
    }
    fn ui(&self, ui: &mut Ui, commands: &mut Commands) {
        Game::ui(self, ui, commands.list_mut());
    }
}
