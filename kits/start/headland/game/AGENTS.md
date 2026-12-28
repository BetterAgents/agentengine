## The way to the beacon

Use WASD, mouse or IJKL, Shift to run, C to crouch, right mouse to focus and E at the lighthouse door.
1, 2 and 3 change the light. Esc opens the controls and R returns to the path.

- Edit the 24-tick motion of the brass switch in `src/state.rs` and its parts in `assets/prefabs/headland/switch.toml`.
  Pause, resume and restart are covered in `tests/beacon.play`.
- The player, camera and active quality are in
  `assets/scenes/main.toml`. Choose `quality/economy`, `quality/balanced` or `quality/high` there.
- Edit the light and mist in `assets/prefabs/landscape` and the currents in `assets/prefabs/headland/tide.toml`.
  Keep the tide at the bank level in `assets/prefabs/headland.toml`. The crossing and trees are separate prefabs.
  If you replace the day or dusk panorama, update `sky.prepare` in the quality prefabs too. It measures
  their light before the first walk.
- For dry land use `landscape/evening`, `landscape/economy` or `landscape/high` on the light. These keep the sky,
  shadows and fog, and leave out the sea. Remove the surf sound when taking the coast away.
- Run `agentengine test` and `agentengine critic --route crossing --release --check`. Look at the walk,
  the close waterline, the hut from the other end and all three skies. Save a run with `--out .x/first`,
  edit, then add `--against .x/first` to the review. For art edits that change state, add `--compare-art` too.
  Check the changed state hashes and the gameplay tests separately.
- Inspect this profile with `agentengine call appearance`. For a new level try `sky.style = "naturalistic"`.
  See `agentengine recipes naturalistic` for a short scene and overrides.
- Esc also chooses the 3D resolution. Game follows `sky.render_height` in the quality prefab.
  Economy caps the scene at 1080p, balanced at 1440p and high uses the window size. Native removes
  the ceiling. Check `scene_size` in `call drawn` when timing a large window. The menu stays sharp.
