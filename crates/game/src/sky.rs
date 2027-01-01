//! The light and the background of a scene, from a mood.
use crate::library::Library;
use crate::look::{Air, Detail, Mood, ShadowQuality, Sky, SkyAir, SkyField, Tone};
use crate::places::Places;
use crate::skies::{Light, Skies, brightness};
use crate::stage::hidden;
use crate::view::Eye;
use agentengine_core::{Aabb, Color, Fault, Tick, Transform3D, Vec3, Vec4};
use agentengine_render::library::{Grade, GradientSky};
use agentengine_render::{
    AirQuality, Bloom, Cloud, Directional, Environment, Fog, Material, Occlusion, OcclusionQuality, Range, Shadows,
    Texture, params,
};
use agentengine_world::World;

params! {
    /// Of the shader `stars`.
    pub struct Stars("stars") {
        sun_color: Color = Color::WHITE,
        sun: Vec3 = Vec3::UP,
        sun_radius: f32 = 0.02,
    }
}

params! {
    /// Of the shader `studio`.
    pub struct Studio("studio") {
        background: Color = Color::WHITE,
        sun: Vec3 = Vec3::UP,
    }
}

params! {
    /// Of the shader `picture_sky`.
    pub struct PictureSky("picture_sky") {
        horizon: Vec3 = Vec3::ZERO,
        haze: f32 = 0.,
        east: Vec3 = Vec3::ZERO,
        south: Vec3 = Vec3::ZERO,
        turn: f32 = 0.,
        strength: f32 = 1.,
        blend: f32 = 0.,
        picture: Texture = white,
        next_picture: Texture = white,
    }
}

/// The part of all light that a `bloom` of 1 spreads.
const SPREADS: f32 = 0.5;

/// Texels along a side of the cube in which metal mirrors a picture.
const MIRROR: u32 = 256;

/// The numbers behind a mood.
struct Numbers {
    /// Degrees above the horizon, and around from north by east.
    sun: [f32; 2],
    light: Color,
    energy: f32,
    ambient: Color,
    ambient_energy: f32,
    /// The upper, the horizon and the ground. A plain background has only the second.
    sky: Option<[Color; 2]>,
    horizon: Color,
    /// Where fog begins and where things vanish, compared to how far away the scene is.
    fog: [f32; 2],
    haze: f32,
    contact: f32,
    contrast: f32,
    glow: f32,
    vignette: f32,
}

fn numbers(mood: Mood) -> Numbers {
    let c = Color::rgb;
    let studio = Numbers {
        sun: [52., 228.],
        light: c(1., 0.97, 0.92),
        energy: 0.95,
        ambient: c(0.86, 0.9, 1.),
        ambient_energy: 0.62,
        sky: None,
        horizon: c(0.8, 0.82, 0.84),
        fog: [0.95, 2.4],
        haze: 1.,
        contact: 1.,
        contrast: 1.04,
        glow: 0.25,
        vignette: 0.22,
    };
    match mood {
        Mood::Studio => studio,
        Mood::Day => Numbers {
            sun: [48., 222.],
            light: c(1., 0.95, 0.84),
            energy: 1.25,
            ambient: c(0.66, 0.78, 0.98),
            ambient_energy: 0.52,
            sky: Some([c(0.2, 0.45, 0.8), c(0.63, 0.74, 0.83)]),
            horizon: c(0.72, 0.84, 0.94),
            fog: [2., 24.],
            haze: 0.9,
            contrast: 1.05,
            ..studio
        },
        Mood::Dusk => Numbers {
            sun: [9., 236.],
            light: c(1., 0.62, 0.34),
            energy: 1.25,
            ambient: c(0.62, 0.55, 0.82),
            ambient_energy: 0.4,
            sky: Some([c(0.2, 0.2, 0.42), c(0.72, 0.45, 0.38)]),
            horizon: c(0.98, 0.62, 0.42),
            fog: [2., 20.],
            haze: 0.85,
            glow: 0.5,
            ..studio
        },
        Mood::Night => Numbers {
            sun: [40., 210.],
            light: c(0.68, 0.78, 1.),
            energy: 0.34,
            ambient: c(0.45, 0.54, 0.82),
            ambient_energy: 0.16,
            sky: Some([c(0.02, 0.03, 0.08), c(0.055, 0.08, 0.15)]),
            horizon: c(0.07, 0.1, 0.19),
            fog: [2., 20.],
            haze: 0.9,
            glow: 0.7,
            ..studio
        },
        Mood::Overcast => Numbers {
            sun: [66., 215.],
            light: c(1., 0.99, 0.97),
            energy: 0.4,
            ambient: c(0.88, 0.92, 0.97),
            ambient_energy: 0.85,
            sky: Some([c(0.62, 0.67, 0.72), c(0.72, 0.77, 0.81)]),
            horizon: c(0.78, 0.81, 0.83),
            fog: [1.2, 12.],
            haze: 0.95,
            contrast: 1.,
            ..studio
        },
        Mood::Space => Numbers {
            sun: [28., 235.],
            light: c(1., 0.98, 0.95),
            energy: 1.5,
            ambient: c(0.5, 0.6, 0.9),
            ambient_energy: 0.07,
            horizon: c(0.004, 0.005, 0.012),
            fog: [0.; 2],
            haze: 0.,
            contact: 0.5,
            glow: 0.6,
            vignette: 0.1,
            ..studio
        },
    }
}

/// Those of a sky where it says nothing.
fn usual(sky: &Sky) -> Numbers {
    let own = numbers(sky.mood);
    match sky.tone {
        // The last step works on the logarithm of the light then, and the dark corners of a mood would be two stops.
        Some(Tone::Log) => Numbers { contrast: 1., vignette: 0., ..own },
        _ => own,
    }
}

impl Sky {
    fn ground(&self) -> f32 {
        self.ground_light.unwrap_or_else(|| if self.haze.is_some_and(|value| value <= 0.5) { 1. } else { 0. })
    }

    // A resolved value can land back on the ordinary default. Preserve it the
    // next time the style fills in unwritten fields, including after a save.
    fn keep_default(&mut self, field: SkyField) {
        if self.naturalistic() {
            let reset = self.reset.get_or_insert_with(Vec::new);
            if !reset.contains(&field) {
                reset.push(field);
            }
        }
    }

