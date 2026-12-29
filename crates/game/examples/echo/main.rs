//! Measure the chamber at its camera, then play back that measurement at each knock.
//! From the workspace root:
//! `agentengine echo -p agentengine-game --example echo --scene chamber --at 0,1.5,3 --bake stone-room`
//! `agentengine run -p agentengine-game --example echo --scene listen --window`
use agentengine_game::prelude::*;
use std::path::Path;

#[derive(Clone, Reflect)]
struct Chamber {
    world: World,
    #[cfg(feature = "physics")]
    physics: Physics,
}

impl Game for Chamber {
    const NAME: &str = "echo";
    type Command = ();

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self {
            world: start.load("chamber")?,
            #[cfg(feature = "physics")]
            physics: Physics::new(),
        })
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }

    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }

    fn step(&mut self, step: &mut Step<()>) {
        #[cfg(feature = "physics")]
        step.physics(&mut self.world, &mut self.physics);
        if step.tick.0 % 480 == 120
            && let Some(block) = self.world.find("knocker")
        {
            step.sound("hit", self.world.global(block).origin).by = Some(block);
        }
    }
}

fn main() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/echo");
    agentengine_game::run_in::<Chamber>(folder, || ());
}
