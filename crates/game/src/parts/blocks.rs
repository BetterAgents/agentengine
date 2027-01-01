//! Ground of blocks in a whole game: seen, touched, dug, saved and walked through.
use super::*;
use crate::{Block, Blocks};
use agentengine_nav::Walker;

#[derive(Clone, Reflect)]
struct Cave {
    world: World,
    physics: Physics,
    navigation: Navigation,
    /// Dig a block here in every tick.
    digs: u32,
}
impl Game for Cave {
    const NAME: &str = "cave";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let world = start.load("main")?;
        Ok(Self { world, physics: Physics::new(), navigation: Navigation::default(), digs: 0 })
    }
    fn step(&mut self, step: &mut Step<()>) {
        if self.digs > 0 {
            self.digs += 1;
            let from = Vec3::new((self.digs * 7 % 23) as f32 - 11.3, 30., (self.digs * 11 % 21) as f32 - 10.3);
            let hit = self.physics.ray(from, Vec3::DOWN, 60., &Filter::all().still());
            if let Some(block) = hit.and_then(|hit| Block::hit(&self.world, &hit)) {
                block.dig(&mut self.world);
            }
        }
        step.navigate(&mut self.world, &mut self.navigation, &mut self.physics);
        step.physics(&mut self.world, &mut self.physics);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

const CAVE: &str = r##"
[entities.sky]
sky = { mood = "day" }
[entities.eye]
at = [0, 14, 30]
transform.rotation = [-25, 0, 0]
camera = {}
[entities.ground]
solid = {}
blocks.kinds.grass = { color = "#5f9a4a" }
blocks.kinds.earth = { color = "#7a5a3a" }
blocks.sides.grass = { color = "#7a5a3a" }
blocks.cells = [
    { at = [-24, -12, -24], size = [48, 9, 48], kind = "stone" },
    { at = [-24, -3, -24], size = [48, 2, 48], kind = "earth" },
    { at = [-24, -1, -24], size = [48, 1, 48], kind = "grass" },
    { at = [-6, 0, -8], size = [12, 6, 3], kind = "stone" },
]
[entities.ball]
at = [12.5, 3, 4.5]
mesh.ball.radius = 0.5
solid = {}
body = {}
"##;

fn cave(more: &str) -> (tempfile::TempDir, Host<Cave>) {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "scenes/main.toml", format!("{CAVE}{more}"));
    write(folder.path(), "materials/stone.toml", "color = \"#8a9098\"\n");
    let host = open(&folder, None);
    (folder, host)
}
fn open(folder: &tempfile::TempDir, save: Option<&[u8]>) -> Host<Cave> {
    let mut session = Session::<Cave>::new(1, None, folder.path().into()).unwrap();
    session.loud = true;
    save.into_iter().for_each(|save| session.load(save).unwrap());
    Host::new(session)
}
fn run(host: &mut Host<Cave>, ticks: u32) {
    (0..ticks).for_each(|_| host.session.step());
}
fn told(host: &Host<Cave>) -> Vec<String> {
    let log = host.session.log(Tick(0)).into_iter();
    log.filter(|(_, event)| event["level"] != "info").map(|(_, event)| event.to_string()).collect()
}
fn game_of(host: &mut Host<Cave>) -> &mut Cave {
    &mut host.session.state.game
}
fn blocks(host: &mut Host<Cave>) -> &mut Blocks {
    let world = &mut game_of(host).world;
    world.get_mut(world.find("ground").unwrap()).unwrap()
}
/// How high the ground is here.
fn height(host: &Host<Cave>, x: f32, z: f32) -> f64 {
    let hit = host.session.state.game.physics.ray(Vec3::new(x, 50., z), Vec3::DOWN, 100., &Filter::default());
    hit.map_or(f64::NAN, |hit| (hit.point.y() * 1000.).round() / 1000.)
}

