//! Alternate passes along the fixed walk. Never mix them with a timing comparison.
use super::{
    Action, Color, Entity, Fault, Kind, Leg, Material, Options, Path, Play, Result, Route, SETTLE, Tick, check,
    fixture, json, ms,
};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(super) fn validate(options: &Options) -> Result {
    let special = options.crossings != 0 || options.edits != 0 || options.reload != 0 || options.hz.is_some();
    if special && (options.geometry.focus.is_some() || options.hashes.is_some()) {
        return Err(Fault::new("a walk experiment needs its own run").fix("omit --focus and --hashes"));
    }
    if options.crossings > 0 && options.kind != Kind::Plain {
        return Err(Fault::new("the long crossing is on the plain").fix("use plain with --crossings"));
    }
    if options.edits > 0 && !options.map {
        return Err(Fault::new("there are no cell edits without a map").fix("add --map"));
    }
    if options.reload > 0
        && (options.edits > 0
            || options.hz.is_some()
            || options.crossings != 0
            || options.until != u32::MAX
            || options.pictures.is_some()
            || !options.detail.is_empty())
    {
        return Err(Fault::new("file edits use a stationary camera").fix("run --reload separately from the walk"));
    }
    Ok(())
}

pub(super) fn prepare(fixture: &mut fixture::Fixture, options: &Options) -> Result {
    if options.crossings > 0 {
        let back = fixture
            .walk
            .iter()
            .filter(|l| l.action == Action::Sprint)
            .max_by_key(|l| l.ticks)
            .ok_or_else(|| Fault::new("missing sprint").fix("generate the complete plain route"))?
            .clone();
        if back.ticks.checked_mul(options.crossings).is_none() {
            return Err(Fault::new("too many crossing ticks").fix("reduce --crossings"));
        }
        let out = Leg { from: back.to, to: back.from, yaw: -back.yaw, ..back.clone() };
        let at = |p: super::Vec3| format!("at = [{}, {}, {}]", p.x, p.y, p.z);
        let player = fixture
            .assets
            .get_mut("scenes/plain-always.toml")
            .ok_or_else(|| Fault::new("missing initial camera").fix("generate the permanent scene for the plain"))?;
        *player = player.replace(&at(fixture.walk[0].from), &at(out.from));
        fixture.walk = [out, back].into_iter().cycle().take(options.crossings as usize).collect();
    }
    if options.reload > 0 {
        let start = &fixture.walk[0];
        let point = start.from + (start.to - start.from).normalized() * 4.;
        let scene = fixture
            .assets
            .get_mut(file(options.kind))
            .ok_or_else(|| Fault::new("missing first cell").fix("use the complete fixture"))?;
        scene.push_str(&format!(
            "\n[entities.sample]\nat = [{}, {}, {}]\nmesh.box.size = [1, 1, 1]\nmaterial.color = \"{RED}\"\n",
            point.x, point.y, point.z
        ));
    }
    Ok(())
}

pub(super) fn waits(play: &Play<impl Route>, since: Tick) -> usize {
    let mut count = 0;
    for (_, event) in play.log_since(since) {
        if event["wait_ms"].is_number() && event["cell"].is_string() {
            count += 1;
            println!(
                "{}",
                json!({"wait":event, "route_tick":event["tick"].as_u64().unwrap_or(0).saturating_sub(SETTLE)})
            );
        }
    }
    count
}

#[derive(Default)]
pub(super) struct Changes {
    // Do not put the measuring equipment in the save. A cell that comes
    // again must still have its paint without a new edit from this list.
    paint: BTreeMap<Entity, Color>,
    revisited: std::collections::BTreeSet<Entity>,
    away: std::collections::BTreeSet<Entity>,
}

