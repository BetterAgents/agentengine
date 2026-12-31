//! What a cell brings to the light, the air and the flat world finds its pipelines ready.
use super::tests::Field;
use crate::host::Host;
use crate::picture::{Pixels, Shot};
use crate::session::Session;
use crate::view::Sight;
use crate::{Hidden, Smoothing};
use agentengine_core::{Result, Vec3};
use agentengine_scene::Cell;
use agentengine_testkit::{at_night, software_world};
use std::io::Write;
use std::path::Path;

const GRID: Cell = Cell::Grid(0, 0);
const MAP: &str = "cell = 100\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'grid/*'";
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
material = { color = "#df7755", metallic = 1, roughness = 0.1 }
"##;
const REMOTE: &str = "[entities.remote]\nat = [8, 1.3, 6]\n";
const ROOM: &str = "mirror_room = { size = [12, 6, 12] }\n";
const MIST: &str = "air = { size = [10, 3, 10], density = 0.25 }\n";
/// Walls around the camera and a ball of chrome that shows them, also those behind the camera.
const HALL: &str = r##"[entities.hall]
at = [8, 2, 5]
mirror_room = { size = [8, 4, 8] }
air = { size = [8, 4, 8], round = false, density = 0.05 }
[entities.roof]
at = [8, 4.1, 5]
mesh.box.size = [8.4, 0.2, 8.4]
[entities.sides]
at = [[3.9, 2, 5], [12.1, 2, 5]]
mesh.box.size = [0.2, 4, 8]
material.color = "#237884"
[entities.ends]
at = [[8, 2, 0.9], [8, 2, 9.1]]
mesh.box.size = [8.4, 4, 0.2]
material.color = "#293642"
[entities.stripes]
at = [[6, 2, 8.94], [10, 2, 8.94]]
mesh.box.size = [0.7, 3.6, 0.1]
material.color = "#ff812f"
[entities.bulb]
at = [8, 3.6, 7]
light = { energy = 6, range = 9, shadow = true }
[entities.chrome]
at = [6.3, 1, 5]
mesh.ball.radius = 0.9
material = { metallic = 1, roughness = 0.04 }
movable = {}
"##;
const PROBES: &str = "probes = { size = [6, 4, 6], spacing = 2 }\n";
const COVER: &str =
    "sky = { mood = 'day', cover = { size = 60, height = 90, amount = 0.6, draw = true, shade = 0.8 } }\n";
const DAY: &str = "[entities.day]\nsky = { mood = 'day', air = { density = 0.03, shadows = true } }\n";
const PUFF: &str = "[emitters.puff]\nburst = 16\nspeed = 0\nlifetime = 4\nsize = 0.1\nshadow = 1";

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join("assets").join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// A map with one cell that is away at first.
fn files(base: &str, cell: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "maps/field.toml", MAP);
    write(root.path(), "scenes/base.toml", &format!("{BASE}{base}"));
    write(root.path(), "scenes/grid/0_0.toml", &format!("{REMOTE}{cell}"));
    root
}

fn open(root: &Path) -> Result<Host<Field>> {
    Ok(Host::new(Session::new(1, None, root.into())?))
}

fn arrive(host: &mut Host<Field>) -> Result<()> {
    let due = host.session.state.game.map.hold(GRID)?;
    while host.session.state.game.map.tick() <= due {
        host.session.step();
        assert!(host.session.broken.is_none(), "{:?}", host.session.broken);
    }
    assert!(host.session.state.game.map.fully_present(&GRID));
    Ok(())
}

fn leave(host: &mut Host<Field>) -> Result<()> {
    host.session.state.game.map.release(&GRID)?;
    // Smoke and flames that are in the air live on for up to 2.4 s after their cell.
    for _ in 0..150 {
        host.session.step();
    }
    assert!(!host.session.state.game.map.is_live(&GRID));
    Ok(())
}

fn shot() -> Shot {
    Shot { grain: false, ..Shot::new([160, 96]) }
}

fn far() -> Shot {
    Shot { sight: Sight::Map, ..shot() }
}

fn made(host: &mut Host<Field>) -> Result<usize> {
    Ok(host.painter()?.gpu.pipelines_made())
}

