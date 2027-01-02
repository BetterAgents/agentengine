//! From a session to a picture. The first half needs no graphics card, the second is all of it.
use crate::any::AnyGame;
use crate::effects::{Effects, Spray};
use crate::figures;
use crate::focus;
use crate::frame::{self, Frame, Marks};
use crate::framing::{self, Framed};
use crate::game::Mouse;
use crate::letters::{Letters, OWN};
use crate::library::Library;
use crate::look::{Camera, Light, Sky, Smoothing};
use crate::map_shaders::{Brings, Own, Reach};
use crate::menu::{Menu, append};
use crate::paint::{self, press};
use crate::plane;
use crate::portrait::{self, Second};
use crate::probes;
use crate::rig;
use crate::saves;
use crate::session::{Live, Session};
use crate::sky::{Lit, Weather};
use crate::sound::Ear;
use crate::stage::{Item, Stage, around, has_scene, lighting::vectors};
use crate::veil::Line;
use crate::view::{self, Eye, Sight};
mod cells;
#[cfg(not(feature = "packaged"))]
mod findings;
#[cfg(not(feature = "packaged"))]
mod measured;
#[cfg(not(feature = "packaged"))]
mod passes;
#[cfg(all(feature = "remote", not(feature = "packaged")))]
pub mod reference;
mod screen;
pub(crate) mod split;
pub(crate) mod steer;
mod temporal;
use agentengine_canvas::{Align, Canvas, Draw, Fonts, Image, StyleBox, Tessellator};
use agentengine_core::{Aabb, Color, Fault, Rect2, Result, Transform2D, Vec2, Vec3, Vec4};
use agentengine_gpu::{Coming, Gpu, Graph};
use agentengine_particles::FlatEye;
use agentengine_reflect::{Value, json};
use agentengine_render::canvas::{CanvasPass, Layer};
use agentengine_render::{LampQuality, Quality, RayReport, Renderer, Scene, Target, Texture, View};
use agentengine_sprite::{self as sprite, SpriteRenderer, View2};
use agentengine_world::{Entity, Transform2, World};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

#[cfg(not(feature = "packaged"))]
pub use agentengine_render::{Asked, Values};
#[cfg(not(feature = "packaged"))]
pub(crate) use findings::{arrives, brightness};
#[cfg(not(feature = "packaged"))]
pub use measured::Measured;

/// The format of every picture of the renderer.
pub(crate) const OUTPUT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A rectangle of a picture that is `zoom` times as large as it would be, in the pixels of that large one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub corner: [u32; 2],
    pub size: [u32; 2],
    pub zoom: f64,
}

impl Part {
    /// How large all of it is.
    pub fn whole(&self, size: [u32; 2]) -> [u32; 2] {
        size.map(|side| (f64::from(side) * self.zoom).round().max(1.) as u32)
    }
}

/// What to show, and how large.
#[derive(Clone, Debug)]
pub struct Shot {
    pub size: [u32; 2],
    /// Return this part. It is as sharp as a picture of its own. A lens can also
    /// need its surroundings, and the automatic meters need the whole view.
    pub part: Option<Part>,
    /// The mean of so many pictures of a scene, each a part of a pixel beside the others. 1 is a picture as in a window.
    /// Only [`Host::take`](crate::host::Host::take) knows it.
    pub fine: u32,
    /// Only for a deliberate capture. Reconstruct this same instant 1 to 64 times with fresh history.
    pub settled: Option<u32>,
    /// Of the rows that the scene can have, those that it gets in a window that steers itself. 1 is all of them.
    pub steered: f64,
    pub sight: Sight,
    pub overlays: Vec<String>,
    /// Between the tick before, 0, and the last one, 1.
    pub weight: f64,
    /// See [`Frame::motion`].
    pub motion: Vec2,
    /// Equal states give equal pictures, whatever was drawn before.
    pub exact: bool,
    /// Only the scene: nothing that the game draws over it, no interface and no marks. A game without a scene is drawn
    /// by nothing else, so there it stays.
    pub bare: bool,
    /// Whether it has the grain of its sky. Each tick has another one, so whoever compares pictures leaves it out.
    pub grain: bool,
    /// Written into a corner.
    pub caption: String,
    /// In the middle, over everything: why the game stands still.
    pub notice: String,
    /// Only the view of this player, as if they were alone, or with 0 the first view. Without it a split screen has all
    /// of them.
    pub player: Option<usize>,
}

impl Shot {
    pub fn new(size: [u32; 2]) -> Self {
        Self {
            size,
            part: None,
            fine: 1,
            settled: None,
            steered: 1.,
            sight: Sight::Game,
            overlays: Vec::new(),
            weight: 1.,
            motion: Vec2::ZERO,
            exact: true,
            bare: false,
            grain: true,
            caption: String::new(),
            notice: String::new(),
            player: None,
        }
    }
    /// The same of a split screen, but only its first view, for somebody who looks into one scene with one eye.
    pub fn first(size: [u32; 2]) -> Self {
        Self { player: Some(0), ..Self::new(size) }
    }
}

/// The overlays of this crate. A game can have more, see [`Frame::overlay`].
pub const OVERLAYS: [&str; 19] = [
    "names",
    "bounds",
    "axes",
    "physics",
    "nav",
    "bones",
    "lights",
    "probes",
    "grid",
    "cells3",
    "soft-shadows",
    "mirrors",
    "polish",
    "blockers",
    "motion",
    "upscale",
    "rays",
    "sound",
    "textures",
];
/// What a person sees with F3, one after the other.
pub const STAGES: [&[&str]; 2] = [&["names", "bounds"], &["physics", "nav", "bones", "lights"]];

/// What is drawn around a part, compared to the height of the whole picture, when light spreads: a lamp beside the part
/// lights it up too, and what a lens blurs gets into it. What comes from further away is hardly seen.
const AROUND: f64 = 0.125;
/// A side is not made larger than this for it.
const WIDEST: u32 = 4096;
/// A part begins on such a step, so that the levels of the light lie as in the whole picture.
const STEP: u32 = 64;

/// This part with what lights it up.
fn widened(part: Part, whole: [u32; 2], moving: bool) -> Part {
    // The shutter can also look across a moving silhouette, up to ten radii.
    let margin = if moving { 160 } else { 0 };
    let more = margin.max((f64::from(whole[1]) * AROUND) as u32);
    let mut wide = part;
    for i in 0..2 {
        let more = more.min(WIDEST.saturating_sub(part.size[i]) / 2);
        let begin = part.corner[i].saturating_sub(more) / STEP * STEP;
        let end = (part.corner[i] + part.size[i] + more).next_multiple_of(STEP).min(whole[i]);
        (wide.corner[i], wide.size[i]) = (begin, end - begin);
    }
    wide
}

/// Everything that makes a picture, before the graphics card.
pub struct Composed {
    /// The poses of a picture for the window, if it has vectors.
    pub(crate) figures: vectors::Figures,
    /// What is drawn.
    pub size: [u32; 2],
    /// Where that begins which somebody wants to have of it, and how large it is, if it is not all.
    pub keep: Option<([u32; 2], [u32; 2])>,
    /// Of the game, when this picture is not its own.
    own_view: Option<Own>,
    /// So much further to the right and down, in pixels, is the scene seen.
    pub shift: [f64; 2],
    /// The size of the whole picture and where this one begins in it, if it is only a part.
    pub whole: Option<([u32; 2], [u32; 2])>,
    /// Where the scene is seen from. `None` for a flat game.
    pub eye: Option<Eye>,
    /// How that place was found, if somebody has asked for one.
    pub framed: Option<Framed>,
    pub lit: Option<Lit>,
    /// `None` is up to the settings of the game.
    pub smoothing: Option<Smoothing>,
    pub piece_detail: crate::PieceDetail,
    /// Upper bound on the 3D view alone, or zero for native.
    pub render_height: u32,
    /// Reconstruction applies only to the player's window and explicit settled captures.
    upscale: crate::Upscale,
    settled: Option<u32>,
    shows_upscale: bool,
    /// Prepare on first load, even if this display is smaller or the player chose Native.
    prepare_enlargement: bool,
    /// How small a part of its rows the scene can get, if the window steers that itself.
    pub(crate) lowest: Option<f64>,
    /// The sky asks for rays by name, so `drawn` says when the card has none.
    names_rays: bool,
    /// See [`Sky::lamps`].
    pub lamps: u32,
    pub background: Color,
    pub time: f64,
    /// The function of the game over the picture.
    screen: Option<crate::screen::Called>,
    /// What the game has drawn, then the marks, the overlays and the caption.
    pub canvas: Canvas,
    /// How many commands of the canvas are the game's.
    pub own: usize,
    /// From the canvas to pixels.
    pub place: Transform2D,
    /// How a flat world lies on the canvas.
    pub flat: Option<crate::Flat>,
    /// From where the sprites are seen. `None` without any.
    pub look: Option<View2>,
    pub overlay: sprite::Overlay,
    /// Whether the probes are drawn over it. Only the renderer knows their light.
    pub shows_probes: bool,
    pub shows_rays: bool,
    pub weight: f64,
    /// How many commands of the canvas belong to a flat world, which particles are in front of.
    pub split: usize,
    pub images: BTreeSet<String>,
    /// What the game has painted for the things in the scene, as far as somebody shows it.
    pub sheets: Vec<paint::Sheet>,
    /// Pictures of the same scene inside this one.
    pub seconds: Vec<Second>,
    pub faults: Vec<Fault>,
    /// The pointer that `draw` has asked for.
    cursor: Option<String>,
    /// The views of a split screen. Then this picture has no eye of its own, and is what lies over them.
    pub(crate) panes: Vec<split::Pane>,
    /// It is drawn over the views, which are there.
    divided: bool,
    /// It is one of them.
    pub(crate) pane: bool,
}

impl Composed {
    /// Nothing but this canvas.
    fn plain(size: [u32; 2], canvas: Canvas, place: Transform2D) -> Self {
        Self {
            figures: vectors::Figures::new(),
            size,
            keep: None,
            shift: [0.; 2],
            whole: None,
            eye: None,
            framed: None,
            lit: None,
            own_view: None,
            smoothing: None,
            upscale: crate::Upscale::Off,
            settled: None,
            shows_upscale: false,
            piece_detail: crate::PieceDetail::default(),
            names_rays: false,
            prepare_enlargement: false,
            lowest: None,
            render_height: 0,
            lamps: 0,
            background: Color::BLACK,
            time: 0.,
            screen: None,
            own: canvas.commands.len(),
            canvas,
            place,
            flat: None,
            look: None,
            overlay: sprite::Overlay::default(),
            shows_probes: false,
            shows_rays: false,
            weight: 1.,
            split: 0,
            images: BTreeSet::new(),
            sheets: Vec::new(),
            seconds: Vec::new(),
            faults: Vec::new(),
            cursor: None,
            panes: Vec::new(),
            divided: false,
            pane: false,
        }
    }
    /// Whether no part of it shows a scene.
    pub(crate) fn is_flat(&self) -> bool {
        self.eye.is_none() && self.panes.iter().all(|pane| pane.picture.eye.is_none())
    }
    /// For the renderer.
    fn view(&self, target: &Texture) -> Option<View> {
        let (eye, lit) = (self.eye.as_ref()?, self.lit.as_ref()?);
        let target = Target::Texture(target.clone());
        Some(View { projection: self.projection(eye), ..seen(eye, lit, self.time, target) })
    }
    /// The size of the picture that comes of it.
    pub fn kept(&self) -> [u32; 2] {
        self.keep.map_or(self.size, |(_, size)| size)
    }
    /// The flat world as the sprite renderer and its questions take it.
    pub fn plane<'a>(&self, live: Live<'a>, art: &'a sprite::Art) -> Option<sprite::Shot<'a>> {
        let (look, world) = (self.look?, live.world?);
        let shot = sprite::Shot::new(world, art, self.size).view(look).between(live.past, self.weight);
        let shot = shot.time(self.time).overlay(self.overlay);
        Some(if self.eye.is_some() { shot.over() } else { shot })
    }
    /// From where it is heard: once for each player whose view shows a world. Nobody listens at a map from above.
    pub fn ears(&self) -> Vec<Ear> {
        if self.panes.is_empty() {
            return vec![ear(self.eye.as_ref(), self.flat_eye())];
        }
        let players = self.panes.iter().filter(|pane| pane.player > 0);
        let views = players.map(|pane| ear(pane.picture.eye.as_ref(), pane.picture.flat_eye()));
        let ears: Vec<Ear> = views.filter(|ear| *ear != Ear::Nowhere).collect();
        if ears.is_empty() { vec![Ear::Nowhere] } else { ears }
    }
    /// Keep only a part.
    fn cut(&mut self, part: Part) {
        let [x, y] = part.corner;
        self.whole = Some((self.size, part.corner));
        self.size = part.size;
        self.place.origin -= Vec2::new(x as f32, y as f32);
        self.look = self.look.map(|look| look.part(part.corner, part.size));
    }
    /// Through the camera of the scene, onto this part of the picture.
    fn projection(&self, eye: &Eye) -> agentengine_render::Projection {
        let pixels = |size: [u32; 2]| size.map(f64::from);
        if self.whole.is_none() && self.shift == [0.; 2] {
            return eye.projection();
        }
        let (whole, corner) = self.whole.unwrap_or((self.size, [0; 2]));
        let corner = [0, 1].map(|i| f64::from(corner[i]) + self.shift[i]);
        eye.projection().part(pixels(whole), corner, pixels(self.size))
    }
    fn flat_eye(&self) -> Option<FlatEye> {
        flat_eye(self.look, self.flat.filter(|_| self.eye.is_none()), self.place, self.size)
    }
}

/// From where a flat world is seen, whether a camera shows it or the game draws it by itself.
fn flat_eye(look: Option<View2>, flat: Option<crate::Flat>, place: Transform2D, size: [u32; 2]) -> Option<FlatEye> {
    let seen = look.map(|look| look.drawn()).map(|look| FlatEye {
        center: look.focus(),
        height: look.size[1] as f32 / look.scale,
        degrees: look.degrees,
        size: look.size,
    });
    seen.or_else(|| flat.map(|flat| plane::flat_eye(&flat, place, size)))
}

fn ear(eye: Option<&Eye>, flat: Option<FlatEye>) -> Ear {
    match (eye, flat) {
        (Some(eye), _) => Ear::Space(eye.place),
        (None, Some(eye)) => Ear::Flat { center: eye.center, height: eye.height },
        (None, None) => Ear::Nowhere,
    }
}

fn entity(world: &World, name: &str) -> Result<Entity> {
    world.find(name).ok_or_else(|| Fault::new(format!("there is no entity `{name}`")))
}

type Skins = std::collections::BTreeSet<(agentengine_render::skin::Blend, bool)>;

struct MapShaders {
    name: String,
    files: u64,
    /// A prefab that comes later is not among the files of the map.
    scenes: Arc<agentengine_scene::Scenes>,
    reach: Arc<Reach>,
    version: u32,
    names: Arc<[String]>,
    skins: Skins,
    pieces: bool,
    budget: agentengine_render::StreamBudget,
    /// Whether mods are among those who bring something.
    has_code: bool,
    /// A mod can write any sky, and no list can hold them all. Then a new one compiles what it needs when it comes.
    any_sky: bool,
}

/// What mods can bring into a game without a map.
struct Brought {
    names: Vec<String>,
    reach: Reach,
}
impl Brought {
    fn new(brings: &Brings) -> Self {
        let mut reach = Reach::default();
        reach.open(brings);
        Self { names: crate::map_shaders::brought(brings), reach }
    }
}

/// Does all of the work that needs no graphics card.
pub struct Composer {
    pub library: Library,
    pub stage: Stage,
    map: Option<MapShaders>,
    brought: Option<Brought>,
    fonts: Option<Fonts>,
    letters: Letters,
    /// How often somebody has used the fonts since they were made.
    used: u32,
    pub(crate) weather: Weather,
    /// Those of the views after the first one, as far as `draw` has given them another sky.
    weathers: Vec<Weather>,
    /// For which of several views the stage is set.
    turned: Option<split::Turn>,
}

/// Of the interface in a window of this size, in units of the canvas.
fn unit(size: [u32; 2], wanted: f32, canvas: [f32; 2]) -> f32 {
    crate::menu::scale(size, wanted) / frame::scale(size, canvas.into()) as f32
}

fn on(mut look: View2, background: Color) -> View2 {
    look.background = background;
    look
}

/// The camera of this player, or with 0 the one that is seen.
pub fn camera(world: &World, who: u8, places: &crate::places::Places, weight: f64) -> Option<Eye> {
    rig::seen(world, who).map(|(entity, lens)| Eye { place: places.global(world, entity, weight), lens: *lens })
}

/// What is said of a scene in which somebody walks and nobody looks. The critic knows it by these words.
pub(crate) const BLIND: &str = "no entity has a camera, so the picture shows the whole scene";
/// Whether somebody walks in this world, and nothing in it is a camera.
pub(crate) fn is_blind(world: &World) -> bool {
    world.first::<Camera>().is_none()
        && (world.find("player").is_some()
            || world.entities().any(|one| crate::motion::record::walk(world, one).is_some()))
}
pub(crate) fn blind() -> Fault {
    Fault::new(format!("warning: {BLIND}"))
        .fix("write `[entities.camera]`, `camera = { lens = 35 }` and `rig = { target = \"player\" }` in the scene")
}

impl Composer {
    pub fn new(library: Library) -> Self {
        Self {
            library,
            stage: Stage::default(),
            map: None,
            brought: None,
            fonts: None,
            letters: Letters::default(),
            used: 0,
            weather: Weather::default(),
            weathers: Vec::new(),
            turned: None,
        }
    }

    /// A run recorded before a file edit has its own models, textures and
    /// map shader set. Keep the live stage intact for when the run ends.
    #[cfg(feature = "mods")]
    pub(crate) fn select(&mut self, library: &Library) -> Option<Self> {
        if self.library.same_picture_files(library) {
            return None;
        }
        Some(std::mem::replace(self, Self::new(library.clone())))
    }

    /// Reading the fonts takes a few milliseconds, which a game without a picture does not spend.
    pub fn fonts(&mut self) -> Result<&mut Fonts> {
        if self.fonts.is_none() {
            self.fonts = Some(self.letters.fonts(&self.library)?);
            self.used = 0;
        }
        self.fonts.as_mut().ok_or_else(|| Fault::new("no fonts"))
    }

    /// The same with the files that the theme of this game names, as they are now.
    pub fn fonts_for(&mut self, session: &Session<dyn AnyGame>) -> Result<&mut Fonts> {
        // A mod can change the theme.
        #[cfg(feature = "mods")]
        let _tables = session.base().tables();
        self.used = self.used.saturating_add(1);
        // The font of a mod has room for so many letters. Then it starts again, but not for every picture.
        let is_crowded = self.used > 1200 && self.fonts.as_ref().is_some_and(Fonts::is_crowded);
        if self.letters.look(session.settings.theme, session.state.game.language(), &self.library) || is_crowded {
            self.fonts = None;
        }
        self.fonts()
    }

    /// `menus` are the interfaces over the picture, from below, with the size that they were described for.
    pub fn compose(
        &mut self,
        session: &Session<dyn AnyGame>,
        shot: &Shot,
        menus: &[(&Menu, [u32; 2])],
    ) -> Result<Composed> {
        self.compose_for(session, shot, menus, false)
    }

    pub(crate) fn compose_for(
        &mut self,
        session: &Session<dyn AnyGame>,
        shot: &Shot,
        menus: &[(&Menu, [u32; 2])],
        window: bool,
    ) -> Result<Composed> {
        let is_game = shot.sight == Sight::Game && !shot.overlays.iter().any(|name| name == "cells3");
        let views = session.world().filter(|_| is_game).map_or_else(|| vec![0], rig::views);
        let who = match shot.player {
            None if views.len() > 1 => {
                shot.check_settled()?;
                return self.divide(session, shot, menus, window, &views);
            }
            None | Some(0) => views[0],
            Some(who) => u8::try_from(who).unwrap_or(rig::NOBODY),
        };
        Ok(self.compose_view(session, shot, menus, window, who, None)?.0)
    }