    /// Keep a player's drawing settings across a change of weather or time. Mist needs to be enabled
    /// in both skies. Its density, hue and height still come from this sky.
    pub fn use_quality_of(&mut self, profile: &Self) {
        let air = self.resolved().air;
        let profile = &*profile.resolved();
        self.shadow_distance = profile.shadow_distance;
        self.shadow_error = profile.shadow_error;
        self.shadow_quality = profile.shadow_quality;
        self.shadows = profile.shadows;
        self.cull_instances = profile.cull_instances;
        self.fast_cutouts = profile.fast_cutouts;
        self.foliage = profile.foliage;
        self.backdrop = profile.backdrop;
        self.local_probes = profile.local_probes;
        self.bounce = profile.bounce;
        self.probe_sky = profile.probe_sky;
        self.lamp_shadows = profile.lamp_shadows;
        self.auto_lamps = profile.auto_lamps;
        self.probe_suns.clone_from(&profile.probe_suns);
        self.occlusion_quality = profile.occlusion_quality;
        self.smoothing = profile.smoothing;
        self.water_contact = profile.water_contact;
        self.auto_exposure = profile.auto_exposure;
        self.autofocus = profile.autofocus;
        self.motion_blur = profile.motion_blur;
        self.render_height = profile.render_height;
        self.render_least = profile.render_least;
        self.upscale = profile.upscale;
        self.reflections = profile.reflections;
        self.rays = profile.rays;
        self.lamps = profile.lamps;
        self.anisotropy = profile.anisotropy;
        self.weathering = profile.weathering;
        self.air = air.zip(profile.air).map(|(mut air, selected)| {
            air.quality = selected.quality;
            air.shadows = selected.shadows;
            air
        });
        if self.air.is_none() {
            self.keep_default(SkyField::Air);
        }
        if self.smoothing.is_none() {
            self.keep_default(SkyField::Smoothing);
        }
        if self.shadow_quality == ShadowQuality::Original {
            self.keep_default(SkyField::ShadowQuality);
        }
    }

    /// Like [Self::between], but let the sun travel through an arc longer than 45 degrees,
    /// sweeping the shadows over the ground. A change from sun to moon still fades.
    #[must_use]
    pub fn time_lapse(from: &Self, to: &Self, by: f32) -> Self {
        Self::transition(from, to, by, true)
    }

    /// On the way from one sky to another: 0 is `from` and 1 is `to`. It is meant for skies with a `picture`, which fade
    /// into each other. Painted ones change half way. If the sun of the second stands elsewhere, or if one of the two has
    /// the mood `night` and thus a moon, the first goes out, and then the other comes up. What only one of them says, such
    /// as `sun`, counts all the time, so say it in both. That goes for the `tone` too: another one comes half way, with a
    /// step in the picture, and its first picture takes long. If only one has `bloom` or `halation`, for which `glow` and
    /// `halo` rest, those of the other go out first, and then it comes up. Clouds in `cover` change their `amount` and
    /// `shade` all the time if the rest of them is the same in both, and else half way.
    ///
    /// A `turn` is the same for both pictures. If the two differ, everything around turns on the way.
    #[must_use]
    pub fn between(from: &Self, to: &Self, by: f32) -> Self {
        Self::transition(from, to, by, false)
    }

