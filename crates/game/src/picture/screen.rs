//! The function of a game over the picture of a flat world. In a scene the renderer calls it.
use super::{Composed, OUTPUT};
use crate::functions::Functions;
use agentengine_core::Result;
use agentengine_gpu::{Gpu, Graph, wgpu};
use agentengine_render::Screens;
use std::{path::Path, sync::Arc};

/// Made with the first flat picture.
#[derive(Default)]
pub(super) struct FlatScreen {
    screens: Option<(Arc<Functions>, Option<Screens>)>,
    before: Option<([u32; 2], wgpu::TextureView)>,
}
impl FlatScreen {
    /// Where the flat world is drawn in place of the picture, for [`draw`](Self::draw).
    pub fn before(&mut self, gpu: &Gpu, size: [u32; 2]) -> wgpu::TextureView {
        if let Some((_, view)) = self.before.as_ref().filter(|(own, _)| *own == size) {
            return view.clone();
        }
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
        let made = agentengine_gpu::texture(&gpu.device, "before the screen function", extent, OUTPUT, 1, usage);
        self.before.insert((size, made.create_view(&Default::default()))).1.clone()
    }
    /// Nothing if it has these functions.
    pub fn load(&mut self, gpu: &Gpu, shaders: &Path, functions: Arc<Functions>) -> Result<()> {
        if self.screens.as_ref().is_none_or(|(known, _)| !Arc::ptr_eq(known, &functions)) {
            let made = Screens::new(gpu, shaders, functions.all())?;
            self.screens = Some((functions, made));
        }
        Ok(())
    }
    pub fn draw(&self, gpu: &Gpu, graph: &mut Graph, picture: &Composed, output: &wgpu::TextureView) -> Result<()> {
        let Some((screen, (_, before))) = picture.screen().zip(self.before.as_ref()) else { return Ok(()) };
        let Some((_, Some(screens))) = &self.screens else { return Ok(()) };
        screens.draw(gpu, graph, (&screen, picture.time as f32), before, output)
    }
}

impl Composed {
    /// What the function of the game gets, for this part of the picture.
    pub(super) fn screen(&self) -> Option<agentengine_render::Screen> {
        let (whole, corner) = self.whole.unwrap_or((self.size, [0; 2]));
        let corner = [0, 1].map(|i| f64::from(corner[i]) + self.shift[i]);
        Some(self.screen.as_ref()?.over(whole, corner, self.size))
    }
}
