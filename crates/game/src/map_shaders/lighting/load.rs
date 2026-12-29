//! Prepare the alternatives from the real view's registry. Never draw one
//! of these environments or submit a second set of meshes for it.
use super::{Lens, Lighting, Target};
use crate::effects::Effects;
use crate::map_shaders::Names;
use agentengine_core::{Color, Result, Tick, Vec3};
use agentengine_gpu::{Gpu, wgpu};
use agentengine_particles::{FlatTarget, Particles};
use agentengine_render::{self as render, Environment, Quality, Range, Renderer, Scene, View};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

impl Lens {
    fn of(env: &Environment) -> Self {
        Self {
            focus: env.focus.is_some(),
            autofocus: env.autofocus && env.focus.is_some(),
            exposure: env.auto_exposure,
            motion: env.motion.as_ref().is_some_and(|m| m.fraction > 0.),
            bloom: env.range != Range::Display && env.bloom.is_some_and(|b| b.strength > 0. || b.halation > 0.),
        }
    }
}

impl Target {
    fn of(env: &Environment) -> Self {
        let sides = |axes: &[Vec3]| axes.iter().any(|v| *v != Vec3::ZERO);
        Self {
            air: env.air.as_ref().map(|_| env.cloud_shadows),
            cover: env.has_cover(),
            rooms: env.mirrors.as_ref().is_some_and(|m| !m.rooms.is_empty()),
            light: env.range != Range::Display,
            clear: env.background.to_array()[3] < 1.,
            occlusion: env.occlusion.is_some_and(|o| o.strength > 0. && o.radius > 0.),
            sides: sides(&env.ambient_along) || env.fog.is_some_and(|fog| sides(&fog.around)),
            screen: env.mirrors.as_ref().is_some_and(|m| m.screen),
            grids: env.probes.as_ref().map_or(0, |p| if p.grids.len() == 1 { 1 } else { 2 }),
        }
    }

    /// Only the choices read by the renderer and the guest. In particular
    /// the room stands for a nonempty list, not a request for a capture.
    fn environment(self, lens: Lens, view: &Environment) -> Environment {
        let mut env = Environment {
            air: self.air.map(|_| render::Air::default()),
            cloud_shadows: self.air == Some(true),
            guest_shadows: view.guest_shadows,
            temporal: view.temporal,
            cover: self.cover.then_some(render::Cover {
                size: 1.,
                height: 1.,
                amount: 1.,
                draw: true,
                ..Default::default()
            }),
            range: if self.light { Range::Scene { tone: render::Tone::Agx, exposure: 0. } } else { Range::Display },
            background: Color::BLACK.with_alpha(if self.clear { 0. } else { 1. }),
            occlusion: self.occlusion.then(render::Occlusion::default),
            focus: lens.focus.then(render::Focus::default),
            autofocus: lens.autofocus,
            auto_exposure: lens.exposure,
            bloom: lens.bloom.then(render::Bloom::default),
            motion: lens.motion.then(|| {
                Arc::new(render::Motion { camera: [Default::default(); 2], movers: vec![], fraction: 1., part: 1. })
            }),
            ..Default::default()
        };
        if self.sides {
            env.ambient_along[0] = Vec3::UP;
        }
        if self.rooms || self.screen {
            let mut mirrors = render::Mirrors { screen: self.screen, ..Default::default() };
            if self.rooms {
                mirrors.rooms.push(render::RoomMirror { bounds: [[-1.; 3], [1.; 3]], ..Default::default() });
                env.mirror_layers = Some(crate::probes::LAYER);
            }
            env.mirrors = Some(mirrors);
        }
        if self.grids > 0 {
            let grid = render::ProbeGrid { center: Vec3::ZERO, size: Vec3::ONE, spacing: 1. };
            env.probes = Some(Arc::new(render::Probes {
                grids: vec![grid; usize::from(self.grids)],
                layers: crate::probes::LAYER,
                ..Default::default()
            }));
        }
        env
    }
}

impl Lighting {
    pub(super) fn alternatives(&self, view: &Environment, fine: bool) -> Vec<Environment> {
        let active = Target::of(view);
        let lens = Lens::of(view);
        // A game can configure a layer while drawing, even in a map with no sky.
        let cloud = view.cover.is_some_and(|c| c.size > 0. && c.height > 0. && (c.shade > 0. || c.draw));
        let mut wanted = BTreeMap::<Target, Lens>::new();
        let mut add = |key: Target, needs| {
            if key != active || !lens.covers(needs) {
                wanted.entry(key).or_default().include(needs);
            }
        };
        for (&key, &needs) in &self.targets {
            if self.one_sky {
                // A game can set its tone and lights in draw. Keep those while
                // varying the independent cells, including across a clear spell.
                let mut needs = needs;
                needs.include(lens);
                let grids = if self.fixed_grids { active.grids } else { key.grids };
                let key = Target { air: key.air, rooms: key.rooms, cover: key.cover, grids, ..active };
                add(key, needs);
                if cloud {
                    add(Target { cover: !key.cover, ..key }, needs);
                }
                if let Some(air) = active.air
                    && key.air != active.air
                {
                    add(Target { air: Some(air), ..key }, needs);
                    if cloud {
                        add(Target { air: Some(air), cover: !key.cover, ..key }, needs);
                    }
                }
            } else {
                add(Target { occlusion: fine && key.occlusion, ..key }, needs);
            }
        }
        if cloud {
            add(Target { cover: !active.cover, ..active }, lens);
        }
        wanted.into_iter().map(|(key, needs)| key.environment(needs, view)).collect()
    }
}