    fn transition(from: &Self, to: &Self, by: f32, travel: bool) -> Self {
        let by = by.clamp(0., 1.);
        if by == 0. || by == 1. {
            return if by == 0. { from.clone() } else { to.clone() };
        }
        // Resolve the endpoints before mixing. Otherwise the ordinary mood would fill
        // in contrast, glow and vignette before a style got a chance to supply them.
        let from = &*from.resolved();
        let to = &*to.resolved();
        let mix = |a: f32, b: f32| a + (b - a) * by;
        let maybe = |a: Option<f32>, b: Option<f32>| Some(mix(a.or(b)?, b.or(a)?));
        let color = |a: Option<Color>, b: Option<Color>| {
            let (a, b) = (a.or(b)?, b.or(a)?);
            Some(Color::new(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), 1.))
        };
        let tint = |a: Option<Color>, b: Option<Color>| {
            let pale = a.or(b).map(|_| Color::WHITE);
            color(a.or(pale), b.or(pale))
        };
        // For what there is only one of.
        let near = if by < 0.5 { from } else { to };
        // What changes finished colors means something else for the logarithm of light.
        let is_log = |sky: &Self| sky.tone == Some(Tone::Log);
        let (first, last) = if is_log(from) == is_log(to) { (from, to) } else { (near, near) };
        let (own, later) = (usual(first), usual(last));
        // Where light spreads, glow and halo rest. So the one goes out, and then the other comes up.
        let spreads = |sky: &Self| sky.tone.is_some() && (sky.bloom > 0. || sky.halation > 0.);
        let shine = |a: f32, b: f32| match by < 0.5 {
            _ if spreads(from) == spreads(to) => mix(a, b),
            true => a * (1. - 2. * by),
            false => b * (2. * by - 1.),
        };
        let glow = |sky: &Self| sky.glow.unwrap_or(numbers(sky.mood).glow);
        let contact = |sky: &Self| sky.contact.unwrap_or(numbers(sky.mood).contact);
        // The short way around, unless that is so far that shadows would sweep over the ground. No moon becomes a sun.
        let moon = (from.mood == Mood::Night) != (to.mood == Mood::Night);
        let mut energy = mix(from.sun_energy, to.sun_energy);
        let sun = match (from.sun, to.sun) {
            (Some(a), Some(b)) => {
                let around = (b[1] - a[1] + 540.).rem_euclid(360.) - 180.;
                if moon || (!travel && around.abs().max((b[0] - a[0]).abs()) > 45.) {
                    energy = near.sun_energy * (1. - 2. * by).abs();
                    near.sun
                } else {
                    Some([mix(a[0], b[0]), a[1] + around * by])
                }
            }
            (a, b) => a.or(b),
        };
        // With a tone it counts in light, without one about twice as much, see `Sky::exposure`.
        let stops = |sky: &Self| if sky.tone.is_some() { 1. } else { 2. };
        let exposure = mix(from.exposure * stops(from), to.exposure * stops(to)) / stops(near);
        let both = from.picture.is_some() && to.picture.is_some() && from.picture != to.picture;
        let mut sky = Self {
            style: near.style,
            reset: near.reset.clone(),
            picture: if both { from.picture.clone() } else { near.picture.clone() },
            next: if both { to.picture.clone() } else { None },
            prepare: near.prepare.clone(),
            blend: if both { by } else { 0. },
            turn: mix(from.turn, to.turn),
            strength: mix(from.strength, to.strength),
            haze: maybe(from.haze, to.haze),
            // Crossing 0.5 in haze used to change the whole lower hemisphere in a single tick.
            ground_light: if from.ground_light.is_some()
                || to.ground_light.is_some()
                || ((from.picture.is_some() || to.picture.is_some()) && from.ground() != to.ground())
            {
                Some(mix(from.ground(), to.ground()))
            } else {
                None
            },
            sun,
            sun_energy: energy,
            sun_color: color(from.sun_color, to.sun_color),
            ambient: mix(from.ambient, to.ambient),
            ambient_color: color(from.ambient_color, to.ambient_color),
            local_probes: near.local_probes,
            bounce: near.bounce,
            probe_sky: near.probe_sky,
            auto_lamps: near.auto_lamps,
            lamp_shadows: near.lamp_shadows,
            probe_suns: near.probe_suns.clone(),
            color: color(from.color, to.color),
            fog: maybe(from.fog, to.fog),
            backdrop: near.backdrop,
            backdrop_seed: near.backdrop_seed,
            shadow_distance: maybe(from.shadow_distance, to.shadow_distance),
            cull_instances: near.cull_instances,
            fast_cutouts: near.fast_cutouts,
            foliage: near.foliage,
            shadow_error: near.shadow_error,
            shadow_quality: near.shadow_quality,
            anisotropy: near.anisotropy,
            weathering: near.weathering,
            exposure,
            saturation: mix(first.saturation, last.saturation),
            glow: Some(shine(glow(from), glow(to))),
            halo: shine(from.halo, to.halo),
            bloom: shine(from.bloom, to.bloom),
            halation: shine(from.halation, to.halation),
            // Without a tone there is none.
            grain: if near.tone.is_some() { mix(from.grain, to.grain) } else { near.grain },
            lut: near.lut.clone(),
            contrast: Some(mix(first.contrast.unwrap_or(own.contrast), last.contrast.unwrap_or(later.contrast))),
            vignette: Some(mix(first.vignette.unwrap_or(own.vignette), last.vignette.unwrap_or(later.vignette))),
            tint_dark: tint(first.tint_dark, last.tint_dark),
            tint_bright: tint(first.tint_bright, last.tint_bright),
            occlusion: mix(from.occlusion, to.occlusion),
            contact: from.contact.or(to.contact).map(|_| mix(contact(from), contact(to))),
            occlusion_radius: maybe(from.occlusion_radius, to.occlusion_radius),
            mood: near.mood,
            tone: near.tone,
            shadows: near.shadows,
            occlusion_quality: near.occlusion_quality,
            air: match (from.air, to.air) {
                (None, None) => None,
                (a, b) => {
                    // Air that comes or goes gets thicker or thinner and keeps the rest.
                    let gone = |air: SkyAir| SkyAir { density: 0., ..air };
                    let (a, b) = (a.or(b.map(gone)), b.or(a.map(gone)));
                    // A height of 0 has no end. So what is mixed is how fast the air gets thinner.
                    let height = |a: f32, b: f32| {
                        let thinner = |height: f32| if height > 0. { 1. / height } else { 0. };
                        let mixed = mix(thinner(a), thinner(b));
                        if a == b || mixed <= 0. { a } else { 1. / mixed }
                    };
                    a.zip(b).map(|(a, b)| SkyAir {
                        density: mix(a.density, b.density),
                        height: height(a.height, b.height),
                        floor: mix(a.floor, b.floor),
                        scatter: mix(a.scatter, b.scatter),
                        color: color(Some(a.color), Some(b.color)).unwrap_or(a.color),
                        lamps: mix(a.lamps, b.lamps),
                        quality: if by < 0.5 { a.quality } else { b.quality },
                        shadows: if by < 0.5 { a.shadows } else { b.shadows },
                        sun: mix(a.sun, b.sun),
                    })
                }
            },
            smoothing: near.smoothing,
            water_contact: near.water_contact,
            auto_exposure: near.auto_exposure,
            autofocus: near.autofocus,
            motion_blur: near.motion_blur,
            render_height: near.render_height,
            render_least: near.render_least,
            lamps: near.lamps,
            cover: crate::Cover::between(from.cover, to.cover, by),
            reflections: near.reflections,
            rays: near.rays,
            upscale: near.upscale,
        };
        if sky.saturation == 1. {
            sky.keep_default(SkyField::Saturation);
        }
        sky
    }
}

fn curve(tone: Tone) -> agentengine_render::Tone {
    match tone {
        Tone::Agx => agentengine_render::Tone::Agx,
        Tone::Neutral => agentengine_render::Tone::Neutral,
        Tone::Log => agentengine_render::Tone::Log,
    }
}

/// What this sky says without a use.
fn idle(sky: &Sky) -> Option<Fault> {
    let named = [("bloom", sky.bloom > 0.), ("halation", sky.halation > 0.), ("grain", sky.grain > 0.)];
    let named = named.into_iter().chain([("lut", sky.lut.is_some())]).find(|(_, is_there)| *is_there);
    match (sky.tone, named) {
        (None, Some((name, _))) => Some(
            Fault::new(format!("`{name}` of the `Sky` does nothing without a `tone`"))
                .fix("write `tone = \"agx\"` or `tone = \"neutral\"` beside it"),
        ),
        (Some(Tone::Log), _) if sky.lut.is_none() => Some(
            Fault::new("`tone = \"log\"` of the `Sky` is no picture without a `lut` that brings a curve")
                .fix("name a `.cube` for ACEScct in `lut`, or write `tone = \"agx\"`"),
        ),
        _ => None,
    }
}

