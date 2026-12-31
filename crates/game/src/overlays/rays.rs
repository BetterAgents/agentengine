//! This overlay is the renderer's inspection picture. It adds no canvas marks.
use agentengine_core::Result;
use agentengine_gpu::Gpu;
use agentengine_reflect::{Value, json};
use agentengine_render::{RayMirrorReport, RayReport};
use agentengine_world::World;
use std::time::Duration;

/// Match the first sky used to compose the picture. A game without screen reflections
/// never requests experimental features, even on a device offering them.
pub(crate) fn requested(world: Option<&World>) -> bool {
    let sky = world.and_then(|w| w.first::<crate::Sky>());
    sky.is_some_and(|(_, sky)| crate::look::lighting::rays(sky.rays, sky.reflections).is_some())
}

/// Whether a missing ray scene is worth a word: not to someone who only has the default.
pub(crate) fn named(sky: &crate::Sky) -> bool {
    sky.rays.is_some_and(|own| own != crate::Rays { mirrors: Some(false), ..Default::default() })
}

pub(crate) fn headless(request: bool) -> Result<Gpu> {
    if request { Gpu::with_rays() } else { Gpu::headless() }
}

pub(crate) fn report(r: &RayReport) -> Value {
    let mut value = json!({
        "ready": r.fault.is_none(),
        "revision": r.revision,
        "instances": r.instances,
        "meshes": r.meshes,
        "triangles": r.triangles,
        "built": r.built,
        "compacted": r.compacted,
        "omitted": r.omitted,
        "figures": r.figures,
        "reduced": r.reduced,
        "table_bytes": r.bytes,
        "queries": r.queries,
    });
    if let Some(fault) = &r.fault {
        value["fault"] = json!({"cause":fault.cause, "fix":fault.fix});
    }
    value
}

/// The rays from polished surfaces, and what the card spent on them in the last picture that it has measured.
pub(crate) fn mirrors(r: &RayMirrorReport, latest: &[(String, Duration)]) -> Value {
    let mut value = json!({"ready": r.fault.is_none(), "draws": r.draws, "texture_bytes": r.bytes});
    let spent = latest.iter().filter(|(name, _)| name.starts_with("ray mirror"));
    if let Some(time) = spent.map(|(_, time)| *time).reduce(|a, b| a + b) {
        value["last_gpu_ms"] = (time.as_secs_f64() * 1000.).into();
    }
    if let Some(fault) = &r.fault {
        value["fault"] = json!({"cause":fault.cause, "fix":fault.fix});
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, Game, Material, Mesh, Rays, Sky, Start, Step, host::Host, picture::Shot, session::Session};
    use agentengine_core::{Color, Vec3};
    use agentengine_reflect::Reflect;
    use agentengine_world::Transform;

    #[derive(Clone, Reflect)]
    struct Wall {
        world: World,
    }

    impl Game for Wall {
        const NAME: &'static str = "wall";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let wall = world.spawn("wall");
            world
                .with(wall, Mesh::cuboid(3., 2., 0.2))
                .with(wall, Material::color(Color::rgb(0.2, 0.5, 0.9)))
                .with(wall, Transform::at(Vec3::new(0., 0., -3.)));
            let eye = world.spawn("eye");
            world.with(eye, Camera::default()).with(eye, Transform::at(Vec3::ZERO));
            let sky = world.spawn("sky");
            world.with(sky, Sky::default());
            Ok(Self { world })
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
    }

    fn host() -> Result<Host<Wall>> {
        let root = std::env::temp_dir().join("agentengine no such folder");
        Ok(Host::new(Session::new(1, None, root)?))
    }

    fn request(host: &mut Host<Wall>) {
        let world = &mut host.session.state.game.world;
        let sky = world.find("sky").unwrap();
        world.get_mut::<Sky>(sky).unwrap().rays = Some(Rays::default());
    }

    #[test]
    fn a_warmed_card_keeps_the_picture_and_reports_a_late_request() -> Result<()> {
        let mut host = host()?;
        host.warm();
        let mut shot = Shot::new([96, 64]);
        let first = host.take(&shot)?;
        let before = host.painter()?.drawn();
        assert!(before.get("rays").is_none());
        request(&mut host);
        shot.overlays.push("rays".into());
        assert!(first == host.take(&shot)?);
        let after = host.painter()?.drawn();
        assert_eq!(before["pipelines"], after["pipelines"]);
        assert_eq!(after["rays"]["ready"], false);
        assert!(!after["rays"]["fault"]["fix"].as_str().unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn both_the_first_shot_and_early_warmup_honour_the_sky() -> Result<()> {
        for early in [false, true] {
            let mut host = host()?;
            request(&mut host);
            if early {
                host.warm();
            } else {
                host.warm_later();
            }
            let mut shot = Shot::new([96, 64]);
            let first = host.take(&shot)?;
            let before = host.painter()?.drawn();
            shot.overlays.push("rays".into());
            let inspection = host.take(&shot)?;
            let after = host.painter()?.drawn();
            assert_eq!(before["pipelines"], after["pipelines"]);
            assert_eq!(before["rays"]["queries"], 0);
            if host.painter()?.gpu.can_trace().is_ok() {
                assert_eq!(after["rays"]["ready"], true, "{after}");
                assert_eq!(after["rays"]["queries"], 96 * 64);
                assert!(after["rays"]["instances"].as_u64().unwrap() > 0);
                assert!(first != inspection);
            } else {
                assert_eq!(after["rays"]["ready"], false, "{after}");
                assert!(!after["rays"]["fault"]["fix"].as_str().unwrap().is_empty());
                assert!(first == inspection);
            }
        }
        Ok(())
    }
}
