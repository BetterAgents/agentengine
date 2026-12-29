//! The largest stored image on each mesh, including all its layers and mip levels.
use super::{Marks, Places, Stage, World};
use agentengine_core::Color;
use agentengine_render::{Format, Material, Texture, Uniform};

fn largest(material: &Material) -> Option<(usize, String)> {
    let mut pass = Some(material);
    let mut best = None;
    while let Some(one) = pass {
        for (_, field) in one.fields() {
            let Uniform::Texture(Texture::Image(p) | Texture::Mipmapped(p, _)) = field else { continue };
            let bytes = p.bytes.len();
            if best.as_ref().is_some_and(|(n, _)| *n >= bytes) {
                continue;
            }
            let name = match p.format {
                Format::Astc6 => "ASTC 6x6".into(),
                Format::Astc4 => "ASTC 4x4".into(),
                other => format!("{other:?}").to_uppercase(),
            };
            let [width, height, layers] = p.size;
            let depth = if layers > 1 { format!("x{layers}") } else { String::new() };
            best = Some((bytes, format!("{name}  {width}x{height}{depth}  {bytes} B")));
        }
        pass = one.next_pass.as_deref();
    }
    best
}

pub(super) fn draw(_: &World, _: &Places, _: f64, stage: &Stage, marks: &mut Marks) {
    let mut images = vec![None; stage.items.len()];
    stage.mesh_materials(|owners, material| {
        let Some(image) = largest(material) else { return };
        for &owner in owners {
            if let Some(entry) = images.get_mut(owner)
                && entry.as_ref().is_none_or(|(bytes, _)| image.0 > *bytes)
            {
                *entry = Some(image.clone());
            }
        }
    });
    for (item, image) in stage.items.iter().zip(images) {
        if let Some((_, text)) = image {
            marks.label(item.around().get_center(), text, Color::WHITE);
        }
    }
}
