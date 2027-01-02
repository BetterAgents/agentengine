#![doc = include_str!("../README.md")]
// Without the socket nobody asks for what is only made for agents, and the linker leaves it out.
#![cfg_attr(not(all(feature = "remote", not(feature = "packaged"))), allow(dead_code))]
// The test program has so much unwind data that `ld` leaves out an index of it. Only panics get slower by that.
#![cfg_attr(test, allow(linker_messages))]
mod absent;
mod again;
#[cfg(all(feature = "remote", not(feature = "packaged")))]
mod agent;
mod alone;
mod any;
mod api;
mod args;
mod base;
#[cfg(not(feature = "packaged"))]
mod blame;
mod blocks;
#[cfg(any(feature = "physics", feature = "physics-flat"))]
mod bodies;
mod bot;
mod brief;
mod cell_jobs;
mod clip;
mod closeup;
mod controls;
mod crash;
pub mod critic;
mod cursor;
mod cutscene;
pub use agentengine_scene::sequence::Sequence;
pub use cutscene::Cutscene;
mod describe;
mod disk;
#[cfg(all(feature = "remote", not(feature = "packaged")))]
mod distance;
mod distant;
mod dye;
mod effects;
#[cfg(not(feature = "packaged"))]
mod export;
mod figures;
mod files;
mod film;
mod fine;
mod focus;
#[cfg(not(feature = "packaged"))]
mod footing;
mod frame;
mod frame_log;
mod framing;
mod freeze;
mod functions;
mod game;
mod geometry;
#[cfg(all(test, not(feature = "packaged")))]
#[path = "../../scene/examples/worlds/fixture/glb.rs"]
mod glb;
mod grip;
mod ground;
#[cfg(test)]
mod guide;
mod hints;
mod host;
#[cfg(all(feature = "remote", not(feature = "packaged")))]
mod hot;
mod inspect;
mod languages;
mod last;
pub use languages::{Decimal, Languages, Message, Messages};
mod letters;
mod library;
mod look;
mod made;
mod map_shaders;
mod matching;
#[cfg(not(feature = "packaged"))]
pub use matching::cook_motions;
mod materials;
mod menu;
#[cfg(feature = "mods")]
pub mod mods;
pub mod motion;
mod names;
#[cfg(feature = "multiplayer")]
pub mod net;
#[cfg(not(feature = "packaged"))]
mod notes;
mod order;
mod overlays;
mod pace;
mod pages;
mod paint;
#[cfg(test)]
mod parts;
mod picture;
mod places;
mod plane;
mod play;
mod player;
#[cfg(not(feature = "packaged"))]
mod playtest;
mod portrait;
mod probes;
mod proof;
mod recording;
mod report;
mod review;
mod rig;
mod rumble;
mod run;
mod saves;
mod scenery;
mod scenes;
mod screen;
mod session;
mod shapes;
mod skies;
mod sky;
mod sound;
mod speak;
mod stage;
mod stock;
mod style;
mod surface;
mod tape;
mod textures;
mod threads;
#[cfg(not(feature = "packaged"))]
pub mod trace;
mod trail;
mod tune;
mod tuning;
mod unfinished;
mod veil;
#[cfg(not(feature = "packaged"))]
mod versions;
mod view;
mod walking;
mod water;
#[cfg(not(feature = "packaged"))]
mod why;
#[cfg(all(feature = "remote", not(feature = "packaged")))]
mod work;

