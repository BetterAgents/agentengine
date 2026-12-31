//! Three persons go over a yard, each from the same recordings. The piece itself has no code.
use agentengine_game::physics::{Character, Physics};
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct Demo {
    pub world: World,
    pub physics: Physics,
    /// The next place of each, in the order of `ROUNDS`.
    pub next: Vec<usize>,
    /// So many ticks each still rests.
    pub rest: Vec<u32>,
}

/// Who goes how fast from place to place, and how many ticks they rest at each.
type Round = (&'static str, f32, u32, &'static [(f32, f32)]);
const ROUNDS: [Round; 3] = [
    ("walker", 1.3, 0, &[(3.5, 2.), (4.5, 0.), (2.5, -2.), (-3., -2.), (-4.5, 0.), (-3.5, 2.)]),
    ("waiter", 1., 90, &[(1.5, 0.6), (-1.5, -0.4)]),
    ("runner", 3.2, 0, &[(-4.5, -3.), (-5.4, 2.6), (0., 3.2), (5.4, 2.6), (4.8, -2.8)]),
];

impl Game for Demo {
    const NAME: &str = "walks";
    type Command = ();

    fn new(start: &mut Start) -> Result<Self> {
        let none = || vec![0; ROUNDS.len()];
        let rest = vec![0; ROUNDS.len()];
        Ok(Self { world: start.load("animation/walks")?, physics: Physics::default(), next: none(), rest })
    }

    fn step(&mut self, step: &mut Step<()>) {
        for (i, (name, speed, rest, places)) in ROUNDS.into_iter().enumerate() {
            let Some(who) = self.world.find(name) else { continue };
            let at = self.world.global(who).origin;
            let (x, z) = places[self.next[i] % places.len()];
            let mut way = Vec3::new(x - at.x, 0., z - at.z);
            if way.length() < 0.3 {
                self.next[i] = (self.next[i] + 1) % places.len();
                self.rest[i] = rest;
                way = Vec3::ZERO;
            }
            self.rest[i] = self.rest[i].saturating_sub(1);
            let goes =
                if self.rest[i] > 0 || way == Vec3::ZERO { Vec3::ZERO } else { way.normalized() * f64::from(speed) };
            if let Some(body) = self.world.get_mut::<Character>(who) {
                body.walk = goes;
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

/// Twenty seconds: everybody comes round, on feet that stay on the ground, and the log has no complaint about a speed
/// that was never recorded.
#[test]
fn everybody_goes_round_from_the_recordings() -> Result<()> {
    let mut play = Play::<Demo>::new(1)?;
    let mut far = [0f64; ROUNDS.len()];
    let mut before = ROUNDS.map(|(name, ..)| play.game().world.global(play.game().world.find(name).unwrap()).origin);
    let mut stood = 0;
    for _ in 0..1200 {
        play.step(1);
        let game = play.game();
        for (i, (name, ..)) in ROUNDS.into_iter().enumerate() {
            let who = game.world.find(name).unwrap();
            let at = game.world.global(who).origin;
            far[i] += (at - before[i]).length();
            before[i] = at;
            assert!(at.y.abs() < 0.1, "{name} is {} m high", at.y);
            stood +=
                usize::from(name == "waiter" && game.world.get::<Character>(who).unwrap().velocity.length() < 0.05);
            assert_eq!(game.world.get::<Animator>(who).unwrap().problem, "", "{name}");
        }
    }
    assert!(far[0] > 22. && far[1] > 8. && far[2] > 50., "they went {far:?} m");
    assert!(stood > 300, "the one who rests stood for {stood} ticks");
    let told: Vec<String> = play.log().into_iter().filter(|line| line.contains("recordings")).collect();
    assert!(told.is_empty(), "{told:?}");
    play.check()
}