    /// What `who` sees, in a picture of their own or in one of several views.
    fn compose_view(
        &mut self,
        session: &Session<dyn AnyGame>,
        shot: &Shot,
        menus: &[(&Menu, [u32; 2])],
        window: bool,
        who: u8,
        pane: Option<split::Place>,
    ) -> Result<(Composed, Option<split::Turn>)> {
        shot.check_settled()?;
        #[cfg(feature = "mods")]
        let _tables = session.base().tables();
        let size = shot.part.map_or(shot.size, |part| part.whole(shot.size));
        if shot.settled.is_some() && shot.part.is_some() && size.into_iter().any(|n| n > WIDEST) {
            return Err(Fault::new(format!("The full settled view exceeds {WIDEST} pixels on a side"))
                .fix("Reduce --zoom or --size so the whole view fits before cropping"));
        }
        let enlarge = |look: View2| shot.part.map_or(look, |part| look.enlarge(part.zoom, size));
        let (game, wanted) = (&session.state.game, session.preferences());
        let map = game.map();
        let show_cells = shot.sight == Sight::Map || shot.overlays.iter().any(|name| name == "cells3");
        let need_map = || {
            map.ok_or_else(|| {
                Fault::new("the `map` view and the `cells3` overlay need a map, but this game has none")
                    .fix("return the map from Game::map, or use `--view game` without `--overlay cells3`")
            })
        };
        // There may be no camera or meshes at all until the first arrival.
        let world = if show_cells { Some(&need_map()?.world) } else { session.world() };
        let scene = world.filter(|world| show_cells || has_scene(world));
        let scale = frame::scale(size, session.settings.canvas.into());
        let extent = Vec2::new((f64::from(size[0]) / scale) as f32, (f64::from(size[1]) / scale) as f32);
        let aspect = f64::from(size[0]) / f64::from(size[1].max(1));
        if let Some(world) = world {
            self.library.prepare(world);
        }
        if let Some(map) = map {
            let version = self.library.version();
            if self.map.as_ref().is_none_or(|known| {
                known.files != map.files_hash()
                    || known.name != map.name()
                    || known.version != version
                    || known.has_code != session.has_code()
                    || !Arc::ptr_eq(&known.scenes, &session.base().scenes)
            }) {
                let brings = session.brings();
                let brings = brings.as_ref();
                self.map = Some(MapShaders {
                    name: map.name().to_owned(),
                    files: map.files_hash(),
                    scenes: session.base().scenes.clone(),
                    reach: Reach::of(session.base(), map, brings)?.into(),
                    version,
                    names: crate::map_shaders::names(session.base(), map, brings)?.into(),
                    skins: figures::skins(&self.library),
                    pieces: !session.base().library.list(agentengine_assets::Kind::Pieces, "").is_empty(),
                    budget: session.settings.streaming,
                    has_code: brings.is_some(),
                    any_sky: brings
                        .is_some_and(|brings| brings.has(<crate::Sky as agentengine_reflect::Component>::NAME)),
                });
            }
        } else {
            self.map = None;
            crate::distant::Distant::clear(&mut self.stage);
        }
        if map.is_some() || !session.has_code() {
            self.brought = None;
        } else if self.brought.is_none() {
            self.brought = session.brings().as_ref().map(Brought::new);
        }
        // A camera that follows somebody, for the player. Whoever looks from elsewhere sees it where the tick put it.
        let captured = game.mouse() == Mouse::Captured;
        let motion = if captured { shot.motion } else { Vec2::ZERO };
        let follows = scene
            .filter(|_| shot.sight == Sight::Game)
            .and_then(|_| rig::shown(game, who, &self.library, shot.weight, motion, wanted.shake));
        session.places.camera.set(follows.as_ref().map(|one| (one.camera, one.place)));
        let mut shown = Vec::new();
        if let Some(world) = scene {
            shown = figures::shown(world, &self.library, &session.poses, shot.weight, session.tick);
            self.stage.unseen = follows.as_ref().and_then(|one| Some([one.unseen?, one.camera]));
            self.stage.thin = follows.as_ref().and_then(|one| Some(([one.thin?.0, one.camera], one.thin?.1)));
            self.stage.fading = follows.as_ref().and_then(|one| {
                let (target, radius) = one.fades?;
                let feet = session.places.global(world, target, shot.weight).origin;
                Some((Line { eye: one.eye.place.origin, feet, radius: radius.into() }, [target, one.camera]))
            });
            self.stage.scenery.tick = session.tick.0 as f64 - (1. - shot.weight);
        }
        let art = self.library.art();
        let mut look = world.filter(|world| plane::has_plane(world)).map(|world| {
            let own = sprite::Shot::new(world, &art, shot.size).between(&session.past, shot.weight);
            let own = match sprite::seen(world, who) {
                Some(camera) => own.camera(camera),
                None => own,
            };
            let look = enlarge(own.shaking(wanted.shake).look());
            let own = world.all::<sprite::Camera2>().any(|(_, camera)| camera.active);
            if own { look } else { on(look, session.settings.background) }
        });
        let sky = scene.and_then(|world| world.first::<Sky>()).map_or_else(Sky::default, |(_, sky)| sky.clone());
        let screen = world.and_then(|world| world.first::<crate::PostProcess>()).map(|(_, screen)| screen.clone());
        let tick = session.tick.seconds() - (1. - shot.weight) * agentengine_core::Tick::DT;
        self.fonts_for(session)?;
        let Some(fonts) = &mut self.fonts else { return Err(Fault::new("no fonts")) };
        let now = game.view().unwrap_or_default();
        // That of the game is of the first player.
        let is_own = pane.is_some() || shot.player.is_some_and(|who| who > 0);
        let view = match &follows {
            // The game has no other view than this camera.
            Some(one) if is_own || rig::view(world, who) == Some(now) => one.view,
            _ => {
                let view = view::View::between(session.view.as_ref().unwrap_or(&now), &now, shot.weight);
                if captured { view.followed(shot.motion) } else { view }
            }
        };
        let eye = follows.map(|one| one.eye);
        let mut frame = Frame {
            canvas: Canvas::default(),
            size: extent,
            player: if who == rig::NOBODY { 0 } else { who.into() },
            unit: match &pane {
                Some(pane) => pane.unit(session.settings.canvas),
                None => unit(menus.first().map_or(size, |(_, size)| *size), wanted.interface, session.settings.canvas),
            },
            tick: session.tick,
            time: tick.max(0.),
            weight: shot.weight,
            view,
            motion: shot.motion,
            eye: eye.or_else(|| scene.and_then(|world| camera(world, who, &session.places, shot.weight))),
            pointer: session.controls.points().then(|| match &pane {
                Some(pane) => pane.pointer(session.controls.pointer(), session.settings.canvas),
                None => session.controls.pointer(),
            }),
            sky,
            post_process: screen,
            background: session.settings.background,
            preferences: wanted,
            languages: session.settings.languages.map(|texts| (texts, session.state.game.language())),
            kept: &session.state.kept,
            grip: if matches!(who, 1..=8) { session.grip().player(who.into()) } else { session.grip() },
            cursors: session.settings.cursors,
            cursor: None,
            faults: Vec::new(),
            marks: session.marks.clone(),
            overlays: &shot.overlays,
            world,
            places: &session.places,
            before: session.previous.as_deref(),
            images: Vec::new(),
            paints: Vec::new(),
            library: &self.library,
            flat: look.map(|look| plane::on_canvas(&look, scale)),
            split: 0,
            fonts: std::cell::RefCell::new(fonts),
        };
        let original_eye = frame.eye;
        crate::crash::guard(|| session.state.game.draw(&mut frame))
            .map_err(|fault| Fault { cause: format!("{} while it drew", fault.cause), ..fault })?;
        let Frame {
            mut canvas,
            eye,
            mut sky,
            post_process: screen,
            background,
            mut marks,
            images,
            paints,
            mut flat,
            mut split,
            cursors,
            cursor,
            faults: told,
            ..
        } = frame;
        self.library.papers().lay(&paints);
        sky = sky.with_style();
        // Game::draw may have supplied another sky. The geometry and lights must use
        // the very same settings as the sky that appears in the picture.
        if let Some(world) = scene {
            self.stage.sync_map(
                (world, &sky, map, [session.settings.cull_rooms, session.settings.map_occlusion]),
                &session.places,
                shot.weight,
                &shown,
                &self.library,
                shot.exact,
            );
            if let Some(map) = map {
                crate::distant::Distant::sync(
                    &mut self.stage,
                    session.base(),
                    map,
                    sky.foliage == Some(true),
                    shot.exact,
                )?;
            }
        }
        if shot.bare && (scene.is_some() || look.is_some()) {
            canvas.clear();
            marks = Marks::default();
            split = 0;
        }
        let known = || {
            session
                .settings
                .overlays
                .iter()
                .map(String::as_str)
                .chain(OVERLAYS)
                .chain(plane::OVERLAYS)
                .chain(agentengine_animation::OVERLAYS)
        };
        if let Some(name) = shot.overlays.iter().find(|name| !known().any(|own| own == *name)) {
            return Err(
                Fault::new(format!("there is no overlay `{name}`")).fix(agentengine_reflect::closest(name, known()))
            );
        }
        let mut faults = self.library.take_faults();
        faults.append(&mut self.stage.faults);
        faults.append(&mut self.stage.mirrored);
        faults.extend(told);
        if let (Sight::Free { eye, .. }, Some(world)) = (&shot.sight, scene) {
            faults.extend(crate::ground::below_ground(world, *eye, &self.library));
        }

        let mut place =
            Transform2D { x: Vec2::new(scale as f32, 0.), y: Vec2::new(0., scale as f32), origin: Vec2::ZERO };
        let bounds = self.stage.bounds();
        let whole = bounds.unwrap_or(Aabb::new(Vec3::splat(-1.), Vec3::splat(2.)));
        let usual = || eye.unwrap_or_else(|| view::fit(whole, view::SIDES[0].1, aspect));
        // Another view shows the ways to the ear of the game, not to its own eye.
        let shows_sound = shot.overlays.iter().any(|name| name == "sound");
        let ear = shows_sound.then(|| ear(scene.map(|_| usual()).as_ref(), flat_eye(look, flat, place, size)));
        // Another view of the flat world, or of the scene without it.
        let flat_sight = match (&shot.sight, world, look) {
            (_, _, None) | (_, None, _) | (Sight::Game, ..) => None,
            (Sight::Entity(name), Some(world), Some(old)) => {
                let entity = world.find(name).filter(|entity| scene.is_none() || plane::is_flat(world, *entity));
                entity.map(|entity| on(enlarge(plane::near(world, &art, shot.size, entity)), old.background))
            }
            (Sight::All, Some(world), Some(old)) if scene.is_none() => {
                Some(on(enlarge(plane::whole(world, &art, shot.size)), old.background))
            }
            (Sight::Flat { center, height }, _, Some(old)) => {
                Some(on(enlarge(View2::new(*center, *height, shot.size)), old.background))
            }
            _ => None,
        };
        if shot.sight != Sight::Game && look.is_some() {
            canvas.clear();
            split = 0;
            look = flat_sight;
            flat = look.map(|look| plane::on_canvas(&look, scale));
        }
        let scene = scene.filter(|_| flat_sight.is_none());
        let mut framed = None;
        let eye = match (scene, &shot.sight) {
            (None, Sight::Framed(framing)) => {
                return Err(Fault::new(
                    "a camera finds its place in a scene with `mesh` and `transform`, and this game is flat",
                )
                .fix(format!("`--view {0}` is near it, and `--around {0}` a part of the picture", framing.frame)));
            }
            (None, Sight::Game) => None,
            (None, _) if look.is_some() => None,
            (None, Sight::Entity(name)) => {
                // Nearer to the place of the entity on the canvas.
                let at = world.and_then(|w| w.get::<Transform2>(w.find(name)?)).map(|t| t.position);
                let (Some(at), Some(flat)) = (at, flat) else {
                    return Err(Fault::new(format!("`{name}` has no place in this flat picture"))
                        .fix("give it a `Transform2` and draw with `frame.flat`, or leave out the view"));
                };
                let nearer = 3.;
                let middle = Vec2::new(size[0] as f32, size[1] as f32) * 0.5;
                place = Transform2D { x: place.x * nearer, y: place.y * nearer, origin: Vec2::ZERO };
                place.origin = middle - place * flat.to_canvas(at);
                None
            }
            (None, _) => {
                return Err(Fault::new("this game is flat and has nothing to look at from there")
                    .fix("leave out the view, or name an entity"));
            }
            (Some(world), sight) => {
                if *sight != Sight::Game {
                    canvas.clear();
                } else {
                    faults.extend((eye.is_none() && is_blind(world)).then(blind));
                    faults.extend(rig::seen(world, who).and_then(|(_, lens)| focus::idle(lens, sky.autofocus)));
                }
                Some(match sight {
                    Sight::Map => cells::above(need_map()?, aspect),
                    Sight::Game if show_cells && eye.is_none() && bounds.is_none() => cells::above(need_map()?, aspect),
                    Sight::Game => usual(),
                    Sight::Side(direction) => view::fit(whole, *direction, aspect),
                    Sight::All => view::fit(whole, view::SIDES[0].1, aspect),
                    Sight::Flat { .. } => {
                        return Err(Fault::new("this game has no flat world")
                            .fix(r#"look from a place: {"eye": [0, 3, 8], "target": [0, 1, 0]}"#));
                    }
                    Sight::Alone(what) => return Err(only_drawn(what)),
                    Sight::Free { eye, target, fov } => Eye::looking(*eye, *target, Camera::fov(*fov)),
                    Sight::Plan(name) => {
                        view::plan(world.find(name).map_or(Vec3::ZERO, |one| world.global(one).origin))
                    }
                    Sight::Entity(name) => self.near(session, world, name, aspect, shot.weight)?,
                    Sight::Orbit { around, degrees } => {
                        let whole = match around {
                            Some(name) => {
                                let entity = entity(world, name)?;
                                self.around(world, entity, session.places.global(world, entity, shot.weight).origin)
                            }
                            None => whole,
                        };
                        view::fit(whole, view::turned(*degrees), aspect)
                    }
                    Sight::Through(eye) => *eye,
                    Sight::Framed(framing) => {
                        let around = framing::Around {
                            stage: &self.stage,
                            world,
                            places: &session.places,
                            poses: &session.poses,
                            weight: shot.weight,
                            library: &self.library,
                        };
                        // A part of the picture is taken from the same place.
                        framed.insert(framing::find(framing, &around, shot.size)?).eye
                    }
                })
            }
        };
        if let Some(world) = world {
            self.overlay(world, session, shot, eye.is_some(), look.is_none() && flat.is_some(), &mut marks);
        }
        if let Some(ear) = ear {
            crate::overlays::sound::draw(session, ear, shot.sight == Sight::Game, &self.library, &mut marks);
        }
        // The fog is made for the player, who is not as far away as somebody who sees all.
        let far = matches!(shot.sight, Sight::Side(_) | Sight::All | Sight::Map | Sight::Plan(_) | Sight::Orbit { .. });
        let own_view = (shot.sight != Sight::Game).then(|| Own { lens: original_eye.map(|eye| eye.lens), far });
        if far {
            (sky.fog, sky.air) = (None, None);
        }
        let fine = session.settings.fine;
        // Somebody who sees all from above wants to see what is there.
        let named = screen.filter(|_| !far);
        // What is wrong with the one of the world is told when its file is read.
        if let Some(own) = &named
            && world.and_then(|world| world.first::<crate::PostProcess>()).is_none_or(|(_, first)| first != own)
        {
            faults.extend(crate::functions::screen_fault(own, &self.library));
        }
        let screen = named.and_then(|own| crate::screen::Called::of(&own, &self.library));
        // Lines from the depth have steps, which the samples of a scene do not smooth.
        let rests = temporal::rests(screen.as_ref());
        let has_lines = fine && rests;
        if has_lines && scene.is_none() {
            let fix = "write one that looks only at `at.color` and `near(at, ..).color`";
            faults.push(
                Fault::new("warning: the function for the picture asks for depth, and a flat world has none").fix(fix),
            );
        }
        // Fog, shadows and contact shading reach as far as this.
        let bounds = match &eye {
            Some(eye) if shot.sight == Sight::Game => split::bounds(&self.stage, map, who, eye),
            _ => bounds,
        };
        let weather = split::weather(&mut self.weather, &mut self.weathers, &sky, pane.as_ref());
        let mut lit =
            eye.as_ref().map(|eye| weather.light(&sky, eye, bounds, fine, session.tick, shot.grain, &self.library));
        if shot.overlays.iter().any(|name| name == "soft-shadows")
            && let (Some(lit), Some(eye)) = (&lit, &eye)
        {
            crate::overlays::cover::draw(&lit.environment, bounds, eye, &mut marks);
        }
        let back = place.affine_inverse();
        self::menus(&mut canvas, menus, size, back, session, cursors, cursor.as_deref(), &mut faults);
        let own = canvas.commands.len();
        // From here on in pixels, so that it is as clear in a small picture.
        canvas.clip(None);
        canvas.draw_set_transform_matrix(back);
        canvas.text_options.oversampling = 1.;
        let pixels = Vec2::new(size[0] as f32, size[1] as f32);
        // What will be seen of it: marks and names shall be as large in a part as in any other picture.
        let part = shot.part.unwrap_or(Part { corner: [0; 2], size, zoom: 1. });
        let [corner, seen] = [part.corner, part.size].map(|v| Vec2::new(v[0] as f32, v[1] as f32));
        let unit = marks_unit(part);
        let fonts = self.fonts()?;
        if show_cells {
            let eye = eye.ok_or_else(|| {
                Fault::new("the `cells3` overlay needs a view in space").fix("use `--view map` to see all the cells")
            })?;
            cells::draw(
                need_map()?,
                &eye,
                &mut canvas,
                fonts,
                pixels,
                Rect2::new(corner, seen),
                unit,
                shot.sight == Sight::Map,
            );
        }
        // A plan cuts off the ceilings, but no way of a sound and no ear above them.
        let marked = eye.map(|mut eye| {
            if shows_sound && matches!(shot.sight, Sight::Plan(_)) {
                eye.lens.near = 0.1;
            }
            eye
        });
        let project = |at: Vec3| match (&marked, flat) {
            (Some(eye), _) => eye.project(at, pixels),
            _ if look.is_some() => look.map(|look| look.to_screen(Vec2::new(at.x, at.y))),
            (None, Some(flat)) => Some(place * flat.to_canvas(Vec2::new(at.x, at.y))),
            _ => Some(place * Vec2::new(at.x, at.y)),
        };
        for (from, to, color) in &marks.lines {
            let line = match &marked {
                Some(eye) => eye.project_line(*from, *to, pixels),
                None => project(*from).zip(project(*to)),
            };
            if let Some((from, to)) = line {
                canvas.draw_line(from, to, *color, 1.6 * unit, true);
            }
        }
        for (at, text, color) in &marks.labels {
            if let Some(at) = project(*at) {
                caption(&mut canvas, fonts, text, at, 13. * unit, *color, Align::Center);
            }
        }
        let motion_overlay = shot.overlays.iter().any(|name| name == "motion");
        if motion_overlay && eye.is_none() {
            return Err(Fault::new("The motion overlay needs a 3D picture")
                .fix("Use the game view with a camera and a visible mesh, or omit `--overlay motion`"));
        }
        if motion_overlay && !shot.bare {
            crate::overlays::motion::legend(corner, seen.x, unit, |text, at, size, ink| {
                caption(&mut canvas, fonts, text, at, size, ink, Align::Center);
            });
        }
        if shows_sound && !shot.bare {
            crate::overlays::sound::legend(corner, seen.x, unit, |text, at, size, ink| {
                caption(&mut canvas, fonts, text, at, size, ink, Align::Center);
            });
        }
        sign(&mut canvas, fonts, shot, part, size);
        if let (Some(lit), Some(world)) = (&mut lit, scene) {
            if let Some(eye) = &eye {
                self.stage.backdrop.haze(&sky, &mut lit.environment, far || eye.lens.ortho.is_some(), eye.lens.far);
            }
            lit.environment.probes = probes::wanted(world, &session.places, shot.weight, &mut faults);
            crate::stage::lighting::boxes(&mut lit.environment, world, &session.places, shot.weight, &mut faults);
        }
        if let Some(lit) = &lit {
            let [radius, strength] = lit.contact;
            self.stage.contact(radius, strength);
        }
        if let (Some(lit), Some(world), false) = (&mut lit, scene, far) {
            let (env, fine) = (&mut lit.environment, session.settings.fine);
            crate::sky::add_air(env, world, &session.places, shot.weight, fine, &mut faults);
        }
        if let Some(eye) = &eye {
            self.stage.look(eye, size);
        }
        // Of the eye and of every second one. A lens that cannot be sharp at anything is sharp everywhere.
        let unseen = self.stage.unseen;
        let focus = |eye: &Eye, items: &[Item], faults: &mut Vec<Fault>| {
            let focus =
                scene.map(|world| focus::of(eye, world, &session.places, shot.weight, items, unseen)).transpose();
            focus.map(Option::flatten).unwrap_or_else(|fault| {
                faults.push(fault);
                None
            })
        };
        let drawn = canvas.commands.iter().filter_map(|command| Some(command.image()?.path.to_string()));
        let images = images.into_iter().chain(drawn).filter(|name: &String| !portrait::is_alive(name));
        let (on_canvas, mut images): (BTreeSet<_>, BTreeSet<_>) =
            images.partition(|name| name.starts_with(paint::PREFIX));
        let on_canvas = on_canvas.iter().map(|name| name[paint::PREFIX.len()..].to_owned()).collect();
        images.extend(paint::files(&paints, &self.library, &on_canvas).into_iter().cloned());
        // What stands alone has no game around it that could paint.
        let stands = (game as &dyn std::any::Any).is::<crate::alone::Stand>();
        if !stands {
            let who = |name: &str, texture: &Texture| self.stage.who_shows(scene?, name, texture, &self.library);
            faults.extend(paint::unpainted(&paints, &self.library, &on_canvas, who));
        }
        let plain = if stands { Color::rgb(0.5, 0.5, 0.5) } else { paint::MISSING };
        let sheets = self.library.papers().sheets(paints, &on_canvas, plain);
        let mut seconds = Vec::new();
        if let (Some(world), Some(lit)) = (scene, &mut lit) {
            let asked = portrait::asked(&canvas);
            let figures = portrait::figures(&asked, world);
            // Only now is it known who stands alone. It changes when a page opens or closes.
            if self.stage.alone != figures {
                self.stage.alone.clone_from(&figures);
                self.stage.sync_map(
                    (world, &sky, map, [session.settings.cull_rooms, session.settings.map_occlusion]),
                    &session.places,
                    shot.weight,
                    &shown,
                    &self.library,
                    shot.exact,
                );
                self.stage.faults.clear();
                self.stage.mirrored.clear();
                if let Some(eye) = &eye {
                    self.stage.look(eye, size);
                }
            }
            self.stage.set_apart(world, &figures);
            probes::outdoors(&mut self.stage, world, &sky, &self.library, &mut lit.environment, &mut faults);
            probes::blockers::add(
                &mut lit.environment,
                world,
                &session.places,
                shot.weight,
                &self.library,
                &self.stage,
                &mut faults,
            );
            if let Some(eye) = &eye {
                probes::lamps(&mut self.stage, world, &sky, &self.library, eye.place.origin, &lit.environment);
            }
            for (name, size) in asked {
                let (places, items) = (&session.places, &self.stage.items);
                match portrait::eye((&name, size), world, places, shot.weight, items, &self.library) {
                    Ok(eye) => {
                        let eye = portrait::follow(eye, &name, world, &session.poses, shot.weight, &self.library);
                        let mut lit = portrait::light(&name, &eye, lit, &self.weather);
                        let auto = focus::autofocus(&eye.lens, None);
                        lit.environment.autofocus = auto.is_some();
                        lit.environment.focus = auto.or_else(|| focus(&eye, items, &mut faults));
                        let layers = portrait::layers(&name, world, &figures);
                        seconds.push(Second { name, size, eye, lit, layers });
                    }
                    Err(fault) => faults.push(fault),
                }
            }
        }
        let mut moved = vectors::Figures::new();
        let preferences = session.preferences();
        let upscale = if session.is_played() && shot.settled.is_none() {
            crate::Upscale::Off
        } else {
            preferences.upscale.unwrap_or(sky.upscale)
        };
        let render_height = if shot.fine == 1 && (shot.part.is_none() || shot.settled.is_some()) {
            let wanted = preferences.render_height.unwrap_or(sky.render_height);
            pane.as_ref().map_or(wanted, |pane| pane.render_height(wanted))
        } else {
            0
        };
        // A height that the player has chosen stays, and so does every picture that is not for a person who plays. To
        // rebuild it from several pictures costs more than all rows, so with `upscale` nothing would be won.
        let steers = window && lit.is_some() && !session.is_played() && preferences.render_height.is_none();
        let steers = steers && upscale == crate::Upscale::Off;
        let least = pane.as_ref().map_or(sky.render_least, |pane| pane.render_height(sky.render_least));
        let lowest = lowest(size[1], render_height, least).filter(|_| steers);
        let render_height =
            lowest.map_or(render_height, |lowest| rows(size[1], render_height, shot.steered.max(lowest)));
        if let (Some(lit), Some(eye)) = (&mut lit, &eye) {
            if lit.environment.probes.is_none() && shot.overlays.iter().any(|own| own == "probes") {
                let fix = "give an entity `probes = {}`, see `agentengine describe probes`";
                faults.push(Fault::new("no probes are here to draw over the picture").fix(fix));
            }
            let env = &mut lit.environment;
            let auto = focus::autofocus(&eye.lens, sky.autofocus.filter(|_| !far));
            env.autofocus = auto.is_some();
            env.focus = auto.or_else(|| focus(eye, &self.stage.items, &mut faults));
            env.auto_exposure = !far && sky.auto_exposure == Some(true);
            env.motion = focus::motion((session, who), shot, eye, &self.stage, &self.library, motion, sky.motion_blur);
            if shot.settled.is_some() {
                // Every sample sees this same instant, independent of the window and the previous tick.
                env.vectors = motion_overlay
                    .then(|| Arc::new(agentengine_render::MotionVectors { overlay: true, ..Default::default() }));
            } else if motion_overlay
                || (window && !rests && upscale != crate::Upscale::Off && scene_size(size, render_height) != size)
            {
                let own = shot.sight == Sight::Game && original_eye.is_some_and(|first| first.place == eye.place);
                let earlier = own.then_some(window);
                let past = if earlier == Some(false) { vectors::earlier(session, &self.stage) } else { None };
                let past = past.as_deref();
                faults.extend(
                    vectors::bend((session, who), pane.is_some(), &self.stage, &self.library, earlier, past).err(),
                );
                if earlier == Some(true) {
                    moved = self.stage.poses(shown);
                }
                env.vectors = Some(vectors::request(
                    (session, who),
                    shot,
                    &self.stage,
                    &self.library,
                    motion,
                    window,
                    past,
                    original_eye,
                    eye,
                ));
            }
        }
        let moving = lit.as_ref().and_then(|lit| lit.environment.motion.as_ref()).is_some_and(|m| m.moving());
        let spreads = lit.as_ref().is_some_and(|Lit { environment, .. }| {
            environment.bloom.is_some() && sky.tone.is_some() || environment.focus.is_some() || moving
        });
        // A function looks around itself too.
        let spreads = spreads || screen.is_some();
        // Keep the eye and the light meter on the same subjects as in a whole picture.
        // A highly enlarged part may stand for more pixels than fit on the card.
        let meters = lit.as_ref().is_some_and(|lit| lit.environment.auto_exposure || lit.environment.autofocus);
        let drawn = shot.part.map(|part| {
            if (meters || shot.settled.is_some()) && size.iter().all(|side| *side <= WIDEST) {
                Part { corner: [0; 2], size, ..part }
            } else if spreads {
                widened(part, size, moving)
            } else {
                part
            }
        });
        let keep = shot.part.zip(drawn).filter(|(part, drawn)| part != drawn);
        let keep = keep.map(|(part, drawn)| ([0, 1].map(|i| part.corner[i] - drawn.corner[i]), part.size));
        if let (Some(lit), Some(part)) = (&mut lit, drawn.filter(|part| part.size != size || shot.settled.is_none())) {
            let share = |v: [u32; 2], i: usize| v[i] as f32 / size[i].max(1) as f32;
            let [x, y, w, h] = [share(part.corner, 0), share(part.corner, 1), share(part.size, 0), share(part.size, 1)];
            self.weather.cut(lit, Vec4::new(x, y, w, h));
            if let Some(motion) = &mut lit.environment.motion {
                Arc::make_mut(motion).part = h;
            }
        }
        let mut composed = Composed {
            figures: moved,
            size,
            keep,
            shift: [0.; 2],
            whole: None,
            eye,
            framed,
            lit,
            own_view,
            smoothing: preferences.smoothing.or(sky.smoothing).or(has_lines.then_some(Smoothing::Best)),
            upscale,
            settled: shot.settled,
            shows_upscale: shot.overlays.iter().any(|name| name == "upscale"),
            piece_detail: session.settings.piece_detail,
            names_rays: crate::overlays::rays::named(&sky),
            prepare_enlargement: sky.render_height != 0 || sky.render_least != 0 || preferences.render_height.is_some(),
            lowest,
            render_height,
            lamps: sky.lamps,
            background,
            time: tick,
            screen,
            canvas,
            own,
            place,
            flat,
            look,
            overlay: plane::overlay(&shot.overlays),
            shows_probes: shot.overlays.iter().any(|own| own == "probes"),
            shows_rays: shot.overlays.iter().any(|own| own == "rays"),
            weight: shot.weight,
            split,
            images,
            sheets,
            seconds,
            faults,
            cursor,
            panes: Vec::new(),
            divided: false,
            pane: pane.is_some(),
        };
        let turn = if pane.is_some() { self.turn_of(session, shot, &sky, eye, size) } else { None };
        if let Some(part) = drawn.filter(|part| part.size != size || shot.settled.is_none()) {
            composed.cut(part);
        }
        Ok((composed, turn))
    }

    /// See [`Reach::lights`]. `eye` is that of the view with this sky and the light `now`.
    fn lights(
        &self,
        (reach, sky): (&Reach, Option<&crate::Sky>),
        now: &agentengine_render::Environment,
        eye: &Eye,
        own: Option<Own>,
        fine: bool,
    ) -> Vec<agentengine_render::Environment> {
        let Some(sky) = sky else { return vec![now.clone()] };
        // The faults of the other skies are told when they come. Those of the present one are told already.
        let told = self.library.take_faults();
        let mut weather = Weather::default();
        let lights = reach.lights(now, sky, &eye.lens, own, |sky| {
            weather.light(sky, eye, None, fine, agentengine_core::Tick(0), false, &self.library).environment
        });
        self.library.take_faults();
        told.into_iter().for_each(|fault| self.library.fault(fault));
        lights
    }

    /// Through the camera of an entity, or at it with some of what is around.
    fn near(&self, session: &Session<dyn AnyGame>, world: &World, name: &str, aspect: f64, weight: f64) -> Result<Eye> {
        let entity = entity(world, name)?;
        let place = session.places.global(world, entity, weight);
        if let Some(lens) = world.get::<Camera>(entity) {
            let resting = rig::resting(&session.state.game, world, &self.library, entity);
            return Ok(resting.unwrap_or(Eye { place, lens: *lens }));
        }
        Ok(view::fit(self.around(world, entity, place.origin), view::SIDES[0].1, aspect))
    }
    /// The box around an entity and what belongs to it, with some of what is around. `at` is its place.
    fn around(&self, world: &World, entity: Entity, at: Vec3) -> Aabb {
        let below = |mut one: Entity| loop {
            if one == entity {
                return true;
            }
            match world.parent(one) {
                Some(parent) => one = parent,
                None => return false,
            }
        };
        let own = self.stage.items.iter().filter(|item| below(item.entity)).map(|item| item.around());
        let bounds = own.reduce(Aabb::merge).unwrap_or(Aabb::new(at - Vec3::splat(0.5), Vec3::ONE));
        bounds.grow(bounds.size.length() * 0.3)
    }

    fn overlay(
        &self,
        world: &World,
        session: &Session<dyn AnyGame>,
        shot: &Shot,
        space: bool,
        drawn_by_hand: bool,
        marks: &mut Marks,
    ) {
        let has = |name: &str| shot.overlays.iter().any(|own| own == name);
        let (names, axes, bounds) = (has("names"), has("axes"), has("bounds"));
        for name in &shot.overlays {
            crate::overlays::draw(name, world, &session.places, shot.weight, &self.stage, marks);
            // The parts of the state, and theirs: a game can keep its physics with other things.
            let mut line = |from: Vec3, to: Vec3, color: Color| marks.line(from, to, color);
            session.state.game.each_part(&mut |part| {
                part.item.overlay_lines(name, &mut line);
                part.item.each_part(&mut |part| part.item.overlay_lines(name, &mut line));
            });
        }
        if has("nav") {
            // The ground has drawn itself, as a part of the state.
            let ways = agentengine_nav::Overlay::walkers(world);
            let ways = if space { ways } else { ways.flat() };
            ways.lines.iter().for_each(|line| marks.line(line.from, line.to, line.color));
            ways.labels.into_iter().for_each(|label| marks.label(label.at, label.text, label.color));
        }
        let soft = Color::rgb(1., 0.82, 0.35);
        if !space {
            for (entity, _) in world.all::<Transform2>().filter(|_| drawn_by_hand) {
                let place = session.places.flat(world, entity, shot.weight);
                let at = Vec3::new(place.position.x, place.position.y, 0.);
                if names {
                    marks.label(at, world.label(entity), Color::WHITE);
                }
            }
            return;
        }
        for item in &self.stage.items {
            if names {
                let around = item.around();
                let top = around.get_center() + Vec3::new(0., around.size.y * 0.5, 0.);
                marks.label(top, world.label(item.entity), Color::WHITE);
            }
            if bounds {
                marks.cuboid(item.place, item.bounds.position, item.bounds.end(), soft);
            }
            if axes {
                let half = around(item.place, item.bounds).size.length() * 0.5;
                marks.axes(item.place, (half * 0.8).clamp(0.2, 3.));
            }
        }
        if axes {
            marks.axes(agentengine_core::Transform3D::IDENTITY, 1.);
        }
        if has("bones") {
            let library = self.library.figures();
            for (entity, _) in world.all::<agentengine_animation::Animator>() {
                if let Some(bones) = agentengine_animation::overlay_at(world, &library, entity, names, session.tick.0) {
                    bones.lines.iter().for_each(|(from, to, color)| marks.line(*from, *to, *color));
                    bones.labels.into_iter().for_each(|(at, text, color)| marks.label(at, text, color));
                }
            }
        }
        for name in agentengine_animation::OVERLAYS.into_iter().filter(|name| has(name)) {
            let library = self.library.figures();
            let overlay = match name {
                #[cfg(feature = "physics")]
                "dolls" => Some(crate::motion::doll_overlay(world, &library)),
                _ => {
                    let wishes = crate::matching::wishes(world, &library).into_iter();
                    let wishes = wishes.map(|(entity, (wish, _))| (entity, wish)).collect();
                    agentengine_animation::overlay_named(world, &library, &wishes, name)
                }
            };
            if let Some(overlay) = overlay {
                overlay.lines.into_iter().for_each(|(from, to, color)| marks.line(from, to, color));
                overlay.labels.into_iter().for_each(|(at, text, color)| marks.label(at, text, color));
            }
        }
        if has("lights") {
            for (entity, light) in world.all::<Light>() {
                marks.lamp(session.places.global(world, entity, shot.weight), light);
                if names {
                    marks.label(world.global(entity).origin, world.label(entity), light.color);
                }
            }
        }
        if has("grid") {
            let center = self.stage.bounds().map_or(Vec3::ZERO, |all| all.get_center());
            marks.grid(center);
        }
    }
}

/// Of a thing without the game around it there is a picture, and nothing else.
pub fn only_drawn(what: &crate::alone::Alone) -> Fault {
    Fault::new(format!("`{what}` can only be drawn")).fix(format!("use `shot` or `sheet`, such as `sheet {what}`"))
}

/// Lay the interfaces over a picture of this size. `back` goes from its pixels to the canvas.
fn menus(
    canvas: &mut Canvas,
    menus: &[(&Menu, [u32; 2])],
    size: [u32; 2],
    back: Transform2D,
    session: &Session<dyn AnyGame>,
    cursors: Option<&'static crate::Tuning<crate::Cursors>>,
    cursor: Option<&str>,
    faults: &mut Vec<Fault>,
) {
    let first = menus.iter().rposition(|(menu, _)| !menu.only_says);
    for (at, (menu, laid_out)) in menus.iter().enumerate() {
        let pixels = menu.scale * (f64::from(size[1]) / f64::from(laid_out[1].max(1))) as f32;
        let view = Transform2D { x: Vec2::new(pixels, 0.), y: Vec2::new(0., pixels), origin: Vec2::ZERO };
        if !menu.canvas.commands.is_empty() {
            append(canvas, &menu.canvas, back * view, pixels);
        }
        // The pointer lies above everything.
        let last = Some(at) == first && session.state.game.mouse() == Mouse::Visible;
        let cursors = cursors.filter(|_| last);
        match cursors.map(|cursors| cursors.get().draw(menu, cursor)).transpose() {
            Ok(Some(Some(pointer))) => append(canvas, &pointer, back * view, pixels),
            Ok(_) => {}
            Err(fault) => faults.push(fault),
        }
    }
}

/// How large marks are in this part of a picture.
fn marks_unit(part: Part) -> f32 {
    (f64::from(part.size[1]) / 720.).clamp(0.6, 3.) as f32
}

/// The words about the picture, in pixels.
fn sign(canvas: &mut Canvas, fonts: &mut Fonts, shot: &Shot, part: Part, size: [u32; 2]) {
    let unit = marks_unit(part);
    let pixels = |size: [u32; 2]| Vec2::new(size[0] as f32, size[1] as f32);
    if !shot.caption.is_empty() {
        let at = pixels(part.corner) + Vec2::new(10. * unit, pixels(part.size).y - 10. * unit);
        // The cells of a sheet are small, and their names have to be read all the same.
        caption(canvas, fonts, &shot.caption, at, 15. * unit.max(1.), Color::WHITE, Align::Left);
    }
    if !shot.notice.is_empty() {
        notice(canvas, &shot.notice, pixels(size), unit);
    }
}

/// A text on a dark ground that can be read on everything. `at` is the lower middle or the lower left.
fn caption(canvas: &mut Canvas, fonts: &mut Fonts, text: &str, at: Vec2, size: f32, color: Color, align: Align) {
    let size = size.round().max(6.);
    let width = fonts.get_string_size(OWN.body, text, Align::Left, -1., size as u16).map_or(0., |s| s.x) + size;
    let left = if align == Align::Center { at.x - width * 0.5 } else { at.x };
    let rect = Rect2 { position: Vec2::new(left, at.y - size * 1.5), size: Vec2::new(width, size * 1.5) };
    let style = StyleBox {
        fill: Color::new(0.05, 0.06, 0.08, 0.72),
        radius: [size * 0.3; 4],
        corner_detail: 4,
        ..Default::default()
    };
    canvas.draw_style_box(&style, rect);
    let base = Vec2::new(left + size * 0.5, at.y - size * 0.42);
    canvas.draw_string(OWN.body, base, text, Align::Left, -1., size as u16, color);
}

/// Several lines on a dark ground.
fn notice(canvas: &mut Canvas, text: &str, pixels: Vec2, unit: f32) {
    let size = (17. * unit).round().max(6.);
    let width = (pixels.x * 0.8).min(1000. * unit);
    // Long lines are broken, which makes about this many.
    let lines: f32 = text.lines().map(|line| (line.chars().count() as f32 * size * 0.55 / width).ceil().max(1.)).sum();
    let height = (lines * size * 1.3 + size * 2.).min(pixels.y);
    let rect = Rect2 {
        position: Vec2::new((pixels.x - width) * 0.5 - size, (pixels.y - height) * 0.5),
        size: Vec2::new(width + size * 2., height),
    };
    let style = StyleBox { fill: Color::new(0.05, 0.06, 0.08, 0.88), radius: [size * 0.5; 4], ..Default::default() };
    canvas.draw_style_box(&style, rect);
    let base = rect.position + Vec2::new(size, size * 2.);
    canvas.draw_multiline_string(OWN.body, base, text, Align::Left, width, size as u16, -1, Color::WHITE);
}

/// A finished picture in main memory.
pub use agentengine_testkit::Image as Pixels;

struct PreparedMap {
    names: Arc<[String]>,
    skins: Skins,
    pieces: bool,
    motion: bool,
    temporal: bool,
}

/// The half of the pictures that needs a graphics card.
pub struct Painter {
    pub gpu: Arc<Gpu>,
    /// It draws for no window, so the next picture can open another card when this one is gone.
    pub(crate) windowless: bool,
    pub(crate) graph: Graph,
    renderer: Option<Renderer>,
    map_shaders: Option<PreparedMap>,
    upscaling: temporal::Upscaling,
    /// See [`Picture::names_rays`].
    names_rays: bool,
    /// What the light of the map was loaded for, for the game and for pictures from far away.
    reach: Option<(Arc<Reach>, [bool; 2])>,
    /// Whether the renderer knows what mods can bring without a map.
    has_brought: bool,
    pass: CanvasPass,
    tessellator: Tessellator,
    images: HashMap<String, Option<Image>>,
    press: press::Press,
    warned_astc: bool,
    library: u32,
    #[cfg(feature = "mods")]
    selection: crate::library::PictureSource,
    /// Of pictures beside the window, by their size.
    targets: Vec<([u32; 2], Texture)>,
    /// Of pictures inside the picture, by their names.
    seconds: HashMap<String, Texture>,
    flat: Option<([u32; 2], wgpu::Texture)>,
    flat_screen: screen::FlatScreen,
    sprites: Option<SpriteRenderer>,
    pub effects: Effects,
    /// Of what is in front of particles in a flat world.
    above: Tessellator,
    shaders: std::path::PathBuf,
    /// The functions that the renderer has got.
    functions: Option<Arc<crate::functions::Functions>>,
    fine: bool,
    timings: Vec<(String, Duration)>,
    /// What the last picture of a scene was made of.
    drawn: Option<agentengine_render::Stats>,
    mirror: Option<(agentengine_render::Stats, [u32; 2])>,
    pending: Vec<Pending>,
    /// Of a split screen, beside and in the window.
    views: [Vec<split::Own>; 2],
    /// Where one of these views is drawn.
    pane: Option<Texture>,
    /// The others, for the cells that all of them need.
    beside: Vec<View>,
    motions: Vec<agentengine_render::MotionFrame>,
    /// The time of the card for the last finished picture of the window, until somebody takes it.
    pub(crate) window_time: Option<Duration>,
    /// Work beside which the time of a picture is measured, while somebody does.
    #[cfg(all(feature = "remote", not(feature = "packaged")))]
    pub reference: Option<reference::Reference>,
    /// Not there before somebody asks for one.
    #[cfg(not(feature = "packaged"))]
    passes: Option<agentengine_render::Passes>,
}

/// What the card had to draw, and for a mirror.
type Drawn = (Option<agentengine_render::Stats>, Option<(agentengine_render::Stats, [u32; 2])>);

/// Work whose time is not known yet: of one picture, which has a submission for each view of a split screen.
struct Pending {
    frames: Vec<agentengine_gpu::Frame>,
    found: Vec<agentengine_gpu::Timings>,
    report: Option<agentengine_render::UpscaleReport>,
    window: bool,
}

/// Where the last picture is.
pub enum Painted {
    Scene,
    /// A separate full-size target, including enlarged scenes with native overlays.
    Flat,
}

fn scene_size([w, h]: [u32; 2], height: u32) -> [u32; 2] {
    if height == 0 || h <= height {
        return [w, h];
    }
    let width = (u64::from(w) * u64::from(height) + u64::from(h / 2)) / u64::from(h);
    [width.max(1) as u32, height]
}

fn time(ms: f64) -> Duration {
    Duration::from_secs_f64(ms.max(0.) / 1000.)
}

/// Of the pictures whose times are still to come only six wait. The first is the next to be finished: with a card that is
/// too slow its time comes five pictures later, and whoever drops that one never gets any. The last one is for `times`.
/// One whose time never comes must not stand before the others.
fn make_room<T>(pending: &mut Vec<T>, comes: impl Fn(&T) -> bool) {
    let mut left = pending.len();
    pending.retain(|one| {
        left -= 1;
        left == 0 || comes(one)
    });
    while pending.len() > 6 {
        pending.remove(pending.len() - 2);
    }
}

/// The height of the scene in a view so high: no more than `most`, where 0 is no limit, and `part` of that.
fn rows(height: u32, most: u32, part: f64) -> u32 {
    let full = if most == 0 { height } else { most.min(height) };
    if part >= 1. { most } else { ((f64::from(full) * part).round() as u32).max(1) }
}

/// The part of them that `least` rows are. Nothing where the view has no more than these, or none are asked for.
fn lowest(height: u32, most: u32, least: u32) -> Option<f64> {
    let full = if most == 0 { height } else { most.min(height) };
    (0 < least && least < full).then(|| f64::from(least) / f64::from(full))
}

fn astc_fallback() -> Fault {
    Fault::new("warning: This card cannot read ASTC. Textures use decoded RGBA8")
        .fix("Export on this system or remove the small compression rule from assets.toml")
}

impl Painter {
    pub fn new(gpu: Arc<Gpu>, root: &std::path::Path, fine: bool) -> Result<Self> {
        Ok(Self {
            graph: Graph::new(&gpu, 64)?,
            renderer: None,
            map_shaders: None,
            upscaling: Default::default(),
            names_rays: false,
            reach: None,
            has_brought: false,
            pass: CanvasPass::new(&gpu, OUTPUT, 1)?,
            tessellator: Tessellator::default(),
            images: HashMap::new(),
            press: press::Press::new(&gpu)?,
            warned_astc: false,
            library: 0,
            #[cfg(feature = "mods")]
            selection: Default::default(),
            targets: Vec::new(),
            seconds: HashMap::new(),
            flat: None,
            flat_screen: Default::default(),
            sprites: None,
            effects: Effects::default(),
            above: Tessellator::default(),
            shaders: root.join(crate::functions::FOLDER),
            functions: None,
            fine,
            timings: Vec::new(),
            drawn: None,
            mirror: None,
            pending: Vec::new(),
            views: Default::default(),
            pane: None,
            beside: Vec::new(),
            motions: Vec::new(),
            window_time: None,
            #[cfg(all(feature = "remote", not(feature = "packaged")))]
            reference: None,
            #[cfg(not(feature = "packaged"))]
            passes: None,
            gpu,
            windowless: false,
        })
    }

    #[cfg(test)]
    pub(crate) fn press(&self) -> &press::Press {
        &self.press
    }

    /// Compile now what the first picture of such a world needs.
    pub fn warm(&mut self, flat: bool) -> Result<()> {
        if flat {
            self.sprites = Some(SpriteRenderer::new(&self.gpu, OUTPUT)?);
        } else {
            let quality = self.quality([1280, 720], None);
            self.renderer = Some(renderer(&self.gpu, &self.shaders, quality)?);
        }
        Ok(())
    }

    /// Another session comes into the window. The renderer knows its programs by name, so it begins anew if the session
    /// has another surface function with the name of one that is compiled. After a map has loaded it takes no new name
    /// either.
    #[cfg(any(feature = "p2p", not(feature = "packaged")))]
    pub fn enter(&mut self, library: &Library) {
        let Some(known) = &self.functions else { return };
        let sealed = self.map_shaders.is_some();
        let is_other = |new: &agentengine_render::Function| known.get(new.name()).map_or(sealed, |old| old != new);
        if library.functions().all().iter().any(is_other) {
            (self.renderer, self.map_shaders) = (None, None);
        }
    }

    fn quality(&self, size: [u32; 2], wanted: Option<Smoothing>) -> Quality {
        use agentengine_render::Smoothing as How;
        let usual = if self.fine { Smoothing::Samples } else { Smoothing::None };
        let (samples, smoothing) = match wanted.unwrap_or(usual) {
            Smoothing::None => (1, How::Samples),
            Smoothing::Soft => (1, How::Picture),
            Smoothing::Samples => (4, How::Samples),
            Smoothing::Best => (4, How::Best),
        };
        let shadow_size = if self.fine { 4096 } else { 2048 };
        Quality { size, samples, shadow_size, smoothing, ..Quality::default() }
    }

    /// Draw. For the window the renderer keeps its own target, whatever other pictures are taken.
    pub fn paint(
        &mut self,
        mut picture: Composed,
        composer: &mut Composer,
        live: Live,
        window: bool,
    ) -> Result<Painted> {
        let begun = self.pending.len();
        let painted = self.paint_panes(&mut picture, composer, live, window).and_then(|views| {
            let painted = self.paint_all(picture, composer, live, window)?;
            if let Some(views) = views {
                (self.drawn, self.mirror) = views;
                let all = self.pending.split_off(begun);
                let report = all.iter().rev().find_map(|one| one.report);
                let frames = all.into_iter().flat_map(|one| one.frames).collect();
                self.pending.push(Pending { frames, found: Vec::new(), report, window });
            }
            self.look_at_times()?;
            Ok(painted)
        });
        painted.map_err(|fault| if composer.map.is_some() { crate::map_shaders::late(fault) } else { fault })
    }

    fn paint_all(
        &mut self,
        mut picture: Composed,
        composer: &mut Composer,
        live: Live,
        window: bool,
    ) -> Result<Painted> {
        let request = self.upscaling.choose(&picture, window)?;
        self.register(&mut picture, composer)?;
        let screen = picture.screen();
        let brought = composer.brought.as_ref();
        let reach = composer.map.as_ref().map(|map| &*map.reach).or(brought.map(|all| &all.reach));
        self.effects.expected = reach.is_some_and(|reach| reach.emitters);
        self.effects.follow(&self.gpu, live.trail, &composer.library, picture.weight)?;
        if let Some(particles) = &mut self.effects.particles {
            particles.hide(composer.stage.gone.clone());
        }
        let known = composer.sky_of(&picture);
        if let Some(lit) = &mut picture.lit {
            lit.environment.temporal = request;
            lit.environment.screen.clone_from(&screen);
            let env = &mut lit.environment;
            if window && request.is_none() && self.upscaling.retired.is_some() {
                // Nobody reads it any more, apart from the person who asked to see it.
                env.vectors = env.vectors.take().filter(|v| v.overlay);
            }
            // Also inside of it, where no particles are: otherwise its materials would be compiled once more in play.
            let casts = self.effects.shadows;
            let all = picture.seconds.iter_mut().map(|one| &mut one.lit).chain([&mut *lit]);
            all.for_each(|lit| lit.environment.guest_shadows = casts);
            if let (Some(map), Some(sky)) = (&composer.map, known) {
                let coming = map.reach.coming(sky);
                lit.environment.coming = coming;
                let cameras = picture.seconds.iter_mut().filter(|one| !portrait::is_figure(&one.name));
                cameras.for_each(|one| one.lit.environment.coming = coming);
            }
        }
        let size = picture.size;
        self.drawn = None;
        self.mirror = None;
        self.refer();
        let mut settled_frame = None;
        let mut report = None;
        let (painted, mut view, mut load) = match (&picture.eye, &picture.lit) {
            (Some(eye), Some(lit)) => {
                let scene_size = scene_size(size, picture.render_height);
                let temporal = request.is_some();
                self.names_rays = picture.names_rays;
                let overlay = if scene_size != size && !temporal {
                    Some(self.flat(size)?.create_view(&Default::default()))
                } else {
                    None
                };
                let target = if picture.pane {
                    // What upscaling gathers has the full size.
                    let size = if temporal { size } else { scene_size };
                    Target::Texture(split::Own::place(&mut self.pane, size)?)
                } else if picture.settled.is_some() {
                    self.upscaling.target(size)?
                } else {
                    self.target(scene_size, window)?
                };
                let mut view = View { projection: picture.projection(eye), ..seen(eye, lit, picture.time, target) };
                let inside = self.inside(&picture)?;
                let quality =
                    self.quality(scene_size, if temporal { Some(Smoothing::None) } else { picture.smoothing });
                // Returning to an ordinary scene, or adding a shader by editing a file, begins
                // a fresh loading phase. A cell coming into range never changes this index.
                let motion = view.environment.vectors.is_some() || view.environment.temporal.is_some();
                if let Some(loaded) = &self.map_shaders
                    && composer.map.as_ref().is_none_or(|map| {
                        (map.pieces && !loaded.pieces)
                            || (motion && !loaded.motion)
                            || (temporal && !loaded.temporal)
                            || !map.skins.is_subset(&loaded.skins)
                            || (!Arc::ptr_eq(&loaded.names, &map.names)
                                && map.names.iter().any(|name| loaded.names.binary_search(name).is_err()))
                    })
                {
                    self.renderer = None;
                    self.map_shaders = None;
                }
                // Once for each state of the files, all the light that the cells can bring to each camera.
                let far = usize::from(picture.own_view.is_some_and(|own| own.far));
                let mut lights = Vec::new();
                let later = if temporal { None } else { self.upscaling.later(&picture, window) };
                let mut later_lights = Vec::new();
                let one = self.quality(temporal::LATER, Some(Smoothing::None));
                let mut reach = None;
                if let Some(map) = &composer.map {
                    let known =
                        self.reach.take().filter(|(of, _)| self.map_shaders.is_some() && Arc::ptr_eq(of, &map.reach));
                    let (_, loaded) = reach.insert(known.unwrap_or_else(|| (map.reach.clone(), [false; 2])));
                    if !std::mem::replace(&mut loaded[far], true) {
                        let here = (&*map.reach, composer.sky_of(&picture));
                        for (one, (_, _, view)) in picture.seconds.iter().zip(&inside) {
                            lights.push(match portrait::is_figure(&one.name) {
                                true => vec![view.environment.clone()],
                                false => composer.lights(here, &view.environment, &one.eye, None, self.fine),
                            });
                        }
                        let own = picture.own_view;
                        lights.push(composer.lights(here, &view.environment, eye, own, self.fine));
                        if later.is_some() {
                            later_lights.clone_from(&lights[inside.len()]);
                            later_lights.iter_mut().for_each(|light| light.temporal = later);
                        }
                    }
                }
                let renderer = match &mut self.renderer {
                    Some(renderer) => renderer,
                    None => {
                        self.functions = None;
                        self.has_brought = false;
                        let mut new = renderer(&self.gpu, &self.shaders, quality)?;
                        // A figure can come later also without a map, which prepares its own below.
                        if composer.map.is_none() {
                            for (blend, eight) in figures::skins(&composer.library) {
                                new.anticipate_skin(&self.gpu, blend, eight)?;
                            }
                        }
                        self.renderer.insert(new)
                    }
                };
                // Before anything loads, and after an edit in `reload`.
                let functions = composer.library.functions();
                if self.functions.as_ref().is_none_or(|known| !Arc::ptr_eq(known, &functions)) {
                    renderer.set_functions(functions.all().to_vec())?;
                    self.functions = Some(functions);
                }
                self.press.lend(renderer);
                renderer.set_ray_overlay(false);
                // For the overlay. What draws with rays prepares them by itself.
                if picture.names_rays && view.environment.rays.is_some() {
                    renderer.prepare_rays(&self.gpu);
                }
                if picture.prepare_enlargement {
                    renderer.prepare_enlargement(&self.gpu)?;
                }
                if self.effects.decals {
                    renderer.anticipate(&self.gpu, "decal")?;
                }
                if let Some(brought) = &composer.brought
                    && !std::mem::replace(&mut self.has_brought, true)
                {
                    for name in &brought.names {
                        renderer.anticipate(&self.gpu, name)?;
                    }
                }
                for texture in &lit.prepared {
                    renderer.texture(&self.gpu, texture)?;
                }
                renderer.set_smoothing(quality.samples, quality.smoothing);
                renderer.set_piece_detail(picture.piece_detail);
                // A person rather sees a shadow of before for a moment, or the scene without the light of probes, than
                // nothing. A picture on its own waits for both, and is the same whatever was drawn before.
                let redraws = if window { LampQuality::default().redraws } else { u32::MAX };
                renderer.set_lamp_quality(LampQuality { lamps: picture.lamps, redraws, ..LampQuality::default() });
                renderer.wait_for_probes(!window);
                renderer.inspect_probes(picture.shows_probes);
                if window && !picture.pane || temporal {
                    renderer.resize(scene_size[0], scene_size[1]);
                }
                let scene = &composer.stage.scene;
                let waters = &mut composer.stage.waters;
                if let Some(map) = &composer.map {
                    let loading = self.map_shaders.is_none();
                    if loading {
                        renderer.load_cells(&self.gpu, map.budget)?;
                        if map.pieces {
                            renderer.load_pieces(&self.gpu)?;
                        }
                        renderer.prepare_enlargement(&self.gpu)?;
                        for name in &*map.names {
                            renderer.anticipate(&self.gpu, name)?;
                        }
                        for &(blend, eight) in &map.skins {
                            renderer.anticipate_skin(&self.gpu, blend, eight)?;
                        }
                    }
                    let capture = waters.reflection(scene, Some((&view, scene_size)))?;
                    let views = inside.iter().map(|(_, _, v)| v).chain([&view]).chain(capture.iter());
                    let views: Vec<_> = views.chain(&self.beside).collect();
                    let exact = !window || loading || !renderer.can_keep_cells(scene, &views);
                    renderer.stream_cells(&self.gpu, scene, &views, exact)?;
                    let more =
                        !loading && !lights.iter().chain([&later_lights]).all(|one| renderer.has_cell_lights(one));
                    if more {
                        renderer.load_more();
                    }
                    if loading || more {
                        let mirrors = map.names.iter().any(|s| s == "water");
                        let loaded = views.iter().enumerate().try_for_each(|(i, &camera)| {
                            renderer.load(&self.gpu, scene, camera)?;
                            // A mirror has what is loaded for the view that shows it.
                            let Some(lights) = lights.get(i) else { return Ok(()) };
                            renderer.load_cell_lights(&self.gpu, camera, lights, mirrors)
                        });
                        // The window can grow, and then draws a smaller scene from several pictures.
                        let loaded = loaded.and_then(|()| {
                            let Some(request) = later else { return Ok(()) };
                            let [width, height] = request.output;
                            let target = Target::Texture(Texture::target(width, height)?);
                            let mut small = View { target, ..view.clone() };
                            small.environment.temporal = later;
                            renderer.set_smoothing(one.samples, one.smoothing);
                            renderer.resize(temporal::LATER[0], temporal::LATER[1]);
                            let loaded = renderer
                                .load(&self.gpu, scene, &small)
                                .and_then(|()| renderer.load_cell_lights(&self.gpu, &small, &later_lights, mirrors));
                            renderer.set_smoothing(quality.samples, quality.smoothing);
                            renderer.resize(scene_size[0], scene_size[1]);
                            loaded
                        });
                        if (more || loaded.is_ok()) && !map.any_sky {
                            renderer.finish_loading();
                        }
                        loaded?;
                        let before = self.map_shaders.as_ref();
                        self.map_shaders = Some(PreparedMap {
                            names: map.names.clone(),
                            skins: map.skins.clone(),
                            pieces: map.pieces,
                            motion: motion || later.is_some() || before.is_some_and(|b| b.motion),
                            temporal: temporal || later.is_some() || before.is_some_and(|b| b.temporal),
                        });
                    }
                    if !lights.is_empty() {
                        lights.push(later_lights);
                        self.effects.load(&self.gpu, renderer, &lights.concat(), map.reach.flat, OUTPUT)?;
                        if map.reach.flat.is_some() && self.sprites.is_none() {
                            self.sprites = Some(SpriteRenderer::new(&self.gpu, OUTPUT)?);
                        }
                    }
                    self.reach = reach;
                }
                if !inside.is_empty() {
                    waters.reflection(scene, None)?;
                }
                for (image, target, view) in &inside {
                    renderer.record(&self.gpu, &mut self.graph, scene, view)?;
                    self.pass.image(&self.gpu, image.clone(), &renderer.texture(&self.gpu, target)?)?;
                }
                renderer.set_ray_overlay(picture.shows_rays);
                let samples = picture.settled.unwrap_or(1);
                for index in 0..samples {
                    if picture.settled.is_some() {
                        temporal::sample(&mut view, index);
                    }
                    let particles = self.effects.scene(&self.gpu, renderer, quality.samples, &view.environment)?;
                    self.drawn = Some(
                        if let Some(capture) = waters.reflection(scene, Some((&view, scene_size)))?
                            && let Target::Texture(image) = &capture.target
                        {
                            let guest = particles.map(|p| p as &mut dyn agentengine_render::Guest);
                            let (main, reflected) =
                                renderer.record_reflected(&self.gpu, &mut self.graph, scene, &view, &capture, guest)?;
                            self.mirror = Some((reflected, image.size()));
                            main
                        } else if let Some(particles) = particles {
                            renderer.record_with(&self.gpu, &mut self.graph, scene, &view, particles)?
                        } else {
                            renderer.record(&self.gpu, &mut self.graph, scene, &view)?
                        },
                    );
                    if temporal {
                        report = renderer.upscale();
                        if let Some(warning) = renderer.take_upscale_warning() {
                            self.upscaling.warning = Some(warning);
                            // From the next picture on the window has its several samples back.
                            if window {
                                self.upscaling.retired = report.map(|r| r.requested);
                            }
                        }
                    }
                    if picture.settled.is_some() {
                        let frame = renderer.recorded_motion().ok_or_else(|| {
                            Fault::new("Cannot settle without motion inputs")
                                .fix("Use a single-sampled 3D scene with render_height below display height")
                        })?;
                        if index + 1 == samples {
                            settled_frame = Some(frame);
                        } else {
                            Renderer::submit(&self.gpu, &mut self.graph)?;
                            frame.presented();
                        }
                    }
                }
                if picture.shows_probes
                    && let Some(report) = renderer.probes()
                {
                    let whole = picture.whole.map_or(size, |(whole, _)| whole);
                    probes::show(&report, eye, whole, &mut picture.canvas);
                }
                if let Some(view) = overlay {
                    renderer.enlarge(&self.gpu, &mut self.graph, &view)?;
                    (Painted::Flat, view, wgpu::LoadOp::Load)
                } else {
                    (Painted::Scene, renderer.output()?, wgpu::LoadOp::Load)
                }
            }
            _ if picture.divided => {
                let view = self.flat(size)?.create_view(&wgpu::TextureViewDescriptor::default());
                (Painted::Flat, view, wgpu::LoadOp::Load)
            }
            _ => {
                // All of them, before one is named.
                self.flat_screen.load(&self.gpu, &self.shaders, composer.library.functions())?;
                let view = match screen {
                    Some(_) => self.flat_screen.before(&self.gpu, size),
                    None => self.flat(size)?.create_view(&wgpu::TextureViewDescriptor::default()),
                };
                let c = picture.background;
                let clear = wgpu::Color { r: c.r.into(), g: c.g.into(), b: c.b.into(), a: 1. };
                (Painted::Flat, view, wgpu::LoadOp::Clear(clear))
            }
        };
        if !self.warned_astc
            && !self.gpu.supports_astc()
            && self.renderer.as_ref().and_then(Renderer::astc_bytes).is_some()
        {
            self.warn_astc(&composer.library);
        }
        if let Some(is_lit) =
            composer.brought.as_ref().and_then(|all| all.reach.flat).filter(|_| self.sprites.is_none())
        {
            self.sprites = Some(SpriteRenderer::new(&self.gpu, OUTPUT)?);
            self.effects.load_flat(&self.gpu, is_lit, OUTPUT)?;
        }
        let art = composer.library.art();
        let shot = picture.plane(live, &art);
        let mut spray = match picture.flat_eye() {
            Some(eye) => self.effects.flat(&self.gpu, &mut self.graph, &eye, live.world, picture.look, OUTPUT)?,
            None => Spray::default(),
        };
        if let Some(shot) = shot {
            let sprites = match &mut self.sprites {
                Some(sprites) => sprites,
                None => self.sprites.insert(SpriteRenderer::new(&self.gpu, OUTPUT)?),
            };
            let particles = self.effects.particles.as_ref();
            let draw = |pass: &mut wgpu::RenderPass<'_>, index: usize, lit: bool| {
                let Some((particles, item)) = particles.zip(spray.items.get(index)) else { return };
                if lit { particles.draw_flat_lit(pass, *item) } else { particles.draw_flat(pass, *item) }
            };
            let between = sprite::Between { layers: &spray.layers, draw: &draw };
            sprites.draw_with(&self.gpu, &mut self.graph, &shot, &view, between)?;
            load = wgpu::LoadOp::Load;
        } else {
            spray.layers.clear();
        }
        // The others lie between a flat world and the score.
        let front = &spray.items[spray.layers.len()..];
        let changes = screen.is_some() && picture.eye.is_none();
        let above = (changes || !front.is_empty()).then(|| cut(&mut picture.canvas, picture.split));
        let fonts = composer.fonts()?;
        if picture.shows_upscale {
            caption(
                &mut picture.canvas,
                fonts,
                &temporal::label(report),
                Vec2::new(6., 25.),
                14.,
                Color::WHITE,
                Align::Left,
            );
        }
        let mut shown = self.tessellator.tessellate(&picture.canvas, picture.place, Some(fonts))?;
        let empty = Canvas::default();
        let over = self.above.tessellate(above.as_ref().unwrap_or(&empty), picture.place, Some(fonts))?;
        if shown.atlas_generation != over.atlas_generation {
            shown = self.tessellator.tessellate(&picture.canvas, picture.place, Some(fonts))?;
        }
        self.pass.prepare(&self.gpu, size, &[Layer::new(shown), Layer::new(over)], Some(fonts), |_| None)?;
        fn onto(view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPassColorAttachment<'_> {
            let ops = wgpu::Operations { load, store: wgpu::StoreOp::Store };
            wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops }
        }
        let world = |canvas: &CanvasPass, effects: &Effects, pass: &mut wgpu::RenderPass<'_>| {
            canvas.draw_layer(pass, 0);
            if let Some(particles) = &effects.particles {
                front.iter().for_each(|item| particles.draw_flat(pass, *item));
            }
        };
        if changes {
            let mut pass = self.graph.render("flat world", &[Some(onto(&view, load))], None);
            world(&self.pass, &self.effects, &mut pass);
            drop(pass);
            view = self.flat(size)?.create_view(&wgpu::TextureViewDescriptor::default());
            load = wgpu::LoadOp::Load;
            self.flat_screen.draw(&self.gpu, &mut self.graph, &picture, &view)?;
        }
        {
            let mut pass = self.graph.render("canvas", &[Some(onto(&view, load))], None);
            if !changes {
                world(&self.pass, &self.effects, &mut pass);
            }
            self.pass.draw_layer(&mut pass, 1);
        }
        self.refer();
        let frames = vec![Renderer::submit(&self.gpu, &mut self.graph)?];
        self.pending.push(Pending { frames, found: Vec::new(), report, window });
        if let Some(frame) = settled_frame {
            frame.presented();
        }
        let Some(([x, y], size)) = picture.keep else { return Ok(painted) };
        let whole = view.texture().clone();
        let kept = self.flat(size)?.clone();
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let from = wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x, y, z: 0 }, ..whole.as_image_copy() };
        encoder.copy_texture_to_texture(from, kept.as_image_copy(), kept.size());
        self.gpu.queue.submit([encoder.finish()]);
        Ok(Painted::Flat)
    }

    fn refer(&mut self) {
        #[cfg(all(feature = "remote", not(feature = "packaged")))]
        if let Some(reference) = &self.reference {
            reference.record(&mut self.graph);
        }
    }
    /// The picture that does not belong to the renderer.
    fn flat(&mut self, size: [u32; 2]) -> Result<&wgpu::Texture> {
        if self.flat.as_ref().is_none_or(|(own, _)| *own != size) {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING;
            let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
            let made = agentengine_gpu::texture(&self.gpu.device, "flat", extent, OUTPUT, 1, usage);
            self.gpu.check()?;
            self.flat = Some((size, made));
        }
        self.flat.as_ref().map(|(_, texture)| texture).ok_or_else(|| Fault::new("no picture"))
    }

    fn target(&mut self, size: [u32; 2], window: bool) -> Result<Target> {
        if window {
            return Ok(Target::Window);
        }
        let known = self.targets.iter().position(|(own, _)| *own == size);
        let index = known.map_or_else(
            || {
                if self.targets.len() >= 3 {
                    self.targets.remove(0);
                }
                self.targets.push((size, Texture::target(size[0], size[1])?));
                Ok::<_, Fault>(self.targets.len() - 1)
            },
            Ok,
        )?;
        Ok(Target::Texture(self.targets[index].1.clone()))
    }

    /// What is drawn before the picture, because it is shown in it.
    fn inside(&mut self, picture: &Composed) -> Result<Vec<(Image, Texture, View)>> {
        let asked = |name: &String, target: &Texture| {
            picture.seconds.iter().any(|one| one.name == *name && Some(one.size) == size_of(target))
        };
        let mut free: Vec<Texture> = Vec::new();
        for (name, target) in self.seconds.extract_if(|name, target| !asked(name, target)) {
            if let Some([width, height]) = size_of(&target) {
                self.pass.remove_image(&Image::new(name.as_str(), width, height));
            }
            free.push(target);
        }
        let mut all = Vec::new();
        for one in &picture.seconds {
            let target = match self.seconds.get(&one.name) {
                Some(target) => target.clone(),
                None => {
                    // A figure that turns has another name in each picture.
                    let old = free.iter().position(|old| size_of(old) == Some(one.size));
                    let target = match old {
                        Some(old) => free.swap_remove(old),
                        None => Texture::target(one.size[0], one.size[1])?,
                    };
                    self.seconds.insert(one.name.clone(), target.clone());
                    target
                }
            };
            let target_view = Target::Texture(target.clone());
            let layers = one.layers & !probes::LAYER;
            let view = View { layers, ..seen(&one.eye, &one.lit, picture.time, target_view) };
            all.push((Image::new(one.name.as_str(), one.size[0], one.size[1]), target, view));
        }
        Ok(all)
    }

    fn warn_astc(&mut self, library: &Library) {
        self.warned_astc = true;
        library.fault(astc_fallback());
    }

    /// Give the canvas its pictures, and the pictures their size.
    fn register(&mut self, picture: &mut Composed, composer: &mut Composer) -> Result<()> {
        let library = &composer.library.clone();
        // Pictures of saved games come and go with their page.
        let gone = |file: &String| file.starts_with(saves::PREFIX) && !picture.images.contains(file);
        for (_, image) in self.images.extract_if(|file, _| gone(file)) {
            image.iter().for_each(|image| self.pass.remove_image(image));
        }
        let version = library.version();
        let changed = self.library != version;
        #[cfg(feature = "mods")]
        let changed = library.picture_changed(&mut self.selection) || changed;
        if changed {
            self.library = version;
            for image in self.images.drain().filter_map(|(_, image)| image) {
                self.pass.remove_image(&image);
            }
        }
        for file in &picture.images {
            if self.images.contains_key(file) {
                continue;
            }
            let known = match library.texture(file) {
                Texture::White => None,
                texture => {
                    let [width, height] = texture.size();
                    let image = Image::new(file.as_str(), width, height);
                    self.pass.image(&self.gpu, image.clone(), &upload(&self.gpu, &texture)?)?;
                    if !self.warned_astc
                        && !self.gpu.supports_astc()
                        && let Texture::Image(p) | Texture::Mipmapped(p, _) = &texture
                        && matches!(p.format, agentengine_render::Format::Astc4 | agentengine_render::Format::Astc6)
                    {
                        self.warn_astc(library);
                    }
                    Some(image)
                }
            };
            self.images.insert(file.clone(), known);
        }
        let images = &self.images;
        let file = |path: &str| match images.get(path) {
            Some(Some(known)) => press::Found::Image(known.clone()),
            _ => press::Found::Missing,
        };
        if !picture.sheets.is_empty() || !self.press.is_empty() {
            let tools =
                &mut press::Tools { gpu: &self.gpu, canvas: &mut self.pass, fonts: composer.fonts()?, find: &file };
            // They go now. Who still holds on to a page shows it, and that decides whether it is kept.
            self.press.print(std::mem::take(&mut picture.sheets), tools)?;
        }
        let Composed { canvas, seconds, .. } = picture;
        let find = |path: &str| {
            if portrait::is_alive(path) {
                let one = seconds.iter().find(|one| one.name == path);
                // Nobody is there, or the game is flat. The fault was told.
                let Some([width, height]) = one.map(|one| one.size) else { return press::Found::Nothing };
                return press::Found::Image(Image::new(path, width, height));
            }
            self.press.image(path).cloned().map_or_else(|| file(path), press::Found::Image)
        };
        press::resolve(canvas, &find);
        Ok(())
    }

    pub fn read(&self, painted: &Painted, size: [u32; 2]) -> Result<Pixels> {
        let rgba = match painted {
            Painted::Scene => match &self.renderer {
                Some(renderer) => renderer.read_back(&self.gpu)?,
                None => return Err(Fault::new("no picture was drawn")),
            },
            Painted::Flat => {
                let Some((_, texture)) = &self.flat else { return Err(Fault::new("no picture was drawn")) };
                self.gpu.arrived(self.gpu.bring(texture)?)?
            }
        };
        Ok(Pixels { width: size[0], height: size[1], rgba })
    }

    /// Begin to bring the last picture into main memory, and draw the next one meanwhile.
    pub fn bring(&self, painted: &Painted) -> Result<Coming> {
        let none = || Fault::new("no picture was drawn");
        match painted {
            Painted::Scene => self.renderer.as_ref().ok_or_else(none)?.bring(&self.gpu),
            Painted::Flat => self.gpu.bring(&self.flat.as_ref().ok_or_else(none)?.1),
        }
    }

    /// The view of the last picture, to copy it into a window.
    pub fn output(&self, painted: &Painted) -> Result<wgpu::TextureView> {
        match painted {
            Painted::Scene => self.renderer.as_ref().ok_or_else(|| Fault::new("no picture"))?.output(),
            Painted::Flat => {
                let (_, texture) = self.flat.as_ref().ok_or_else(|| Fault::new("no picture"))?;
                Ok(texture.create_view(&wgpu::TextureViewDescriptor::default()))
            }
        }
    }

    #[cfg(not(feature = "packaged"))]
    pub(crate) fn camera_readings(&self) -> Result<[Option<f32>; 2]> {
        let Some(renderer) = &self.renderer else { return Ok([None; 2]) };
        renderer.camera_readings(&self.gpu)
    }

    /// How the light of the probes was made, if the last scene has any.
    #[cfg(test)]
    pub fn probes(&self) -> Option<agentengine_render::ProbeReport> {
        self.renderer.as_ref()?.probes()
    }
    /// Take the times of a finished picture without waiting for one.
    fn look_at_times(&mut self) -> Result<()> {
        make_room(&mut self.pending, |one| {
            one.found.len() + one.frames.iter().filter(|frame| frame.is_timed()).count() == one.frames.len()
        });
        let mut last = None;
        for (i, one) in self.pending.iter_mut().enumerate() {
            for frame in &mut one.frames {
                one.found.extend(frame.try_timings(&self.gpu)?);
            }
            if one.found.len() == one.frames.len() {
                last = Some(i);
            }
        }
        // Another picture can be finished at the same look as that of the window.
        let all: Vec<_> = last.map_or_else(Vec::new, |i| self.pending.drain(..=i).collect());
        for one in all.into_iter().filter(|one| one.found.len() == one.frames.len()) {
            self.keep(one.found, one.report);
            if one.window {
                self.window_time = self.timings.last().map(|(_, whole)| *whole);
            }
        }
        Ok(())
    }
    /// Cells of a map are still on their way. Another size would have to wait for all of them.
    pub(crate) fn is_streaming(&self) -> bool {
        self.renderer.as_ref().and_then(Renderer::streamed).is_some_and(|report| report.pending > 0)
    }
    /// The times of a picture, whose views come one after the other.
    fn keep(&mut self, all: Vec<agentengine_gpu::Timings>, report: Option<agentengine_render::UpscaleReport>) {
        let count = all.first().map_or(0, |one| one.passes.len());
        let Some(all) = all.into_iter().reduce(|all, one| all.and(&one)) else { return };
        let mut passes = all.passes.iter().zip(&all.own_ms).map(|((name, _), ms)| ((*name).to_owned(), time(*ms)));
        self.timings = passes.by_ref().take(count).collect();
        for (name, more) in passes {
            match self.timings.iter_mut().find(|(known, _)| *known == name) {
                Some((_, all)) => *all += more,
                None => self.timings.push((name, more)),
            }
        }
        self.timings.push(("whole".into(), time(all.span_ms)));
        self.upscaling.cost = temporal::cost(report, &self.timings);
    }
    /// Of the last picture that is known to be finished. It waits for nothing.
    pub fn latest(&self) -> &[(String, Duration)] {
        &self.timings
    }
    /// The last 3D picture, before enlargement. Flat pictures have no such size.
    pub(crate) fn last_scene_size(&self) -> Option<[u32; 2]> {
        self.drawn.as_ref()?;
        self.renderer.as_ref().map(|r| [r.width, r.height])
    }
    pub(crate) fn recorded_motion(&self) -> Option<agentengine_render::MotionFrame> {
        self.drawn.as_ref()?;
        self.renderer.as_ref()?.recorded_motion()
    }
    /// The name of the graphics card, how many pipelines were made on it so far, and how much it had to draw for the last
    /// picture. A flat one is not counted.
    pub fn drawn(&self) -> Value {
        let mut value = json!({"card": self.gpu.adapter.get_info().name, "pipelines": self.gpu.pipelines_made()});
        if let Some(stats) = &self.drawn {
            value["triangle_counts"] = "direct".into();
            value["triangles"] = stats.visible.into();
            value["shadow_triangles"] = stats.shadow.into();
            value["sun_triangles"] = stats.sun_triangles.into();
            value["sun_draws"] = stats.sun_draws.into();
            if let Some(renderer) = &self.renderer {
                value["scene_size"] = json!([renderer.width, renderer.height]);
                if let Some(report) = renderer.upscale() {
                    value["upscale"] = self.upscaling.report(report);
                }
                value["mesh_bytes"] = renderer.mesh_bytes().into();
                if let Some((stored, resident)) = renderer.astc_bytes() {
                    value["astc"] = json!({"stored_bytes": stored, "resident_bytes": resident});
                    if !self.gpu.supports_astc() {
                        value["astc"]["fault"] = json!(astc_fallback());
                    }
                }
                value["view_allocations"] = renderer.view_allocations().into();
                value["rebuilds"] = renderer.rebuilds().into();
                if let Some(report) = renderer.cover() {
                    let layer = report.cover;
                    value["cover"] = json!({
                        "amount": layer.amount, "height": layer.height, "size": layer.size, "shade": layer.shade,
                        "draw": layer.draw, "seed": layer.seed, "offset": layer.offset,
                        "tile_bytes": report.tile_bytes, "upload_bytes": report.uploaded,
                    });
                }
                if let Some(report) = renderer.polish() {
                    value["polish"] = json!({
                        "draws": report.draws, "direct_triangles": report.triangles,
                        "levels": report.levels, "fine": report.fine,
                    });
                    let spent = self.latest().iter().filter(|(name, _)| name == "polish" || name == "polish blur");
                    if let Some(time) = spent.map(|(_, time)| *time).reduce(|a, b| a + b) {
                        value["polish"]["last_gpu_ms"] = (time.as_secs_f64() * 1000.).into();
                    }
                }
                // Nobody wants to read about the missing rays of a setting that nobody wrote.
                let told = |r: &&RayReport| self.names_rays || r.fault.is_none() || self.gpu.can_trace().is_ok();
                if let Some(report) = renderer.ray_report().filter(told) {
                    value["rays"] = crate::overlays::rays::report(report);
                    if let Some(mirrors) = renderer.ray_mirror_report() {
                        value["rays"]["mirrors"] = crate::overlays::rays::mirrors(&mirrors, self.latest());
                    }
                }
                if let Some(report) = renderer.mirrors() {
                    value["mirrors"] = json!({
                        "rooms":report.rooms, "side":report.side, "bytes":report.bytes, "sources":report.sources,
                        "captured":report.captured, "loaded":report.loaded, "masked":report.masked, "lit":report.lit,
                    });
                    if let Some((_, cost)) = self.latest().iter().find(|(name, _)| name == "room mirrors") {
                        value["mirrors"]["latest_gpu_ms"] = (cost.as_secs_f64() * 1000.).into();
                    }
                }
                if let Some(report) = renderer.streamed() {
                    value["stream"] = streamed(report);
                }
                if let Some(report) = renderer.cloud_shadows() {
                    value["cloud_shadows"] = json!({
                        "clouds": report.clouds, "sun": report.sun, "lamps": report.lamps, "draws": report.draws,
                        "upload_bytes": report.uploaded, "shared_map_bytes": report.maps, "mist_sun": report.mist,
                    });
                }
                if let Some(report) = renderer.motion_report() {
                    value["motion"] = crate::overlays::motion::report(report, self.latest());
                }
            }
            value["draws"] = stats.draws.into();
            if let Some((reflected, size)) = &self.mirror {
                value["mirror"] = json!({"size": size, "triangles": reflected.visible, "draws": reflected.draws});
            }
            if let Some(report) = self.renderer.as_ref().and_then(Renderer::probe_stats) {
                value["probes"] = probes::told(&report).into();
                value["probe_stats"] = json!({
                    "ready":report.is_ready, "points":report.points, "nodes":report.nodes,
                    "bakes":report.bakes, "lit":report.lit, "seconds":report.seconds,
                });
                if let Some(revision) = report.ray_revision {
                    value["probe_stats"]["rays"] = json!({
                        "revision": revision, "queries": report.ray_queries, "updated": report.changed,
                        "updates": report.updates, "rays_per_probe": report.rays, "bounce_rays": report.bounce_rays,
                    });
                    if let Some(ms) = probes::ray_cost(self.latest()) {
                        value["probe_stats"]["rays"]["latest_gpu_ms"] = ms.into();
                    }
                } else if let Some(fault) = &report.ray_fault {
                    value["probe_stats"]["rays"] = json!({"fault":{"cause":fault.cause, "fix":fault.fix}});
                }
                if report.blockers != 0 {
                    value["blockers"] = json!({
                        "boxes":report.blockers, "per_grid":report.blockers.min(32), "updates":report.updates,
                        "changed":report.changed, "rays_per_probe":report.rays,
                        "bounce_rays_per_probe":report.bounce_rays,
                        "rays":if report.changed { report.points * report.rays as usize } else { 0 },
                    });
                    if let Some(ms) = probes::blockers::cost(self.latest()) {
                        value["blockers"]["latest_gpu_ms"] = ms.into();
                    }
                }
            }
        }
        value
    }
    pub(crate) fn counted_at(&self, at: Option<&Value>) -> Result<Value> {
        let mut value = self.counted()?;
        if let Some(at) = at {
            crate::overlays::motion::read(&mut value, at, &self.gpu, self.renderer.as_ref())?;
        }
        Ok(value)
    }
    /// For a capture or an explicit request only. Wait until the copies in assemblies
    /// have been culled and the card has picked a level of detail for each of them.
    pub fn counted(&self) -> Result<Value> {
        let mut value = self.drawn();
        let (Some(renderer), Some(direct)) = (&self.renderer, self.drawn) else { return Ok(value) };
        let (all, mirror) = renderer.counts_with_assemblies(&self.gpu, direct, self.mirror.map(|(stats, _)| stats))?;
        value["triangle_counts"] = "including_assemblies".into();
        value["triangles"] = all.visible.into();
        value["shadow_triangles"] = all.shadow.into();
        value["sun_triangles"] = all.sun_triangles.into();
        value["assemblies"] = json!({"triangles": all.visible-direct.visible,
            "shadow_triangles": all.shadow-direct.shadow,
            "sun_triangles": ([0,1].map(|i| all.sun_triangles[i]-direct.sun_triangles[i]))});
        if let (Some(count), Some((before, _))) = (mirror, self.mirror) {
            value["mirror"]["triangles"] = count.visible.into();
            value["mirror"]["assembly_triangles"] = (count.visible - before.visible).into();
        }
        Ok(value)
    }
    /// How long the passes of the last picture took on the graphics card.
    pub fn times(&mut self) -> Vec<(String, Duration)> {
        if let Some(Pending { frames, mut found, report, .. }) = self.pending.pop() {
            self.pending.clear();
            let count = frames.len();
            // One that has told its time has none left.
            found.extend(frames.into_iter().filter_map(|frame| frame.wait(&self.gpu).ok().flatten()));
            if found.len() == count {
                self.keep(found, report);
            } else {
                // Those of a picture before say nothing about this one.
                self.timings.clear();
                self.upscaling.cost = None;
            }
        }
        self.timings.clone()
    }

    /// As a card that has no clock for its passes.
    #[cfg(test)]
    pub fn without_times(&mut self) {
        self.graph = Graph::new(&self.gpu, 0).unwrap();
        self.pending.clear();
    }

    /// Read the shaders again. After a fault the old ones stay.
    pub fn reload(&mut self, stage: &Scene, library: &Library) -> Result<()> {
        let size = [64, 64];
        let Some(renderer) = &mut self.renderer else { return Ok(()) };
        let functions = library.functions();
        let known = self.functions.replace(functions.clone());
        // The scene is as it was, and can still show one whose file is gone.
        let gone = known.iter().flat_map(|known| known.all()).filter(|one| functions.get(one.name()).is_none());
        let all = functions.all().iter().chain(gone).take(agentengine_render::FUNCTIONS).cloned();
        renderer.set_functions(all.collect())?;
        let is_new = |name: &str| known.as_ref().is_none_or(|known| known.get(name).is_none());
        if self.map_shaders.is_some() && functions.all().iter().any(|one| is_new(one.name())) {
            // A map has every pipeline before it begins to play, so it loads again.
            (self.renderer, self.map_shaders) = (None, None);
            return Ok(());
        }
        // A map uploads nothing for the layer of the probes, and refuses a camera that asks for it.
        let view = View { layers: !probes::LAYER, ..View::to(&Texture::target(size[0], size[1])?)? };
        #[cfg(not(feature = "packaged"))]
        {
            self.passes = None;
        }
        renderer.reload(&self.gpu, stage, &view)
    }
}