fn around(air: SkyAir, fine: bool) -> agentengine_render::Air {
    agentengine_render::Air {
        density: air.density,
        height: air.height,
        floor: air.floor,
        scatter: air.scatter,
        color: air.color,
        lamps: air.lamps,
        sun: air.sun,
        clouds: Vec::new(),
        quality: match air.quality {
            _ if !fine => AirQuality::Low,
            Detail::Low => AirQuality::Low,
            Detail::Medium => AirQuality::Medium,
            Detail::High => AirQuality::High,
        },
    }
}
/// Add the entities with [`Air`] to that of the sky.
pub(crate) fn add_air(
    environment: &mut Environment,
    world: &World,
    places: &Places,
    weight: f64,
    fine: bool,
    faults: &mut Vec<Fault>,
) {
    let clouds: Vec<_> = world
        .all::<Air>()
        .filter(|(entity, air)| air.density > 0. && !hidden(world, *entity))
        .map(|(entity, air)| (entity, places.global(world, entity, weight), air))
        .filter(|(entity, place, air)| {
            let ok = place.is_finite() && air.size.is_finite();
            if !ok {
                let cause = format!("the air of `{}` is too large or too far away for a number", world.label(*entity));
                faults.push(Fault::new(cause).fix("give it a smaller `size`, `scale` or `at`"));
            }
            ok
        })
        .map(|(_, place, air)| Cloud {
            place: place.into(),
            size: air.size,
            round: air.round,
            density: air.density,
            color: air.color,
            shadow: air.shadow,
            ..Cloud::default()
        })
        .collect();
    // Also while there is none of it to see: a view that gets air has to make pipelines, which takes long in play.
    if world.all::<Air>().next().is_some() {
        let none = || around(SkyAir { density: 0., ..SkyAir::default() }, fine);
        environment.air.get_or_insert_with(none).clouds = clouds;
    }
}

/// The direction from the scene to the sun.
pub(crate) fn towards([up, around]: [f32; 2]) -> Vec3 {
    let (up, around) = (f64::from(up).to_radians(), f64::from(around).to_radians());
    Vec3::new((up.cos() * around.sin()) as f32, up.sin() as f32, (-up.cos() * around.cos()) as f32)
}

/// As much brighter or darker than `usual` as `wanted` is.
fn blend(color: Color, wanted: Color, usual: Color) -> Color {
    let part = |c: f32, w: f32, u: f32| (c * w / u.max(1e-3)).min(1.);
    Color::new(part(color.r, wanted.r, usual.r), part(color.g, wanted.g, usual.g), part(color.b, wanted.b, usual.b), 1.)
}

/// Only the hue of a color: with it, something is as bright as without.
fn even(color: Color) -> Color {
    let bright = (color.r * 0.299 + color.g * 0.587 + color.b * 0.114).max(0.02);
    Color::new(color.r / bright, color.g / bright, color.b / bright, 1.)
}

/// Keeps the materials, so that a sun that moves costs nothing.
pub struct Weather {
    gradient: Material,
    stars: Material,
    studio: Material,
    grade: Material,
    /// A lens that changes nothing.
    plain: Material,
    /// That of a part of a picture.
    cut: Material,
    /// What they were last set to.
    pub(crate) known: Option<Sky>,
    /// The version of the files and the tick of the grain that `grade` has.
    film: (u32, Option<u64>),
    /// Made when a scene has one.
    picture: Option<Material>,
    skies: Skies,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            gradient: Material::new(GradientSky::default()),
            stars: Material::new(Stars::default()),
            studio: Material::new(Studio::default()),
            grade: Material::new(Grade::default()),
            plain: Material::new(Grade::default()),
            cut: Material::new(Grade::default()),
            known: None,
            film: (0, None),
            picture: None,
            skies: Skies::default(),
        }
    }
}

/// How the scene is lit, and how strongly its corners are darkened within how many metres.
#[derive(Clone)]
pub struct Lit {
    pub environment: Environment,
    pub contact: [f32; 2],
    pub prepared: Vec<Texture>,
}

impl Weather {
    /// The light of a photographer, the same by day and night and below the earth. Colours stay what they are.
    pub fn studio(&self, sun: Vec3, background: Color) -> Environment {
        let own = numbers(Mood::Studio);
        let pose = Transform3D::IDENTITY.looking_at(-sun, Vec3::UP).into();
        let lamp = Directional { pose, color: own.light, energy: own.energy, ..Default::default() };
        Environment {
            background,
            ambient: own.ambient,
            ambient_energy: own.ambient_energy,
            lens: Some(self.plain.clone()),
            // As in `light`.
            sun: Some(Directional { energy: 0., ..lamp }),
            fill: Some(Directional { layers: 0, ..lamp }),
            ..Environment::default()
        }
    }

    /// The same light for a part of a picture, whose edges are not those that the lens darkens. `part` is where it begins
    /// and how large it is, from 0 to 1.
    pub fn cut(&self, lit: &mut Lit, part: Vec4) {
        if let Some(focus) = &mut lit.environment.focus {
            focus.part = part.w;
        }
        let Some(grade) = lit.environment.lens.as_ref().and_then(Material::get::<Grade>) else { return };
        if self.cut.set(Grade { part, ..grade }).is_ok() {
            lit.environment.lens = Some(self.cut.clone());
        }
        if let Some(bloom) = &mut lit.environment.bloom {
            bloom.part = part.w;
        }
    }