impl Changes {
    pub(super) fn edit(&mut self, play: &mut Play<impl Route>, count: usize) -> Result {
        let map = play.game_mut().map_mut().ok_or_else(|| Fault::new("missing map").fix("use --map"))?;
        for (&id, &color) in &self.paint {
            if let Some(material) = map.world.get::<Material>(id) {
                if material.color != color {
                    return Err(Fault::new(format!("{} lost the new paint", map.world.label(id)))
                        .fix("check the changes reapplied when a cell returns"));
                }
                if self.away.contains(&id) {
                    self.revisited.insert(id);
                }
            } else {
                self.away.insert(id);
            }
        }
        if self.paint.len() == count {
            return Ok(());
        }
        let cells: Vec<_> = map.live().cloned().collect();
        for cell in cells {
            for id in map.assigned(&cell)? {
                if self.paint.contains_key(&id) {
                    continue;
                }
                if let Some(material) = map.world.get_mut::<Material>(id) {
                    let n = self.paint.len();
                    let color = Color::rgb(0.011 + (n % 251) as f64 / 256., 0.137, 0.397);
                    if color == material.color {
                        continue;
                    }
                    self.paint.insert(id, color);
                    material.color = color;
                    if self.paint.len() == count {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn verify(&self, play: &mut Play<impl Route>, count: usize, bytes: &[u8], hash: u64) -> Result {
        if self.paint.len() != count {
            return Err(Fault::new(format!("only {} distinct materials for {count} edits", self.paint.len()))
                .fix("complete the walk or ask for fewer edits"));
        }
        let tick = play.tick();
        play.step(1);
        play.load_bytes(bytes)?;
        if play.hash() != hash || play.tick() != tick {
            return Err(Fault::new("the restored walk differs from the save")
                .fix("check cell changes, navigation and colliders"));
        }
        println!(
            "{}",
            json!({"edits":count, "unloaded":self.away.len(), "revisited":self.revisited.len(), "restored":true})
        );
        Ok(())
    }
}

fn file(kind: Kind) -> &'static str {
    match kind {
        Kind::Plain => "scenes/plain/-8_0.toml",
        Kind::Town => "scenes/town/-3_-1.toml",
    }
}
const RED: &str = "#ff0010";
const GREEN: &str = "#00ff10";

fn center(play: &mut Play<impl Route>) -> Result<[u8; 3]> {
    let image = play.pixels()?;
    let offset = ((image.height / 2 * image.width + image.width / 2) * 4) as usize;
    Ok([image.rgba[offset], image.rgba[offset + 1], image.rgba[offset + 2]])
}

// Compare the same file and camera with the watcher enabled in both runs.
// Let the polling interval elapse before the edit, outside the measurement.
pub(super) fn reload(mut play: Play<impl Route>, folder: &Path, options: &Options) -> Result {
    let path = folder.join("assets").join(file(options.kind));
    let red = std::fs::read_to_string(&path)?;
    let green = red.replace(RED, GREEN);
    play.step(SETTLE + 2);
    let first = center(&mut play)?;
    check(&play)?;
    if first[0] <= first[1] || red == green {
        return Err(Fault::new(format!("the red test surface is not visible at the center {first:?}"))
            .fix("check the initial pose and its first cell"));
    }
    for edit in 1..=options.reload {
        std::thread::sleep(Duration::from_millis(125));
        let want_green = edit % 2 == 1;
        let contents = if want_green { &green } else { &red };
        let start = Instant::now();
        std::fs::write(&path, contents)?;
        let write_ms = ms(start);
        let mut attempts = 0;
        loop {
            attempts += 1;
            play.step(1);
            let step_ms = ms(start);
            let rgb = center(&mut play)?;
            let elapsed_ms = ms(start);
            if (want_green && rgb[1] > rgb[0]) || (!want_green && rgb[0] > rgb[1]) {
                println!(
                    "{}",
                    json!({"edit":edit, "world":options.kind.name(), "map":options.map, "rgb":rgb, "write_ms":write_ms, "step_ms":step_ms-write_ms, "picture_ms":elapsed_ms-step_ms, "elapsed_ms":elapsed_ms, "attempts":attempts})
                );
                break;
            }
            check(&play)?;
            if elapsed_ms > 5000. {
                return Err(Fault::new(format!("the edited color did not appear in {attempts} pictures"))
                    .fix("check file reload and the live cell's material"));
            }
        }
    }
    check(&play)
}