fn streamed(report: &agentengine_render::StreamReport) -> Value {
    use agentengine_render::StreamKind;
    let bytes = |b: &agentengine_render::StreamBytes| {
        json!({
            "resident": b.resident, "staging": b.staging, "queued": b.queued, "uploaded": b.uploaded,
        })
    };
    let mut value = json!({
        "total":bytes(&report.all), "cached":bytes(&report.cached), "pending":report.pending,
        "lists":report.lists, "list_total":report.list_total, "reused":report.reused,
        "rows":report.rows, "list_ms":report.list_time.as_secs_f64() * 1000., "cells": {}, "kinds": {},
    });
    for (kind, count) in &report.by_kind {
        let name = match kind {
            StreamKind::Mesh => "mesh",
            StreamKind::Assembly => "assembly",
            StreamKind::MultiMesh => "multimesh",
            StreamKind::Texture => "texture",
            StreamKind::Page => "page",
        };
        value["kinds"][name] = bytes(count);
    }
    for (name, count) in &report.by_cell {
        value["cells"][&**name] = bytes(count);
    }
    for (name, pixels) in &report.coverage {
        value["coverage"][&**name] = (*pixels).into();
    }
    value
}

fn size_of(target: &Texture) -> Option<[u32; 2]> {
    if let Texture::Target(size) = target { Some(**size) } else { None }
}

