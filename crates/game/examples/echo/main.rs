//! A stone chamber that sounds by itself, and the same echo from a file. From the workspace root:
//! `agentengine echo -p agentengine-game --example echo --at 0,1.5,3` measures at the camera,
//! `agentengine echo -p agentengine-game --example echo --at 0,1.5,3 --bake stone-room` makes the file, and
//! `agentengine run -p agentengine-game --example echo --scene listen --window` plays it at each knock.
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
struct Chamber {
    world: World,
    physics: Physics,
}

impl Game for Chamber {
    const NAME: &str = "echo";
    type Command = ();

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("chamber")?, physics: Physics::new() })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<()>) {
        step.physics(&mut self.world, &mut self.physics);
        if step.tick.0 % 480 == 120
            && let Some(block) = self.world.find("knocker")
        {
            step.sound("hit", self.world.global(block).origin);
        }
    }
}

fn main() {
    agentengine_game::run_in::<Chamber>(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/echo"), || ());
}
