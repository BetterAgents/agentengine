//! Start on either side of a cell boundary. Every subsequent exact picture
//! must use the registry prepared by the first one, including the guest's.
use super::{COVER, GRID, MAP, MIST, ROOM};
use crate::host::Host;
use crate::picture::{Pixels, Shot};
use crate::session::Session;
use crate::view::Sight;
use crate::{Game, Hidden, Map, Settings, Sky, Smoothing, Start, Step};
use agentengine_core::{Result, Vec3};
use agentengine_reflect::Reflect;
use agentengine_world::Transform;
use std::fs;
use std::path::Path;

const BASE: &str = r##"[entities.eye]
at = [8, 1.3, 8]
camera = {}
[entities.floor]
at = [8, -0.5, 4]
mesh.box.size = [12, 1, 14]
material.color = "#909090"
[entities.box]
at = [8, 0.8, 3]
mesh.box.size = [1.6, 1.6, 1.6]
material.color = "#df7755"
"##;
const MARK: &str = r##"shape = "circle"
color = "#ff0000"
size = [3, 3]
"##;
const PUFF: &str = "[emitters.puff]\nburst = 16\nspeed = 0\nlifetime = 4\nsize = 0.1\nshadow = 1";
const MODES: [Smoothing; 2] = [Smoothing::None, Smoothing::Best];

#[derive(Clone, Reflect)]
struct Field {
    map: Map,
    spawn: bool,
}

impl Game for Field {
    const NAME: &str = "field";
    type Command = ();
    fn settings(s: &mut Settings) {
        s.map_prefabs.push("late".into());
        s.quick_effects = true;
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")?, spawn: false })
    }
    fn step(&mut self, step: &mut Step<()>) {
        if std::mem::take(&mut self.spawn) {
            step.spawn(&mut self.map.world, "late", "spawned", Vec3::new(8., 1., 5.));
        }
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
}

fn write(root: &Path, path: &str, text: &str) -> Result<()> {
    let file = root.join("assets").join(path);
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, text)?;
    Ok(())
}

fn files(root: &Path, base: &str, distant: &str) -> Result<()> {
    write(root, "maps/field.toml", MAP)?;
    write(root, "scenes/base.toml", &format!("{BASE}\n{base}"))?;
    write(root, "scenes/grid/0_0.toml", "include = ['details']")?;
    write(root, "scenes/details.toml", &format!("[entities.remote]\nat = [8, 1.3, 6]\n{distant}"))?;
    write(root, "prefabs/late.toml", "extends = 'source'")?;
    write(root, "prefabs/source.toml", "movable = {}")
}

fn open(root: &Path) -> Result<Host<Field>> {
    Ok(Host::new(Session::new(1, None, root.into())?))
}

fn step(host: &mut Host<Field>) {
    host.session.step();
    assert!(host.session.broken.is_none(), "{:?}", host.session.broken);
}

fn arrive(host: &mut Host<Field>) -> Result<()> {
    let due = host.session.state.game.map.hold(GRID)?;
    for _ in 0..=due.0.saturating_sub(host.session.state.game.map.tick().0) {
        step(host);
    }
    assert!(host.session.state.game.map.fully_present(&GRID));
    Ok(())
}

fn leave(host: &mut Host<Field>) -> Result<()> {
    host.session.state.game.map.release(&GRID)?;
    step(host);
    assert!(!host.session.state.game.map.is_live(&GRID));
    Ok(())
}

fn shot() -> Shot {
    Shot { grain: false, ..Shot::new([160, 96]) }
}

fn count(host: &mut Host<Field>) -> Result<usize> {
    Ok(host.painter()?.gpu.pipelines_made())
}

fn frame(host: &mut Host<Field>) -> Result<agentengine_gpu::wgpu::BindGroupLayout> {
    // This is the renderer identity the guest itself checks in for_scene.
    Ok(host.painter()?.guest_frame().unwrap())
}

fn sealed(host: &mut Host<Field>, shot: &Shot, ready: usize) -> Result<Pixels> {
    let before = frame(host)?;
    let picture = host.take(shot)?;
    assert_eq!(frame(host)?, before);
    let report = host.painter()?.drawn();
    assert_eq!(report["stream"]["pending"], 0, "{report}");
    assert_eq!(count(host)?, ready, "{report}");
    Ok(picture)
}