    /// `bounds` say how far shadows have to reach. Clouds always follow the simulation tick, even without film grain.
    pub fn light(
        &mut self,
        sky: &Sky,
        eye: &Eye,
        bounds: Option<Aabb>,
        fine: bool,
        tick: Tick,
        grain: bool,
        library: &Library,
    ) -> Lit {
        let mut own = usual(sky);
        let seen = self.seen(sky, library);
        let mut sun = towards(sky.sun.unwrap_or(own.sun));
        if let Some(seen) = &seen {
            if sky.sun.is_none() {
                // Shadows of a sun at the horizon would be endless.
                sun = Vec3::new(seen.sun.x, seen.sun.y.max(0.07), seen.sun.z).normalized();
            }
            (own.light, own.energy) = (shown(seen.sun_color), seen.sun_energy as f32);
            own.horizon = shown(seen.horizon);
            if own.sky.is_none() {
                (own.fog, own.haze) = (numbers(Mood::Day).fog, 1.);
            }
        }
        own.light = sky.sun_color.unwrap_or(own.light);
        let horizon = sky.color.unwrap_or(own.horizon);
        // A number that a material can hold exactly.
        let film = (library.version(), (grain && sky.grain > 0.).then_some(tick.0 % 65_536));
        // They guess what is bright from a finished picture, and the logarithm of light is none.
        let shines = sky.tone != Some(Tone::Log);
        let changed = self.known.as_ref() != Some(sky);
        if changed {
            self.known = Some(sky.clone());
            idle(sky).into_iter().for_each(|fault| library.fault(fault));
            let [top, ground] = own.sky.unwrap_or([own.horizon; 2]);
            // A color of the game replaces the horizon and tints the rest.
            let tint = |c: Color| sky.color.map_or(c, |wanted| blend(c, wanted, own.horizon));
            let shine = own.light * f64::from((own.energy * sky.sun_energy).min(1.5));
            let set = self.gradient.set(GradientSky {
                top: tint(top),
                horizon,
                ground: tint(ground),
                sun_color: shine.with_alpha(1.),
                sun,
                sun_radius: 0.022,
            });
            let set = set.and_then(|()| {
                self.stars.set(Stars { sun_color: own.light * f64::from(sky.sun_energy), sun, sun_radius: 0.02 })
            });
            // They have the types that they were made with.
            let _ = set.and_then(|()| self.studio.set(Studio { background: horizon, sun }));
        }
        if changed || self.film != film {
            self.film = film;
            let lut = sky.lut.as_ref().filter(|_| sky.tone.is_some()).and_then(|file| library.lut(file));
            let (lut, lut_size) = lut.unwrap_or((Texture::White, 0.));
            let grade = Grade {
                // The range has it if there is a curve.
                exposure: if sky.tone.is_some() { 0. } else { sky.exposure },
                contrast: sky.contrast.unwrap_or(own.contrast),
                saturation: sky.saturation,
                vignette: sky.vignette.unwrap_or(own.vignette),
                glow: if shines { sky.glow.unwrap_or(own.glow) } else { 0. },
                threshold: 0.92,
                dark: sky.tint_dark.map_or(Color::WHITE, even),
                bright: sky.tint_bright.map_or(Color::WHITE, even),
                halo: if shines { sky.halo } else { 0. },
                grain: film.1.map_or(0., |_| sky.grain.clamp(0., 1.)),
                tick: film.1.unwrap_or(0) as f32,
                lut,
                lut_size,
                ..Grade::default()
            };
            let _ = self.grade.set(grade);
        }
        // From the eye to the furthest thing, in steps, so that the shadows do not crawl while it moves.
        let far =
            bounds.map_or(20., |b| (0..8).map(|i| (b.get_endpoint(i) - eye.place.origin).length()).fold(0., f64::max));
        let step = |v: f64| 2f64.powf((v.log2() * 2.).ceil() * 0.5);
        let limit = f64::from(eye.lens.far);
        let distance = sky.shadow_distance.map_or_else(|| step(far * 1.05).clamp(6., 220.), f64::from).min(limit);
        let one = distance <= 45.;
        // Local +Z points to the sun.
        let level = if sun.y.abs() > 0.999 { Vec3::FORWARD } else { Vec3::UP };
        let pose = Transform3D::IDENTITY.looking_at(-sun, level).into();
        let lamp = Directional { pose, color: own.light, energy: own.energy * sky.sun_energy, ..Default::default() };
        let near = eye.lens.ortho.map_or_else(|| step(far.min(400.)) * 0.045, |height| f64::from(height) * 0.06);
        let occlusion = (fine && sky.occlusion > 0.).then(|| Occlusion {
            radius: sky.occlusion_radius.unwrap_or(near as f32),
            strength: sky.occlusion,
            quality: match sky.occlusion_quality {
                Detail::Low => OcclusionQuality::Low,
                Detail::Medium => OcclusionQuality::Medium,
                Detail::High => OcclusionQuality::High,
            },
        });
        // It knows better where it is dark.
        let contact =
            if fine && occlusion.is_none() { [near as f32, sky.contact.unwrap_or(own.contact)] } else { [0.; 2] };
        let fog = match sky.fog {
            Some(end) => Some([0., end]),
            // Everything is equally far away for a camera without perspective.
            None if eye.lens.ortho.is_some() => None,
            None => Some(own.fog.map(|part| (far.max(4.) * f64::from(part)) as f32)),
        };
        let mut lit = Lit {
            environment: Environment {
                background: horizon,
                ambient: sky.ambient_color.unwrap_or(own.ambient),
                ambient_energy: own.ambient_energy * sky.ambient,
                local_probes: sky.local_probes,
                probe_sky: sky.probe_sky.unwrap_or(0.),
                probe_suns: sky.probe_suns.iter().copied().map(towards).collect(),
                sky: match sky.mood {
                    Mood::Space if sky.color.is_none() => Some(self.stars.clone()),
                    Mood::Studio | Mood::Space => Some(self.studio.clone()),
                    _ => Some(self.gradient.clone()),
                },
                reflection: true,
                lens: Some(self.grade.clone()),
                fog: fog.filter(|[_, end]| *end > 0.).map(|[begin, end]| Fog {
                    color: horizon,
                    density: if sky.fog.is_some() { 1. } else { own.haze },
                    begin,
                    end,
                    ..Fog::default()
                }),
                // The soft shaders take the color of the sun from the fill light, see `soft.wgsl`.
                sun: Some(Directional { energy: 0., ..lamp }),
                fill: Some(Directional { layers: 0, ..lamp }),
                shadows: sky.shadows.then_some(Shadows {
                    split: if one { 1. } else { 0.22 },
                    distance,
                    fade: 0.85,
                    pancake: distance.min(60.),
                    bias: 0.012,
                    normal_bias: 1.,
                    opacity: 1.,
                    error: sky.shadow_error,
                    tests: match sky.shadow_quality {
                        ShadowQuality::Original => None,
                        ShadowQuality::Low => Some(4),
                        ShadowQuality::Medium => Some(6),
                        ShadowQuality::High => Some(10),
                    },
                }),
                cull_instances: sky.cull_instances,
                fast_cutouts: sky.fast_cutouts,
                anisotropy: sky.anisotropy,
                occlusion,
                air: sky.air.map(|air| around(air, fine)),
                cloud_shadows: sky.air.is_some_and(|air| air.shadows),
                cover: sky.cover.map(|cover| cover.at_tick(tick)),
                mirrors: sky.reflections.map(Into::into),
                rays: crate::look::lighting::rays(sky.rays, sky.reflections),
                range: match sky.tone {
                    None => Range::Display,
                    Some(tone) => Range::Scene { tone: curve(tone), exposure: sky.exposure.clamp(-24., 24.) },
                },
                halo: shines && sky.halo > 0.,
                bloom: (sky.bloom > 0. || sky.halation > 0.).then(|| Bloom {
                    strength: sky.bloom.clamp(0., 1.) * SPREADS,
                    halation: sky.halation.clamp(0., 1.),
                    part: 1.,
                }),
                ..Environment::default()
            },
            contact,
            prepared: self.prepare(sky, library),
        };
        if let Some(seen) = seen {
            self.show(sky, &seen, &mut lit.environment, library);
        }
        lit
    }