/// A fixed sky can acquire directional light from an edited picture, or
/// a different grid count from a new bake, with unchanged declarations.
/// Keep the single-view case inline.
pub(super) struct Prepared {
    main: (Target, Lens),
    others: Vec<(Target, Lens)>,
}

impl Prepared {
    pub(super) fn new(main: &Environment, others: &[Environment]) -> Self {
        let key = |env: &Environment| (Target::of(env), Lens::of(env));
        Self { main: key(main), others: others.iter().map(key).collect() }
    }
    pub(super) fn covers(&self, env: &Environment) -> bool {
        let (key, needs) = (Target::of(env), Lens::of(env));
        std::iter::once(&self.main).chain(&self.others).any(|&(target, lens)| key == target && lens.covers(needs))
    }
}

/// What was actually anticipated for this renderer. Files can add a mark or
/// change the smoke reader without changing any of the scene components.
pub(crate) struct Loaded {
    names: Arc<Names>,
    prepared: Prepared,
    pieces: bool,
    decals: bool,
    shadows: bool,
    particles: bool,
    halves: bool,
    flat: Option<bool>,
}

impl Loaded {
    pub(crate) fn covers(
        &self,
        names: &Arc<Names>,
        pieces: bool,
        effects: &Effects,
        flat: Option<bool>,
        env: &Environment,
    ) -> bool {
        (!pieces || self.pieces)
            && (!effects.decals || self.decals)
            && effects.shadows == self.shadows
            && self.flat >= flat
            && (effects.particles.is_none() || self.particles && (!effects.quick || self.halves))
            && (Arc::ptr_eq(&self.names, names) || self.names.covers(names) && self.prepared.covers(env))
    }
}

impl Names {
    pub(crate) fn flat(&self) -> Option<bool> {
        self.lighting.flat
    }

    pub(crate) fn prepare_emitters(&self, gpu: &Gpu, effects: &mut Effects) -> Result<()> {
        // A built-in effect has no file to make Effects::follow allocate its
        // guest before the first cell with an emitter is actually present.
        if self.lighting.emitters && effects.particles.is_none() {
            let mut particles = Particles::new(gpu, Tick::RATE)?;
            particles.set_halves(effects.quick);
            effects.shadows = particles.casts();
            effects.particles = Some(particles);
        }
        Ok(())
    }

    pub(crate) fn load_views(
        self: &Arc<Self>,
        gpu: &Gpu,
        renderer: &mut Renderer,
        scene: &Scene,
        views: &[&View],
        main: &View,
        effects: &mut Effects,
        fine: bool,
        pieces: bool,
        flat: Option<bool>,
        format: wgpu::TextureFormat,
    ) -> Result<Loaded> {
        let mirrors = self.iter().any(|s| s == "water");
        let others = self.lighting.alternatives(&main.environment, fine);
        for &camera in views {
            renderer.load(gpu, scene, camera)?;
            if std::ptr::eq(camera, main) {
                renderer.load_cell_environments(gpu, camera, mirrors, &others)?;
            } else if camera.environment.mirror.is_none() {
                // Studio portraits have fixed lighting. Other cameras see
                // the same world as the main view. Water has its own target.
                renderer.load_cell_targets(gpu, camera, mirrors)?;
            }
        }
        if let Some(particles) = &mut effects.particles {
            load_particles(gpu, renderer, particles, &main.environment, &others)?;
            if let Some(lit) = flat {
                particles.for_flat(gpu, FlatTarget { format, samples: 1, depth: None })?;
                if lit {
                    particles.for_flat_lit(gpu)?;
                }
            }
            particles.finish_loading();
        }
        renderer.finish_loading();
        Ok(Loaded {
            names: self.clone(),
            prepared: Prepared::new(&main.environment, &others),
            pieces,
            decals: effects.decals || self.iter().any(|s| s == "decal"),
            shadows: effects.shadows,
            particles: effects.particles.is_some(),
            halves: effects.quick,
            flat,
        })
    }
}

fn load_particles(
    gpu: &Gpu,
    renderer: &Renderer,
    particles: &mut Particles,
    main: &Environment,
    others: &[Environment],
) -> Result<()> {
    let samples = Quality::sample_counts(gpu)[2];
    let casts = particles.casts();
    let mut seen = BTreeSet::new();
    let mut focus = false;
    for env in others.iter().chain([main]) {
        focus |= env.focus.is_some();
        let key = Target::of(env);
        if seen.insert((key.light, key.air.is_some(), casts || env.cloud_shadows, key.cover, key.rooms)) {
            particles.for_environment(gpu, renderer, 1, env)?;
            if samples != 1 {
                particles.for_environment(gpu, renderer, samples, env)?;
            }
        }
    }
    if focus {
        particles.for_focus(gpu)?;
    }
    Ok(())
}