fn pair(host: &mut Host<Field>, ready: usize) -> Result<Vec<(u32, Pixels)>> {
    let samples = agentengine_render::Quality::sample_counts(&host.painter()?.gpu)[2];
    let mut seen = Vec::new();
    for (mode, count) in MODES.into_iter().zip([1, samples]) {
        host.session.player.profile.preferences.smoothing = Some(mode);
        seen.push((count, sealed(host, &shot(), ready)?));
        if samples == 1 {
            break;
        }
    }
    Ok(seen)
}

fn compare(name: &str, actual: &[(u32, Pixels)], reference: &[(u32, Pixels)]) -> Result<()> {
    assert_eq!(actual.len(), reference.len());
    for ((sample, a), (other, b)) in actual.iter().zip(reference) {
        assert_eq!(sample, other);
        if let Some(folder) = std::env::var_os("AGENTENGINE_MAP_LIGHT_PICTURES") {
            let folder = Path::new(&folder);
            fs::create_dir_all(folder)?;
            a.write_png(folder.join(format!("{name}-{sample}-live.png")))?;
            b.write_png(folder.join(format!("{name}-{sample}-cold.png")))?;
        }
        assert!(a == b, "{name} at {sample} samples");
    }
    Ok(())
}

#[test]
fn local_air_and_room_arrive_hide_and_leave_in_either_order() -> Result<()> {
    let root = tempfile::tempdir()?;
    files(root.path(), "", &format!("{MIST}\n{ROOM}"))?;
    let mut host = open(root.path())?;
    host.session.player.profile.preferences.smoothing = Some(Smoothing::None);
    host.take(&shot())?;
    let ready = count(&mut host)?;
    let empty = pair(&mut host, ready)?;
    assert!(host.painter()?.drawn().get("mirrors").is_none());
    arrive(&mut host)?;
    let active = pair(&mut host, ready)?;
    assert_ne!(active[0].1.mismatches(&empty[0].1)?, 0);
    assert_eq!(host.painter()?.drawn()["mirrors"]["rooms"], 1);
    let world = &mut host.session.state.game.map.world;
    let remote = world.find("remote").unwrap();
    world.with(remote, Hidden);
    sealed(&mut host, &shot(), ready)?;
    assert!(host.painter()?.drawn().get("mirrors").is_none());
    host.session.state.game.map.world.remove::<Hidden>(remote);
    sealed(&mut host, &shot(), ready)?;
    assert_eq!(host.painter()?.drawn()["mirrors"]["rooms"], 1);
    leave(&mut host)?;
    let returned = pair(&mut host, ready)?;
    drop(host);

    let mut cold = open(root.path())?;
    arrive(&mut cold)?;
    cold.take(&shot())?;
    let ready = count(&mut cold)?;
    compare("room-enter", &active, &pair(&mut cold, ready)?)?;
    leave(&mut cold)?;
    compare("room-leave", &pair(&mut cold, ready)?, &empty)?;
    compare("room-return", &returned, &empty)?;
    Ok(())
}