pub use agentengine_render::PieceDetail;
pub use args::{Args, HELP};
pub use blocks::{Block, Blocks};
#[cfg(any(feature = "physics", feature = "physics-flat"))]
pub use bodies::Solid;
#[cfg(feature = "physics")]
pub use bodies::{Toward, Turns};
pub use bot::Bot;
pub use controls::{Bindings, Controls, Device};
pub use crash::UNFINISHED;
pub use cursor::{CursorShape, Cursors};
pub use focus::Focus;
pub use frame::{Flat, Frame, Marks, Painter2, fonts};
pub use framing::{FrameSize, Framing, RigFrame, Thirds};
pub use freeze::Freeze;
pub use game::{Game, Mods, Mouse, Place, Settings, Sound, Spot, Start, Step, Voice};
pub use paint::Page;
/// Microphone sources, worker and delivery interfaces for shared games.
#[cfg(feature = "voice")]
pub mod voice {
    pub use crate::net::voice::{Consent, RoomLine, Routes};
    pub use agentengine_voice::*;
}
pub use grip::{Gamepad, Grip};
pub use look::{
    Air, Camera, Detail, Finish, Flash, Hidden, Layer, LayerBy, LayerField, Light, LightChannels, Look, Mapping,
    Material, MaterialField, Mesh, Mood, NoReflection,
};
pub use look::{BlocksLight, Cover, MirrorRoom, Rays, Reflections, Upscale};
pub use look::{ShadowQuality, Sky, SkyAir, SkyField, Smoothing, Style, Tone, Vary, Weathering, types};
#[cfg(all(feature = "multiplayer", not(feature = "packaged")))]
pub use net::NetPlay;
#[cfg(feature = "multiplayer")]
pub use net::{Hears, Multiplayer};
pub use order::System;
pub use pages::{Pages, Preference};
#[cfg(not(feature = "packaged"))]
pub use picture::{Asked, Measured, Values};
pub use play::Play;
pub use player::Preferences;
pub use probes::{Movable, Probes};
pub use rig::{Gaze, Limits, Rig, RigHold, RigKind};
pub use rumble::{Rumble, RumbleCurve};
pub use run::{run, run_from, run_in};
pub use saves::Saved;
pub use screen::PostProcess;
#[cfg(not(feature = "packaged"))]
pub use session::Moment;
pub use session::State;
pub use sound::{Change, Echo, EchoMode, Hearing, LOOPS, Music, Room, SOUNDS, SoundSource, Sounds, Surface};
pub use stage::Opening;
pub use surface::Sway;
pub use trail::Trail;
pub use tuning::Tuning;
pub use veil::Fades;
pub use view::{Eye, SIDES, Sight, View};
#[cfg(feature = "physics")]
pub use walking::Navigation;
pub use walking::{Navigation2, WalkArea, WalkLink};
pub use water::{
    Water, WaterCurrent, WaterFlow, WaterKind, WaterMirror, WaterOptics, WaterPoint, WaterView, WaterWake,
};

/// A tick or a picture more is done. A tool that waits for a long answer sees by it that the game is not stuck.
fn works() {
    #[cfg(all(feature = "remote", not(feature = "packaged")))]
    agentengine_remote::works();
}

/// Figures with bones: [`Animator`](animation::Animator) on an entity shows one.
pub use agentengine_animation as animation;
/// What [`Frame::canvas`] draws with: shapes, text and its `Align`, images.
pub use agentengine_canvas as canvas;
/// Vectors, colours and [`real`](math::real): the sine and its like that are the same on every computer.
pub use agentengine_core::math;
/// Terrain, what grows on it and decals: components, and the numbers behind them.
pub use agentengine_land as land;
/// Ways around walls and each other: a [`Walker`](nav::Walker) on an entity goes to its goal.
pub use agentengine_nav as nav;
/// Particle effects: [`Emitter`](particles::Emitter) on an entity shows one, see also [`Step::effect`].
pub use agentengine_particles as particles;
/// Bodies, colliders and characters, with the features `physics` and `physics-flat`.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
pub use agentengine_physics as physics;
/// Everything that a state is made of. The derives look for it here.
pub use agentengine_reflect as reflect;
/// Scenes and prefabs as files, see [`Start::load`].
pub use agentengine_scene as scene;
pub use agentengine_scene::{Cell as MapCell, Map, map::Event as MapEvent};
/// Images, shapes, texts, tiles, lamps and cameras of a flat world.
pub use agentengine_sprite as sprite;
/// Widgets for [`Game::ui`].
pub use agentengine_ui as ui;
/// Entities and their components, and what a component needs that brings parts: [`Maker`](world::Maker).
pub use agentengine_world as world;

