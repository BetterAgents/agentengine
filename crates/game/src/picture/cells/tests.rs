use super::*;
use crate::alone::Stand;
use crate::host::Host;
use crate::picture::{Part, Shot};
use crate::session::Session;
use crate::view::Sight;
use crate::{Game, Start, Step};
use agentengine_canvas::Draw;
use agentengine_core::Result;
use agentengine_reflect::Reflect;
use agentengine_world::Transform;
use std::fs;

#[derive(Clone, Reflect)]
struct Travel {
    map: Map,
}

impl Game for Travel {
    const NAME: &str = "travel";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")? })
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, _: &mut Step<()>) {}
}

fn field() -> Result<(tempfile::TempDir, Host<Travel>)> {
    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets");
    fs::create_dir_all(assets.join("maps"))?;
    fs::create_dir_all(assets.join("scenes/row"))?;
    fs::write(
        assets.join("maps/field.toml"),
        r#"
cell = 100
near = 1
ahead = 1
always = ["base"]
cells = "row/*"
budget.entities = 1
[places.room]
scene = "inside"
doors = ["gate", "hatch"]
"#,
    )?;
    fs::write(
        assets.join("scenes/base.toml"),
        "[entities.runner]\nat = [-180, 0, 75]\nanchor = {}\n[entities.gate]\nat = [30, 0, 80]",
    )?;
    fs::write(assets.join("scenes/inside.toml"), "[entities.table]\nat = [30, 0, 80]")?;
    fs::write(assets.join("scenes/row/-2_0.toml"), "[entities.box]\nat = [-150, 0, 20]\nmesh = 'box'")?;
    fs::write(assets.join("scenes/row/1_-1.toml"), "[entities.hatch]\nat = [180, 0, -60]")?;
    for cell in ["0_0", "1_0", "0_1", "1_1"] {
        fs::write(assets.join(format!("scenes/row/{cell}.toml")), "")?;
    }
    let host = Host::new(Session::new(1, None, root.path().into())?);
    Ok((root, host))
}

#[test]
fn an_unloaded_grid_fits_from_above_even_without_a_camera() -> Result {
    let (_root, mut host) = field()?;
    let before = host.session.hash();
    for size in [[960, 540], [240, 480]] {
        let sight = Sight::parse(&"map".into(), host.session.world())?;
        let shot = Shot { sight, ..Shot::new(size) };
        let picture = host.compose(&shot)?;
        let eye = picture.eye.unwrap();
        assert_eq!(eye.ahead(), Vec3::DOWN);
        let pixels = Vec2::new(size[0] as f32, size[1] as f32);
        let a = eye.project(Vec3::new(-200., 0., -100.), pixels).unwrap();
        let b = eye.project(Vec3::new(200., 0., 200.), pixels).unwrap();
        assert!(a.x > 0. && a.y > 0. && b.x < pixels.x && b.y < pixels.y);
        assert!(b.x > a.x && b.y > a.y);
        assert!((b - a).x / pixels.x > 0.7 || (b - a).y / pixels.y > 0.7);
        let explicit = host.compose(&Shot { overlays: vec!["cells3".into()], ..shot })?;
        assert_eq!(picture.canvas, explicit.canvas);
        let names = &picture.canvas.strings;
        for name in ["-2_0", "1_-1", "1_1", "runner", "gate / room"] {
            assert!(names.contains(name), "{name} missing at {size:?} from {names}");
        }
        assert!(!names.contains("-1_0"), "a hole became a cell");
        if size[0] == 960 {
            assert!(names.contains("hatch / room"), "missing the reserved entrance in {names}");
        }
    }
    let map = &host.session.state.game.map;
    assert_eq!(map.live().count(), 1);
    assert!(map.pending().next().is_none() && map.world.find("hatch").is_none());
    let sight = Sight::Free { eye: Vec3::new(140., 3., 50.), target: Vec3::new(140., 3., 40.), fov: 55. };
    let shot = Shot { sight, overlays: vec!["cells3".into()], ..Shot::new([640, 360]) };
    assert!(host.compose(&shot)?.canvas.strings.contains("eye  1_0"));
    assert_eq!(host.session.hash(), before);
    let world = &mut host.session.state.game.map.world;
    for (name, x) in [("gate", -700.), ("runner", 800.)] {
        let id = world.find(name).unwrap();
        world.get_mut::<Transform>(id).unwrap().position.x = x;
    }
    let outside = host.compose(&Shot { sight: Sight::Map, ..Shot::new([960, 540]) })?.canvas.strings;
    assert!(outside.contains("gate / room") && outside.contains("runner"), "{outside}");
    Ok(())
}

