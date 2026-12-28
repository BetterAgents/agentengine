## A walk to three bells

Walk with WASD, turn with the mouse or IJKL, sprint with Shift and ring the bell on a table with E.
The arrow points at the next house. The balloon flies there too. Any order works. Escape opens the
menu. Return to the lane keeps the bells lit. R starts a new round after the third bell.

- Start in `src/state.rs`. The game owns a `Map`. Use `self.map.world` in systems and
  `agentengine run "step 40; state map/world/player; shot"` to see the player on the first square.
  The first ticks wait for the ground. Keep the game’s two map accessors.
- `assets/maps/valley.toml` names the permanent scene, the grid and the three places. In
  `assets/scenes/main.toml` the player and balloon have anchors. Either can bring a cell in.
  A destination's `bell` is empty while the room is away. Its `rung` flag lives in the permanent
  scene. The glow lives on the bell and comes back with it.
- The sixteen files in `assets/scenes/fields` cover X and Z from -500 to 500 metres.
  `0_-1.toml` covers X from 0 to 250 and Z from -250 to 0. The lower edges belong to this square.
  Keep the same grid and seed in `assets/prefabs/pasture.toml`. The road in `fields/0_0.toml`
  crosses several squares. The `doorstep` prefab levels the ground under each house.
- A 2 m grid and 18 ticks of `ahead` kept waits under a tick on the headless route on an Apple M5 Pro.
  These are starting values. Rerun the route on your machine after adding rocks, bushes or finer ground.
- Move a house, its room and its destination together in `assets/values.toml`. If it changes
  squares, move the house block to the new square. Match its rotation in `assets/scenes/rooms`
  and, for the mill, on `blue.parts.sails` in `main.toml`. Set the initial balloon position there too.
  Keep the walls in the square, list every opening in the map and put the furniture under the
  room marker. The pieces in `assets/prefabs/wayside` also work in an ordinary scene.
- Run `agentengine test` and `agentengine critic --route bells --check`. The walk in
  `tests/bells.play` follows the lane at Z = 9. Update that walk, the route and the bot in
  `playtest` together when changing the lane. Use `agentengine watch --no-pictures` to follow
  the bot and `agentengine cook --far` to prepare distant views after editing the map.
