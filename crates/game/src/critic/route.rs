//! A single stop of a scripted route. The CLI owns the script, its limits and comparisons.
//! Only the game knows the camera used to draw the picture and which surfaces it drew.
use super::{ground, solid::Solids};
use crate::any::AnyGame;
use crate::host::{Host, known, size, whole};
use crate::picture::{Asked, Composed, Pixels, Shot, encode};
use crate::{Game, Material, Mesh, Sight};
use agentengine_core::{Fault, Result, Tick, Vec2};
use agentengine_reflect::{Reflect, Value, json};
use agentengine_render::{Directional, Range, Uniform};
use agentengine_scene::Origin;
use std::collections::BTreeMap;
use std::path::Path;

mod map;
#[cfg(test)]
mod tests;

impl<G: Game> Host<G> {
    /// Draw into files named by the caller. Even the normal game view must not send menu
    /// commands or change where the next pointer event will go.
    pub(super) fn route_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "critic", &["route", "view", "size", "subjects", "support", "fine", "owners", "passes"])?;
        self.can_draw()?;
        let file = args["route"]
            .as_str()
            .filter(|name| name.ends_with(".png"))
            .ok_or_else(|| Fault::new("a route needs a new PNG file").fix("give `route` a file ending in .png"))?;
        let sight = Sight::parse_optional(&args["view"], self.session.world())?;
        let Some([w @ 1..=4096, h @ 1..=4096]) = size(args)? else {
            return Err(Fault::new("no usable route size").fix("give two pixel counts up to 4096, such as [1280, 720]"));
        };
        let fine = whole(args, "fine", 1)?;
        if !(1..=64).contains(&fine) {
            return Err(Fault::new("the number of reference samples is out of range").fix("use `fine` from 1 to 64"));
        }
        let names = |key: &str| -> Result<Vec<String>> {
            if args[key].is_null() {
                return Ok(Vec::new());
            }
            serde_json::from_value(args[key].clone())
                .map_err(|_| Fault::new(format!("`{key}` needs entity names")).fix("use an array of strings"))
        };
        let (subjects, support) = (names("subjects")?, names("support")?);
        let passes = names("passes")?;
        let shot = Shot { sight, ..Shot::first([w, h]) };
        let (eye, flat) = (self.session.controls.eye, self.session.controls.flat);
        let views = self.session.controls.views.clone();
        let result = self.look_only(|host| {
            let pixels = host.take(&shot)?;
            // Save the timings of the ordinary image before drawing any diagnostic.
            let mut row = host.report(&shot, &subjects, &support)?;
            save(&pixels, Path::new(file))?;
            if fine > 1 {
                let reference = host.take(&Shot { fine: fine as u32, ..shot.clone() })?;
                save(&reference, &Path::new(file).with_extension("fine.png"))?;
            }
            if args["owners"] == true {
                row["owners"] = host.route_owners(&shot, &Path::new(file).with_extension("owners.png"))?;
            }
            // Keep the pass sheet inside look_only too. A HUD button must never
            // turn into a command because a route asked to see roughness.
            if !passes.is_empty() {
                let path = Path::new(file).with_extension("passes.png");
                drop(fresh(&path)?);
                let request = json!({"file":path,"view":args["view"],"size":shot.size,"passes":passes});
                let report = host.passes_verb(&request)?;
                row["passes"] =
                    json!({"image":path.file_name().and_then(|s|s.to_str()),"names":passes,"report":report});
            }
            Ok(row)
        });
        (self.session.controls.eye, self.session.controls.flat) = (eye, flat);
        self.session.controls.views = views;
        result
    }
}

