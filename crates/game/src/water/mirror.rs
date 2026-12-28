//! One live capture per main view. Keep its binding stable even across gaps in visibility.
use super::{Optical, Sheet, Waters};
use agentengine_core::Result;
use agentengine_render::{Scene, Texture, View};

pub(super) const GUARD: f64 = 1.1;

impl Sheet {
    fn visible_mirror(&mut self, scene: &Scene, view: &View, size: [u32; 2]) -> Result<Option<View>> {
        let Some(mirror) = self.optics.and_then(|o| o.planar) else {
            self.capture = None;
            return Ok(None);
        };
        let node = &scene[self.node];
        let layers = view.layers & mirror.layers;
        if layers == 0 || !node.bounds.is_some_and(|b| view.sees(size, &node.transform.into(), b)) {
            return Ok(None);
        }
        let longest = size[0].max(size[1]).max(1);
        let extent =
            size.map(|n| (u64::from(n) * u64::from(mirror.size.clamp(64, 1024)) / u64::from(longest)).max(1) as u32);
        if self.capture.as_ref().is_none_or(|t| t.size() != extent) {
            self.capture = Some(Texture::target(extent[0], extent[1])?);
        }
        let level = f64::from(node.transform.origin.y);
        let Some(target) = &self.capture else { return Ok(None) };
        let mut capture = view.mirror(size, level, f64::from(mirror.distance), GUARD, target)?;
        if let Some(camera) = &mut capture {
            camera.layers = layers;
        }
        Ok(capture)
    }
}

impl Waters {
    /// With no source, as in a portrait, no sheet may sample a target from another camera or an earlier frame.
    pub(crate) fn reflection(&mut self, scene: &Scene, source: Option<(&View, [u32; 2])>) -> Result<Option<View>> {
        let mut next = None;
        for sheet in &mut self.sheets {
            let before = sheet.capture.as_ref().map(Texture::size);
            let mut active = false;
            if next.is_none()
                && let Some((view, size)) = source
            {
                next = sheet.visible_mirror(scene, view, size)?;
                active = next.is_some();
            }
            if active != sheet.active || before != sheet.capture.as_ref().map(Texture::size) {
                sheet.material.edit(|optical: &mut Optical| {
                    optical.active = active;
                    optical.capture.clone_from(&sheet.capture);
                })?;
                sheet.active = active;
            }
        }
        Ok(next)
    }
}