#[test]
fn a_hole_can_be_seen_and_touched_in_the_same_tick() {
    let (_folder, mut host) = cave("");
    run(&mut host, 1);
    assert_eq!((height(&host, 0.5, 0.5), height(&host, 0.5, -6.5)), (0., 6.));
    keep(&host.take(&with(&[])).unwrap(), "cave");
    blocks(&mut host).clear_box([-3, -6, 2], [7, 6, 5]);
    run(&mut host, 1);
    assert_eq!((height(&host, 0.5, 4.5), height(&host, 4.5, 4.5)), (-6., 0.));
    let changed = host.take(&with(&[])).unwrap();
    keep(&changed, "cave-dug");
    let (_other, mut fresh) = cave("");
    blocks(&mut fresh).clear_box([-3, -6, 2], [7, 6, 5]);
    run(&mut fresh, 2);
    assert_eq!(differ(&changed, &fresh.take(&with(&[])).unwrap()), 0, "a picture shows the state alone");
    assert_eq!(told(&host), Vec::<String>::new());

    // Hundreds of changes leave nothing behind.
    game_of(&mut host).digs = 1;
    for tick in 0..300 {
        run(&mut host, 1);
        if tick % 10 == 0 {
            host.take(&with(&[])).unwrap();
        }
    }
    let stage = &host.composer.stage;
    let (kept, drawn) = (stage.shapes(), stage.copies().len());
    assert!(kept <= 2 * drawn, "{kept} meshes are kept for {drawn}");
    let models = host.session.state.game.physics.model_names().count();
    assert!(models <= blocks(&mut host).places().len(), "{models} models");
    assert_eq!(told(&host), Vec::<String>::new());
}

#[test]
fn only_what_lies_on_the_changed_chunk_wakes() {
    let (_folder, mut host) =
        cave("[entities.far]\nat = [-20, 3, -20]\nmesh.ball.radius = 0.5\nsolid = {}\nbody = {}\n");
    run(&mut host, 300);
    let asleep = |host: &mut Host<Cave>| {
        let game = game_of(host);
        ["ball", "far"].map(|name| game.physics.is_asleep(game.world.find(name).unwrap()))
    };
    assert_eq!(asleep(&mut host), [true, true]);
    blocks(&mut host).clear([12, -1, 4]);
    run(&mut host, 1);
    assert_eq!(asleep(&mut host), [false, true]);
    run(&mut host, 100);
    let world = &host.session.state.game.world;
    assert!(world.global(world.find("ball").unwrap()).origin.y() < 0.2, "it fell into the hole");
}

#[test]
fn a_hit_knows_its_block_wherever_the_ground_stands() {
    let (_folder, mut host) = cave("");
    let small = "small";
    {
        let world = &mut game_of(&mut host).world;
        let one = world.spawn(small);
        let mut own = Blocks { size: 0.25, ..Blocks::default() };
        own.fill([0, 0, 0], [20, 20, 20], "stone");
        own.clear_ball(Vec3::new(20., 20., 20.), 9.);
        world.insert(one, own);
        world.insert(one, crate::Solid {});
        let turned = Transform::at(Vec3::new(-20., 20., 3.)).turned(Vec3::new(0.3, 1., 0.2), 0.8);
        world.insert(one, turned.scaled(Vec3::splat(2.)));
    }
    run(&mut host, 1);
    let game = game_of(&mut host);
    let one = game.world.find(small).unwrap();
    let middle = game.world.global(one) * Vec3::splat(2.5);
    let (mut count, mut seed) = (0, 5u32);
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1 << 24) as f32 - 0.5
    };
    for _ in 0..500 {
        let from = middle + Vec3::new(next(), next(), next()).normalized() * 12.;
        let to = middle + Vec3::new(next(), next(), next()) * 5.;
        let Some(hit) = game.physics.ray(from, to - from, 30., &Filter::all()) else { continue };
        if hit.entity != one {
            continue;
        }
        let block = Block::hit(&game.world, &hit).unwrap_or_else(|| panic!("no block at {hit:?}"));
        let own = game.world.get::<Blocks>(one).unwrap();
        assert!(own.get(block.cell).is_some() && own.get(block.beside()).is_none(), "{block:?} {hit:?}");
        let (at, side) = block.place(&game.world, block.cell).unwrap();
        assert!((side - 0.5).abs() < 1e-5 && (at - hit.point).length() < 0.5 * 0.5 * 3f64.sqrt() + 1e-3);
        count += 1;
    }
    assert!(count > 200, "{count}");
    // What a hand does.
    let hit = game.physics.ray(Vec3::new(2.5, 9., 2.5), Vec3::DOWN, 20., &Filter::all()).unwrap();
    let block = Block::hit(&game.world, &hit).unwrap();
    assert_eq!((block.cell, block.side, block.kind(&game.world)), ([2, -1, 2], [0, 1, 0], Some("grass")));
    assert!(block.build(&mut game.world, "earth") && !block.build(&mut game.world, "earth"));
    assert_eq!(block.dig(&mut game.world).as_deref(), Some("grass"));
    assert_eq!((block.dig(&mut game.world), block.kind(&game.world)), (None, None));
    let gone = Blocks::blast(&mut game.world, Vec3::new(0., 3., -6.5), 1.9);
    assert!(gone.len() > 20 && gone.iter().all(|(at, kind)| kind == "stone" && at.y() > 1.), "{gone:?}");
    let before = game.world.version::<Blocks>();
    assert!(Blocks::blast(&mut game.world, Vec3::new(0., 90., 0.), 3.).is_empty());
    assert_eq!(game.world.version::<Blocks>(), before, "nothing is made again");
}