#[test]
fn a_far_first_view_loads_the_mist_writer_and_a_late_local_caster() -> Result<()> {
    let root = tempfile::tempdir()?;
    let sky = "[entities.day]\nsky.mood = 'day'\nsky.air = { density = 0.03, shadows = true }";
    files(root.path(), sky, "air = { size = [5, 3, 4], density = 0.4, shadow = 1 }\nemitter.effect = 'puff'")?;
    write(root.path(), "effects/puff.toml", PUFF)?;
    let mut host = open(root.path())?;
    let far = Shot { sight: Sight::Map, ..shot() };
    host.take(&far)?;
    assert!(host.painter()?.effects.shadows);
    let ready = count(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    arrive(&mut host)?;
    pair(&mut host, ready)?;
    assert_eq!(host.painter()?.drawn()["cloud_shadows"]["clouds"], 1);
    sealed(&mut host, &far, ready)?;
    leave(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    Ok(())
}

#[test]
fn a_streamed_sky_prepares_the_first_water_reflection_and_builtin_emitter() -> Result<()> {
    let root = tempfile::tempdir()?;
    let row = format!(
        "{COVER}\nsky.mood = 'day'\nemitter.effect = 'fire'\n\
         [entities.pond]\nat = [8, 0.2, 5]\nwater = {{ size = [6, 5], mirror = true }}\n\
         [entities.mark]\nat = [7, 0, 3]\ndecal = {{ shape = 'circle', size = [2, 2] }}"
    );
    files(root.path(), "", &row)?;
    let mut host = open(root.path())?;
    host.take(&shot())?;
    assert!(host.painter()?.effects.particles.is_some());
    let ready = count(&mut host)?;
    arrive(&mut host)?;
    pair(&mut host, ready)?;
    let report = host.painter()?.drawn();
    assert!(report["cover"]["draw"] == true && report["mirror"].is_object(), "{report}");
    let world = &mut host.session.state.game.map.world;
    let remote = world.find("remote").unwrap();
    for amount in [0., 0.7] {
        let sky = host.session.state.game.map.world.get_mut::<Sky>(remote).unwrap();
        sky.cover.as_mut().unwrap().amount = amount;
        sealed(&mut host, &shot(), ready)?;
        assert_eq!(host.painter()?.drawn().get("cover").is_some(), amount > 0.);
    }
    leave(&mut host)?;
    pair(&mut host, ready)?;
    Ok(())
}

#[test]
fn editing_only_a_declared_prefab_loads_its_new_lighting_before_spawn() -> Result<()> {
    let root = tempfile::tempdir()?;
    files(root.path(), "", "")?;
    let mut host = open(root.path())?;
    let opening = host.take(&shot())?;
    let ready = count(&mut host)?;
    let before = host.session.state.game.map.files_hash();
    let version = host.session.base().library.version();
    write(root.path(), "prefabs/source.toml", "air = {")?;
    assert!(host.session.reload_scenes().is_err());
    let kept = host.look_only(|host| host.take(&shot()))?;
    assert_eq!(kept.mismatches(&opening)?, 0);
    assert_eq!(count(&mut host)?, ready);
    write(root.path(), "prefabs/source.toml", MIST)?;
    host.session.reload_scenes().unwrap();
    assert_eq!(host.session.state.game.map.files_hash(), before);
    host.look_only(|host| host.take(&shot()))?;
    assert_eq!(version, host.session.base().library.version());
    let loaded = count(&mut host)?;
    assert!(loaded > ready);
    host.session.state.game.spawn = true;
    step(&mut host);
    assert!(host.session.state.game.map.world.find("spawned").is_some());
    let mist = sealed(&mut host, &shot(), loaded)?;
    assert_ne!(mist.mismatches(&opening)?, 0);
    Ok(())
}

#[test]
fn an_edited_remote_include_changes_the_layout_without_adding_a_shader_name() -> Result<()> {
    let root = tempfile::tempdir()?;
    files(root.path(), "", "")?;
    let mut host = open(root.path())?;
    host.take(&shot())?;
    let before = count(&mut host)?;
    write(root.path(), "scenes/details.toml", &format!("[entities.remote]\nat = [8, 1.3, 6]\n{ROOM}"))?;
    host.session.reload_scenes().unwrap();
    host.look_only(|host| host.take(&shot()))?;
    let ready = count(&mut host)?;
    assert!(ready > before);
    arrive(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    assert_eq!(host.painter()?.drawn()["mirrors"]["rooms"], 1);
    leave(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    Ok(())
}

#[test]
fn a_decal_file_can_be_added_before_its_first_mark() -> Result<()> {
    let root = tempfile::tempdir()?;
    files(root.path(), "", "")?;
    let mut host = open(root.path())?;
    let plain = host.take(&shot())?;
    let before = count(&mut host)?;
    write(root.path(), "decals/track.toml", MARK)?;
    assert!(host.reload().is_empty());
    let loaded = host.take(&shot())?;
    assert!(plain == loaded);
    let ready = count(&mut host)?;
    assert!(ready > before);
    let decal = crate::ground::look("track", &host.session.base().library)?;
    let world = &mut host.session.state.game.map.world;
    let mark = world.spawn("track");
    world.with(mark, Transform::at(Vec3::new(8., 0., 5.))).with(mark, decal);
    step(&mut host);
    let marked = sealed(&mut host, &shot(), ready)?;
    assert_ne!(plain.mismatches(&marked)?, 0);
    Ok(())
}

#[test]
fn unused_scenes_and_prefabs_cost_no_pipelines_or_pixels() -> Result<()> {
    let root = tempfile::tempdir()?;
    files(root.path(), "", "")?;
    let load = || {
        let mut host = open(root.path())?;
        let picture = host.take(&shot())?;
        assert!(host.painter()?.effects.particles.is_none());
        let ready = count(&mut host)?;
        arrive(&mut host)?;
        sealed(&mut host, &shot(), ready)?;
        Ok::<_, agentengine_core::Fault>((picture, ready))
    };
    let (plain, initial) = load()?;
    write(root.path(), "scenes/other.toml", &format!("[entities.other]\n{ROOM}\n{COVER}"))?;
    write(root.path(), "prefabs/unused.toml", &format!("{MIST}\nemitter.effect = 'fire'\ndecal = {{}}"))?;
    let (with, next) = load()?;
    assert_eq!(initial, next);
    assert!(plain == with);
    Ok(())
}

#[test]
fn a_retained_effect_keeps_the_guest_layout_until_a_replacement_stops_casting() -> Result<()> {
    let root = tempfile::tempdir()?;
    let root = root.path();
    files(root, "", "emitter.effect = 'fire'")?;
    let path = "effects/fire.toml";
    write(root, path, PUFF)?;
    let mut host = open(root)?;
    host.take(&shot())?;
    let check = |host: &mut Host<Field>, casts| {
        let effects = &host.painter()?.effects;
        let particles = effects.particles.as_ref().unwrap();
        assert_eq!(particles.casts(), casts);
        assert_eq!(effects.shadows, casts);
        Ok::<_, agentengine_core::Fault>(())
    };
    check(&mut host, true)?;
    let ready = count(&mut host)?;
    arrive(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    // The same library retains the last applied override of the built-in
    // effect even when the directory no longer lists its file.
    let first = frame(&mut host)?;
    fs::remove_file(root.join("assets").join(path))?;
    assert!(host.reload().is_empty());
    host.take(&shot())?;
    check(&mut host, true)?;
    assert_eq!(first, frame(&mut host)?);
    let retained = count(&mut host)?;
    leave(&mut host)?;
    sealed(&mut host, &shot(), retained)?;
    for casts in [false, true] {
        let before = frame(&mut host)?;
        let text = PUFF.replace("shadow = 1", if casts { "shadow = 1" } else { "shadow = 0" });
        write(root, path, &text)?;
        assert!(host.reload().is_empty());
        host.take(&shot())?;
        check(&mut host, casts)?;
        assert_ne!(before, frame(&mut host)?);
        let loaded = count(&mut host)?;
        arrive(&mut host)?;
        pair(&mut host, loaded)?;
        leave(&mut host)?;
        sealed(&mut host, &shot(), loaded)?;
    }
    Ok(())
}

const FLAT: &str = "[entities.panel]\nat = [0, 0]\ncamera2.height = 8\nambient2 = {}\n\
                    [entities.dot]\nat = [0, 0]\nemitter = { effect = 'fire', layer = 0 }";

#[test]
fn a_late_flat_camera_and_lit_particles_do_not_reopen_a_3d_map() -> Result<()> {
    let root = tempfile::tempdir()?;
    files(root.path(), "", FLAT)?;
    let mut host = open(root.path())?;
    let first = host.take(&shot())?;
    let ready = count(&mut host)?;
    arrive(&mut host)?;
    let mixed = sealed(&mut host, &shot(), ready)?;
    assert!(host.painter()?.effects.flat);
    assert!(mixed != first);
    leave(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    Ok(())
}

#[test]
fn a_flat_preview_can_follow_a_sealed_map_and_an_edit_can_add_a_lit_flat_view() -> Result<()> {
    let root = tempfile::tempdir()?;
    let root = root.path();
    files(root, "", "emitter.effect = 'fire'")?;
    write(root, "effects/drop.toml", "flat = true\n[emitters.dot]\nburst = 20\nlifetime = 1\nsize = 0.3\nspeed = 1")?;
    let mut host = open(root)?;
    let plain = host.take(&shot())?;
    let original = frame(&mut host)?;
    let preview = crate::alone::Alone::parse("effect:drop+4").unwrap();
    let sheet = host.alone(&preview, [128, 96])?;
    assert_eq!(sheet.len(), 1);
    assert!(host.painter()?.effects.flat);
    let ready = count(&mut host)?;
    assert!(sealed(&mut host, &shot(), ready)? == plain);
    assert_eq!(frame(&mut host)?, original);

    write(root, "scenes/details.toml", FLAT)?;
    host.session.reload_scenes().unwrap();
    host.look_only(|host| host.take(&shot()))?;
    let mixed = frame(&mut host)?;
    assert_ne!(mixed, original);
    let ready = count(&mut host)?;
    arrive(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    assert!(host.painter()?.effects.flat);
    leave(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    write(root, "scenes/details.toml", "[entities.remote]\nat = [8, 1, 6]\nemitter.effect = 'fire'")?;
    host.session.reload_scenes().unwrap();
    host.look_only(|host| host.take(&shot()))?;
    assert_eq!(frame(&mut host)?, mixed);
    let ready = count(&mut host)?;
    arrive(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    leave(&mut host)?;
    sealed(&mut host, &shot(), ready)?;
    Ok(())
}
