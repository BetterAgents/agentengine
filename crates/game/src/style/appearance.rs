//! `call appearance` inspects the first sky and camera. Only `measure=true` takes a picture.
use crate::Sky;
use crate::any::AnyGame;
use crate::host::{Host, known};
use crate::picture::Shot;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Reflect, Value, json};

impl Host<dyn AnyGame> {
    pub(crate) fn appearance_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "appearance", &["measure"])?;
        let measure = match args.get("measure") {
            None => false,
            Some(value) => value.as_bool().ok_or_else(|| {
                Fault::new("expected a boolean for `appearance measure`")
                    .fix("use measure=true to read the camera meters, or leave it out")
            })?,
        };
        let world = self
            .session
            .world()
            .ok_or_else(|| Fault::new("there is no world to inspect").fix("return the world from `Game::world`"))?;
        let fallback = Sky::default();
        let scene = world.first::<Sky>();
        let name = scene.map(|(id, _)| world.label(id));
        let sky = scene.map_or(&fallback, |(_, sky)| sky);
        let inside = name.as_ref().is_some_and(|name| super::inside(self, world, name, "sky"));
        // Compose with the camera and preferences of this tick, without touching the controls or menus.
        let mut picture = self.composer.compose(&self.session, &Shot::first(self.size), &[])?;
        let mut out = settings(sky, inside);
        out["entity"] = name.into();
        if picture.lit.is_some()
            && let Some(drawn) = self.composer.weather.known.as_ref()
            && drawn != &*sky.resolved()
        {
            // Keep the file edits with the scene they apply to. The game might
            // have replaced that sky altogether.
            let current = settings(drawn, false);
            out = json!({"source":"Game::draw", "sky":current["sky"], "style":current["style"], "scene":out});
        }
        self.tell(std::mem::take(&mut picture.faults));
        if let Some(lit) = &picture.lit {
            let env = &lit.environment;
            out["view"] = json!({
                // Soft materials take their sun from the fill, as in Weather::light.
                "sun_energy": env.fill.or(env.sun).map(|s| s.energy),
                "ambient_energy": env.ambient_energy,
                "probe_grids": env.probes.as_ref().map_or(0, |p| p.grids.len()),
                "air_density": env.air.as_ref().map(|a| a.density),
                // The meter reads the picture on the card. The distance in an automatic
                // lens here is its fallback, not a measurement.
                "auto_exposure": env.auto_exposure,
                "autofocus": env.autofocus,
                "focus_m": env.focus.filter(|_| !env.autofocus).map(|f| f.distance),
                "motion_blur": env.motion.as_ref().map(|m| m.fraction),
                "bloom": env.bloom.map(|b| b.strength),
                "fog_end_m": env.fog.map(|f| f.end),
                "shadows_m": env.shadows.map(|s| s.distance),
                "occlusion": env.occlusion.map(|o| o.strength),
                "occlusion_radius_m": env.occlusion.map(|o| o.radius),
                "contact_pass": lit.contact[1] > 0.,
                "smoothing": picture.smoothing.to_value(),
                "render_height": picture.render_height,
            });
            if let Some((seed, layout)) = self.composer.stage.backdrop.chosen() {
                out["backdrop"] = json!({
                    "seed":seed, "center":layout.center.to_array(), "radius_m":layout.scale,
                    "ridges_m":layout.ridges, "fog_m":env.fog.map(|f| [f.begin, f.end]),
                });
            }
            if measure && (env.autofocus || env.auto_exposure) {
                self.paint(picture)?;
                let [metres, gain] = self.painter()?.camera_readings()?;
                if let Some(metres) = metres {
                    out["view"]["focus_m"] = metres.into();
                }
                out["view"]["exposure_gain"] = gain.into();
            }
        }
        Ok(out)
    }
}

/// Compare against the real resolver. No second list of preset values to keep in step.
fn settings(sky: &Sky, inside: bool) -> Value {
    let written = sky.to_value();
    let normal = Sky::default().to_value();
    let mut out = json!({"style":sky.style.to_value(), "sky":{}});
    let mut overrides = Vec::new();
    let mut reset = sky.reset.as_deref().unwrap_or_default().iter().map(Reflect::to_value).collect::<Vec<_>>();
    sky.styled().each_part(&mut |part| {
        let key = part.key;
        let value = part.item.to_value();
        if key != "style" && (key == "mood" || value != normal[key]) {
            out["sky"][key] = value.clone();
        }
        if value != written[key] {
            let off = match key {
                "lamp_shadows" | "motion_blur" => "0",
                _ if value == false => return,
                _ if value == true => "false",
                _ => {
                    reset.push(key.into());
                    return;
                }
            };
            overrides.push(format!("sky.{key} = {off}"));
        }
    });
    if reset.len() > sky.reset.as_deref().unwrap_or_default().len() {
        overrides.push(format!("sky.reset = {}", Value::Array(reset)));
    }
    if inside {
        out["edit_inside"] = "sky".into();
    }
    let local = |s: &str| if inside { s.trim_start_matches("sky.").to_owned() } else { s.to_owned() };
    if sky.naturalistic() {
        out["restore_defaults"] = overrides.iter().map(|s| local(s)).collect::<Vec<_>>().into();
    } else {
        out["try"] = local("sky.style = \"naturalistic\"").into();
    }
    out
}