#[test]
fn a_saved_game_and_a_replay_go_on_in_the_same_way() {
    let (folder, mut host) = cave("");
    game_of(&mut host).digs = 1;
    run(&mut host, 40);
    let save = host.session.save();
    let mut other = open(&folder, Some(&save));
    assert_eq!(other.session.save(), save);
    assert_eq!(told(&other), Vec::<String>::new());
    let mut kept = host.session.saved().unwrap();
    for _ in 0..4 {
        run(&mut host, 20);
        run(&mut other, 20);
        (0..20).for_each(|_| kept.step());
        assert_eq!(other.session.hash(), host.session.hash());
        assert_eq!(kept.hash(), host.session.hash());
    }
    let (one, two) = (host.take(&with(&[])).unwrap(), other.take(&with(&[])).unwrap());
    assert_eq!(differ(&one, &two), 0);
}

#[test]
fn a_save_from_before_a_kind_was_given_up_loads_and_shows_it_pink() {
    let (folder, mut host) = cave("");
    run(&mut host, 2);
    let save = host.session.save();
    std::fs::remove_file(folder.path().join("assets/materials/stone.toml")).unwrap();
    write(folder.path(), "materials/stones.toml", "color = \"#8a9098\"\n");
    let mut other = open(&folder, Some(&save));
    run(&mut other, 3);
    other.take(&with(&[])).unwrap();
    blocks(&mut other).clear([0, 5, -7]);
    run(&mut other, 30);
    keep(&other.take(&with(&[])).unwrap(), "cave-pink");
    let notes = told(&other);
    assert!(notes.len() == 1 && notes[0].contains("blocks `stone`") && notes[0].contains("`stones`"), "{notes:?}");
    assert_eq!(height(&other, 0.5, -7.5), 6., "it is as solid as before");
    assert_eq!(blocks(&mut other).get([0, 4, -7]), Some("stone"));
}

#[test]
fn a_slip_in_a_scene_is_told_also_if_it_lies_deep() {
    let slip = "[entities.more]\nblocks.cells = [{ at = [0, 40, 0], size = [3, 3, 3], kind = \"stone\" }, \
                { at = [1, 41, 1], kind = \"stoen\" }]\n";
    let (_folder, host) = cave(slip);
    let state = &host.session.state;
    let faults = crate::materials::problems(&state.game.world, &state.base.library);
    assert!(faults.len() == 1 && faults[0].cause.contains("`more`/blocks/kinds"), "{faults:?}");
    assert!(faults[0].cause.contains("`stoen`") && faults[0].fix.contains("`stone`"), "{faults:?}");
}

