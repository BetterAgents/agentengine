//! Thirty figures fall towards each other. Run with `cargo run -p agentengine-game --example dolls`.
//! No test runs it, so look at it by hand after a change of the solver or the limbs.
//! Add `-- --check` for a report without a window or graphics card, or `-- --check FOLDER` to keep pictures too.
use agentengine_game::animation::{DollPhase, Limb};
use agentengine_game::prelude::*;
use std::path::Path;

const COUNT: usize = 30;
const SHELLS: [u32; 5] = [0x56c4c9ff, 0xff9568ff, 0xfad371ff, 0xa0b7ffff, 0xf0ede2ff];

#[derive(Clone, Reflect)]
struct Pile {
    world: World,
    physics: Physics,
}

impl Game for Pile {
    const NAME: &str = "dolls";
    type Command = ();

    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let sky = world.spawn("sky");
        world.with(sky, Sky { sun: Some([46., 135.]), occlusion: 0.6, ..Sky::new(Mood::Day) });
        let camera = world.spawn("camera");
        world
            .with(camera, Transform::at(Vec3::new(3.6, 5.8, 7.)).look_at(Vec3::UP * 0.65))
            .with(camera, Camera::fov(38.));
        let floor = world.spawn("floor");
        world
            .with(floor, Transform::at(Vec3::DOWN * 0.5))
            .with(floor, Mesh::cuboid(24., 1., 24.))
            .with(floor, Material::color(Color::hex(0x354657ff)).texture("grid", 2.))
            .with(floor, Collider::cuboid(Vec3::new(24., 1., 24.)));
        for i in 0..COUNT {
            let figure = world.spawn(&format!("figure {i}"));
            let at = Vec3::new((i % 6) as f32 - 2.5, 0.08, (i / 6) as f32 - 2.) * 0.84;
            world
                .with(figure, Transform::at(at).look_at(Vec3::UP * at.y()))
                .with(figure, Animator::with_graph("mannequin", "pile"))
                .with(figure, Look::new().color("shell", Color::hex(SHELLS[i % SHELLS.len()])));
        }
        Ok(Self { world, physics: Physics::new() })
    }

    fn step(&mut self, step: &mut Step<()>) {
        if step.tick.0 == 2 {
            for figure in self.world.having::<&Animator>() {
                let place = self.world.global(figure);
                let blow = Blow { way: place.basis * Vec3::FORWARD * 40., at: place.origin + Vec3::UP * 1.3 };
                step.limp(&mut self.world, figure, blow);
            }
        }
        step.physics(&mut self.world, &mut self.physics);
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }

    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

fn check(folder: &Path, pictures: Option<&Path>) -> Result<()> {
    let mut play = Play::<Pile>::in_folder(folder, 1, None)?.still();
    play.step(1);
    let motion = play.motion(|play| {
        play.step(360);
    })?;
    println!("{motion}");
    let pile = play.game();
    let limbs = pile.world.all::<Limb>().count();
    let asleep = pile.world.all::<Limb>().filter(|(e, _)| pile.physics.is_asleep(*e)).count();
    let lying = pile.world.all::<Doll>().filter(|(_, d)| d.phase == DollPhase::Lying).count();
    let recorded = motion.dolls.iter().filter(|fall| fall.rest_tick.is_some()).count();
    println!(
        "{lying} of {COUNT} lying, {recorded} falls recorded at rest, {asleep} of {limbs} limbs asleep, hash {:016x}",
        play.hash()
    );
    if let Some(out) = pictures {
        let mut show = Play::<Pile>::in_folder(folder, 1, None)?.still();
        for tick in [1, 24, 48, 361] {
            show.step(tick - show.tick().0).shot(out.join(format!("pile-{tick:03}.png")))?;
        }
    }
    if lying != COUNT || limbs == 0 || asleep != limbs {
        return Err(Fault::new("the pile did not settle in six seconds")
            .fix("check the doll limit in the graph and the joints named in the report"));
    }
    if motion.dolls.len() != COUNT || recorded != COUNT {
        return Err(Fault::new(format!("motion recorded {recorded} of {COUNT} falls at rest"))
            .fix("start the recording before the blow and keep it running until every figure lies down"));
    }
    motion.check()
}

fn main() -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/dolls");
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|s| s == "--check") {
        return check(&folder, args.next().as_deref().map(Path::new));
    }
    agentengine_game::run_in::<Pile>(folder, || ());
    Ok(())
}