/// The game with four samples, or if `all` is wanted with one and with four.
fn game(host: &mut Host<Field>, all: bool) -> Result<Vec<Pixels>> {
    let mut see = |mode| {
        host.session.player.profile.preferences.smoothing = Some(mode);
        host.take(&shot())
    };
    let modes = if all { &[Smoothing::None, Smoothing::Best][..] } else { &[Smoothing::Best] };
    modes.iter().map(|&mode| see(mode)).collect()
}

/// The same, and for `all` the whole map from above.
fn look(host: &mut Host<Field>, all: bool) -> Result<Vec<Pixels>> {
    let mut seen = game(host, all)?;
    if all {
        seen.push(host.take(&far())?);
    }
    Ok(seen)
}

/// Without a card the processor compiles and draws everything, and each world with its pipelines lies in its memory. So
/// one test at a time has a world there, and does less unless it is told to do `all`. The log says what, also if the test
/// passes.
fn left_out(what: &str) {
    let test = std::thread::current().name().unwrap_or_default().to_owned();
    let run = "cargo test -p agentengine-game --lib map_shaders::";
    let _ = writeln!(
        std::io::stderr(),
        "NOT TESTED on a software card: {test}: {what}. On a computer with a graphics card run `{run}`, or here with \
         AGENTENGINE_ARRIVALS=all"
    );
}
fn does_all<T>(software: &Option<T>) -> bool {
    software.is_none() || std::env::var("AGENTENGINE_ARRIVALS").as_deref() == Ok("all")
}

/// Let the cell come and go with nothing compiled. On a software card `a_room_with_air` alone does all of [`compare`], and
/// the others run at night.
fn travel(name: &str, root: &Path) -> Result<()> {
    at_night!();
    let software = software_world();
    let all = does_all(&software);
    if !all {
        left_out("one sample, the far view, and the same picture as a map loaded with the cell");
    }
    compare(name, root, all)
}

/// Let the cell come and go with nothing compiled. If `all` is wanted, also with one sample and from far away, and see
/// the same as somebody who loads the map at that moment.
fn compare(name: &str, root: &Path, all: bool) -> Result<()> {
    let mut host = open(root)?;
    host.take(&shot())?;
    let ready = made(&mut host)?;
    game(&mut host, all)?;
    assert_eq!(made(&mut host)?, ready, "{name} away");
    // A tool that looks from far away loads its own share, once.
    let away = look(&mut host, all)?;
    eprintln!("{name}: {ready} pipelines, {} with all views", made(&mut host)?);
    let ready = made(&mut host)?;
    arrive(&mut host)?;
    let there = look(&mut host, all)?;
    assert_eq!(made(&mut host)?, ready, "{name} arrived");
    leave(&mut host)?;
    let gone = look(&mut host, all)?;
    assert_eq!(made(&mut host)?, ready, "{name} left");
    // The caption of the far view tells the tick.
    assert!(away.iter().take(2).eq(gone.iter().take(2)), "{name} left something behind");
    assert!(away != there, "{name} is not seen");
    if !all {
        return Ok(());
    }
    drop(host);
    let mut cold = open(root)?;
    arrive(&mut cold)?;
    look(&mut cold, true)?;
    let ready = made(&mut cold)?;
    assert!(there == look(&mut cold, true)?, "{name} differs from a map loaded with it");
    leave(&mut cold)?;
    assert!(gone == look(&mut cold, true)?, "{name} differs from a map loaded with it, after it left");
    assert_eq!(made(&mut cold)?, ready, "{name} left first");
    Ok(())
}

#[test]
fn a_map_without_any() -> Result<()> {
    travel("plain", files("", "mesh.ball.radius = 0.4").path())
}

#[test]
fn a_room() -> Result<()> {
    travel("room", files("", ROOM).path())
}

#[test]
fn local_air() -> Result<()> {
    travel("air", files("", MIST).path())
}

#[test]
fn a_room_with_air() -> Result<()> {
    let root = files("", "");
    write(root.path(), "scenes/grid/0_0.toml", HALL);
    let _alone = software_world();
    compare("room-air", root.path(), true)
}

#[test]
fn a_shadow_caster_in_a_sky_with_shadows() -> Result<()> {
    travel("caster", files(DAY, "air = { size = [5, 3, 4], density = 0.4, shadow = 1 }").path())
}