/// One that keeps the light of its probes beside the folder of the shaders.
fn renderer(gpu: &Gpu, shaders: &std::path::Path, quality: Quality) -> Result<Renderer> {
    let mut made = Renderer::new(gpu, shaders, quality)?;
    if let Some(root) = shaders.parent() {
        made.keep_probes(Some(Box::new(probes::Kept::new(root))));
    }
    Ok(made)
}

fn seen(eye: &Eye, lit: &Lit, time: f64, target: Target) -> View {
    #[expect(clippy::manual_clamp, reason = "`clamp` lets through a number that is none")]
    let near = f64::from(eye.lens.near).max(1e-4).min(1e30);
    View {
        camera: eye.pose(),
        projection: eye.projection(),
        near,
        far: f64::from(eye.lens.far).min(1e35).max(near * 2.),
        environment: lit.environment.clone(),
        target,
        time: time as f32,
        layers: !probes::LAYER,
        ..View::default()
    }
}

/// Leave the first commands in a canvas, and move the others to a new one that goes on in the same way.
fn cut(canvas: &mut Canvas, at: usize) -> Canvas {
    let mut above = canvas.clone();
    canvas.commands.truncate(at);
    let mut place = 0;
    above.commands.retain(|command| {
        place += 1;
        let sets = matches!(command, Draw::Transform(_) | Draw::Clip(_) | Draw::Group { .. } | Draw::EndGroup);
        place > at || sets
    });
    above
}

