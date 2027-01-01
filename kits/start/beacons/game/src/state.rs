//! One simulation, one motor per pilot. Every machine has its own copy of the scenery.
use crate::kit::glide::{self, Glide, Stick};
use agentengine_game::net::{HOST, Owner, PeerId, Plan};
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct State {
    pub world: World,
    pub score: u32,
    pub local: PeerId,
}

#[derive(Clone, Default, Reflect, Component)]
pub struct Pilot;

#[derive(Clone, Reflect)]
pub enum Command {
    Arrive(PeerId),
    Leave(PeerId),
    Steer { peer: PeerId, stick: Stick },
}

// One lap. Only a confirmed touch advances the whole team to the next beacon.
pub const LIGHTS: [(i32, i32); 8] = [(-1, 0), (5, 3), (7, -2), (2, -3), (-4, -2), (-7, 3), (0, 3), (6, 0)];

impl State {
    pub fn target(&self) -> Vec2 {
        let (x, y) = LIGHTS[self.score as usize % LIGHTS.len()];
        vec2(f64::from(x), f64::from(y))
    }
    pub fn pilot(&self, peer: PeerId) -> Option<Entity> {
        self.world.all::<Owner>().find_map(|(e, owner)| (owner.0 == peer).then_some(e))
    }
    fn spot(&self) -> Vec3 {
        let at = self.target();
        Vec3::new(at.x, 0., -at.y)
    }
    fn light(&mut self) {
        if let Some(e) = self.world.find("beacon") {
            self.world.insert(e, Transform::at(self.spot()));
        }
    }
}

impl Game for State {
    const NAME: &str = "beacons";
    type Command = Command;

    fn settings(settings: &mut Settings) {
        settings.title = "Beacon Isles".into();
        glide::keys(&mut settings.bindings);
    }
    fn types(types: &mut Types) {
        crate::kit::types(types);
        types.add::<Pilot>().add::<Owner>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut game = Self { world: start.load("main")?, score: 0, local: HOST };
        game.light();
        Ok(game)
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    // In solo play the ordinary controls generate the same commands as an admission and a sample.
    fn controls(&self, controls: &Controls, send: &mut Vec<Command>) {
        if self.pilot(HOST).is_none() {
            send.push(Command::Arrive(HOST));
        }
        send.push(Self::command(HOST, self.input(HOST, controls)));
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match *command {
                Command::Arrive(peer) => {
                    if self.pilot(peer).is_some() {
                        continue;
                    }
                    // A returning guest has a fresh peer number. Occupied pads stay occupied.
                    let mut pads = [0., -2., 2., -3.7].into_iter().flat_map(|y| [-5., -7.].map(|x| vec2(x, y)));
                    let at = pads
                        .find(|&p| self.world.all::<Glide>().all(|(_, m)| (m.at - p).length() > 0.82))
                        .unwrap_or(Vec2::ZERO);
                    let motor = Glide { at, velocity: Vec2::ZERO, speed: 6., edge: vec2(9., 4.) };
                    let Some(e) = step.spawn(&mut self.world, "skimmer", "", ()) else { continue };
                    self.world.with(e, Pilot).with(e, Owner(peer)).with(e, motor).with(e, glide::space(&motor));
                }
                Command::Leave(peer) => {
                    if let Some(e) = self.pilot(peer) {
                        self.world.despawn(e);
                    }
                }
                Command::Steer { peer, stick } => {
                    let Some(e) = self.pilot(peer) else { continue };
                    if let Some(motor) = self.world.get_mut::<Glide>(e) {
                        glide::advance(motor, &stick, step.tick);
                        let pose = glide::space(motor);
                        self.world.insert(e, pose);
                    }
                }
            }
        }
        let target = self.target();
        if self.world.all::<Glide>().any(|(_, motor)| (motor.at - target).length() <= 0.8) {
            self.score = self.score.saturating_add(1);
            step.sound("coin", ());
            self.light();
        }
    }
    fn playtest(&self, bot: &mut Bot) {
        bot.won(self.score as usize >= LIGHTS.len());
        bot.score(self.score);
        if let Some(me) = self.pilot(HOST) {
            bot.player(me, &self.world);
            bot.go(self.spot());
        }
    }
    fn draw(&self, frame: &mut Frame) {
        super::show::draw(self, frame);
    }
}

impl Multiplayer for State {
    type Input = Stick;
    type View = u32;
    const RULES: &'static str = "1";

    fn network(plan: &mut Plan<Self>) {
        plan.prefab::<Pilot>("skimmer").sample::<Transform>();
        plan.predict::<Pilot, Glide>(glide::advance, glide::space);
    }
    fn input(&self, _: PeerId, controls: &Controls) -> Stick {
        Stick::read(controls)
    }
    fn validate(input: &Stick) -> Result {
        input.check()
    }
    fn missing(last: Option<&Stick>, ticks: u32) -> Stick {
        last.copied().filter(|_| ticks <= 3).unwrap_or_default()
    }
    fn joined(peer: PeerId) -> Option<Command> {
        Some(Command::Arrive(peer))
    }
    fn left(peer: PeerId) -> Option<Command> {
        Some(Command::Leave(peer))
    }
    fn command(peer: PeerId, stick: Stick) -> Command {
        Command::Steer { peer, stick }
    }
    fn view_for(&self, _: PeerId) -> u32 {
        self.score
    }
    fn apply(&mut self, peer: PeerId, score: u32) -> Result {
        self.local = peer;
        self.score = score;
        self.light();
        Ok(())
    }
}