#[test]
fn somebody_walks_through_a_tunnel_that_was_just_dug() {
    let walker = "[entities.one]\nat = [0, 0.9, 6]\ncharacter = {}\ncollider.shape.capsule = { radius = 0.3, height = 1.8 }\n\
                  walker = { goal.point = [0, 0, -14], speed = 4 }\n";
    // A wall from one end to the other.
    let wall =
        "[entities.wall]\nsolid = {}\nblocks.cells = [{ at = [-24, 0, -8], size = [48, 6, 3], kind = \"stone\" }]\n";
    let (_folder, mut host) = cave(&format!("{walker}{wall}"));
    let z = |host: &mut Host<Cave>| {
        let world = &game_of(host).world;
        world.global(world.find("one").unwrap()).origin.z()
    };
    run(&mut host, 240);
    assert!(z(&mut host) > -5.5, "the wall is in the way");
    let before = told(&host);
    for name in ["ground", "wall"] {
        let world = &mut game_of(&mut host).world;
        let one = world.find(name).unwrap();
        world.get_mut::<Blocks>(one).unwrap().clear_box([-1, 0, -8], [3, 3, 3]);
    }
    let world = &mut game_of(&mut host).world;
    let one = world.find("one").unwrap();
    world.get_mut::<Walker>(one).unwrap().go(Vec3::new(0., 0., -14.));
    run(&mut host, 420);
    assert!(z(&mut host) < -12., "it stands at {}", z(&mut host));
    assert_eq!(told(&host), before);
}

/// Every kind has a look of its own in the scene. `apart` gives each another tile, which nobody sees without a texture.
fn painted(apart: bool, sky: &str) -> (tempfile::TempDir, Host<Cave>) {
    let mut scene = CAVE.replace("mood = \"day\"", &format!("mood = \"day\"{sky}"));
    for (number, line) in [
        "blocks.kinds.grass = { color = \"#5f9a4a\" }",
        "blocks.kinds.earth = { color = \"#7a5a3a\" }",
        "blocks.sides.grass = { color = \"#7a5a3a\" }",
    ]
    .into_iter()
    .enumerate()
    {
        let tile = if apart { 1.1 + number as f32 / 10. } else { 1. };
        scene = scene.replace(line, &line.replace(" }", &format!(", tile = {tile} }}")));
    }
    let folder = tempfile::tempdir().unwrap();
    let stone = "blocks.kinds.stone = { color = \"#8a9098\" }\nblocks.cells = [";
    write(folder.path(), "scenes/main.toml", scene.replace("blocks.cells = [", stone));
    let host = open(&folder, None);
    (folder, host)
}

#[test]
fn kinds_that_only_have_other_colors_are_drawn_at_once_and_look_the_same() {
    for sky in ["", ", weathering = true"] {
        let [one, all] = [false, true].map(|apart| {
            let (_folder, mut host) = painted(apart, sky);
            run(&mut host, 2);
            blocks(&mut host).clear_box([-3, -6, 2], [7, 6, 5]);
            run(&mut host, 1);
            let picture = host.take(&with(&[])).unwrap();
            assert_eq!(told(&host), Vec::<String>::new());
            let copies = host.composer.stage.copies();
            (picture, copies.iter().filter(|(form, _)| form == "Made").count())
        });
        keep(&one.0, &format!("cave-at-once{}", sky.len()));
        keep(&all.0, &format!("cave-apart{}", sky.len()));
        let chunks = 4 * 4;
        assert!(one.1 <= chunks * 2 && all.1 > one.1, "{} parts, and {} apart", one.1, all.1);
        assert_eq!(differ(&one.0, &all.0), 0, "{sky}");
    }
}

#[test]
fn a_color_that_changes_is_seen_in_the_ground_that_was_made_before() {
    let (_folder, mut host) = painted(false, "");
    run(&mut host, 2);
    host.take(&with(&[])).unwrap();
    let red = crate::Material::color(Color::rgb(0.9, 0.1, 0.1));
    blocks(&mut host).kinds.insert("grass".into(), red.clone());
    run(&mut host, 1);
    let changed = host.take(&with(&[])).unwrap();
    let (_other, mut fresh) = painted(false, "");
    blocks(&mut fresh).kinds.insert("grass".into(), red);
    run(&mut fresh, 3);
    assert_eq!(differ(&changed, &fresh.take(&with(&[])).unwrap()), 0);
}