fn canvas_rgba(pixels: &agentengine_render::Pixels, levels: u32, limit: u32) -> Result<std::borrow::Cow<'_, [u8]>> {
    let [width, height, _] = pixels.size;
    if pixels.kind != agentengine_render::TextureKind::D2 || width.max(height) > limit {
        return Err(Fault::new("The canvas needs a single picture that fits the graphics card")
            .fix(format!("Use one layer no wider or taller than {limit} pixels")));
    }
    pixels.rgba8(levels)
}

#[cfg(test)]
fn read_level(gpu: &Gpu, blit: &wgpu::util::TextureBlitter, texture: &wgpu::Texture, level: u32) -> Result<Vec<u8>> {
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    });
    let size = texture.size().mip_level_size(level, wgpu::TextureDimension::D2);
    let target = agentengine_gpu::texture(
        &gpu.device,
        "canvas",
        size,
        OUTPUT,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    blit.copy(&gpu.device, &mut encoder, &view, &target.create_view(&Default::default()));
    gpu.submit(encoder)?;
    gpu.arrived(gpu.bring(&target)?)
}

#[cfg(feature = "remote")]
#[test]
fn cooked_cutouts_keep_every_level_on_the_card_and_when_unpacked() -> Result<()> {
    use agentengine_assets::{Assets, Format, Root, TextureTarget, cook_for};
    let root = tempfile::tempdir()?;
    let input = root.path().join("source");
    let cooked = root.path().join("cooked");
    std::fs::create_dir(&input)?;
    std::fs::write(input.join("assets.toml"), "texture = [{ files = ['bars.svg'], compress = 'small' }]")?;
    std::fs::write(
        input.join("bars.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24">
        <path d="M0 0h4v24H0zM8 0h4v24H8zM16 0h4v24h-4z" fill="green"/></svg>"#,
    )?;
    let target = TextureTarget { astc: true, bc: false };
    let report = cook_for(&[Root::new("", input)], &cooked, target)?;
    assert!(report.faults.is_empty(), "{:?}", report.faults);
    let bars = Assets::open(cooked)?.get::<agentengine_assets::Texture>("bars.svg")?;
    assert_eq!((bars.format, bars.levels), (Format::Astc6, 5));
    let mut gpu = Gpu::headless()?;
    let blit = gpu.blitter(OUTPUT);
    let mut renderer =
        Renderer::new(&gpu, "built in", Quality { size: [32, 32], shadow_size: 64, ..Default::default() })?;
    for native in [true, false] {
        if native && !gpu.supports_astc() {
            continue;
        }
        if !native {
            gpu.features.remove(wgpu::Features::TEXTURE_COMPRESSION_ASTC);
        }
        let image = agentengine_render::models::texture(&bars)?;
        let texture = renderer.texture(&gpu, &image)?;
        assert_eq!(matches!(texture.format(), wgpu::TextureFormat::Astc { .. }), native);
        for level in 0..bars.levels {
            let sampled = read_level(&gpu, &blit, &texture, level)?;
            let decoded = bars.rgba(0, level);
            assert_eq!(sampled.len(), decoded.len());
            for (i, (pixel, expected)) in sampled.chunks_exact(4).zip(decoded.chunks_exact(4)).enumerate() {
                let x = i % (24 >> level);
                let alpha = if level >= 3 {
                    128
                } else if x & (4 >> level) == 0 {
                    255
                } else {
                    0
                };
                assert_eq!((pixel[3], expected[3]), (alpha, alpha), "{native} {level} {i}");
                assert!(pixel.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= u8::from(native)));
            }
        }
    }
    gpu.check()
}

