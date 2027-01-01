//! Two players who walk in different parts of a streamed map: each has the cells, the ground, the picture and the
//! sounds that they would have alone.
use super::*;
use agentengine_scene::Map;

/// The second one starts so many metres to the east of the first.
const FAR: f32 = 960.;
const PLACES: [f32; 2] = [0., FAR];

#[derive(Clone, Reflect)]
struct Land {
    map: Map,
    physics: Physics,
}
impl Game for Land {
    const NAME: &str = "land";
    /// Who goes where.
    type Command = (u8, Vec3);

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("land")?, physics: Physics::new() })
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, step: &mut Step<(u8, Vec3)>) {
        for (who, to) in step.commands {
            let hero = self.map.world.find(&format!("hero{who}")).unwrap();
            self.map.world.get_mut::<Transform>(hero).unwrap().position = *to;
            step.cut(hero);
        }
        step.physics(&mut self.map.world, &mut self.physics);
    }
}

/// A map in which only these players are. The land around each place looks and sounds different.
fn land(players: &[u8]) -> Result<(tempfile::TempDir, Host<Land>)> {
    let root = tempfile::tempdir()?;
    let write = |file: &str, text: &str| {
        let path = root.path().join("assets").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("maps/land.toml", "cell = 64\nnear = 20\nahead = 5\nalways = [\"base\"]\ncells = \"row/*\"");
    let mut base = "[entities.sky]\nsky.mood = \"day\"\n".to_owned();
    for who in players {
        let x = PLACES[usize::from(*who) - 1] + 30.;
        base += &format!(
            "[entities.hero{who}]\nat = [{x}, 1, 40]\nanchor = {{}}\ncharacter = {{}}\n\
             mesh.capsule = {{ radius = 0.3, height = 1.8 }}\nmaterial.color = \"#39506b\"\n\
             [entities.camera{who}]\ncamera = {{ fov = 60, player = {who} }}\n\
             rig = {{ kind = \"behind\", target = \"hero{who}\", distance = 5 }}\n"
        );
    }
    write("scenes/base.toml", &base);
    for (place, color, tone) in [(0, "#a03030", "low"), (15, "#3050c0", "high")] {
        for cell in 0..3 {
            let (name, left) = (format!("{}_0", place + cell), f64::from(place + cell) * 64.);
            let all = format!(
                "[entities.ground-{name}]\nat = [{}, -0.5, 32]\nmesh.box.size = [64, 1, 64]\n\
                 material = {{ color = \"{color}\", vary = \"tone\" }}\nsolid = {{}}\n\
                 [entities.tower-{name}]\nat = [{}, 6, 8]\nmesh.box.size = [4, 12, 4]\nmaterial.color = \"#d0b040\"\n\
                 solid = {{}}\n\
                 [entities.lamp-{name}]\nat = [{}, 3, 30]\nlight = {{ energy = 40, range = 12 }}\n\
                 sound = {{ file = \"{tone}\", repeat = true, range = 60 }}\n",
                left + 32.,
                left + 40.,
                left + 33.,
            );
            write(&format!("scenes/row/{name}.toml"), &all);
        }
    }
    std::fs::create_dir_all(root.path().join("assets/sounds"))?;
    for (name, pitch) in [("low", 220.), ("high", 880.)] {
        let wave = (0..8000).map(|i| {
            (agentengine_core::real::sin(f64::from(i) / 8000. * pitch * std::f64::consts::TAU) * 6000.) as i16
        });
        let wave = crate::sound::wav(8000, &wave.collect::<Vec<_>>());
        std::fs::write(root.path().join(format!("assets/sounds/{name}.wav")), wave)?;
    }
    let host = Host::new(Session::new(1, None, root.path().into())?);
    Ok((root, host))
}
fn steps(host: &mut Host<Land>, count: usize) {
    for _ in 0..count {
        host.step();
        assert!(host.session.broken.is_none(), "{:?}", host.session.broken);
    }
}
fn cells(host: &Host<Land>) -> Vec<String> {
    host.session.state.game.map.live().map(ToString::to_string).collect()
}
/// Each of these stands on the ground, whose top is at 0.
fn stand(host: &Host<Land>, players: &[u8]) {
    let world = &host.session.state.game.map.world;
    for who in players {
        let hero = world.find(&format!("hero{who}")).unwrap();
        let (is_on_ground, at) = (world.get::<Character>(hero).unwrap().on_ground, world.global(hero).origin);
        assert!(is_on_ground && (0.85..1.).contains(&at.y), "{who}: {is_on_ground} {at:?}");
    }
}
/// The files that somebody hears in this picture.
fn heard(host: &mut Host<Land>, shot: &Shot) -> Vec<String> {
    let all = host.inspect(shot, 50).unwrap();
    let loud = all["sounds"].as_array().into_iter().flatten().filter(|one| one.get("silent").is_none());
    loud.map(|one| one["sound"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn players_far_apart_on_a_map_have_ground_picture_and_sound_around_them() -> Result<()> {
    let (_both, mut both) = land(&[1, 2])?;
    steps(&mut both, 90);
    stand(&both, &[1, 2]);
    assert_eq!(cells(&both), ["always:base", "0_0", "15_0"]);
    let areas = areas(SIZE, 2);
    let all = both.take(&Shot::new(SIZE))?;
    keep("split_map.png", &all);
    let sounds = heard(&mut both, &Shot::new(SIZE));
    for (who, area) in (1..).zip(&areas) {
        let (_root, mut alone) = land(&[who])?;
        steps(&mut alone, 90);
        let shot = Shot::new(area.size);
        let one = alone.take(&shot)?;
        keep(&format!("split_map_{who}.png"), &one);
        assert!(one.rgba == cut(&all, *area), "the picture of player {who}");
        let own = heard(&mut alone, &shot);
        assert_eq!(own, [["low", "high"][usize::from(who) - 1]]);
        assert!(sounds.contains(&own[0]), "{sounds:?}");
    }
    Ok(())
}

#[test]
fn a_window_brings_the_cells_of_each_player_and_follows_whoever_moves() -> Result<()> {
    let areas = areas(SIZE, 2);
    let (_both, mut both) = land(&[1, 2])?;
    let (_root, mut alone) = land(&[2])?;
    for x in [None, Some(FAR + 100.), Some(100.)] {
        for host in [&mut both, &mut alone] {
            if let Some(x) = x {
                host.session.send((2, Vec3::new(x, 1., 40.)));
            }
            steps(host, 90);
        }
        stand(&both, &[1, 2]);
        let all = shown(&mut both, &Shot::new(SIZE), 40)?;
        let all = Pixels { width: SIZE[0], height: SIZE[1], rgba: all };
        keep(&format!("split_map_window_{x:?}.png"), &all);
        let one = shown(&mut alone, &Shot::new(areas[1].size), 40)?;
        let own = cut(&all, areas[1]);
        let off = one.iter().zip(&own).filter(|(a, b)| a.abs_diff(**b) > 8).count();
        assert!(off * 200 < one.len(), "{x:?}: {off} of {}", one.len());
    }
    // Nobody is in the east any more.
    assert_eq!(cells(&both), ["always:base", "0_0", "1_0"]);
    Ok(())
}
