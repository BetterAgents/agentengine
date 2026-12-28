## The sundial

Walk with WASD, look with the mouse or IJKL, run with Shift and crouch with C. Press Esc for the menu or R
during play to restart. Follow the path under the arch and wade into the spring. Turn around to see the dial.

- In `src/state.rs` the chime marks the approach. The sun climbs over 156 ticks. 1, 2 and 3 choose dawn, noon
  and dusk and take over the light until reset. At dusk the bronze lights up and the fireflies come out.
- The eyes, player, sounds and lights are in `assets/scenes/main.toml`. Set `quality/economy`, `quality/balanced`
  or `quality/high` on the sun there. Its prefab supplies the cascade and keeps the same cost settings at each hour.
- The terrain and the trees along the trail belong to `assets/prefabs/woodland.toml`. Move a tree or change
  the road widths there. Edit the skies, trunks and arch in `assets/prefabs/woodland`.
- `assets/prefabs/rill-valley.toml` cuts the channel into the ground. Move the whole cascade with its stamps,
  stones, pools, sounds and spray. `assets/prefabs/rill.toml` controls the water levels and current.
- Check `agentengine test` and `agentengine critic --route spring --release --check`. Inspect the cut end of
  the log, the view through the arch, the pool, the return and dusk. For a comparison save the first review
  with `--out .x/first`, edit, then run with `--against .x/first`. Add `--compare-art` for intentional
  changes to state and review those separately. The scripts in `tests` exercise the walk, pause and recovery.
- Inspect this profile with `agentengine call appearance`. For a new level try `sky.style = "naturalistic"`.
  See `agentengine recipes naturalistic` for a short scene and overrides.
- Esc also chooses the 3D resolution. Game follows `sky.render_height` in the quality prefab.
  Economy caps the scene at 1080p, balanced at 1296p and high uses the window size. Native removes
  the ceiling. Check `scene_size` in `call drawn` when timing a large window. The menu stays sharp.