#[test]
fn the_ways_follow_a_large_change_within_two_looks() {
    let (folder, mut host) = cave("");
    run(&mut host, 16);
    let before = game_of(&mut host).navigation.mesh.version();
    // All chunks of the surface at once, in the middle between two looks.
    run(&mut host, 4);
    blocks(&mut host).clear_box([-24, -1, -24], [48, 1, 48]);
    run(&mut host, 12);
    let version = game_of(&mut host).navigation.mesh.version();
    assert!(version > before, "some have come");
    let save = host.session.save();
    let mut other = open(&folder, Some(&save));
    run(&mut host, 18);
    run(&mut other, 18);
    assert_eq!(other.session.hash(), host.session.hash());
    let (_other, mut fresh) = cave("");
    blocks(&mut fresh).clear_box([-24, -1, -24], [48, 1, 48]);
    run(&mut fresh, 1);
    let (now, all) = (&game_of(&mut host).navigation.mesh, &game_of(&mut fresh).navigation.mesh);
    assert!(now.version() > version + 1, "not all came at once");
    // A ball that rests is ground too, and it has just come to the other one.
    let ground = |mesh: &agentengine_nav::NavMesh| {
        let pieces = mesh.pieces().iter().filter(|(name, _)| *name != "ball");
        pieces.map(|(name, piece)| (name.clone(), piece.clone())).collect::<Vec<_>>()
    };
    assert!(ground(now) == ground(all));
}

/// Two cells of a map, each with a hill of blocks.
#[derive(Clone, Reflect)]
struct Hills {
    physics: Physics,
    navigation: Navigation,
    map: agentengine_scene::Map,
}
impl Game for Hills {
    const NAME: &str = "hills";
    type Command = ();
    fn settings(settings: &mut crate::Settings) {
        settings.map_navigation = Some(Default::default());
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("hills")?, physics: Physics::new(), navigation: Navigation::default() })
    }
    fn map(&self) -> Option<&agentengine_scene::Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut agentengine_scene::Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, step: &mut Step<()>) {
        step.navigate(&mut self.map.world, &mut self.navigation, &mut self.physics);
        step.physics(&mut self.map.world, &mut self.physics);
    }
}

#[test]
fn blocks_in_the_cells_of_a_map_come_with_their_ways_and_are_saved_as_they_were_dug() {
    let folder = tempfile::tempdir().unwrap();
    let here = folder.path();
    write(here, "maps/hills.toml", "cell = 32\nnear = 20\nahead = 2\nalways = ['base']\ncells = 'row/*'");
    write(here, "scenes/base.toml", "[entities.eye]\nat = [16, 12, 16]\ncamera = {}\nanchor = {}");
    for x in 0..2 {
        let blocks = "solid = {}\nblocks.kinds.stone = { color = \"#808890\" }\n\
                      blocks.cells = [{ at = [-15, 0, -15], size = [30, 3, 30], kind = \"stone\" }]";
        write(
            here,
            &format!("scenes/row/{x}_0.toml"),
            format!("[entities.h{x}]\nat = [{}, 0, 16]\n{blocks}", x * 32 + 16),
        );
    }
    let new = || {
        let mut session = Session::<Hills>::new(1, None, here.into()).unwrap();
        session.loud = true;
        session
    };
    let height = |session: &Session<Hills>, x: f32| {
        let hit = session.state.game.physics.ray(Vec3::new(x, 90., 16.5), Vec3::DOWN, 100., &Filter::default());
        hit.map(|hit| hit.point.y())
    };
    let way = |session: &Session<Hills>| {
        let near = session.state.game.navigation.mesh.nearest(Vec3::new(20.5, 1., 16.5));
        near.map(|at| (at.y() * 10.).round() / 10.)
    };
    let mut session = new();
    (0..12).for_each(|_| session.step());
    assert_eq!((height(&session, 20.5), way(&session)), (Some(3.), Some(3.)));
    // The ways came with the cell, and nobody has found anything else than what was prepared.
    let pieces = session.state.game.navigation.mesh.pieces().len();
    (0..30).for_each(|_| session.step());
    assert_eq!(session.state.game.navigation.mesh.pieces().len(), pieces);
    let world = &mut session.state.game.map.world;
    let hill = world.find("h0").unwrap();
    world.get_mut::<Blocks>(hill).unwrap().clear_box([1, 1, -4], [8, 2, 8]);
    (0..31).for_each(|_| session.step());
    assert_eq!((height(&session, 20.5), way(&session)), (Some(1.), Some(1.)));
    let save = session.save();
    let mut other = new();
    other.load(&save).unwrap();
    assert_eq!(other.save(), save);
    (0..20).for_each(|_| other.step());
    (0..20).for_each(|_| session.step());
    assert_eq!(other.hash(), session.hash());
    assert_eq!((height(&other, 20.5), way(&other)), (Some(1.), Some(1.)));
}