#[test]
fn probes() -> Result<()> {
    travel("probes", files("", PROBES).path())
}

#[test]
fn a_sky_with_clouds() -> Result<()> {
    travel("clouds", files("", COVER).path())
}

#[test]
fn a_sky_with_a_style() -> Result<()> {
    travel("style", files("", "sky.style = 'naturalistic'").path())
}

#[test]
fn an_effect_of_the_engine() -> Result<()> {
    travel("fire", files("", "emitter.effect = 'fire'").path())
}

#[test]
fn an_effect_with_air() -> Result<()> {
    travel("fire-air", files("", &format!("{MIST}emitter.effect = 'fire'")).path())
}

#[test]
fn a_flat_sprite() -> Result<()> {
    let flat = "[entities.panel]\nat = [0, 0]\ncamera2.height = 8\nambient2 = {}\n\
                [entities.dot]\nat = [0, 0]\nshape2.form.circle.radius = 1\nemitter = { effect = 'fire', layer = 0 }";
    travel("flat", files("", flat).path())
}

#[test]
fn a_wall_that_blocks_light() -> Result<()> {
    let probes = format!("[entities.hall]\nat = [8, 1.3, 6]\n{PROBES}");
    travel("blocker", files(&probes, "mesh = 'box'\nblocks_light = { size = [1, 1, 1] }\nmovable = {}").path())
}

#[test]
fn light_of_the_sky_on_a_floor_to_come() -> Result<()> {
    let floor = "mesh.box.size = [6, 0.2, 6]\n[entities.yard]\nat = [20, 0, 20]\nmesh.box.size = [30, 0.2, 30]";
    travel("bounce", files("[entities.day]\nsky = { mood = 'day', bounce = true }", floor).path())
}

#[test]
fn clouds_in_water() -> Result<()> {
    let pond = "[entities.pond]\nat = [8, 0.2, 5]\nwater = { size = [6, 5], mirror = true }";
    travel("pond", files("", &format!("{COVER}{pond}")).path())
}

#[test]
fn a_prefab_of_the_program() -> Result<()> {
    at_night!();
    let software = software_world();
    let all = does_all(&software);
    if !all {
        left_out("one sample and the far view");
    }
    let root = files("", "");
    write(root.path(), "prefabs/late.toml", &format!("spawned = true\n{ROOM}{MIST}"));
    let mut host = open(root.path())?;
    let before = look(&mut host, all)?.remove(0);
    let ready = made(&mut host)?;
    let scenes = host.session.base().scenes.clone();
    scenes.spawn(&mut host.session.state.game.map.world, "late", "guest", Vec3::new(8., 1.3, 6.))?;
    host.session.edited();
    assert!(look(&mut host, all)?[0] != before);
    assert_eq!(made(&mut host)?, ready);
    Ok(())
}

#[test]
fn a_far_view_first() -> Result<()> {
    at_night!();
    let _alone = software_world();
    let root = files(DAY, "air = { size = [5, 3, 4], density = 0.4, shadow = 1 }\nemitter.effect = 'puff'");
    write(root.path(), "effects/puff.toml", PUFF);
    let mut host = open(root.path())?;
    host.take(&far())?;
    look(&mut host, true)?;
    let ready = made(&mut host)?;
    arrive(&mut host)?;
    look(&mut host, true)?;
    assert_eq!(made(&mut host)?, ready);
    Ok(())
}

#[test]
fn a_hidden_room() -> Result<()> {
    at_night!();
    let software = software_world();
    let all = does_all(&software);
    if !all {
        left_out("one sample and the far view");
    }
    let root = files("", ROOM);
    let mut host = open(root.path())?;
    arrive(&mut host)?;
    look(&mut host, all)?;
    let ready = made(&mut host)?;
    let remote = host.session.world().unwrap().find("remote").unwrap();
    host.session.state.game.map.world.with(remote, Hidden);
    look(&mut host, all)?;
    assert_eq!(made(&mut host)?, ready);
    Ok(())
}