/// Items for a game with the feature `multiplayer`. Without it they are left out, so that one file serves both.
#[cfg(feature = "multiplayer")]
#[macro_export]
macro_rules! with_multiplayer {
    ($($item:item)*) => { $($item)* };
}
/// Items for a game with the feature `multiplayer`. Without it they are left out, so that one file serves both.
#[cfg(not(feature = "multiplayer"))]
#[macro_export]
macro_rules! with_multiplayer {
    ($($item:item)*) => {};
}

/// What almost every file of a game needs: `use agentengine_game::prelude::*;`
pub mod prelude {
    #[cfg(all(feature = "multiplayer", not(feature = "packaged")))]
    pub use crate::NetPlay;
    #[cfg(feature = "physics-flat")]
    pub use crate::physics::{Body2, Character2, Collider2, Filter2, Physics2};
    pub use crate::{
        Bindings, Block, Blocks, Bot, Camera, Controls, Cutscene, Decimal, Eye, Fades, Finish, Flash, Frame, Game,
        Gaze, Hidden, Languages, Light, Look, Map, MapCell, MapEvent, Material, Mesh, Messages, Mood, Mouse, Music,
        Navigation2, Opening, Page, Pages, PieceDetail, Play, PostProcess, Preference, Preferences, Rig, RigKind, Room,
        RumbleCurve, Sequence, Settings, Sky, Sound, SoundSource, Sounds, Start, Step, Trail, Tuning, View, WalkArea,
        WalkLink,
    };
    #[cfg(feature = "multiplayer")]
    pub use crate::{Hears, Multiplayer, net};
    #[cfg(feature = "physics")]
    pub use crate::{
        Navigation,
        physics::{Agile, Body, Character, Climbable, Collider, Filter, Ladder, Physics, Shape},
    };
    pub use agentengine_animation::{Animator, Attached, Blow, Doll, Face, Parameter};
    pub use agentengine_core::{Color, Fault, Quat, Rect2, Result, Tick, Vec2, Vec3, math, vec2, vec3};
    pub use agentengine_land::{Bank, Decal, Footprint, LandSample, MeshTint, OnGround, Waterline};
    pub use agentengine_nav::{Goal, Group, NavSettings, Walker};
    pub use agentengine_particles::Emitter;
    pub use agentengine_reflect::{Component, Reflect, Value, json};
    pub use agentengine_sprite::{
        Ambient2, Camera2, Form, Light2, Parallax, Shape2, Sprite, SpriteAnimation, Text2, Tilemap,
    };
    pub use agentengine_ui::{Anchor, Theme, Ui};
    pub use agentengine_world::{Entity, MeshBuilder, MeshSource, Random, Transform, Transform2, Types, World};
}

/// The page with the calls of a game has to compile.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/Interface.md")]
#[doc = include_str!("../Blocks.md")]
#[doc = include_str!("describe/math.md")]
#[doc = include_str!("../../../docs/Sound.md")]
#[doc = include_str!("../../../docs/Player.md")]
#[doc = include_str!("../../../docs/Playtest.md")]
#[doc = include_str!("../../../docs/Tuning.md")]
mod interface {}

#[cfg(all(doctest, feature = "mods", not(feature = "packaged")))]
#[doc = include_str!("../../../docs/Mods.md")]
mod file_mods {}

#[cfg(all(doctest, feature = "multiplayer", not(feature = "packaged")))]
#[doc = include_str!("../../../docs/Multiplayer.md")]
#[doc = include_str!("../../../docs/Prediction.md")]
mod multiplayer {}