/// A hole that is filled and dug again between two looks.
#[test]
fn the_ways_follow_a_block_that_changes_again_while_it_waits() {
    for lasts in [1, 2, 5] {
        let (_folder, mut host) = cave("");
        run(&mut host, 31);
        for phase in 0..8 {
            blocks(&mut host).clear_box([2, -1, 2], [3, 1, 3]);
            run(&mut host, 1);
            blocks(&mut host).fill([3, -1, 3], [1, 1, 1], "earth");
            run(&mut host, lasts);
            blocks(&mut host).clear([3, -1, 3]);
            run(&mut host, 35);
            let game = game_of(&mut host);
            let mut fresh = Navigation::default();
            fresh.look(&game.world, &game.physics, 0);
            let (now, all) = (game.navigation.mesh.pieces(), fresh.mesh.pieces());
            // A ball that rests is ground too, and no tile.
            let same = all.iter().filter(|(name, _)| *name != "ball").all(|(name, piece)| now.get(name) == Some(piece));
            assert!(same, "{lasts} {phase}");
            blocks(&mut host).fill([2, -1, 2], [3, 1, 3], "grass");
            run(&mut host, 18);
        }
    }
}

#[test]
fn a_blast_is_round_also_in_ground_that_is_stretched() {
    let middle = Vec3::new(0., 100., 0.);
    let scales = [(1., 1., 1.), (1., 3., 1.), (3., 1., 1.), (-1., 1., 0.5), (1., 1., 0.)];
    for scale in scales.map(|(x, y, z)| Vec3::new(x, y, z)) {
        let mut world = World::new();
        let one = world.spawn("uneven");
        let mut own = Blocks { size: 0.5, ..Blocks::default() };
        own.fill([-20; 3], [40; 3], "stone");
        world.insert(one, own);
        world.insert(one, Transform::at(middle).turned(Vec3::new(0.3, 1., 0.2), 0.8).scaled(scale));
        let place = world.global(one);
        let all = world.get::<Blocks>(one).unwrap().clone();
        let inside = |cell: &[i32; 3]| (place * all.middle(*cell) - middle).length() <= 2.5;
        let cells = (0..40 * 40 * 40).map(|i| [i % 40 - 20, i / 40 % 40 - 20, i / 1600 - 20]);
        let want = cells.filter(inside).count();
        let gone = Blocks::blast(&mut world, middle, 2.5);
        // What is flat has no cells to go back to.
        assert!(
            (gone.len() == want || scale.z == 0.) && gone.iter().all(|(at, _)| (*at - middle).length() <= 2.5001),
            "{scale:?}"
        );
        let block = Block { entity: one, cell: [0; 3], side: [0, 1, 0] };
        let least = scale.x.abs().min(scale.y.abs()).min(scale.z.abs()) * 0.5;
        assert!((block.place(&world, [0; 3]).unwrap().1 - least).abs() < 1e-5);
    }
}

#[test]
fn a_hit_at_the_foot_of_a_wall_is_the_block_that_can_be_seen() {
    let mut world = World::new();
    let one = world.spawn("ground");
    let mut own = Blocks::default();
    own.fill([0, 0, 0], [10, 1, 10], "stone");
    own.fill([5, 1, 0], [1, 4, 10], "stone");
    world.insert(one, own);
    for x in [4.999, 5., 5.001] {
        let block = Block::at(&world, one, Vec3::new(x, 1., 3.5), Vec3::UP).unwrap();
        assert_eq!(block.cell, [4, 0, 3]);
    }
    // Two walls with their edges to each other: all is hidden, and it is still a block.
    assert!(Block::at(&world, one, Vec3::new(5.5, 1., 3.5), Vec3::UP).is_some());
}

