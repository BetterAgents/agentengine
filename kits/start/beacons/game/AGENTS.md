# The map of this game

Fly through eight golden beacons in order, alone or with friends. WASD, the arrow keys and the left stick steer.
One player touching the light scores for everyone. The next lap starts at once.

- `src/state.rs` has the list of lights, the score, the players and the fields that cross the network.
  A peer sends only a stick. The host decides whose it is, who arrives or leaves and when to score.
- `src/kit/glide.rs` moves both the host's pilot and the guest's prediction. Change speed and bounds in
  `Command::Arrive`. Keep scoring, sound and other effects out of `glide::advance`. A correction may run it again.
- `src/show.rs` uses `frame.place` to show each player at the right moment. The deck and landing pads are in
  `assets/scenes/main.toml`. The two prefabs are the skimmer and the golden signal.
- `src/main.rs` opens the room menu in `src/kit/room.rs`. Run `cargo run` twice. Host on **This computer**,
  copy an invitation and choose **Join from clipboard** in the second window. Each guest needs a new invitation.
  For a LAN choose the local interface at each end. Internet play requires building with the same trusted
  `AGENTENGINE_RELAY` HTTPS URL. Direct paths disclose addresses to the other side.
- `src/tests.rs` plays two peers with a 100 ms round trip. `agentengine test` also plays the solo script.
  After a change to the rules increase `RULES`. After a wire change increase `PROTOCOL` on both ends.

```sh
agentengine describe net
agentengine net test --rtt-ms 100 "step 24; peer 2 hold d; step 60; peer 2 release d; step 30; peer 2 expect score == 1; net stats; net check"
```
