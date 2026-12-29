# How does a whisper come through a doorway, and reach only who is near?

<!-- words: voice chat, proximity chat, whisper, positional voice, spatial voice, door, occlusion, muffled, wall, opening, distance, room, push to talk -->

In the game of `agentengine new glow --multiplayer`, add `"voice"` to the features of `agentengine-game` and
`settings.voice.on = true;` to `settings`. The host decides who is near enough. What is between two players then shapes the
sound in the world of the one who listens. In `impl Multiplayer for State`:

    fn hears(&self, speaker: PeerId, listener: PeerId) -> net::Hears {
        let (Some(from), Some(to)) = (self.pilot(speaker), self.pilot(listener)) else { return net::Hears::No };
        let away = (self.world.global(from).origin - self.world.global(to).origin).length();
        if away <= 6. { net::Hears::At(from) } else { net::Hears::No }
    }

The walls are colliders, so the state needs `pub physics: Physics`. Fill it once in `new`, on the host and on every guest:

    let mut game = Self { world: start.load("main")?, score: 0, local: HOST, physics: Physics::new() };
    game.physics.sync(&mut game.world);

In `assets/scenes/main.toml` a wall with a gap parts two rooms. The origin of the opening is the middle of its threshold:

    [entities.acoustics]
    hearing = { walls = true, doors = true }
    [entities.north]
    at = [0, 1, -2]
    room.size = [20, 4, 6]
    [entities.south]
    at = [0, 1, 4]
    room.size = [20, 4, 6]
    [entities.hatch]
    at = [-4.5, -1, 1]
    opening = { size = [2, 4], rooms = ["north", "south"] }
    [entities.west]
    at = [-7.75, 1, 1]
    mesh.box.size = [4.5, 4, 0.2]
    collider.shape.box.size = [4.5, 4, 0.2]
    [entities.east]
    at = [3.25, 1, 1]
    mesh.box.size = [13.5, 4, 0.2]
    collider.shape.box.size = [13.5, 4, 0.2]

Player 3 stands behind the wall, then before the gap, then too far away:

    agentengine net test --players 3 "step 30; peer 2 speak; step 60; peer 3 hears 2; peer 3 hold d; step 30; peer 3 release d; step 20; peer 3 hears 2; peer 3 hold d; step 60; peer 3 release d; peer 3 hears 2 --not --max 60; peer 1 hears 2"

It prints `through hatch`, then `with nothing between them` and a higher level, then that nothing was sent on. For a door that
shuts, set `open` of the opening and move the collider in every world. A shut door only muffles. For a secret return
`net::Hears::No` as well, and remember that the host can hear everything.
