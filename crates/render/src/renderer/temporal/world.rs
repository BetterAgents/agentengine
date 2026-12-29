//! Only the engine's world materials get the temporal sampling bias. A game
//! can replace a shader or any one of its includes, even under the same name.
use agentengine_core::{Fault, Result};
use agentengine_gpu::{included_shader, library, wgpu::naga};
use std::collections::HashSet;

/// Compare the expanded source to the built-in files, without reading the disk
/// again. The paths here are the engine library's own relative include paths.
fn original(file: &str, seen: &mut HashSet<String>, text: &mut &str) -> bool {
    if !seen.insert(file.to_owned()) {
        return true;
    }
    let Some(source) = library(file) else { return false };
    let folder = file.rsplit_once('/').map_or("", |(dir, _)| &file[..=dir.len()]);
    for line in source.lines() {
        if let Some(include) = included_shader(line) {
            if !original(&format!("{folder}{include}"), seen, text) {
                return false;
            }
        } else if let Some(rest) = text.strip_prefix(line).and_then(|s| s.strip_prefix('\n')) {
            *text = rest;
        } else {
            return false;
        }
    }
    true
}

const SAMPLE: &str = "
fn world_texel(t: texture_2d<f32>, s: sampler, uv: vec2f) -> vec4f {
    return textureSampleBias(t, s, uv, frame.sharper);
}
fn world_grad(t: texture_2d<f32>, s: sampler, uv: vec2f, dx: vec2f, dy: vec2f) -> vec4f {
    let scale = exp2(frame.sharper);
    return textureSampleGrad(t, s, uv, dx * scale, dy * scale);
}
fn world_level(t: texture_2d<f32>, s: sampler, uv: vec2f, lod: f32) -> vec4f {
    return textureSampleLevel(t, s, uv, lod + frame.sharper);
}
";

pub(in crate::renderer) fn maps(name: &str, text: &str) -> Result<Option<(String, naga::Module)>> {
    let file = format!("{name}.wgsl");
    let mut rest = text;
    if !original(&file, &mut HashSet::new(), &mut rest) || !rest.is_empty() {
        return Ok(None);
    }
    // Change only mipmapped 2D surface maps. The sky, scene textures, shadows
    // and coverage of the other samples keep their original level selection.
    let mut source = String::with_capacity(text.len() + SAMPLE.len());
    let mut changed = false;
    for line in text.lines() {
        let replacement = if line.contains(", linear_mipmap") {
            if line.contains("textureSampleGrad(") {
                Some(("textureSampleGrad(", "world_grad("))
            } else if line.contains("textureSample(") {
                Some(("textureSample(", "world_texel("))
            } else if line.contains("textureSampleLevel(")
                && line.contains("linear_mipmap_repeat,")
                && (line.contains("_texture,") || line.contains("_bumps,"))
            {
                Some(("textureSampleLevel(", "world_level("))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((old, new)) = replacement {
            changed = true;
            source.push_str(&line.replacen(old, new, 1));
        } else {
            source.push_str(line);
        }
        source.push('\n');
    }
    if !changed {
        return Ok(None);
    }
    source.push_str(SAMPLE);
    let shader = naga::front::wgsl::parse_str(&source).map_err(|e| {
        Fault::new(e.emit_to_string(&source)).at(file, 0).fix("Check the world texture calls in the built-in shader")
    })?;
    Ok(Some((source, shader)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unmodified_world_maps_use_the_temporal_bias() -> Result<()> {
        for name in [
            "standard",
            "soft",
            "rich_cut",
            "rich_cut_sway",
            "model",
            "soft_model_cut",
            "foliage",
            "terrain",
            "bank",
            "canopy",
            "decal",
            "film",
            "water_fall",
            "water",
        ] {
            let source = agentengine_gpu::unchecked(format!("{name}.wgsl"))?;
            let (_, module) = maps(name, &source)?.unwrap_or_else(|| panic!("No temporal sampling for {name}"));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name} {e:?}"));
            let changed = format!("{source}// game override\n");
            assert!(maps(name, &changed)?.is_none());
            assert!(maps("another", &source)?.is_none());
        }
        Ok(())
    }
}