#[test]
fn a_roof_over_the_light_of_the_sky() -> Result<()> {
    let house =
        "mesh.box.size = [7, 0.3, 7]\nat = [8, 4, 5]\n[entities.wall]\nat = [4.5, 2, 5]\nmesh.box.size = [0.3, 4, 7]";
    let root = files("[entities.day]\nsky = { mood = 'day', bounce = true }", "");
    write(root.path(), "scenes/grid/0_0.toml", &format!("[entities.remote]\n{house}"));
    travel("roof", root.path())
}

/// Solid, polished and glowing things below a sky, with a lamp and one grid of probes. The ground is last, so that
/// [`GREENERY`] can go on with it.
const GARDEN: &str = r##"[entities.eye]
at = [8, 1.6, 9]
transform.rotation = [-14, 0, 0]
camera = {}
[entities.paving]
at = [8, 0.1, 3]
mesh.box.size = [5, 0.2, 6]
material = { color = "#596374", roughness = 0.4, wet = 0.9, polish = true }
[entities.balls]
at = [[6.4, 0.9, 4], [8, 0.9, 3.4], [9.6, 0.9, 4]]
mesh.ball.radius = 0.6
material = { color = "#df7755", metallic = 1, roughness = 0.2 }
[entities.lamp]
at = [8, 2.4, 5]
mesh.ball.radius = 0.1
material = { emission = "#ffcc88", energy = 3 }
light = { energy = 5, range = 8, shadow = true }
[entities.hall]
at = [8, 1.5, 4]
probes = { size = [9, 3, 9], spacing = 1.5 }
[entities.ground]
terrain = { kind = "flat", size = [40, 40], cell = 0.5, height = 0, rough = 0 }
"##;
const GREENERY: &str = r##"grass = {}
[entities.glass]
at = [7.2, 0.8, 5.5]
mesh.box.size = [0.8, 1.2, 0.1]
material.finish = "glass"
[entities.pool]
at = [11.5, 0.15, 5]
water = { size = [3, 4], waves = 0.02 }
water_optics = { depth = 1 }
"##;

/// The garden below a sky, for `all` with its greenery, with `more` that stays and a cell in a far corner.
fn garden(all: bool, sky: &str, more: &str, cell: &str) -> Result<(tempfile::TempDir, Host<Field>)> {
    let root = files("", "");
    let greenery = if all { GREENERY } else { "" };
    write(root.path(), "scenes/base.toml", &format!("{GARDEN}{greenery}[entities.day]\nsky = {{ {sky} }}\n{more}"));
    write(root.path(), "scenes/grid/0_0.toml", &format!("[entities.other]\nat = [80, 2, 80]\n{cell}"));
    let host = open(root.path())?;
    Ok((root, host))
}
const SKIES: [&str; 2] =
    ["mood = 'dusk', tone = 'agx', reflections = { screen = true }", "mood = 'day', style = 'naturalistic'"];

fn coming(host: &Host<Field>, sky: &str) -> Result<[bool; 2]> {
    let style = (sky == SKIES[1]).then_some(crate::Style::Naturalistic);
    let sky = crate::Sky { style, ..Default::default() };
    let coming = super::Reach::of(host.session.base(), &host.session.state.game.map, None)?.coming(&sky.styled());
    Ok([coming.rooms, coming.grids])
}

