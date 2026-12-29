# How do I host a multiplayer game and invite a friend?

<!-- words: multiplayer, networking, peer to peer, p2p, host, connect, lobby, room, LAN, internet, co-op online, RPC, netcode, MultiplayerSpawner, MultiplayerSynchronizer, replication, snapshot, authoritative server, invite, relay, iroh -->

Start with a working game. Add `--flat` to the first line for two dimensions. Both versions include the same
two-player test, a shared movement rule and a menu. The first command below the change of folder describes
what the game sends. The test uses two players in one process, without sockets.

    agentengine new glow --multiplayer
    cd glow
    agentengine describe net
    agentengine net test --rtt-ms 100 "step 24; peer 2 hold d; step 60; peer 2 release d; step 30; peer 2 expect score == 1; net check"

Run `cargo run` twice. On **This computer** choose **Host a room**, then **Copy invite**. In the other window
choose **Join from clipboard**. Each code admits one guest for two minutes. Send it privately. **Revoke** cancels
unused codes. Leaving as host ends the room. **Play solo** opens no connection.

For two machines on a LAN, select the local LAN address on each. Over the internet, build both copies with
`AGENTENGINE_RELAY` set to the same trusted HTTPS iroh relay URL. Pick the same mode on both machines.
**Internet via relay** keeps each player's address from the other player. **Internet with direct paths**
permits a faster direct link that reveals those addresses. The relay sees its clients in either case.
No public relay is configured for you.

## Add a room to a game you already have

1. In `Cargo.toml`, add `"multiplayer"` to the features of `agentengine-game`. Implement `Multiplayer`
   alongside `Game`. Start it with `agentengine_game::net::run::<state::State>()`. The short example in
   `docs/Multiplayer.md` of the engine sends a direction and returns two positions.
2. Let `input` sample controls for one player. The host fills in the sender when it calls `command`. Check
   ranges in `validate`, then check the action against the world in `Game::step`. A guest never steps the rules.
3. Map each player to a root using `net::Owner(peer)`. Spawn and remove roots in the commands supplied by
   `joined` and `left`. Use `replica` if the usual start creates players or loads private state. Guests load
   scenery and wait for the host to tell them which roots exist.
4. In `network` register each root with `plan.prefab` or `plan.entity`. Pick fields for `on_spawn`,
   `on_change` and `sample`. Filter roots with `visible`. Share a team total through `view_for` and `apply`.
   For an action such as opening a door, register a typed `request`. Check ownership or visibility with
   the supplied sender. Send a confirmed effect with `step.event`.
5. Animate the figures on the host alone. A guest sees them walk, jump and wave without more, if the root has its
   `Transform` in `sample`. "Figures of others" in `docs/Multiplayer.md` of the engine says what stays on the host.
6. Test with `agentengine net test "step 60; net stats; net check"`. See `agentengine recipes prediction`
   for responsive movement. To add live play, change the dependency feature to `"p2p"`, run
   `agentengine add ui/room` and use the entry point it prints. Keep that feature independent of `agent`
   so `cargo run -- --export dist` builds a game with multiplayer and no development socket.

For two players at one keyboard use `agentengine recipes two-players`.