#[test]
fn canvas_checks_and_decodes_every_level_of_bc_and_astc_pictures() -> Result<()> {
    use agentengine_render::{Format, Pixels, TextureKind};
    let mut gpu = Gpu::headless()?;
    gpu.features.remove(wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::TEXTURE_COMPRESSION_ASTC);
    let blit = gpu.blitter(OUTPUT);
    // Solid red. The BC7 mode 6 endpoints share the low bit of all four channels.
    let bc3 = [255, 0, 0, 0, 0, 0, 0, 0, 0, 0xf8, 0, 0, 0, 0, 0, 0];
    let bc7 = [0xc0, 255, 31, 0, 0, 0, 0xfe, 255, 1, 0, 0, 0, 0, 0, 0, 0];
    let astc = [0xfc, 0xfd, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 255, 255];
    for (format, block) in [(Format::Bc3, bc3), (Format::Bc7, bc7), (Format::Astc4, astc), (Format::Astc6, astc)] {
        let n = format.block();
        let p = Pixels { size: [n, n, 1], kind: TextureKind::D2, format, bytes: block.repeat(3) };
        let red = if format == Format::Bc7 { [255, 1, 1, 255] } else { [255, 0, 0, 255] };
        let expected = red.repeat((n * n + n * n / 4 + 1) as usize);
        assert_eq!(&*canvas_rgba(&p, 3, n)?, expected);
        assert!(canvas_rgba(&p, 3, n - 1).is_err());
        let texture = upload(&gpu, &Texture::mipmapped(p, 3)?)?;
        for level in 0..3 {
            let size = texture.size().mip_level_size(level, wgpu::TextureDimension::D2);
            assert_eq!(read_level(&gpu, &blit, &texture, level)?, red.repeat((size.width * size.height) as usize));
        }
        let mut p = Pixels { size: [n, n, 1], kind: TextureKind::D2, format, bytes: block.repeat(3) };
        p.bytes.pop();
        assert!(canvas_rgba(&p, 3, n).is_err());
        p.format = Format::Rgba8;
        p.bytes = expected;
        assert!(matches!(canvas_rgba(&p, 3, n)?, std::borrow::Cow::Borrowed(_)));
        p.bytes.push(0);
        assert!(upload(&gpu, &Texture::Mipmapped(Arc::new(p), 3)).is_err());
    }
    gpu.check()
}