    /// Only ask for the texture if the light succeeded, so a missing panorama gets one fault.
    fn prepare(&mut self, sky: &Sky, library: &Library) -> Vec<Texture> {
        sky.prepare
            .iter()
            .filter_map(|file| self.skies.light(file, 0., library).map(|_| library.texture(file)))
            .collect()
    }

    /// The light of the pictures, if there are any and they can be read.
    fn seen(&mut self, sky: &Sky, library: &Library) -> Option<Light> {
        let file = sky.picture.as_ref()?;
        let ground = sky.ground();
        let mut light = self.skies.light(file, ground, library)?;
        if let Some(next) = &sky.next {
            // The second texture is already bound even at zero. Prepare its light at the same time.
            let second = self.skies.light(next, ground, library);
            if sky.blend > 0. {
                light = light.mix(second?, sky.blend.min(1.).into());
            }
        }
        Some(light.turned(sky.turn).stronger(sky.strength.into()))
    }

    /// The picture in place of the painted sky, with its own light from everywhere.
    fn show(&mut self, sky: &Sky, seen: &Light, environment: &mut Environment, library: &Library) {
        let mut around = seen.horizon_along;
        if sky.color.is_some() {
            around = [Vec3::ZERO; 2];
        }
        let horizon = environment.background.srgb_to_linear();
        let haze = sky.haze.unwrap_or(if environment.fog.is_some() { 1. } else { 0. });
        let wanted = PictureSky {
            horizon: Vec3::new(horizon.r, horizon.g, horizon.b),
            haze,
            east: around[0],
            south: around[1],
            turn: sky.turn / 360.,
            strength: sky.strength,
            blend: if sky.next.is_some() { sky.blend.clamp(0., 1.) } else { 0. },
            picture: sky.picture.as_ref().map_or(Texture::White, |file| library.texture(file)),
            next_picture: sky.next.as_ref().map_or(Texture::White, |file| library.texture(file)),
        };
        let material = self.picture.get_or_insert_with(|| Material::new(wanted.clone()));
        let same = material.get::<PictureSky>().is_some_and(|old| old.is(&wanted));
        if !same {
            // It has the type that it was made with.
            let _ = material.set(wanted);
        }
        environment.sky = Some(material.clone());
        environment.reflection_size = MIRROR;
        if let Some(fog) = &mut environment.fog {
            fog.around = around;
        }
        if let Some(color) = sky.ambient_color {
            let linear = color.srgb_to_linear();
            let own = brightness(Vec3::new(linear.r, linear.g, linear.b));
            environment.ambient = color;
            environment.ambient_energy = (brightness(seen.ambient) / own.max(1e-3)) as f32 * sky.ambient;
        } else {
            // A color ends at 1, and the energy does the rest.
            let most = seen.ambient.x.max(seen.ambient.y).max(seen.ambient.z).max(1e-6);
            environment.ambient = shown(seen.ambient / f64::from(most));
            environment.ambient_energy = most * sky.ambient;
            environment.ambient_along = seen.ambient_along.map(|v| v * f64::from(sky.ambient));
        }
    }
}

impl PictureSky {
    fn is(&self, other: &Self) -> bool {
        let numbers = |s: &Self| (s.horizon, s.haze, s.east, s.south, s.turn, s.strength, s.blend);
        numbers(self) == numbers(other)
            && self.picture.same(&other.picture)
            && self.next_picture.same(&other.next_picture)
    }
}