#[test]
fn a_slip_in_the_sides_is_told() {
    let more = "[entities.more]\nblocks.kinds.grass = { color = \"#ffffff\" }\nblocks.sides.gras = { color = \"#ffffff\" }\n\
                blocks.sides.stone = { color = \"#ffffff\" }\nblocks.cells = [{ at = [0, 40, 0], kind = \"grass\" }]\n";
    let (_folder, host) = cave(more);
    let state = &host.session.state;
    let faults = crate::materials::problems(&state.game.world, &state.base.library);
    assert!(faults.len() == 1 && faults[0].cause.contains("`more`/blocks/sides names `gras`"), "{faults:?}");
    assert!(faults[0].fix.contains("`grass`"), "{faults:?}");
}

/// A corner of a mesh holds a color only up to 1.
#[test]
fn a_kind_that_is_brighter_than_white_stays_so() {
    let [one, apart] = [1., 1.1].map(|tile| {
        let (_folder, mut host) = painted(false, "");
        let bright = crate::Material { tile, ..crate::Material::color(Color::rgb(3., 0.2, 0.2)) };
        blocks(&mut host).kinds.insert("grass".into(), bright);
        run(&mut host, 2);
        host.take(&with(&[])).unwrap()
    });
    assert_eq!(differ(&one, &apart), 0);
}

mod own {
    use super::*;
    use agentengine_world::{MeshBuilder, MeshSource};

    /// Of a game that has had it since before the engine had one with this name.
    #[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
    #[reflect(default)]
    pub struct Blocks {
        pub wide: f32,
    }
    impl MeshSource for Blocks {
        fn mesh(&self, mesh: &mut MeshBuilder) {
            mesh.cuboid(Vec3::ZERO, Vec3::splat(self.wide));
        }
    }
    #[derive(Clone, Reflect)]
    pub struct Old {
        pub world: World,
        pub physics: Physics,
    }
    impl Game for Old {
        const NAME: &str = "old";
        type Command = ();
        fn types(types: &mut agentengine_world::Types) {
            types.add_mesh::<Blocks>();
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { world: start.load("main")?, physics: Physics::new() })
        }
        fn step(&mut self, step: &mut Step<()>) {
            step.physics(&mut self.world, &mut self.physics);
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
    }
}

#[test]
fn a_game_with_blocks_of_its_own_keeps_them() {
    let folder = tempfile::tempdir().unwrap();
    let scene = "[entities.floor]\nmesh.box.size = [20, 1, 20]\nsolid = {}\n\
                 [entities.crate]\nat = [0, 3, 0]\nblocks.wide = 1\nsolid = {}\nbody = {}\n";
    write(folder.path(), "scenes/main.toml", scene);
    let mut session = Session::<own::Old>::new(1, None, folder.path().into()).unwrap();
    session.loud = true;
    (0..200).for_each(|_| session.step());
    let world = &session.state.game.world;
    let height = world.global(world.find("crate").unwrap()).origin.y();
    assert!((height - 1.).abs() < 0.05, "it lies on the floor and not in it: {height}");
}

/// A hill of steps as high as a block, and behind it a stair that somebody digs down to a cave.
#[test]
fn somebody_climbs_blocks_and_comes_up_a_stair_that_was_just_dug() {
    let walker = |name: &str, at: [f32; 3], goal: [f32; 3]| {
        format!(
            "[entities.{name}]\nat = {at:?}\ncharacter.step_height = 1\n\
             collider.shape.capsule = {{ radius = 0.3, height = 1.8 }}\n\
             walker = {{ goal.point = {goal:?}, speed = 4, radius = 0.3 }}\n"
        )
    };
    let hill: String = (0..4)
        .map(|i| format!("{{ at = [{}, {i}, 8], size = [{}, 1, 9], kind = \"stone\" }},", 2 + i, 14 - 2 * i))
        .collect();
    let scene = format!(
        "{}{}[entities.hill]\nsolid = {{}}\nblocks.cells = [{hill}]\n",
        walker("one", [-2., 0.9, 12.], [9., 4., 12.]),
        walker("two", [-14.5, -7.1, 10.], [-14.5, 0., -10.]),
    );
    let (_folder, mut host) = cave(&scene);
    let settings = agentengine_nav::NavSettings { step: 1., radius: 0.3, ..Default::default() };
    game_of(&mut host).navigation = Navigation::new(settings).unwrap();
    // A cave with its ground at -8.
    blocks(&mut host).clear_box([-16, -8, 4], [4, 3, 8]);
    let at = |host: &mut Host<Cave>, name: &str| {
        let world = &game_of(host).world;
        world.global(world.find(name).unwrap()).origin
    };
    run(&mut host, 400);
    let one = at(&mut host, "one");
    assert!((one - Vec3::new(9., 4.9, 12.)).length() < 0.6, "{one:?}");
    assert!(at(&mut host, "two").y() < -7., "it is shut in");
    // One block wide, and room for the head.
    (0..8).for_each(|i| blocks(&mut host).clear_box([-15, i - 8, 3 - i], [1, 3, 1]));
    let world = &mut game_of(&mut host).world;
    let two = world.find("two").unwrap();
    world.get_mut::<Walker>(two).unwrap().go(Vec3::new(-14.5, 0., -10.));
    run(&mut host, 500);
    let two = at(&mut host, "two");
    assert!((two - Vec3::new(-14.5, 0.9, -10.)).length() < 0.6, "{two:?}");
}

