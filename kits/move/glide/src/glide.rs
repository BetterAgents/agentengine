//! The host and an owning guest can both take the same step, even during input replay.
use agentengine_game::prelude::*;

net::message! {
    #[derive(Clone, Copy, Default, PartialEq, Reflect)]
    pub struct Stick { x: i8, y: i8 }
}

pub fn keys(keys: &mut Bindings) {
    keys.axis("right", ["a/d", "left/right", "pad left x"]).axis("ahead", ["s/w", "down/up", "pad left y"]);
}

impl Stick {
    pub fn read(controls: &Controls) -> Self {
        let axis = |name| (controls.axis(name).clamp(-1., 1.) * 127.) as i8;
        Self { x: axis("right"), y: axis("ahead") }
    }
    pub fn check(&self) -> Result {
        if self.x == i8::MIN || self.y == i8::MIN {
            return Err(Fault::new("a stick axis is below -127").fix("send each axis in -127 to 127"));
        }
        Ok(())
    }
}

net::message! {
    /// Metres, metres per second, speed limit and the two distances to the edge from the centre.
    #[derive(Clone, Copy, PartialEq, Reflect, Component)]
    pub struct Glide { at: Vec2, velocity: Vec2, speed: f32, edge: Vec2 }
}

pub fn types(types: &mut Types) {
    types.add::<Glide>();
}

pub fn advance(motor: &mut Glide, input: &Stick, _: Tick) {
    let stick = vec2(f64::from(input.x) / 127., f64::from(input.y) / 127.).limit_length(1.);
    let speed = f64::from(motor.speed.max(0.));
    // Reach full speed in six ticks. Coasting to a stop takes the same time.
    motor.velocity += (stick * speed - motor.velocity).limit_length(speed / 6.);
    motor.velocity = motor.velocity.limit_length(speed);
    motor.at += motor.velocity * (1. / 60.);
    let stop = |position: &mut f32, velocity: &mut f32, edge: f32| {
        let bound = edge.max(0.);
        if position.abs() > bound {
            *position = position.clamp(-bound, bound);
            *velocity = 0.;
        }
    };
    stop(&mut motor.at.x, &mut motor.velocity.x, motor.edge.x);
    stop(&mut motor.at.y, &mut motor.velocity.y, motor.edge.y);
}

pub fn space(motor: &Glide) -> Transform {
    Transform::at(Vec3::new(motor.at.x, 0., -motor.at.y))
}
pub fn flat(motor: &Glide) -> Transform2 {
    Transform2::at(motor.at)
}