fn upload(gpu: &Gpu, texture: &Texture) -> Result<wgpu::Texture> {
    let (pixels, levels) = match texture {
        Texture::Image(pixels) => (pixels, 1),
        Texture::Mipmapped(pixels, levels) => (pixels, *levels),
        _ => return Err(Fault::new("this is no picture")),
    };
    let [width, height, _] = pixels.size;
    let rgba = canvas_rgba(pixels, levels, gpu.device.limits().max_texture_dimension_2d)?;
    let made = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("canvas picture"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OUTPUT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut start = 0;
    for level in 0..levels {
        let (w, h) = ((width >> level).max(1), (height >> level).max(1));
        let bytes = w as usize * h as usize * 4;
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { mip_level: level, ..made.as_image_copy() },
            &rgba[start..start + bytes],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        start += bytes;
    }
    gpu.check()?;
    Ok(made)
}

/// Write a PNG small rather than quickly, without its alpha. A model gets it over the network.
pub fn encode_small(image: &Pixels, file: &std::path::Path) -> Result<()> {
    let at = |e: String| Fault::new(e).at(file.to_string_lossy(), 0).fix("check the disk and its permissions");
    let to = std::io::BufWriter::new(std::fs::File::create(file).map_err(|e| at(e.to_string()))?);
    let mut encoder = png::Encoder::new(to, image.width, image.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Balanced);
    let rgb: Vec<u8> = image.rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut writer = encoder.write_header().map_err(|e| at(e.to_string()))?;
    writer.write_image_data(&rgb).map_err(|e| at(e.to_string()))?;
    writer.finish().map_err(|e| at(e.to_string()))
}

/// Write a PNG quickly rather than small.
pub fn encode(image: &Pixels, to: impl std::io::Write) -> Result<()> {
    let fault = |e: png::EncodingError| Fault::new(e.to_string()).fix("check the disk and its permissions");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(to), image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header().map_err(fault)?;
    writer.write_image_data(&image.rgba).map_err(fault)?;
    writer.finish().map_err(fault)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;
    use crate::host::Host;
    use crate::{Light, Material, Mesh, Mood, SkyAir, Start, Step};
    use agentengine_reflect::Reflect;
    use agentengine_world::Transform;

    #[derive(Clone, Reflect)]
    struct Boxes {
        world: World,
        smoothing: Option<Smoothing>,
        /// A picture over all of it.
        page: String,
    }
    impl Game for Boxes {
        const NAME: &str = "boxes";
        type Command = ();
        fn scenes() -> Vec<String> {
            ["boxes", "shapes", "post"].map(String::from).into()
        }
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let ground = world.spawn("ground");
            world.with(ground, Mesh::plane(20., 20.));
            match start.scene.as_deref() {
                Some("shapes") => shapes(&mut world),
                Some("boxes") => boxes(&mut world),
                _ => {}
            }
            Ok(Self { world, smoothing: None, page: String::new() })
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn draw(&self, frame: &mut Frame) {
            if self.page == "ruler" {
                for i in 0..32 {
                    let x = frame.size.x * i as f32 / 32.;
                    let rect = Rect2::new(Vec2::new(x, 0.), Vec2::new(frame.size.x / 32., frame.size.y * 0.125));
                    frame.canvas.draw_rect(
                        rect,
                        if i % 2 == 0 { Color::WHITE } else { Color::BLACK },
                        true,
                        -1.,
                        false,
                    );
                }
            } else if !self.page.is_empty() {
                let page = Image::new(self.page.as_str(), 320, 180);
                frame.canvas.draw_texture_rect(&page, Rect2::new(Vec2::ZERO, frame.size), false, Color::WHITE, false);
            }
        }
        fn preferences(&self) -> crate::Preferences {
            crate::Preferences { smoothing: self.smoothing, ..Default::default() }
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
    }

    fn boxes(world: &mut World) {
        for i in 0..5 {
            let one = world.spawn(format!("box {i}").as_str());
            let side = 0.7 + 0.15 * i as f32;
            world.with(one, Mesh::cube(side));
            let at = Vec3::new(i as f32 * 1.6 - 3.2, side * 0.5, (i % 2) as f32 * -1.2);
            world.with(one, Transform::at(at).turned(Vec3::UP, 20. * i as f32));
        }
    }

    fn shapes(world: &mut World) {
        let all = [
            ("rounded", Mesh::rounded(Vec3::splat(1.), 0.15), Material::color(Color::rgb(0.9, 0.35, 0.25))),
            ("ball", Mesh::ball(0.5), Material::metal(Color::rgb(0.95, 0.75, 0.4))),
            ("capsule", Mesh::capsule(0.3, 1.2), Material::color(Color::rgb(0.25, 0.55, 0.9))),
            ("cylinder", Mesh::cylinder(0.4, 1.), Material::color(Color::rgb(0.3, 0.7, 0.45))),
            ("cone", Mesh::cone(0.5, 1.), Material::color(Color::rgb(0.95, 0.75, 0.25))),
            ("torus", Mesh::torus(0.45, 0.14), Material::glowing(Color::rgb(0.4, 0.9, 1.), 2.)),
            ("wedge", Mesh::wedge(1., 1., 1.), Material::color(Color::rgb(0.6, 0.4, 0.8))),
            ("glass", Mesh::ball(0.5), Material::glass(Color::rgb(0.6, 0.9, 0.85))),
        ];
        for (i, (name, mesh, material)) in all.into_iter().enumerate() {
            let one = world.spawn(name);
            world.with(one, mesh).with(one, material);
            let at = Vec3::new((i % 4) as f32 * 1.6 - 2.4, 0.6, (i / 4) as f32 * 1.6 - 0.8);
            world.with(one, Transform::at(at));
        }
        let lamp = world.spawn("lamp");
        world
            .with(lamp, Light::lamp(Color::rgb(1., 0.7, 0.4), 3., 5.))
            .with(lamp, Transform::at(Vec3::new(0., 1.5, 1.6)));
    }

    fn host(scene: &str) -> Host<Boxes> {
        let root = std::env::temp_dir().join("agentengine no such folder");
        Host::new(Session::new(1, Some(scene), root).unwrap())
    }

    #[test]
    fn cloud_motion_keeps_the_tick_when_grain_is_off() -> Result<()> {
        use crate::Cover;
        use agentengine_core::Tick;
        let mut host = host("boxes");
        let sky = host.session.state.game.world.spawn("sky");
        let layer =
            Cover { amount: 0.5, height: 40., size: 24., shade: 0.9, seed: 13, wind: Vec2::new(6., -2.), draw: true };
        let shot = Shot { grain: false, ..Shot::new([240, 136]) };
        let set = |host: &mut Host<Boxes>, cover| {
            let day = Sky {
                cover,
                grain: 0.5,
                tone: Some(crate::Tone::Neutral),
                sun: Some([65., 25.]),
                ..Sky::new(Mood::Day)
            };
            host.session.state.game.world.with(sky, day);
        };
        set(&mut host, None);
        let clear = host.take(&shot)?;
        set(&mut host, Some(Cover { amount: 0., ..layer }));
        assert!(clear == host.take(&shot)?);
        assert!(host.painter()?.drawn().get("cover").is_none());
        set(&mut host, Some(layer));
        let grain = Shot { grain: true, ..shot.clone() };
        let mut seen = Vec::new();
        for tick in [0, 1, 2_160_001, 0] {
            host.session.tick = Tick(tick);
            let plain = host.take(&shot)?;
            let offsets = json!(layer.at_tick(Tick(tick)).offset);
            assert_eq!(host.painter()?.drawn()["cover"]["offset"], offsets);
            assert!(plain.mismatches(&host.take(&grain)?)? > 100);
            let report = host.painter()?.drawn();
            assert_eq!(report["cover"]["offset"], offsets);
            assert_eq!(report["cover"]["tile_bytes"], 699_050);
            assert_eq!(report["cover"]["upload_bytes"], 0);
            seen.push(plain);
        }
        assert!(seen[0] != clear && seen[0] != seen[1]);
        assert!(seen[0] == seen[3] && seen[1] == seen[2]);
        let overlay = Shot { overlays: vec!["soft-shadows".into()], ..shot };
        assert!(host.take(&overlay)? != seen[0]);
        Ok(())
    }

    #[test]
    fn only_games_asking_for_a_scene_ceiling_load_the_filter() -> Result<()> {
        let mut host = host("boxes");
        let shot = Shot::new([240, 136]);
        let native = host.take(&shot)?;
        let original = host.painter()?.gpu.pipelines_made();
        host.session.player.profile.preferences.render_height = Some(0);
        assert!(native == host.take(&shot)?);
        assert_eq!(host.painter()?.gpu.pipelines_made(), original + 1);
        host.session.player.profile.preferences.render_height = Some(100);
        host.take(&shot)?;
        assert_eq!(host.painter()?.gpu.pipelines_made(), original + 1);
        assert_eq!(host.painter()?.drawn()["scene_size"], json!([176, 100]));
        Ok(())
    }

    #[test]
    fn a_picture_that_waits_for_its_time_is_not_dropped_before_it_comes() {
        // Each time comes five pictures after its own.
        let (mut pending, mut told) = (Vec::new(), 0);
        for now in 0..100 {
            pending.push(now);
            make_room(&mut pending, |_| true);
            assert!(pending.len() <= 6 && pending.last() == Some(&now));
            if let Some(i) = pending.iter().rposition(|made| made + 5 <= now) {
                pending.drain(..=i);
                told += 1;
            }
        }
        assert!(told > 90, "{told}");
        // And later still, they come less often, but they do.
        let (mut pending, mut told) = (Vec::new(), 0);
        for now in 0..100 {
            pending.push(now);
            make_room(&mut pending, |_| true);
            if let Some(i) = pending.iter().rposition(|made| made + 12 <= now) {
                pending.drain(..=i);
                told += 1;
            }
        }
        assert!(told > 20, "{told}");
        // For a while there is no counter for any, and then for every second one.
        let (mut pending, mut told) = (Vec::new(), 0);
        let comes = |made: &i32| *made > 20 && made % 2 == 0;
        for now in 0..100 {
            pending.push(now);
            make_room(&mut pending, comes);
            assert!(pending.last() == Some(&now));
            if let Some(i) = pending.iter().rposition(|made| comes(made) && made + 5 <= now) {
                pending.drain(..=i);
                told += 1;
            }
        }
        assert!(told > 30, "{told}");
    }

    #[test]
    fn only_pictures_of_the_window_tell_it_how_slow_the_card_is() -> Result<()> {
        let mut host = host("boxes");
        for _ in 0..3 {
            host.take(&Shot::new([320, 180]))?;
        }
        let painter = host.painter()?;
        painter.look_at_times()?;
        assert_eq!(painter.window_time, None);
        // A picture has no times while the other tests of this program hold all counters, so it takes one after another. The
        // first look asks for the times, and a later one finds them.
        let begun = std::time::Instant::now();
        while begun.elapsed() < Duration::from_secs(20) {
            host.show(&Shot::new([320, 180]))?;
            let painter = host.painter()?;
            for frame in painter.pending.iter().flat_map(|one| &one.frames) {
                painter.gpu.wait(frame.index.clone())?;
            }
            painter.look_at_times()?;
            if painter.window_time.is_some() {
                return Ok(());
            }
        }
        panic!("no time of the window")
    }

    #[test]
    fn only_the_window_of_a_person_who_plays_gets_fewer_rows() -> Result<()> {
        assert_eq!(
            (rows(1080, 0, 1.), rows(1080, 900, 1.), rows(1080, 900, 0.5), rows(1080, 0, 0.5)),
            (0, 900, 450, 540)
        );
        assert_eq!((lowest(1080, 0, 720), lowest(1080, 900, 720)), (Some(2. / 3.), Some(0.8)));
        assert_eq!((lowest(720, 0, 720), lowest(1080, 0, 0)), (None, None));
        let mut host = host("boxes");
        let sky = host.session.state.game.world.spawn("sky");
        host.session.state.game.world.with(sky, Sky { render_least: 90, ..Sky::new(Mood::Day) });
        let steered = |part: f64| Shot { steered: part, ..Shot::new([320, 180]) };
        let scene = |host: &mut Host<Boxes>| host.painter().unwrap().drawn()["scene_size"].clone();
        host.show(&steered(1.))?;
        assert_eq!((host.lowest, scene(&mut host)), (Some(0.5), json!([320, 180])));
        let made = host.painter()?.gpu.pipelines_made();
        for (part, size) in [(0.75, [240, 135]), (0.2, [160, 90]), (1., [320, 180])] {
            host.show(&steered(part))?;
            assert_eq!(scene(&mut host), json!(size), "{part}");
        }
        host.take(&steered(0.5))?;
        assert_eq!(scene(&mut host), json!([320, 180]), "a picture of its own has all rows");
        host.session.player.profile.preferences.upscale = Some(crate::Upscale::Fsr);
        host.show(&steered(0.5))?;
        assert_eq!(
            (host.lowest, scene(&mut host)),
            (None, json!([320, 180])),
            "several pictures cost more than all rows"
        );
        host.session.player.profile.preferences.upscale = None;
        host.session.player.profile.preferences.render_height = Some(0);
        host.show(&steered(0.5))?;
        assert_eq!((host.lowest, scene(&mut host)), (None, json!([320, 180])), "the player has chosen");
        host.session.player.profile.preferences.render_height = None;
        host.session.state.game.world.get_mut::<Sky>(sky).unwrap().render_least = 0;
        host.show(&steered(0.5))?;
        assert_eq!((host.lowest, scene(&mut host)), (None, json!([320, 180])), "nobody asked for it");
        assert_eq!(host.painter()?.gpu.pipelines_made(), made, "nothing compiles in play");
        Ok(())
    }

    #[test]
    fn enlargement_keeps_the_interface_and_reference_pictures_at_full_resolution() -> Result<()> {
        assert_eq!(scene_size([1397, 840], 720), [1197, 720]);
        assert_eq!(scene_size([1280, 720], 900), [1280, 720]);
        assert_eq!(scene_size([1, 991], 90), [1, 90]);
        let mut host = host("boxes");
        host.session.state.game.page = "ruler".into();
        let sky = host.session.state.game.world.spawn("sky");
        let mut daylight = Sky::new(Mood::Day);
        daylight.render_height = 90;
        host.session.state.game.world.with(sky, daylight);
        let shot = Shot::new([320, 180]);
        let player = |host: &mut Host<Boxes>, height| {
            host.session.player.profile.preferences.render_height = height;
        };
        player(&mut host, Some(0));
        let native = host.take(&shot)?;
        assert_eq!(host.painter()?.drawn()["scene_size"], json!([320, 180]));
        let ready = host.painter()?.gpu.pipelines_made();
        player(&mut host, None);
        let scaled = host.take(&shot)?;
        assert_eq!(host.painter()?.drawn()["scene_size"], json!([160, 90]));
        assert_eq!((scaled.width, scaled.height), (320, 180));
        let strip = 320 * 4 * 18;
        assert!(native.rgba[..strip].contains(&0) && native.rgba[..strip].contains(&255));
        assert!(scaled.rgba[..strip] == native.rgba[..strip]);
        assert!(scaled.mismatches(&native)? > 100);
        let error: u64 = scaled.rgba.iter().zip(&native.rgba).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        assert!(error < 6 * 320 * 180 * 3, "scene shifted or orientation changed");
        player(&mut host, Some(126));
        let display = host.show(&shot)?;
        assert_eq!(display.texture().width(), 320);
        assert_eq!(host.painter()?.drawn()["scene_size"], json!([224, 126]));
        assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
        player(&mut host, Some(1));
        host.take(&shot)?;
        assert_eq!(host.painter()?.drawn()["scene_size"], json!([2, 1]));
        player(&mut host, Some(0));
        assert!(host.take(&shot)? == native);
        player(&mut host, None);
        assert!(host.take(&shot)? == scaled);
        let reference = Shot { fine: 4, ..Shot::new(shot.size) };
        host.take(&reference)?;
        assert_eq!(host.painter()?.drawn()["scene_size"], json!([320, 180]));
        let crop = Shot { part: Some(Part { corner: [32, 24], size: [120, 108], zoom: 1. }), ..shot };
        assert_eq!(host.prepare(&crop)?.render_height, 0);
        Ok(())
    }

    #[test]
    fn settled_requires_one_valid_count_and_a_smaller_3d_picture() -> Result<()> {
        let mut game = host("boxes");
        let mut shot = Shot { settled: Some(16), ..Shot::new([320, 180]) };
        for n in [0, 65, u32::MAX] {
            shot.settled = Some(n);
            assert!(game.take(&shot).unwrap_err().fix.contains("64"));
        }
        shot.settled = Some(1);
        shot.fine = 4;
        assert!(game.take(&shot).unwrap_err().cause.contains("--fine"));
        shot.fine = 1;
        let mut mode = temporal::Upscaling::default();
        let mut picture = game.prepare(&shot)?;
        assert!(mode.choose(&picture, false).unwrap_err().fix.contains("render_height"));
        picture.render_height = 120;
        assert_eq!(mode.choose(&picture, false)?.unwrap().method, agentengine_render::Method::Fsr);
        picture.eye = None;
        assert!(mode.choose(&picture, false).unwrap_err().fix.contains("3D"));
        Ok(())
    }

    #[test]
    fn settled_and_live_views_are_separate_and_keep_native_text() -> Result<()> {
        agentengine_testkit::at_night!();
        use crate::Upscale;
        let mut game = host("boxes");
        game.session.state.game.page = "ruler".into();
        let sky = game.session.state.game.world.spawn("sky");
        let mut day = Sky::new(Mood::Day);
        day.render_height = 120;
        day.upscale = Upscale::Fsr;
        game.session.state.game.world.with(sky, day);
        let size = [320, 180];
        let plain = Shot { grain: false, ..Shot::new(size) };
        let settled = Shot { settled: Some(16), ..plain.clone() };
        let before = game.session.hash();
        let spatial = game.take(&plain)?;
        assert!(game.painter()?.drawn().get("upscale").is_none());
        let image = game.take(&settled)?;
        let info = game.painter()?.drawn();
        assert_eq!(info["upscale"]["used"], "fsr");
        assert_eq!(info["upscale"]["samples"], 16);
        assert_eq!(info["upscale"]["render"], json!([213, 120]));
        assert_eq!(info["upscale"]["display"], json!(size));
        let ruler = 320 * 4 * 18;
        assert!(image.rgba[..ruler] == spatial.rgba[..ruler]);
        assert!(image.mismatches(&spatial)? > 100);
        let display = game.show(&plain)?;
        assert_eq!([display.texture().width(), display.texture().height()], size);
        assert_eq!(game.painter()?.drawn()["upscale"]["samples"], 1);
        // This frame was submitted without presenting a surface.
        game.show(&plain)?;
        assert_eq!(game.painter()?.drawn()["upscale"]["samples"], 1);
        assert!(game.take(&settled)? == image);
        assert!(game.take(&plain)? == spatial);
        assert!(game.painter()?.drawn().get("upscale").is_none());
        let part = Part { corner: [55, 29], size: [98, 73], zoom: 1. };
        let cut = game.take(&Shot { part: Some(part), ..settled.clone() })?;
        assert_eq!((cut.width, cut.height), (98, 73));
        for (row, y) in cut.rgba.chunks_exact(98 * 4).zip(29..102) {
            let left = (y * 320 + 55) * 4;
            assert!(row == &image.rgba[left..left + 98 * 4]);
        }
        let fine = game.take(&Shot { fine: 16, ..plain.clone() })?;
        assert!(game.painter()?.drawn().get("upscale").is_none());
        let sum: u64 = image
            .rgba
            .chunks_exact(4)
            .zip(fine.rgba.chunks_exact(4))
            .map(|(a, b)| (0..3).map(|i| u64::from(a[i].abs_diff(b[i]))).sum::<u64>())
            .sum();
        let error = sum as f64 / (320. * 180. * 3.);
        eprintln!("settled 16 vs fine 16, mean error {error} of 255");
        assert!(error <= 2.);
        game.session.player.profile.preferences.upscale = Some(Upscale::Off);
        game.show(&plain)?;
        assert!(game.painter()?.drawn().get("upscale").is_none());
        assert!(game.take(&settled)? == image);
        assert_eq!(before, game.session.hash());
        Ok(())
    }

    #[test]
    fn settled_preferences_do_not_change_film_or_replay_pictures() -> Result<()> {
        let mut game = host("boxes");
        game.session.player.profile.preferences.render_height = Some(64);
        game.session.player.profile.preferences.upscale = Some(crate::Upscale::Fsr);
        game.session.record()?;
        let shot = Shot::new([180, 108]);
        game.step();
        let ordinary = game.take(&shot)?;
        let copy = game.session.copy()?;
        let session = std::mem::replace(&mut game.session, copy);
        assert!(game.take(&shot)? == ordinary);
        assert!(game.painter()?.drawn().get("upscale").is_none());
        game.session = session;
        game.step();
        let replay = game.session.finish()?;
        game.session.play(replay)?;
        game.step();
        assert!(game.session.is_played());
        game.show(&shot)?;
        assert!(game.painter()?.drawn().get("upscale").is_none());
        assert!(game.take(&shot)? == ordinary);
        Ok(())
    }

    /// Whatever was drawn before, and in whatever order the things came.
    #[test]
    fn equal_states_give_equal_pictures() {
        let shot = Shot::new([320, 180]);
        let mut fresh = host("shapes");
        let first = fresh.take(&shot).unwrap();
        let lit = first.rgba.chunks(4).filter(|p| p[..3] != first.rgba[..3]).count();
        assert!(lit > first.rgba.len() / 8, "the picture is almost empty");

        let mut old = host("boxes");
        old.take(&shot).unwrap();
        old.sheet(&["front".into(), "top".into()]).unwrap();
        let extra = old.session.state.game.world.spawn("extra");
        old.session.state.game.world.with(extra, Mesh::ball(2.));
        old.take(&Shot { overlays: vec!["names".into(), "bounds".into()], ..shot.clone() }).unwrap();
        old.session.load(&fresh.session.save()).unwrap();
        assert_eq!(old.take(&shot).unwrap().mismatches(&first).unwrap(), 0);
        // As a window draws it.
        let picture = old.composer.compose(&old.session, &shot, &[]).unwrap();
        let Host { composer, session, .. } = &mut fresh;
        let fresh_live = session.live();
        let mut painter = Painter::new(Arc::new(Gpu::headless().unwrap()), std::path::Path::new(""), true).unwrap();
        let painted = painter.paint(picture, composer, fresh_live, true).unwrap();
        assert_eq!(painter.read(&painted, shot.size).unwrap().mismatches(&first).unwrap(), 0);
    }

    /// The next level can have as many things as the one before, and a window only looks for what has changed.
    #[test]
    fn a_window_shows_the_next_level_and_not_the_colors_of_the_last_one() {
        let level = |color, size| {
            let mut host = host("post");
            let world = &mut host.session.state.game.world;
            let one = world.spawn("one");
            world.with(one, Mesh::cube(size)).with(one, Material::color(color));
            host
        };
        let shot = Shot { exact: false, ..Shot::new([320, 180]) };
        let (mut host, mut next) = (level(Color::rgb(1., 0., 0.), 1.), level(Color::rgb(0., 0., 1.), 2.));
        host.take(&shot).unwrap();
        host.session.state.game.world = next.session.state.game.world.clone();
        let (shown, wanted) = (host.take(&shot).unwrap(), next.take(&shot).unwrap());
        assert_eq!(shown.mismatches(&wanted).unwrap(), 0);
    }

    /// A lamp that was nearer has a finer shadow map, and in a window it keeps that for a while.
    #[test]
    fn shadows_of_lamps_have_nothing_of_the_picture_before() {
        let take = |ways: &mut dyn Iterator<Item = usize>| -> Vec<(usize, Pixels)> {
            let mut host = host("post");
            let world = &mut host.session.state.game.world;
            let [floor, eye] = ["floor", "eye"].map(|name| world.spawn(name));
            world.with(floor, Mesh::cuboid(12., 0.2, 8.)).with(floor, Transform::at(Vec3::new(0., -0.7, 0.)));
            for i in 0..12u8 {
                let post = world.spawn("post");
                let at = Vec3::new(f32::from(i % 4) * 2.2 - 3.3, 0., f32::from(i / 4) * 2. - 2.);
                world.with(post, Mesh::cuboid(0.3, 1.2, 0.3)).with(post, Transform::at(at));
            }
            for x in [-2., 2.5] {
                let lamp = world.spawn("lamp");
                world.with(lamp, Light { shadow: true, ..Light::lamp(Color::rgb(1., 0.8, 0.6), 3., 8.) });
                world.with(lamp, Transform::at(Vec3::new(x, 2., 1.)));
            }
            world.with(eye, crate::Camera::default());
            let mut step = |way: usize| {
                let from = Vec3::new(0., 5. + 5. * way as f32, 4.);
                host.session.state.game.world.with(eye, Transform::at(from).look_at(Vec3::ZERO));
                (way, host.take(&Shot::new([320, 180])).unwrap())
            };
            ways.map(&mut step).collect()
        };
        let mut back = take(&mut (0..6).rev());
        back.reverse();
        for ((way, there), (_, back)) in take(&mut (0..6)).iter().zip(&back) {
            assert_eq!(there.mismatches(back).unwrap(), 0, "step {way}");
        }
    }

    /// Not even with something beside it that looks the same.
    #[test]
    fn a_figure_stands_alone_in_its_picture() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let (one, two) = (world.spawn("one"), world.spawn("two"));
        world.with(one, Mesh::cube(1.)).with(two, Mesh::cube(1.));
        world.with(two, Transform::at(Vec3::new(1.2, 0., 0.)));
        let bare = |host: &mut Host<Boxes>, page: &str| {
            host.session.state.game.page = page.into();
            let picture = host.take(&Shot::new([320, 180])).unwrap();
            picture.rgba.chunks(4).filter(|pixel| pixel[..3] == [255, 0, 255]).count()
        };
        assert_eq!(bare(&mut host, ""), 0);
        let both = ["figure:one#ff00ff", "figure:two#ff00ff"].map(|page| bare(&mut host, page));
        host.session.state.game.world.despawn(two);
        let alone = bare(&mut host, "figure:one#ff00ff");
        assert!((20_000..55_000).contains(&alone), "{alone} of 57600");
        assert_eq!(both, [alone; 2]);
    }

    #[test]
    fn what_is_in_a_picture_is_told_without_drawing_it() {
        let mut host = host("boxes");
        let world = &mut host.session.state.game.world;
        let wall = world.spawn("wall");
        world.with(wall, Mesh::cuboid(4., 4., 0.2)).with(wall, Transform::at(Vec3::new(0., 2., 3.)));
        let eye = world.spawn("eye");
        world.with(eye, crate::Camera::default()).with(eye, Transform::at(Vec3::new(0., 1., 9.)));
        let seen = host.inspect(&Shot::new([1280, 720]), 40).unwrap();
        let find =
            |list: &str, name: &str| seen[list].as_array().unwrap().iter().find(|one| one["entity"] == name).cloned();
        let front = find("entities", "wall").unwrap();
        assert_eq!(front["distance"].as_f64().unwrap().round(), 6.);
        assert!(front["share"].as_f64().unwrap() > 0.2, "{front}");
        assert_eq!(find("hidden", "box 2").unwrap()["hidden_by"], "wall");
        // From above nothing is in its way.
        let sight = Sight::parse(&"top".into(), host.session.world()).unwrap();
        let above = host.inspect(&Shot { sight, ..Shot::new([1280, 720]) }, 40).unwrap();
        assert!(above["entities"].as_array().unwrap().iter().any(|one| one["entity"] == "box 2"), "{above}");
    }

    #[test]
    fn the_fog_of_the_player_does_not_hide_a_whole_scene_from_above() {
        let mut host = host("boxes");
        let sky = host.session.state.game.world.spawn("sky");
        let mut seen = |fog, view: &str| {
            host.session.state.game.world.with(sky, Sky { fog, ..Sky::new(Mood::Day) });
            let sight = Sight::parse(&view.into(), host.session.world()).unwrap();
            host.take(&Shot { sight, ..Shot::new([320, 180]) }).unwrap()
        };
        let (thin, thick) = (seen(None, "top"), seen(Some(0.5), "top"));
        assert_eq!(thin.mismatches(&thick).unwrap(), 0);
        let (thin, thick) = (seen(None, "game"), seen(Some(0.5), "game"));
        assert!(thin.mismatches(&thick).unwrap() > 0);
    }

    /// A sky can ask for all of them, and for the edges what the player wants comes first.
    #[test]
    fn occlusion_smoothing_and_a_tone_come_from_the_sky() {
        let mut host = host("boxes");
        let sky = host.session.state.game.world.spawn("sky");
        let mut seen = |wanted: Sky, player| {
            host.session.state.game.world.with(sky, wanted);
            host.session.state.game.smoothing = player;
            host.take(&Shot::new([320, 180])).unwrap()
        };
        let day = || Sky::new(Mood::Day);
        let plain = seen(day(), None);
        let mut apart = |wanted, player| seen(wanted, player).mismatches(&plain).unwrap();
        assert!(apart(Sky { occlusion: 1., ..day() }, None) > 500);
        let best = || Sky { smoothing: Some(Smoothing::Best), ..day() };
        assert!(apart(best(), None) > 0);
        assert_eq!(apart(best(), Some(Smoothing::Samples)), 0);
        assert!(apart(day(), Some(Smoothing::Soft)) > 100);
        let toned = [crate::Tone::Neutral, crate::Tone::Agx].map(|tone| apart(Sky { tone: Some(tone), ..day() }, None));
        assert!(toned[0] > 100 && toned[1] > 10_000, "{toned:?}");
        assert_eq!(apart(day(), None), 0);
    }

    /// A scene that has lamps, with a table of colors in the folder.
    fn at_night(folder: &std::path::Path) -> Host<Boxes> {
        std::fs::create_dir_all(folder.join("assets/looks")).unwrap();
        // Without red.
        let lines = (0..8).map(|i| format!("0 {} {}\n", i / 2 % 2, i / 4));
        let table = lines.fold("LUT_3D_SIZE 2\n".to_owned(), |all, line| all + &line);
        std::fs::write(folder.join("assets/looks/cold.cube"), table).unwrap();
        let mut host = Host::new(Session::<Boxes>::new(1, Some("boxes"), folder.into()).unwrap());
        let world = &mut host.session.state.game.world;
        for (i, x) in [-3.4, 0.4, 3.1].into_iter().enumerate() {
            let lamp = world.spawn(format!("lamp {i}").as_str());
            world.with(lamp, Mesh::ball(0.12)).with(lamp, Transform::at(Vec3::new(x, 2.2, 0.5)));
            world.with(lamp, Material::glowing(Color::rgb(1., 0.8, 0.5), 16.));
        }
        host
    }
    fn dark() -> Sky {
        Sky { tone: Some(crate::Tone::Agx), ..Sky::new(Mood::Night) }
    }

    #[test]
    fn a_part_of_a_picture_has_the_light_of_lamps_beside_it() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = at_night(folder.path());
        let sky = host.session.state.game.world.spawn("sky");
        host.session.state.game.world.with(sky, Sky { bloom: 1., halation: 0.5, vignette: Some(0.5), ..dark() });
        let whole = host.take(&Shot::new([960, 540])).unwrap();
        for (corner, size) in [([500, 60], [200, 120]), ([0, 300], [333, 240]), ([0, 0], [960, 540])] {
            let part = Some(Part { corner, size, zoom: 1. });
            let own = host.take(&Shot { part, ..Shot::new([960, 540]) }).unwrap();
            assert_eq!([own.width, own.height], size);
            let (mut most, mut sum) = (0, 0);
            for (y, row) in own.rgba.chunks((size[0] * 4) as usize).enumerate() {
                let at = (((corner[1] as usize + y) * 960) + corner[0] as usize) * 4;
                for (a, b) in row.iter().zip(&whole.rgba[at..]) {
                    let apart = u32::from(a.abs_diff(*b));
                    (most, sum) = (most.max(apart), sum + apart);
                }
            }
            let mean = f64::from(sum) / own.rgba.len() as f64;
            assert!(mean < 0.6 && most < 12, "{corner:?}: {mean} {most}");
        }
    }

    #[test]
    fn a_table_and_grain_come_from_the_sky() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = at_night(folder.path());
        let sky = host.session.state.game.world.spawn("sky");
        let seen = |host: &mut Host<Boxes>, wanted: Sky| {
            host.session.state.game.world.with(sky, wanted);
            host.take(&Shot::new([320, 180])).unwrap()
        };
        let red = |picture: &Pixels| picture.rgba.iter().step_by(4).map(|v| u64::from(*v)).sum::<u64>();
        let plain = seen(&mut host, dark());
        let cold = || Sky { lut: Some("cold".into()), ..dark() };
        assert!(red(&plain) > 100_000 && red(&seen(&mut host, cold())) == 0);
        // Saved again, it counts at once.
        let file = folder.path().join("assets/looks/cold.cube");
        let table = std::fs::read_to_string(&file).unwrap().replace("\n0 ", "\n1 ");
        let until = std::time::Instant::now() + Duration::from_secs(60);
        while red(&seen(&mut host, cold())) == 0 && std::time::Instant::now() < until {
            // Again and again, because a busy system loses some changes for good.
            std::fs::write(&file, &table).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            host.composer.library.poll();
        }
        assert_eq!(red(&seen(&mut host, cold())), 255 * 320 * 180);
        assert_eq!(host.composer.library.take_faults().len(), 0);
        // One that is not there says so and changes nothing.
        let without = seen(&mut host, Sky { lut: Some("colt".into()), ..dark() });
        assert_eq!(without.mismatches(&plain).unwrap(), 0);
        let told = format!("{:?}", host.session.log(Default::default()));
        assert!(told.contains("colt") && told.contains("cold.cube"), "{told}");

        // A mood has contrast, dark corners and glow for finished colors, and a table for the logarithm gets none of it.
        let log = || Sky { tone: Some(crate::Tone::Log), lut: Some("cold".into()), ..dark() };
        let bare = Sky { contrast: Some(1.), vignette: Some(0.), glow: Some(0.), ..log() };
        let bare = seen(&mut host, bare).rgba;
        assert!(seen(&mut host, log()).rgba == bare && seen(&mut host, Sky { halo: 1., ..log() }).rgba == bare);

        let grain = || Sky { grain: 0.5, ..dark() };
        let first = seen(&mut host, grain());
        assert!(first.mismatches(&plain).unwrap() > 1000);
        assert_eq!(seen(&mut host, grain()).mismatches(&first).unwrap(), 0);
        host.session.state.game.world.with(sky, grain());
        host.session.step();
        assert!(seen(&mut host, grain()).mismatches(&first).unwrap() > 1000, "another tick has another grain");
    }

    /// The mean of many looks like a picture with many times the pixels, made smaller.
    #[test]
    fn a_fine_picture_has_no_steps() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = at_night(folder.path());
        let sky = host.session.state.game.world.spawn("sky");
        host.session.state.game.world.with(sky, dark());
        let shot = Shot::new([240, 135]);
        let large = host.take(&Shot::new([1920, 1080])).unwrap();
        let light = |v: u8| Color::rgb(f64::from(v) / 255., 0., 0.).srgb_to_linear().r;
        let mut wanted = vec![0f32; 240 * 135];
        for (i, pixel) in large.rgba.chunks_exact(4).enumerate() {
            wanted[i / 1920 / 8 * 240 + i % 1920 / 8] += light(pixel[0]) / 64.;
        }
        let far = |picture: &Pixels| -> f32 {
            let all = picture.rgba.iter().step_by(4).zip(&wanted);
            (all.map(|(a, b)| (light(*a) - b).powi(2)).sum::<f32>() / wanted.len() as f32).sqrt()
        };
        let plain = host.take(&shot).unwrap();
        let fine = host.take(&Shot { fine: 16, ..shot.clone() }).unwrap();
        println!("{} {}", far(&plain), far(&fine));
        assert!(far(&fine) < far(&plain) * 0.5, "{} {}", far(&fine), far(&plain));
        assert_eq!(host.take(&Shot { fine: 16, ..shot.clone() }).unwrap().mismatches(&fine).unwrap(), 0);
        assert_eq!(host.take(&shot).unwrap().mismatches(&plain).unwrap(), 0);
        assert!(host.take(&Shot { fine: 65, ..shot }).is_err());
    }

    /// The sky and an entity can have it, and both only in the picture of the player.
    #[test]
    fn air_is_in_the_picture_of_the_player_alone() {
        let mut host = host("boxes");
        let world = &mut host.session.state.game.world;
        let (sky, mist) = (world.spawn("sky"), world.spawn("mist"));
        world.with(mist, Transform::at(Vec3::new(0., 1., 0.)));
        let mut seen = |air: Option<SkyAir>, cloud: Option<f32>, view: &str| {
            let world = &mut host.session.state.game.world;
            world.with(sky, Sky { air, ..Sky::new(Mood::Day) });
            world.remove::<crate::Air>(mist);
            if let Some(density) = cloud {
                world.with(mist, crate::Air { density, ..Default::default() });
            }
            let sight = Sight::parse(&view.into(), host.session.world()).unwrap();
            host.take(&Shot { sight, ..Shot::new([320, 180]) }).unwrap()
        };
        let thick = Some(SkyAir { density: 0.1, ..SkyAir::default() });
        for view in ["top", "game"] {
            let plain = seen(None, None, view);
            let mut apart = |air, cloud| seen(air, cloud, view).mismatches(&plain).unwrap();
            let [all, mist, off] = [apart(thick, None), apart(None, Some(0.5)), apart(None, Some(0.))];
            assert!(
                off == 0 && if view == "top" { all + mist == 0 } else { all > mist && mist > 500 },
                "{view} {all} {mist}"
            );
            assert_eq!(apart(None, None), 0);
        }
    }

    /// It is in the picture of its camera alone, a part of that is as blurred as the whole, and what a game draws over it
    /// stays sharp.
    #[test]
    fn a_focus_blurs_the_scene_of_its_camera() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = at_night(folder.path());
        let world = &mut host.session.state.game.world;
        let (sky, camera) = (world.spawn("sky"), world.spawn("camera"));
        world.with(sky, dark());
        world.with(camera, Transform::at(Vec3::new(0., 1.2, 6.)));
        let lens = Camera { aperture: 1.4, ..Camera::lens(50.) };
        let mut seen = |focus: Option<f32>, view: &str, part: Option<Part>| {
            let focus = focus.map(crate::Focus::At);
            host.session.state.game.world.with(camera, Camera { focus, ..lens });
            let sight = Sight::parse(&view.into(), host.session.world()).unwrap();
            host.take(&Shot { part, sight, ..Shot::new([960, 540]) }).unwrap()
        };
        assert_eq!(seen(Some(2.), "top", None).mismatches(&seen(None, "top", None)).unwrap(), 0);
        let whole = seen(Some(2.), "game", None);
        assert!(whole.mismatches(&seen(None, "game", None)).unwrap() > 20_000);
        let (corner, size) = ([500, 60], [200, 120]);
        let part = seen(Some(2.), "game", Some(Part { corner, size, zoom: 1. }));
        let own = whole.rgba.chunks(960 * 4).skip(60).flat_map(|row| &row[500 * 4..700 * 4]);
        let apart: Vec<_> = part.rgba.iter().zip(own).map(|(a, b)| a.abs_diff(*b)).collect();
        let mean = apart.iter().map(|one| f64::from(*one)).sum::<f64>() / apart.len() as f64;
        assert!(mean < 0.6 && apart.iter().all(|one| *one < 12), "{mean} {:?}", apart.iter().max());
    }

    /// Whoever is behind a wall can be seen through it, the rest of the picture stays, and the shadow too.
    #[test]
    fn what_hides_the_target_of_a_rig_fades() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let red = |p: &[u8]| u32::from(p[0]) > 2 * u32::from(p[1]);
        let hero = world.spawn("hero");
        world.with(hero, Mesh::cuboid(0.6, 1.8, 0.6)).with(hero, Transform::at(Vec3::new(0., 0.9, 0.)));
        world.with(hero, Material::color(Color::rgb(0.9, 0.05, 0.05)));
        let eye = world.spawn("eye");
        world.with(eye, crate::Camera::default());
        for (name, x) in [("wall", 0.), ("beside", 4.)] {
            let wall = world.spawn(name);
            world.with(wall, Mesh::cuboid(2.5, 3., 0.2)).with(wall, Transform::at(Vec3::new(x, 1.5, 2.)));
        }
        let mut seen = |fades| {
            let rig = crate::Rig { target: Some(hero), distance: Some(7.), fades, ..Default::default() };
            host.session.state.game.world.with(eye, rig);
            host.take(&Shot::new([320, 180])).unwrap()
        };
        let (closed, open) = (seen(0.), seen(1.));
        let reds = |picture: &Pixels| picture.rgba.chunks(4).filter(|p| red(p)).count();
        assert_eq!(reds(&closed), 0);
        assert!(reds(&open) > 200, "{}", reds(&open));
        // The right quarter has the wall that is in nobody's way.
        let right = |picture: &Pixels| -> Vec<u8> {
            picture.rgba.chunks(320 * 4).flat_map(|row| row[270 * 4..].to_vec()).collect()
        };
        assert_eq!(right(&closed), right(&open));
        assert_eq!(seen(0.).mismatches(&closed).unwrap(), 0);
    }

    /// It is told by its name, also when the numbers go beyond what can be multiplied.
    #[test]
    fn a_mirrored_thing_does_not_stop_the_picture() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let thing = world.spawn("turned");
        world.with(thing, Mesh::cuboid(1., 1., 1.));
        let eye = world.spawn("eye");
        world.with(eye, Camera::default()).with(eye, Transform::at(Vec3::new(0., 1., 6.)));
        for scale in [Vec3::new(-1., 1., 1.), Vec3::new(-1e30, 1e30, 1e30), Vec3::splat(-1e-30)] {
            host.session.state.game.world.with(thing, Transform::at(Vec3::UP).scaled(scale));
            host.take(&Shot::new([64, 64])).unwrap();
        }
        let log = format!("{:?}", host.session.log(Default::default()));
        assert_eq!(log.contains("the scale of `turned` mirrors it"), cfg!(debug_assertions), "{log}");
    }

    /// The nearest lens and light that there can be are shown in place of one that there cannot.
    #[test]
    fn no_number_of_a_lens_or_of_the_light_stops_the_picture() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let eye = world.spawn("eye");
        world.with(eye, Transform::at(Vec3::new(0., 1., 6.)));
        let sky = world.spawn("sky");
        let usual = Camera { focus: Some(crate::Focus::At(3.)), ..Camera::default() };
        let wide = |number: f32| {
            let one = [usual, Camera { focus: None, autofocus: Some(true), ..usual }];
            let lens = move |own: Camera| {
                [
                    Camera { fov: number, ..own },
                    Camera { near: number, ..own },
                    Camera { far: number, ..own },
                    Camera { aperture: number, fov: 1., ..own },
                    Camera { focus: Some(crate::Focus::At(number)), ..own },
                    Camera { ortho: Some(number), focus: None, autofocus: None, ..own },
                ]
            };
            one.into_iter().flat_map(lens)
        };
        for number in [0., -1., 1e-45, 180., f32::MAX, f32::MIN] {
            let light = Sky { exposure: number, tone: Some(crate::Tone::Neutral), ..Sky::new(Mood::Day) };
            host.session.state.game.world.with(sky, light);
            for lens in wide(number) {
                host.session.state.game.world.with(eye, lens);
                host.take(&Shot::new([32, 32])).unwrap_or_else(|fault| panic!("{lens:?}: {fault}"));
            }
        }
    }

    #[test]
    fn air_beyond_all_numbers_is_left_out_and_told() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let [eye, mist] = ["eye", "mist"].map(|name| world.spawn(name));
        world.with(eye, Camera::default()).with(eye, Transform::at(Vec3::new(0., 1., 6.)));
        // Such as after a step that divides by zero.
        world.with(mist, Transform::at(Vec3::splat(f32::INFINITY)));
        world.with(mist, crate::Air { density: 1., ..Default::default() });
        host.take(&Shot::new([32, 32])).unwrap();
        let log = format!("{:?}", host.session.log(Default::default()));
        assert!(log.contains("the air of `mist` is too large"), "{log}");
    }

    /// The walls of a room are seen before anything is loaded that is only for the eye.
    #[test]
    fn a_room_with_mirrors_and_stored_light_can_have_things_that_grow() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let [eye, hall, yard] = ["eye", "hall", "yard"].map(|name| world.spawn(name));
        world.with(eye, Camera::default()).with(eye, Transform::at(Vec3::new(0., 1., 6.)));
        let size = Vec3::new(12., 6., 12.);
        world.with(hall, Transform::at(Vec3::new(0., 2., 0.))).with(hall, crate::MirrorRoom { size });
        world.with(hall, crate::Probes { size: Vec3::new(6., 4., 6.), spacing: 2. });
        let rocks =
            agentengine_land::Scatter { plant: agentengine_land::Plant::Rock, radius: Some(8.), ..Default::default() };
        world.with(yard, Transform::at(Vec3::new(30., 0., 0.))).with(yard, rocks);
        host.take(&Shot::new([32, 32])).unwrap();
    }

    /// Eight lamps are enough for one thing, and more need `Sky::lamps`.
    #[test]
    fn a_floor_can_have_more_lamps_than_eight() {
        let mut host = host("boxes");
        let world = &mut host.session.state.game.world;
        for i in 0..12 {
            let lamp = world.spawn("");
            world.with(lamp, Light::lamp(Color::WHITE, 3., 3.));
            world.with(lamp, Transform::at(Vec3::new(i as f32 * 1.6 - 8.8, 1.5, 3.)));
        }
        let sky = world.spawn("sky");
        let mut seen = |lamps| {
            host.session
                .state
                .game
                .world
                .with(sky, Sky { lamps, ambient: 0.1, sun_energy: 0., ..Sky::new(Mood::Night) });
            let sight = Sight::parse(&"top".into(), host.session.world()).unwrap();
            host.take(&Shot { sight, ..Shot::new([320, 320]) }).unwrap()
        };
        let bright = |picture: &Pixels| picture.rgba.iter().map(|part| u64::from(*part)).sum::<u64>();
        let (few, many) = (seen(32), seen(33));
        assert!(bright(&many) > bright(&few) * 103 / 100, "{} {}", bright(&many), bright(&few));
        assert_eq!(seen(32).mismatches(&few).unwrap(), 0);
    }

    /// Pictures to look at, with `LOOK=<folder>`.
    #[test]
    #[ignore = "for people"]
    fn look() {
        let folder = std::path::PathBuf::from(std::env::var("LOOK").unwrap());
        let gpu = Arc::new(Gpu::headless().unwrap());
        let root = tempfile::tempdir().unwrap();
        let mut painter = Painter::new(gpu, root.path(), true).unwrap();
        for scene in ["boxes", "shapes"] {
            let mut session = Session::<Boxes>::new(1, Some(scene), root.path().into()).unwrap();
            let mut composer = Composer::new(session.base().library.clone());
            let sky = session.state.game.world.spawn("sky");
            let mut cells = Vec::new();
            for mood in [Mood::Studio, Mood::Day, Mood::Dusk, Mood::Overcast, Mood::Night, Mood::Space] {
                session.state.game.world.with(sky, Sky::new(mood));
                let shot = Shot { caption: format!("{mood:?}"), ..Shot::new([960, 540]) };
                let began = std::time::Instant::now();
                let picture = composer.compose(&session, &shot, &[]).unwrap();
                assert!(picture.faults.is_empty(), "{:?}", picture.faults);
                let painted = painter.paint(picture, &mut composer, session.live(), false).unwrap();
                cells.push(painter.read(&painted, shot.size).unwrap());
                eprintln!("{scene} {mood:?} {:?} {:?}", began.elapsed(), painter.times());
            }
            Pixels::contact_sheet(&cells, 2).unwrap().write_png(folder.join(format!("{scene}.png"))).unwrap();
        }
    }

    /// A picture with the contact shading, and one without.
    fn contact(host: &mut Host<Boxes>, shot: &Shot) -> [Vec<u8>; 2] {
        let gpu = Arc::new(Gpu::headless().unwrap());
        let mut painter = Painter::new(gpu, std::path::Path::new(""), true).unwrap();
        [None, Some("contact")].map(|skip| {
            if let Some(renderer) = &mut painter.renderer {
                renderer.skip = skip.map(str::to_owned);
            }
            let picture = host.composer.compose(&host.session, shot, &[]).unwrap();
            let painted = painter.paint(picture, &mut host.composer, host.session.live(), false).unwrap();
            painter.read(&painted, shot.size).unwrap().rgba
        })
    }

    /// The ground beside a post gets darker towards it, evenly and without grain.
    #[test]
    fn contact_shading_is_smooth() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let (post, eye) = (world.spawn("post"), world.spawn("eye"));
        world.with(post, Mesh::cuboid(0.2, 1.6, 0.2)).with(post, Transform::at(Vec3::new(0., 0.8, 0.)));
        world.with(eye, crate::Camera::default()).with(eye, Transform::at(Vec3::new(0., 2.5, 5.)).look_at(Vec3::ZERO));
        let [with, without] = contact(&mut host, &Shot::new([1280, 720]));
        // Just below the foot of the post, from its middle to the side.
        let row = |y: usize| -> Vec<i32> {
            let green = |x: usize| (y * 1280 + x) * 4 + 1;
            (660..700).map(|x| i32::from(without[green(x)]) - i32::from(with[green(x)])).collect()
        };
        let rows: Vec<_> = (372..380).map(row).collect();
        assert!(rows.iter().all(|r| r[0] >= 3 && r[39] <= 1), "{rows:?}");
        let rises = rows.iter().flat_map(|r| r.windows(2)).map(|w| (w[1] - w[0]).max(0)).sum::<i32>();
        assert!(rises <= 4, "{rises} steps up on the way to the light: {rows:?}");
    }

    /// The ground goes on outside of the picture, also where a narrow lens sees no sky.
    #[test]
    fn contact_shading_has_no_dark_rim_with_a_tone() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let (sky, eye, ground) = (world.spawn("sky"), world.spawn("eye"), world.spawn("ground"));
        world.with(ground, Mesh::plane(200., 200.));
        world.with(sky, crate::Sky { tone: Some(crate::look::Tone::Agx), ..crate::Sky::new(crate::Mood::Day) });
        let place = Transform::at(Vec3::new(0., 8., 18.)).turned(Vec3::RIGHT, -22.);
        world.with(eye, crate::Camera { fov: 18., ..crate::Camera::default() }).with(eye, place);
        let [with, without] = contact(&mut host, &Shot::new([320, 180]));
        let most = with.iter().zip(&without).map(|(with, without)| with.abs_diff(*without)).max();
        assert!(most <= Some(3), "{most:?}");
    }

    #[test]
    fn a_sky_can_do_without_contact_shading() {
        let mut host = host("post");
        let world = &mut host.session.state.game.world;
        let (post, eye, sky) = (world.spawn("post"), world.spawn("eye"), world.spawn("sky"));
        world.with(post, Mesh::cuboid(0.2, 1.6, 0.2)).with(post, Transform::at(Vec3::new(0., 0.8, 0.)));
        world.with(eye, crate::Camera::default()).with(eye, Transform::at(Vec3::new(0., 2.5, 5.)).look_at(Vec3::ZERO));
        world.insert(sky, Sky::new(Mood::Studio));
        let shot = Shot::new([320, 180]);
        let [with, without] = contact(&mut host, &shot);
        assert!(with != without);
        host.session.state.game.world.get_mut::<Sky>(sky).unwrap().contact = Some(0.);
        let [with, flat] = contact(&mut host, &shot);
        assert!(with == flat && flat == without);
    }

    /// What the contact shading costs: the mean time of a picture with it and without.
    #[test]
    #[ignore = "for people"]
    fn contact_time() {
        let gpu = Arc::new(Gpu::headless().unwrap());
        let mut painter = Painter::new(gpu.clone(), std::path::Path::new(""), true).unwrap();
        let session = host("shapes").session;
        let mut composer = Composer::new(session.base().library.clone());
        for size in [[1280, 720], [1920, 1080], [3840, 2160]] {
            let shot = Shot::new(size);
            let mut run = |skip: Option<&str>, count: u32| {
                if let Some(renderer) = &mut painter.renderer {
                    renderer.skip = skip.map(str::to_owned);
                }
                let began = std::time::Instant::now();
                for _ in 0..count {
                    let picture = composer.compose(&session, &shot, &[]).unwrap();
                    painter.paint(picture, &mut composer, session.live(), false).unwrap();
                    gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                }
                began.elapsed().as_secs_f64() * 1000. / f64::from(count)
            };
            // The first ones wake the graphics card.
            run(None, 60);
            let times: Vec<_> = (0..3).map(|_| [run(None, 60), run(Some("contact"), 60)]).collect();
            eprintln!("{size:?} with and without: {times:.2?} ms");
        }
    }
}