/// One set of pipelines for a scene with and without rooms, and for one and for several grids, draws the same as those
/// that know what is there. How a compiler rounds is a matter of real cards, and they do all of it. A software card, which
/// needs half a minute and gigabytes for the whole garden, draws a part of it once with what is away.
#[test]
fn what_may_come_changes_no_picture() -> Result<()> {
    at_night!();
    let software = software_world();
    let all = does_all(&software);
    if !all {
        left_out("one sample, the second sky, grass, glass and water, and the pictures with what came");
    }
    let still = format!("[entities.still]\nat = [80, 2, 80]\n{PROBES}");
    let den = "[entities.den]\nat = [8, 2, 6]\nmirror_room = { size = [10, 4, 10] }\n";
    for sky in SKIES {
        let see = |more: &str, cell: &str, may_come: [bool; 2], is_there: bool| -> Result<Vec<Pixels>> {
            let (_root, mut host) = garden(all, sky, more, cell)?;
            assert_eq!(coming(&host, sky)?, may_come);
            host.take(&shot())?;
            if is_there {
                arrive(&mut host)?;
            }
            game(&mut host, all)
        };
        let one = see("", "", [false; 2], false)?;
        if !all {
            assert!(one == see("", &format!("{PROBES}{den}"), [true; 2], false)?, "one grid and no room, {sky}");
            break;
        }
        assert!(one == see("", PROBES, [false, true], false)?, "one grid, {sky}");
        assert!(one == see("", ROOM, [true, false], false)?, "no room, {sky}");
        let two = see(&still, "", [false; 2], true)?;
        assert!(two == see("", PROBES, [false, true], true)?, "two grids, {sky}");
        let one = see(den, "", [false; 2], true)?;
        assert!(one == see("", den, [true, false], true)?, "a room came, {sky}");
        let two = see(&format!("{den}{still}"), "", [false; 2], true)?;
        assert!(two == see(den, PROBES, [false, true], true)?, "a grid came to a room, {sky}");
        assert!(two == see("", &format!("{PROBES}{den}"), [true; 2], true)?, "both came, {sky}");
    }
    Ok(())
}

/// Ordinary maps for comparison, and one with all of it.
fn load(name: &str, base: &str, cell: &str) -> Result<()> {
    at_night!();
    let software = software_world();
    let all = does_all(&software);
    if !all {
        left_out("one sample");
    }
    let root = files(base, cell);
    let mut host = open(root.path())?;
    let began = std::time::Instant::now();
    host.take(&shot())?;
    let ready = made(&mut host)?;
    eprintln!("{name}: {ready} pipelines, first picture after {:?}", began.elapsed());
    arrive(&mut host)?;
    game(&mut host, all)?;
    leave(&mut host)?;
    game(&mut host, all)?;
    assert_eq!(made(&mut host)?, ready, "{name}");
    Ok(())
}

#[test]
fn an_ordinary_day() -> Result<()> {
    load("day", "[entities.day]\nsky.mood = 'day'", "mesh.ball.radius = 0.4")
}

#[test]
fn an_ordinary_day_with_air() -> Result<()> {
    load("day with air", DAY, "mesh.ball.radius = 0.4")
}

#[test]
fn an_ordinary_day_with_a_style() -> Result<()> {
    load("style of the sky", "[entities.day]\nsky = { mood = 'day', style = 'naturalistic' }", "mesh.ball.radius = 0.4")
}

#[test]
#[ignore = "it measures"]
fn a_map_with_everything() -> Result<()> {
    let base = "[entities.day]\nsky = { mood = 'day', style = 'naturalistic', \
                cover = { size = 60, height = 90, amount = 0.6, draw = true, shade = 0.8 } }\n";
    let cell = format!(
        "{ROOM}{MIST}{PROBES}emitter.effect = 'fire'\n\
         [entities.pond]\nat = [8, 0.2, 5]\nwater = {{ size = [6, 5], mirror = true }}\n\
         [entities.dot]\nat = [0, 0]\nshape2.form.circle.radius = 1"
    );
    load("everything", base, &cell)
}

/// An edit loads what is new at once, and not when its cell comes. Nothing else does.
#[test]
fn an_edit_of_what_is_still_away() -> Result<()> {
    let software = software_world();
    let all = does_all(&software);
    if !all {
        left_out("one sample");
    }
    let root = files("", "mesh.ball.radius = 0.4");
    let late = |text: &str| write(root.path(), "prefabs/late.toml", &format!("spawned = true\n{text}"));
    let cell = |text: &str| write(root.path(), "scenes/grid/0_0.toml", &format!("{REMOTE}{text}"));
    late("mesh = 'box'");
    let mut host = open(root.path())?;
    host.take(&shot())?;
    let mut ready = made(&mut host)?;
    let mut edit = |is_new: bool| -> Result<()> {
        host.session.reload_scenes().map_err(|mut faults| faults.remove(0))?;
        host.take(&shot())?;
        assert_eq!(made(&mut host)? > ready, is_new);
        ready = made(&mut host)?;
        game(&mut host, all)?;
        assert_eq!(made(&mut host)?, ready);
        Ok(())
    };
    cell("mesh.ball.radius = 0.5");
    edit(false)?;
    cell(ROOM);
    edit(true)?;
    late(MIST);
    edit(true)?;
    late("air = { size = [4, 3, 4], density = 0.5 }");
    edit(false)?;
    let last = host.take(&shot())?;
    cell("mesh.ball.radius = 'large'");
    assert!(host.session.reload_scenes().is_err());
    assert!(host.take(&shot())? == last);
    arrive(&mut host)?;
    game(&mut host, all)?;
    assert_eq!(made(&mut host)?, ready);
    Ok(())
}