impl Host<dyn AnyGame> {
    fn report(&mut self, shot: &Shot, subjects: &[String], support: &[String]) -> Result<Value> {
        let drawn = self.painter()?.counted()?;
        let picture = self.compose(shot)?;
        let session = &self.session;
        let timings = times(&self.spent);
        let events = session.log(Tick(0));
        let mut counts = BTreeMap::new();
        for (_, event) in &events {
            let key = ["sound", "stinger", "rumble", "music"]
                .into_iter()
                .find(|key| !event[key].is_null())
                .or_else(|| event["level"].as_str())
                .unwrap_or("other");
            *counts.entry(key).or_insert(0usize) += 1;
        }
        let settings = &session.settings;
        let mut row = json!({
            "seed": session.seed, "tick": session.tick.0, "state": format!("{:016x}",session.hash()),
            "scene": session.scene(), "size": shot.size, "game_view": shot.sight == Sight::Game,
            "camera": camera(&picture), "light": light(&picture), "drawn": drawn,
            "timing": timings, "debug": cfg!(debug_assertions),
            "settings": {"fine": settings.fine, "quick_effects": settings.quick_effects,
                "render_height":picture.render_height,
                "smoothing": picture.smoothing.to_value(), "window": self.size, "canvas": settings.canvas,
                "preferences": session.preferences().to_value()},
            "log": {"counts": counts, "first": events.first().map(|(tick,_)| tick.0), "retained": events.len()},
            "subjects": {},
        });
        if let Some(duration) = session.times().last() {
            row["timing"]["last_tick_ms"] = json!(duration.as_secs_f64() * 1000.);
        }
        if let Some(map) = session.state.game.map() {
            row["map"] = map::snapshot(map, &events, &self.composer.stage.scene, &row["drawn"]["stream"]);
        }
        if subjects.is_empty() {
            return Ok(row);
        }
        let Some(world) = session.world() else {
            return Ok(row);
        };
        let stage = &self.composer.stage;
        let visibility = picture.eye.map(|eye| crate::inspect::look(stage, &eye, shot.size));
        let solids = (!support.is_empty()).then(|| Solids::of(stage));
        let materials = self.composer.library.materials();
        for name in subjects {
            let Some(entity) = world.find(name) else {
                row["subjects"][name] = json!({"present": false});
                continue;
            };
            let material = world.get::<Material>(entity);
            let origin = world.get::<Origin>(entity).map(|o| format!("assets/{}", o.file));
            let file = material.and_then(|m| m.like.as_ref()).map(|name| format!("assets/materials/{name}.toml"));
            let shaders = stage.shaders_of(entity);
            let mut one = json!({
                "present": true, "position": world.global(entity).origin.to_array(), "source": origin,
                "components": world.component_names(entity),
                "shaders": (!shaders.is_empty()).then_some(shaders),
                "mesh": world.get::<Mesh>(entity).map(Reflect::to_value),
                "material_file": file, "material": material.map(|m| materials.whole(m).to_value()),
            });
            for key in ["water", "water_optics", "sway"] {
                if let Some(component) = world.component(entity, key) {
                    one[key] = component.to_value();
                }
            }
            if let Some((seen, cells)) = &visibility {
                if let Some(index) = stage.items.iter().position(|item| item.entity == entity) {
                    let item = &seen[index];
                    let blocker = item
                        .before
                        .iter()
                        .max_by_key(|(_, n)| n)
                        .and_then(|(i, _)| stage.items.get(*i as usize))
                        .map(|other| world.label(other.entity));
                    one["grid"] = json!({"cells": cells, "visible": item.visible, "covered": item.covered,
                        "share": f64::from(item.visible) / *cells as f64, "hidden_by": blocker});
                }
                if let Some(solids) = &solids
                    && support.contains(name)
                {
                    one["gaps_m"] = json!(ground::support(world, &stage.items, seen, solids, entity));
                }
            }
            row["subjects"][name] = one;
        }
        Ok(row)
    }

