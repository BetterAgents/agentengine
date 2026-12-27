# How does my player move immediately with network lag?

<!-- words: movement prediction, client prediction, latency, lag, network delay, packet loss, interpolation, input buffer, rewind, replay, corrections, reconciliation, rubber banding, jitter, prediction error -->

In the game made by `agentengine new glow --multiplayer`, compare the same key with and without prediction.
Wait 24 ticks for the guest to receive its pilot. With a 200 ms round trip the local move appears on the next
sample. The host has yet to receive the key. For the second run, only the delayed movement is visible.

    agentengine net test --rtt-ms 200 "step 24; peer 2 hold d; step 1; peer 2 shot now.png; net stats"
    agentengine net test --rtt-ms 200 "peer 2 predict off; step 24; peer 2 hold d; step 1; peer 2 shot delayed.png; net stats"

1. Give each player's root a `net::Owner`, a transform and a component holding everything needed to advance
   one movement tick. The `move/glide` piece uses a position, velocity, speed and bounds. The input is two bytes.
2. Call the same movement function from `Game::step` and `plan.predict` in `Multiplayer::network`. Register
   the root with `sample::<Transform>()` so everyone else gets its pose. For a flat game use `predict2`
   and `Transform2`. For walking on fixed scenery use `character` or `character2`.
3. Read the player's displayed position with `frame.place` or `frame.place2` for labels and the camera.
   Keep the score, damage, saving and spawning in the host step. The guest can repeat movement several times
   after receiving the host's answer. Use `plan.cue` and `step.cue` for an immediate, one-time effect.
4. Send a teleport with `step.cut(entity)`. Keep a sampled pose for a moving platform or other movement that
   needs more world state than the guest has. A wrong prediction should only change the picture briefly.

Use a fresh filename for each trace. The host recording works offline. The guest trace reproduces the network
conditions, samples and corrections. On a mismatch inspect the first confirmed tick that differs.

    agentengine net test --seed 7 --rtt-ms 100 --jitter-ms 15 --loss 0.05 --trace move.net "step 24; peer 2 hold d; step 60; peer 2 release d; step 30; net stats; net check; record host.replay"
    agentengine net replay move.net
    agentengine replay host.replay

See `agentengine recipes multiplayer` for the room and `docs/Prediction.md` in the engine for the exact tick order.
