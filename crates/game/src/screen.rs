//! A function of the game over the whole picture.
use crate::{functions, library::Library};
use agentengine_core::Fault;
use agentengine_reflect::{Component, Reflect};
use agentengine_render as render;
use agentengine_world::World;
use std::collections::BTreeMap;

/// A function of the game over the whole picture, below the interface: ink around every thing, flat bands of light,
/// dots as in print. Put it on one entity: `post_process = { shader = "ink" }`. The first one counts. See
/// `recipes own-screen`.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct PostProcess {
    /// `ink` is `fn screen(at: Pixel) -> vec3f` in `shaders/ink.wgsl`. Nothing for a picture without one.
    pub shader: Option<String>,
    /// Its numbers by name, for example `{ width = 2 }`. The others are as in the first line of the file.
    pub numbers: BTreeMap<String, f32>,
}

/// What is wrong with it in this world. Another one behind the first does nothing.
pub(crate) fn problems(world: &World, library: &Library) -> Vec<Fault> {
    let mut all = world.all::<PostProcess>();
    let Some((first, own)) = all.next() else { return Vec::new() };
    let name = |entity| format!("`{}`/post_process", world.label(entity));
    let fault = functions::screen_fault(own, library).map(|fault| match fault.file.is_empty() {
        true => Fault { cause: format!("{}: {}", name(first), fault.cause), ..fault },
        false => fault,
    });
    let second = all.next().map(|(entity, _)| {
        Fault::new(format!("{} changes nothing, {} is before it", name(entity), name(first)))
            .fix("keep one of them: a picture has one function, which can call as many others as it wants")
    });
    fault.into_iter().chain(second).collect()
}

/// What a picture has of it.
#[derive(Clone, Debug)]
pub(crate) struct Called {
    shader: String,
    numbers: [f32; render::SCREEN_NUMBERS],
    pub reads_depth: bool,
}
impl Called {
    /// Nothing if there is no such function. [`problems`] tells why.
    pub fn of(own: &PostProcess, library: &Library) -> Option<Self> {
        let all = library.functions();
        let function = all.get(own.shader.as_ref()?).filter(|function| function.is_screen())?;
        let mut numbers = [0.; render::SCREEN_NUMBERS];
        for (number, (name, usual)) in numbers.iter_mut().zip(function.numbers()) {
            *number = *own.numbers.get(name).unwrap_or(usual);
        }
        Some(Self { shader: function.name().into(), numbers, reads_depth: function.reads_depth() })
    }
    /// For a picture that is this part of a whole one, all in pixels.
    pub fn over(&self, whole: [u32; 2], corner: [f64; 2], size: [u32; 2]) -> render::Screen {
        let points = |pixels: f64| (pixels * POINTS / f64::from(whole[1].max(1))) as f32;
        render::Screen {
            shader: self.shader.clone(),
            numbers: self.numbers,
            size: whole.map(|side| points(side.into())),
            corner: corner.map(points),
            extent: size.map(|side| points(side.into())),
        }
    }
}
/// The height of every picture, however many pixels it has.
const POINTS: f64 = 1080.;
