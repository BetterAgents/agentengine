use crate::kit::glide::{self, Glide, Stick};
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct Demo {
    motor: Glide,
    trail: Vec<Vec2>,
}

impl Game for Demo {
    const NAME: &str = "glide";
    type Command = Stick;

    fn settings(settings: &mut Settings) {
        glide::keys(&mut settings.bindings);
    }
    fn new(_: &mut Start) -> Result<Self> {
        let motor = Glide { at: vec2(-4., -1.), velocity: Vec2::ZERO, speed: 6., edge: vec2(8., 4.) };
        Ok(Self { motor, trail: Vec::new() })
    }
    fn controls(&self, controls: &Controls, send: &mut Vec<Stick>) {
        send.push(Stick::read(controls));
    }
    fn step(&mut self, step: &mut Step<Stick>) {
        self.trail.push(self.motor.at);
        if self.trail.len() > 90 {
            self.trail.remove(0);
        }
        glide::advance(&mut self.motor, &step.commands.last().copied().unwrap_or_default(), step.tick);
    }
    fn draw(&self, frame: &mut Frame) {
        frame.background = Color::hex(0x0b1730ff);
        let mut board = frame.flat(Vec2::ZERO, 11.);
        board.rounded(Vec2::ZERO, vec2(16.8, 8.8), 0.7, Color::hex(0x4286adff));
        board.rounded(Vec2::ZERO, vec2(16.7, 8.7), 0.65, Color::hex(0x182f4aff));
        for x in -8..=8 {
            for y in -4..=4 {
                board.circle(vec2(f64::from(x), f64::from(y)), 0.034, Color::hex(0x70abccaa));
            }
        }
        for (i, &at) in self.trail.iter().enumerate().step_by(3) {
            board.circle(at, 0.04 + i as f32 / 400., Color::hex(0x6fb8ffcc));
        }
        let at = self.motor.at;
        board.circle(at, 0.58, Color::hex(0x41e2ca26));
        board.ring(at, 0.41, 0.05, Color::hex(0x8afbeeff));
        board.circle(at, 0.29, Color::hex(0xfdfae4ff));
        board.line(at, at + self.motor.velocity * 0.35, 0.07, Color::hex(0xffb447ff));
        board.text("WASD   /   Arrow keys   /   Left stick", vec2(0., 4.85), 0.36, Color::hex(0x98ccffff));
    }
}

#[test]
fn a_diagonal_obeys_the_speed_limit_and_slides_along_the_edge() -> Result {
    let mut play = Play::<Demo>::new(1)?;
    play.hold("d").hold("w").step(90);
    let motor = play.game().motor;
    assert!(motor.at.x > 2. && motor.at.x < 2.3 && motor.at.y == 4.);
    assert_eq!(motor.velocity.y, 0.);
    play.release("d").release("w").step(12);
    assert_eq!(play.game().motor.velocity, Vec2::ZERO);
    assert!(Stick { x: i8::MIN, y: 0 }.check().is_err());
    play.check()
}
