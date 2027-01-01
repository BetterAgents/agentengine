//! Brings the pages to the card, each only when it has changed.
use super::{Content, Sheet};
use agentengine_canvas::{Canvas, Draw, Fonts, Image, Tessellator};
use agentengine_core::{Color, Result, Transform2D};
use agentengine_gpu::Gpu;
use agentengine_render::canvas::{CanvasPass, Layer};
use agentengine_render::page::{self, PagePass};
use agentengine_render::{Renderer, Texture};
use std::sync::{Arc, Weak};

pub(crate) struct Press {
    pass: PagePass,
    tessellator: Tessellator,
    held: Vec<Held>,
    /// What the last page was drawn on first.
    sheet: Option<wgpu::Texture>,
    /// What the canvas has of them.
    on_canvas: Vec<Image>,
    /// How many were drawn since the beginning.
    #[cfg(test)]
    pub drawn: usize,
}

/// As long as somebody has the target, which the renderer knows its texture by.
struct Held {
    of: Weak<[u32; 2]>,
    texture: wgpu::Texture,
    content: Option<Content>,
    /// The letters that its texts were drawn with.
    letters: u64,
}

/// What draws a canvas: the pass, its fonts, and the way from the names of images to what the pass has of them.
pub(crate) struct Tools<'a> {
    pub gpu: &'a Gpu,
    pub canvas: &'a mut CanvasPass,
    pub fonts: &'a mut Fonts,
    pub find: &'a dyn Fn(&str) -> Found,
}

/// What there is for the name of an image.
pub(crate) enum Found {
    Image(Image),
    /// A file is missing, which is a rectangle in a color that nobody chooses.
    Missing,
    /// It is right that nothing is seen.
    Nothing,
}

impl Press {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        Ok(Self {
            pass: PagePass::new(gpu, crate::picture::OUTPUT)?,
            tessellator: Tessellator::default(),
            held: Vec::new(),
            sheet: None,
            on_canvas: Vec::new(),
            #[cfg(test)]
            drawn: 0,
        })
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.held.len()
    }
    pub fn is_empty(&self) -> bool {
        self.held.is_empty() && self.on_canvas.is_empty()
    }

    /// Before the picture that shows them.
    pub fn print(&mut self, sheets: Vec<Sheet>, tools: &mut Tools) -> Result<()> {
        self.held.retain(|held| held.of.strong_count() > 0);
        self.on_canvas.drain(..).for_each(|image| tools.canvas.remove_image(&image));
        for sheet in sheets {
            let Texture::Page(target) = &sheet.texture else { continue };
            let known = self.held.iter().position(|held| held.of.as_ptr() == Arc::as_ptr(target));
            let at = match known {
                Some(at) => at,
                None => {
                    let texture = self.pass.texture(tools.gpu, **target)?;
                    self.held.push(Held { of: Arc::downgrade(target), texture, content: None, letters: 0 });
                    self.held.len() - 1
                }
            };
            // The theme can name another font while the texts stay the same.
            let letters = if matches!(sheet.content, Content::Canvas(_)) { tools.fonts.edition() } else { 0 };
            if self.held[at].content.as_ref() != Some(&sheet.content) || self.held[at].letters != letters {
                // After a fault it is drawn again.
                self.held[at].content = None;
                let page = self.held[at].texture.clone();
                self.draw(&sheet.content, &page, tools)?;
                self.held[at].content = Some(sheet.content);
                self.held[at].letters = letters;
            }
            if sheet.on_canvas {
                let image = Image::new(format!("{}{}", super::PREFIX, sheet.name), target[0], target[1]);
                tools.canvas.image(tools.gpu, image.clone(), &self.held[at].texture)?;
                self.on_canvas.push(image);
            }
        }
        Ok(())
    }

    fn draw(&mut self, content: &Content, page: &wgpu::Texture, tools: &mut Tools) -> Result<()> {
        #[cfg(test)]
        {
            self.drawn += 1;
        }
        let gpu = tools.gpu;
        let size = [page.width(), page.height()];
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        match content {
            Content::Plain(color) => {
                let [r, g, b, a] = [color.r, color.g, color.b, color.a].map(f64::from);
                page::fill(&mut encoder, page, wgpu::Color { r, g, b, a });
            }
            Content::Pixels(pixels) => {
                gpu.queue.write_texture(
                    page.as_image_copy(),
                    pixels,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * 4), rows_per_image: None },
                    wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                );
                self.pass.shrink(gpu, &mut encoder, page);
            }
            Content::Canvas(canvas) => {
                let mut canvas = canvas.clone();
                resolve(&mut canvas, tools.find);
                let shapes = self.tessellator.tessellate(&canvas, Transform2D::IDENTITY, Some(tools.fonts))?;
                tools.canvas.prepare(gpu, size, &[Layer::new(shapes)], Some(tools.fonts), |_| None)?;
                let sheet = match self.sheet.take().filter(|sheet| [sheet.width(), sheet.height()] == size) {
                    Some(sheet) => sheet,
                    None => self.pass.sheet(gpu, size)?,
                };
                {
                    let view = sheet.create_view(&Default::default());
                    let mut pass = page::clear(&mut encoder, &view, wgpu::Color::TRANSPARENT);
                    tools.canvas.draw(&mut pass);
                }
                self.pass.take(gpu, &mut encoder, &sheet, page);
                self.pass.shrink(gpu, &mut encoder, page);
                self.sheet = Some(sheet);
            }
        }
        // On its own, for the next canvas takes the same buffers.
        gpu.submit(encoder)?;
        Ok(())
    }

    /// Let the materials show them, also those of a new renderer.
    pub fn lend(&self, renderer: &mut Renderer) {
        for held in &self.held {
            if let Some(target) = held.of.upgrade() {
                renderer.adopt(&Texture::Page(target), &held.texture);
            }
        }
    }

    /// A page for the canvas, by the name of the image.
    pub fn image(&self, path: &str) -> Option<&Image> {
        self.on_canvas.iter().find(|image| &*image.path == path)
    }
}

/// Give the images of a canvas what the pass has for their names.
pub(crate) fn resolve(canvas: &mut Canvas, find: &dyn Fn(&str) -> Found) {
    for command in &mut canvas.commands {
        if let Draw::Polygon { image, .. } | Draw::Mesh { image, .. } = command {
            let Some(found) = image.take().map(|image| find(&image.path)) else { continue };
            let color = match found {
                Found::Image(known) => {
                    *image = Some(known);
                    continue;
                }
                Found::Missing => super::MISSING,
                Found::Nothing => Color::TRANSPARENT,
            };
            match command {
                Draw::Polygon { colors, .. } => canvas.colors[colors.clone()].fill(color),
                Draw::Mesh { tint, .. } => *tint = color,
                _ => {}
            }
            continue;
        }
        let Draw::Image { image, rect, tint, .. } = command else { continue };
        let color = match find(&image.path) {
            Found::Image(known) => {
                *image = known;
                continue;
            }
            Found::Missing => super::MISSING.with_alpha(f64::from(tint.a)),
            Found::Nothing => Color::TRANSPARENT,
        };
        *command = Draw::Rect { rect: *rect, color, filled: true, width: -1., antialiased: false };
    }
}