/// A polished plate before a wall of two kinds that are drawn at once.
#[test]
fn a_mirror_shows_every_block_in_its_own_color() {
    let pictures = [false, true].map(|apart| {
        let bend = |n: u32| if apart { format!(", bend = 0.3{n}") } else { String::new() };
        let scene = format!(
            r##"
[entities.sky]
sky = {{ mood = "day", reflections = {{ screen = true }} }}
[entities.eye]
at = [0, 6, 7]
transform.rotation = [-50, 0, 0]
camera = {{}}
[entities.ground]
solid = {{}}
blocks.kinds.red = {{ color = "#ff1010"{} }}
blocks.kinds.blue = {{ color = "#1010ff"{} }}
blocks.cells = [
    {{ at = [-8, 1, -9], size = [16, 13, 1], kind = "red" }},
    {{ at = [-4, 1, -9], size = [4, 13, 1], kind = "blue" }},
    {{ at = [4, 1, -9], size = [4, 13, 1], kind = "blue" }},
]
[entities.plate]
mesh.box.size = [20, 0.1, 15]
material = {{ color = "#d2d6dc", metallic = 1, roughness = 0.08, polish = true }}
"##,
            bend(1),
            bend(2)
        );
        let folder = tempfile::tempdir().unwrap();
        write(folder.path(), "scenes/main.toml", scene);
        let mut host = open(&folder, None);
        run(&mut host, 2);
        let picture = host.take(&with(&[])).unwrap();
        keep(&picture, &format!("cave-mirror-{apart}"));
        picture
    });
    assert_eq!(differ(&pictures[0], &pictures[1]), 0);
}

/// A game draws the picture of a material with its own corners, here a triangle.
#[test]
fn a_polygon_of_the_canvas_loads_its_picture() {
    #[derive(Clone, Reflect)]
    struct Drawn;
    impl Game for Drawn {
        const NAME: &str = "drawn";
        type Command = ();
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self)
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn draw(&self, frame: &mut crate::Frame) {
            let corners = [Vec2::ZERO, Vec2::new(200., 0.), Vec2::new(0., 200.)];
            let uv = corners.map(|at| at / 200.);
            for (file, right) in [("hero.png", 0.), ("gone.png", 220.)] {
                let corners = corners.map(|at| at + Vec2::new(right, 0.));
                let image = crate::canvas::Image::new(file, 1, 1);
                frame.canvas.draw_colored_polygon(&corners, Color::WHITE, &uv, Some(image));
            }
        }
    }
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "hero.png", sheet());
    let mut session = Session::<Drawn>::new(1, None, folder.path().into()).unwrap();
    session.loud = true;
    session.step();
    let picture = Host::new(session).take(&with(&[])).unwrap();
    keep(&picture, "polygon");
    let pixels = picture.rgba.as_chunks::<4>().0;
    let count = |color: [u8; 3]| pixels.iter().filter(|pixel| pixel[..3] == color).count();
    assert!(count([255, 0, 0]) > 500 && count([0, 255, 0]) > 100, "the file has both");
    let pink = crate::paint::MISSING;
    let pink = [pink.r, pink.g, pink.b].map(|part| (part * 255.).round() as u8);
    assert!(count(pink) > 500, "there is no such file");
}