    /// Names for solid pixels only. Never fill holes from nearby names. The black pixels
    /// include both the sky and places the CPU could not match to the rendered depth.
    fn route_owners(&mut self, shot: &Shot, file: &Path) -> Result<Value> {
        let measured = self.values(shot, Asked::default())?;
        let Some(world) = self.session.world() else {
            return Ok(Value::Null);
        };
        let mut legend = BTreeMap::new();
        let [width, height] = shot.size;
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for pixel in 0..measured.values.distance.len() {
            let mut rgb = [0; 3];
            if let Some(entity) = measured.entity(pixel) {
                // Base it on the entity, not the order in which surfaces enter the frame.
                let id = (entity.index() as u32 + 1).wrapping_mul(0x9e3779);
                let entry = legend.entry(entity).or_insert(([id as u8, (id >> 8) as u8, (id >> 16) as u8], 0usize));
                entry.1 += 1;
                rgb = entry.0;
            }
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        save(&Pixels { width, height, rgba }, file)?;
        let names: Vec<_> = legend
            .into_iter()
            .map(|(entity, (rgb, pixels))| json!({"name":world.label(entity), "rgb":rgb, "pixels":pixels}))
            .collect();
        Ok(names.into())
    }
}

fn camera(picture: &Composed) -> Value {
    if let Some(eye) = picture.eye {
        let pose = eye.pose();
        return json!({"position": pose.origin, "axes": pose.axes, "lens": eye.lens.to_value()});
    }
    picture.flat.map_or(Value::Null, |flat| json!({"origin":flat.to_canvas(Vec2::ZERO).to_array(), "scale":flat.scale}))
}

fn light(picture: &Composed) -> Value {
    let Some(lit) = &picture.lit else {
        return Value::Null;
    };
    let env = &lit.environment;
    let (tone, exposure) = match env.range {
        Range::Scene { tone, exposure } => (Some(format!("{tone:?}")), Some(exposure)),
        Range::Display => {
            let exposure = env.lens.as_ref().and_then(|lens| {
                lens.fields().into_iter().find_map(|(key, value)| {
                    if key == "exposure"
                        && let Uniform::Float(number) = value
                    {
                        Some(number)
                    } else {
                        None
                    }
                })
            });
            (None, exposure)
        }
    };
    let lamp = |one: Directional| json!({"axes":one.pose.axes,"energy":one.energy,"color":one.color.to_array()});
    json!({"exposure":exposure, "auto_exposure":env.auto_exposure, "tone": tone, "lens":env.lens.as_ref().map(|m| m.shader()),
        "ambient":env.ambient.to_array(), "ambient_energy": env.ambient_energy,
        "sun": env.sun.map(lamp), "fill":env.fill.map(lamp),
        "shadows":env.shadows.map(|s| json!({"distance":s.distance,"split":s.split,"bias":s.bias,
            "normal_bias":s.normal_bias,"opacity":s.opacity,"error":s.error,"tests":s.tests})),
        "anisotropy":env.anisotropy, "cull_instances":env.cull_instances,
        "fast_cutouts":env.fast_cutouts,
        "local_probes":env.local_probes, "probe_suns":env.probe_suns.iter().map(|s|s.to_array()).collect::<Vec<_>>(),
        "probe_grids":env.probes.as_ref().map(|p|p.grids.len()), "reflection":env.reflection})
}

fn times(spent: &[(String, std::time::Duration)]) -> Value {
    let mut cpu = BTreeMap::new();
    let mut passes = Vec::new();
    let mut gpu = None;
    for (name, duration) in spent {
        let ms = duration.as_secs_f64() * 1000.;
        match name.as_str() {
            "whole" => gpu = Some(ms),
            "compose (processor)" => {
                cpu.insert("compose", ms);
            }
            "record (processor)" => {
                cpu.insert("record", ms);
            }
            _ => passes.push(json!({"pass": name, "ms":ms})),
        }
    }
    json!({"cpu_ms": cpu, "gpu_ms": gpu, "passes": passes})
}

fn fresh(file: &Path) -> Result<std::fs::File> {
    std::fs::File::create_new(file).map_err(|e| {
        Fault::new(e.to_string()).at(file.to_string_lossy(), 0).fix("choose a new output folder with write access")
    })
}

fn save(image: &Pixels, file: &Path) -> Result<()> {
    encode(image, fresh(file)?).map_err(|fault| fault.at(file.to_string_lossy(), 0))
}