#[test]
fn what_no_file_tells_says_where_to_write_it() -> Result<()> {
    at_night!();
    let _alone = software_world();
    let root = files("", "");
    let mut host = open(root.path())?;
    host.take(&shot())?;
    let world = &mut host.session.state.game.map.world;
    let fog = world.spawn("fog");
    world.insert(fog, agentengine_world::Transform::at(Vec3::new(8., 1.3, 6.)));
    world.insert(fog, crate::Air { size: Vec3::new(4., 3., 4.), density: 0.3, ..Default::default() });
    host.session.edited();
    let fault = host.take(&shot()).unwrap_err();
    assert!(fault.cause.contains("Unloaded air"), "{fault}");
    assert!(fault.fix.contains("spawned = true"), "{fault}");
    Ok(())
}

#[test]
fn shaders_are_read_again_while_a_map_streams() -> Result<()> {
    at_night!();
    let _alone = software_world();
    let root = files("", "mesh.ball.radius = 0.4");
    let mut host = open(root.path())?;
    host.take(&shot())?;
    assert_eq!(host.reload(), []);
    // A shader of the project takes the place of that of the engine.
    shader(root.path(), "studio", "//! pass=sky\nthis is no shader");
    let faults = host.reload();
    assert!(faults.iter().any(|fault| fault.file.ends_with("studio.wgsl")), "{faults:?}");
    Ok(())
}

/// Green, and as bright as the number says.
const GREEN: &str = "//! numbers bright=1
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, at.my.bright, 0.0);
    return look;
}";

fn shader(root: &Path, name: &str, text: &str) {
    std::fs::create_dir_all(root.join("shaders")).unwrap();
    std::fs::write(root.join("shaders").join(format!("{name}.wgsl")), text).unwrap();
}

#[test]
fn a_surface_function() -> Result<()> {
    let root = files("", "mesh.ball.radius = 0.4\nmaterial.shader = 'green'");
    shader(root.path(), "green", GREEN);
    travel("function", root.path())
}

#[test]
fn a_surface_function_that_code_gives_and_an_edit_brings() -> Result<()> {
    at_night!();
    let _alone = software_world();
    let root = files("", "mesh.ball.radius = 0.4");
    shader(root.path(), "green", GREEN);
    let mut host = open(root.path())?;
    host.take(&shot())?;
    let ready = made(&mut host)?;
    let wear = |host: &mut Host<Field>, name: &str, bright| -> Result<Pixels> {
        let world = &mut host.session.state.game.map.world;
        let one = world.find("box").unwrap();
        let own = world.get_mut::<crate::Material>(one).unwrap();
        (own.shader, own.numbers) = (Some(name.into()), [("bright".to_owned(), bright)].into());
        host.take(&shot())
    };
    assert!(wear(&mut host, "green", 0.2)? != wear(&mut host, "green", 0.9)?);
    assert_eq!(made(&mut host)?, ready);
    // A function that is new needs its pipelines, and one that has changed gets them again.
    shader(root.path(), "red", &GREEN.replace("0.0, at.my.bright", "at.my.bright, 0.0"));
    assert_eq!(host.reload(), []);
    let red = wear(&mut host, "red", 0.9)?;
    assert_eq!(host.composer.stage.shaders_of(host.session.state.game.map.world.find("box").unwrap()), ["surface/red"]);
    let ready = made(&mut host)?;
    assert!(red != wear(&mut host, "green", 0.9)?);
    arrive(&mut host)?;
    host.take(&shot())?;
    assert_eq!(made(&mut host)?, ready);
    shader(root.path(), "red", GREEN);
    assert_eq!(host.reload(), []);
    assert!(wear(&mut host, "red", 0.9)? == wear(&mut host, "green", 0.9)?);
    Ok(())
}