#[test]
fn a_small_cell_across_a_large_gap_is_visible_and_labels_do_not_overlap() -> Result {
    let files = [("maps/wide.toml".to_owned(), "cell = 100\nnear = 0\nahead = 2\ncells = 'row/*'")];
    let cluster = (-10..10).flat_map(|x| (-6..6).map(move |z| (x, z)));
    let rows = cluster.chain([(-80, -80), (79, 79)]).map(|(x, z)| (format!("scenes/row/{x}_{z}.toml"), ""));
    let mut types = agentengine_world::Types::new();
    agentengine_scene::types(&mut types);
    let mut map = agentengine_scene::Scenes::from_texts(files.into_iter().chain(rows)).map(&types, "wide")?;
    map.hold(Cell::Grid(0, 0))?;
    let mut composer = crate::picture::Composer::new(crate::library::Library::new(Default::default()));
    let mut canvas = Canvas::default();
    let pixels = Vec2::new(640., 360.);
    let eye = above(&map, pixels.x() / pixels.y());
    draw(&map, &eye, &mut canvas, composer.fonts()?, pixels, Rect2::new(Vec2::ZERO, pixels), 0.6, true);
    for label in ["-80_-80", "79_79", "0_0  in t2  held 1"] {
        assert!(canvas.strings.contains(label), "{label} missing from {}", canvas.strings);
    }
    let mut placed = Vec::new();
    for command in &canvas.commands {
        if let Draw::Style { rect, .. } = command {
            assert!(placed.iter().all(|&other| !rect.intersects(other)));
            placed.push(*rect);
        }
    }
    assert!(placed.len() >= 3 && placed.len() < 20);
    assert_eq!(map.live().count(), 0);
    Ok(())
}

#[test]
fn a_departure_and_a_promised_return_can_both_be_visible() -> Result {
    let (_root, mut host) = field()?;
    let shot = Shot { sight: Sight::Map, ..Shot::new([1280, 720]) };
    let check = |host: &mut Host<Travel>, text: &str, ink: Color| -> Result {
        let before = host.session.hash();
        let canvas = host.compose(&shot)?.canvas;
        assert!(
            canvas.commands.iter().any(|c| matches!(c, Draw::Text { text: range, color, .. }
            if *color == ink && &canvas.strings[range.clone()] == text)),
            "{}",
            canvas.strings
        );
        assert_eq!(host.session.hash(), before);
        Ok(())
    };
    host.session.step();
    host.session.step();
    check(&mut host, "-2_0  in t3", ARRIVING)?;
    host.session.step();
    check(&mut host, "-2_0", LIVE)?;
    let world = &mut host.session.state.game.map.world;
    let runner = world.find("runner").unwrap();
    world.get_mut::<Transform>(runner).unwrap().position.x = 150.;
    host.session.step();
    let map = &mut host.session.state.game.map;
    let cell = Cell::Grid(-2, 0);
    let due = map.hold(cell.clone())?;
    assert_eq!(map.hold(cell)?, due);
    // The new square gets the only slot at tick five. The old square
    // finishes leaving at six and needs two more slots to return.
    assert_eq!(due.0, 8);
    check(&mut host, "1_0  in t5", ARRIVING)?;
    check(&mut host, "-2_0  out t6  in t8  held 2", LEAVING)?;
    if let Ok(folder) = std::env::var("LOOK") {
        host.take(&shot)?.write_png(std::path::Path::new(&folder).join("map-changing.png"))?;
    }
    Ok(())
}

#[test]
fn an_overlay_keeps_the_eye_and_a_map_picture_is_repeatable() -> Result {
    let (_root, mut host) = field()?;
    let view = Shot { sight: Sight::Map, ..Shot::new([640, 360]) };
    let before = host.session.hash();
    let first = host.take(&view)?;
    assert_eq!(host.session.hash(), before);
    let world = &mut host.session.state.game.map.world;
    let eye = world.spawn("eye");
    world.with(eye, Camera::default()).with(eye, Transform::at(Vec3::new(0., 200., 400.)).look_at(Vec3::ZERO));
    let before = host.session.hash();
    let ordinary = Shot::new(view.size);
    let marked = Shot { overlays: vec!["cells3".into()], ..ordinary.clone() };
    let with_cells = host.compose(&marked)?;
    assert_eq!(host.compose(&ordinary)?.eye, with_cells.eye);
    assert!(with_cells.canvas.strings.contains("0_0"), "a door hid the address of its cell");
    let plain = host.take(&ordinary)?;
    let overlay = host.take(&marked)?;
    assert!(plain.mismatches(&overlay)? > 1000);
    let part = Part { corner: [200, 160], size: [320, 180], zoom: 2. };
    let crop = Shot { part: Some(part), ..view.clone() };
    let names = host.compose(&crop)?.canvas.strings;
    assert!(names.contains("-2_0") && !names.contains("1_1"), "{names}");
    let enlarged = host.take(&crop)?;
    assert_eq!([enlarged.width, enlarged.height], part.size);
    let again = host.take(&view)?;
    assert_eq!(first.mismatches(&again)?, 0);
    assert_eq!(plain.mismatches(&host.take(&ordinary)?)?, 0);
    assert_eq!(host.session.hash(), before);
    if let Ok(folder) = std::env::var("LOOK") {
        let root = std::path::Path::new(&folder);
        first.write_png(root.join("map.png"))?;
        overlay.write_png(root.join("cells3.png"))?;
        enlarged.write_png(root.join("map-part.png"))?;
    }
    Ok(())
}

#[test]
fn only_the_map_requests_need_a_map() -> Result {
    let root = tempfile::tempdir()?;
    let mut host = Host::new(Session::<Stand>::new(1, None, root.path().into())?);
    let ordinary = Shot::new([320, 180]);
    let map = Shot { sight: Sight::Map, ..ordinary.clone() };
    let overlay = Shot { overlays: vec!["cells3".into()], ..ordinary.clone() };
    for shot in [map, overlay] {
        let fault = host.compose(&shot).err().unwrap();
        assert!(fault.cause.contains("map") && fault.fix.contains("Game::map"), "{fault}");
    }
    assert!(host.compose(&ordinary)?.eye.is_none());
    Ok(())
}