/// Light as a color.
fn shown(light: Vec3) -> Color {
    Color::new(light.x, light.y, light.z, 1.).linear_to_srgb()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_initial_light_can_prepare_a_later_sky_without_showing_it() {
        let folder = tempfile::tempdir().unwrap();
        let library = Library::new(folder.path().to_owned());
        let mut weather = Weather::default();
        let file = "skies/later.png";
        let sky = Sky { prepare: vec![file.into()], ..Sky::default() };
        assert!(weather.prepare(&sky, &library).is_empty());
        assert!(weather.seen(&sky, &library).is_none());
        assert!(library.take_faults().iter().any(|fault| fault.to_string().contains(file)));
        let later = Sky::picture(file);
        assert!(weather.seen(&later, &library).is_none());
        assert!(library.take_faults().is_empty(), "the previous measurement is cached");
        assert_eq!(Sky::between(&sky, &later, 0.2).prepare, sky.prepare);
    }

    #[test]
    fn assigning_a_second_picture_prepares_its_light_even_at_zero_weight() {
        let folder = tempfile::tempdir().unwrap();
        let files = folder.path().join("assets/skies");
        std::fs::create_dir_all(&files).unwrap();
        let mut image = Vec::new();
        let mut encoder = png::Encoder::new(&mut image, 8, 4);
        encoder.set_color(png::ColorType::Rgb);
        encoder.write_header().unwrap().write_image_data(&[170; 8 * 4 * 3]).unwrap();
        std::fs::write(files.join("day.png"), &image).unwrap();
        let library = Library::new(folder.path().to_owned());
        let mut weather = Weather::default();
        let mut sky = Sky::picture("skies/day.png");
        let first = weather.seen(&sky, &library).unwrap();
        sky.next = Some("skies/evening.png".to_owned());
        assert_eq!(weather.seen(&sky, &library), Some(first));
        let faults = library.take_faults();
        assert!(faults.iter().any(|problem| problem.to_string().contains("evening.png")));
        sky.blend = 0.5;
        assert!(weather.seen(&sky, &library).is_none());
        assert!(library.take_faults().is_empty(), "the missing picture was already reported");
        std::fs::write(files.join("evening.png"), &image).unwrap();
        library.reload();
        sky.prepare.push("skies/evening.png".into());
        let ready = weather.prepare(&sky, &library);
        assert_eq!(ready.len(), 1);
        assert!(ready[0].same(&library.texture("skies/evening.png")));
        assert_eq!(weather.seen(&sky, &library).unwrap().ambient, first.ambient);
        assert!(library.take_faults().is_empty());
    }

    #[test]
    fn the_ground_of_a_picture_fades_with_the_sky() {
        let mut a = Sky { haze: Some(0.45), ..Sky::picture("sky.png") };
        let b = Sky { haze: Some(0.8), ..Sky::picture("sky.png") };
        let grounds = |a: &Sky| [0., 0.25, 0.5, 0.75, 1.].map(|by| Sky::between(a, &b, by).ground());
        assert_eq!(grounds(&a), [1., 0.75, 0.5, 0.25, 0.]);
        a.ground_light = Some(0.5);
        assert_eq!(grounds(&a), [0.5, 0.375, 0.25, 0.125, 0.]);
        assert_eq!(Sky::between(&b, &b, 0.5).ground_light, None);
    }

    #[test]
    fn a_time_lapse_keeps_the_sun_and_the_selected_quality() {
        let mut dawn = Sky {
            sun: Some([10., 350.]),
            sun_energy: 4.,
            anisotropy: 2,
            air: Some(SkyAir { density: 0.04, ..Default::default() }),
            ..Sky::default()
        };
        let mut noon = Sky {
            sun: Some([70., 10.]),
            sun_energy: 2.,
            anisotropy: 8,
            air: Some(SkyAir { density: 0.02, ..Default::default() }),
            ..Sky::default()
        };
        noon.use_quality_of(&dawn);
        assert_eq!(Sky::between(&dawn, &noon, 0.5).sun_energy, 0.);
        let halfway = Sky::time_lapse(&dawn, &noon, 0.5);
        assert_eq!(halfway.sun, Some([40., 360.]));
        assert_eq!((halfway.sun_energy, halfway.anisotropy), (3., 2));
        assert_eq!(noon.air.map(|a| a.density), Some(0.02));
        assert_eq!(Sky::time_lapse(&dawn, &noon, 2.), noon);
        dawn.mood = Mood::Night;
        dawn.air = None;
        noon.use_quality_of(&dawn);
        assert!(noon.air.is_none());
        assert_eq!(Sky::time_lapse(&dawn, &noon, 0.5).sun_energy, 0.);
    }

    #[test]
    fn sun_directions_stay_prepared_across_a_change_of_weather() {
        let east = Sky { sun: Some([15., 90.]), probe_suns: vec![[15., 90.], [65., 180.]], ..Sky::new(Mood::Day) };
        let mut south = Sky { sun: Some([65., 180.]), ..Sky::new(Mood::Day) };
        south.use_quality_of(&east);
        let eye = Eye::looking(Vec3::new(0., 2., 8.), Vec3::ZERO, Default::default());
        let library = Library::new(Default::default());
        let mut weather = Weather::default();
        for sky in [east.clone(), Sky::between(&east, &south, 0.7), Sky::time_lapse(&east, &south, 0.2), south] {
            let lit = weather.light(&sky, &eye, None, true, Tick(0), true, &library);
            assert_eq!(lit.environment.probe_suns, [towards([15., 90.]), towards([65., 180.])]);
        }
    }

    #[test]
    fn local_probes_follow_the_nearer_sky() {
        let sky = Sky::new(Mood::Day);
        let local = Sky { local_probes: true, ..sky.clone() };
        let eye = Eye::looking(Vec3::new(0., 2., 8.), Vec3::ZERO, Default::default());
        let library = Library::new(Default::default());
        let flags = [0., 0.49, 0.51, 1.].map(|by| {
            let chosen = Sky::between(&sky, &local, by);
            Weather::default().light(&chosen, &eye, None, true, Tick(0), true, &library).environment.local_probes
        });
        assert_eq!(flags, [false, false, true, true]);
    }

    #[test]
    fn one_sky_becomes_another() {
        let day = Sky { sun: Some([48., 350.]), sun_energy: 1.2, glow: Some(0.2), ..Sky::picture("skies/day.jpg") };
        let dusk = Sky { sun: Some([20., 10.]), exposure: 1., ..Sky::picture("skies/dusk.jpg") };
        assert!(Sky::between(&day, &dusk, 0.) == day && Sky::between(&day, &dusk, 1.) == dusk);
        let half = Sky::between(&day, &dusk, 0.5);
        assert_eq!(half.contact, None);
        let print = Sky { contact: Some(0.), ..day.clone() };
        let [start, end] = [Sky::between(&day, &print, 0.01), Sky::between(&day, &print, 0.99)];
        assert!(start.contact > Some(0.4) && end.contact < Some(0.02), "{:?} {:?}", start.contact, end.contact);
        let names = [half.picture.as_deref(), half.next.as_deref()];
        assert_eq!(names, [Some("skies/day.jpg"), Some("skies/dusk.jpg")]);
        assert_eq!((half.blend, half.exposure, half.sun), (0.5, 0.5, Some([34., 360.])), "the short way around");
        // The glow of the mood counts where a sky says nothing.
        assert_eq!(half.glow, Some((0.2 + numbers(Mood::Day).glow) / 2.));

        // Air that only one of them has gets thicker or thinner, and stays what it is otherwise.
        let air = SkyAir { density: 0.04, height: 12., ..SkyAir::default() };
        let misty = Sky { air: Some(air), ..day.clone() };
        for (from, to) in [(&day, &misty), (&misty, &day)] {
            assert_eq!(Sky::between(from, to, 0.5).air, Some(SkyAir { density: 0.02, ..air }));
        }
        // A height of 0 is without an end, and does not begin as a thin layer on the ground.
        let endless = Sky { air: Some(SkyAir { height: 0., ..air }), ..day.clone() };
        let heights = [0.01, 0.5].map(|by| Sky::between(&endless, &misty, by).air.map(|air| air.height.round()));
        assert_eq!(heights, [Some(1200.), Some(24.)]);
        assert_eq!(Sky::between(&misty, &endless, 0.5).air.map(|air| air.height.round()), Some(24.));

        // The moon stands on the other side: the sun goes out, and then the moon comes.
        let night = Sky { sun: Some([40., 180.]), sun_energy: 0.4, ..Sky::picture("skies/night.jpg") };
        let suns = [0.25, 0.5, 0.75].map(|by| Sky::between(&day, &night, by)).map(|sky| (sky.sun, sky.sun_energy));
        assert_eq!(suns, [(day.sun, 0.6), (night.sun, 0.), (night.sun, 0.2)]);

        // So it is with a moon where the sun was.
        let night = Sky { mood: Mood::Night, sun: day.sun, ..night };
        assert_eq!(Sky::between(&day, &night, 0.5).sun_energy, 0.);
    }

    /// It has its pipelines from the start, and not when the mist comes up.
    #[test]
    fn an_entity_whose_air_is_gone_still_counts() {
        let (mut world, mut environment) = (World::new(), Environment::default());
        let mut clouds = |world: &World| {
            environment.air = None;
            add_air(&mut environment, world, &Places::default(), 1., true, &mut Vec::new());
            environment.air.as_ref().map(|air| (air.density, air.clouds.len()))
        };
        assert_eq!(clouds(&world), None);
        let mist = world.spawn("mist");
        for (density, seen) in [(0., 0), (0.1, 1)] {
            world.insert(mist, Air { density, ..Air::default() });
            assert_eq!(clouds(&world), Some((0., seen)));
        }
    }

    /// 0.45 without a tone looks like 0.9 with one, so nothing gets darker or brighter on the way.
    #[test]
    fn an_exposure_on_the_way_counts_as_the_nearer_sky_does() {
        let day = Sky { exposure: 0.45, ..Sky::new(Mood::Day) };
        let evening = Sky { exposure: 0.9, tone: Some(Tone::Agx), ..Sky::new(Mood::Dusk) };
        for (by, wanted) in [(0.49, (None, 0.45)), (0.51, (Some(Tone::Agx), 0.9))] {
            let sky = Sky::between(&day, &evening, by);
            assert!(sky.tone == wanted.0 && (sky.exposure - wanted.1).abs() < 1e-6, "{by}: {}", sky.exposure);
        }
    }

    /// The least bloom switches glow and halo off, so on the way there must be nothing left of them by then.
    #[test]
    fn glow_goes_out_before_bloom_comes_up() {
        let tone = Some(Tone::Agx);
        let night = Sky { bloom: 0.3, halation: 0.5, grain: 0.2, tone, ..Sky::new(Mood::Night) };
        for tone in [None, tone] {
            let day = Sky { halo: 0.5, tone, ..Sky::new(Mood::Day) };
            for (from, to) in [(&day, &night), (&night, &day)] {
                let seen = |by| {
                    let sky = Sky::between(from, to, by);
                    assert!(idle(&sky).is_none(), "{by}: {:?}", idle(&sky));
                    let glow = [sky.glow.unwrap_or(numbers(sky.mood).glow), sky.halo];
                    let rests = sky.bloom > 0. || sky.halation > 0.;
                    [glow.map(|v| if rests { 0. } else { v }), [sky.bloom, sky.halation]].concat()
                };
                for by in 0..100 {
                    let two = [by, by + 1].map(|by| seen(by as f32 / 100.));
                    let step = two[0].iter().zip(&two[1]).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
                    assert!(step < 0.011, "{by}: {two:?}");
                }
            }
        }
    }

    /// A little contrast and dark corners are much on the logarithm of light.
    #[test]
    fn what_changes_colors_does_not_reach_into_the_logarithm() {
        let day = Sky { tone: Some(Tone::Agx), saturation: 1.25, ..Sky::new(Mood::Day) };
        let aces = Sky { tone: Some(Tone::Log), lut: Some("aces".into()), ..Sky::new(Mood::Night) };
        let [before, after] = [0.4, 0.6].map(|by| Sky::between(&day, &aces, by));
        assert_eq!((before.contrast, before.vignette, before.saturation), (Some(1.05), Some(0.22), 1.25));
        assert_eq!((after.contrast, after.vignette, after.saturation), (Some(1.), Some(0.), 1.));
    }

    #[test]
    fn what_a_sky_says_in_vain_is_told() {
        let told = |sky: Sky| idle(&sky).map(|fault| fault.cause);
        let toned = Sky { bloom: 0.3, halation: 1., grain: 0.1, tone: Some(Tone::Agx), ..Sky::default() };
        assert_eq!((told(Sky::default()), told(toned.clone())), (None, None));
        assert!(told(Sky { tone: None, bloom: 0., halation: 0., ..toned.clone() }).unwrap().contains("`grain`"));
        assert!(told(Sky { tone: None, ..toned.clone() }).unwrap().contains("`bloom`"));
        assert!(told(Sky { tone: Some(Tone::Log), ..toned.clone() }).unwrap().contains("`lut`"));
        assert_eq!(told(Sky { tone: Some(Tone::Log), lut: Some("aces.cube".into()), ..toned }), None);
    }

    /// The lens must not make it brighter a second time.
    #[test]
    fn with_a_tone_the_exposure_comes_before_the_curve() {
        let eye = Eye::looking(Vec3::new(0., 2., 8.), Vec3::ZERO, Default::default());
        let exposures = |tone| {
            let sky = Sky { exposure: 1.5, tone, ..Sky::new(Mood::Day) };
            let environment = Weather::default()
                .light(&sky, &eye, None, true, Tick(0), true, &Library::new(Default::default()))
                .environment;
            let lens = environment.lens.as_ref().and_then(|lens| lens.fields().into_iter().find(|f| f.0 == "exposure"));
            (environment.range, format!("{:?}", lens.map(|field| field.1)))
        };
        let (plain, toned) = (exposures(None), exposures(Some(Tone::Agx)));
        assert!(plain.0 == Range::Display && plain.1.contains("1.5"), "{plain:?}");
        assert_eq!(toned.0, Range::Scene { tone: agentengine_render::Tone::Agx, exposure: 1.5 });
        assert!(!toned.1.contains("1.5"), "{toned:?}");
    }
}
