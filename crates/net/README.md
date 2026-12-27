# agentengine-net

The wire format, inputs and in-memory link for a game with peers. A game usually uses
[`agentengine_game::net`](../game/src/net.rs) and [`NetPlay`](../../docs/Multiplayer.md).

- In the protocol all time comes in as [`Tick`](../core/src/time.rs). The same seed, link settings and sends deliver the same bytes.
- A peer is the player on the admitted connection. An input packet never says who sent it.
- A packet carries the input of a tick and up to two preceding inputs. At most one input counts for a player in
  a tick. After a tick is finalized, even a packet that fills a gap is late.
- Each datagram has a version, kind and tick, then one typed value in little endian. A single packet must fit
  in 1,000 bytes. The receiver checks a whole packet before admitting any input.
- Use `message!` to declare fixed fields, or implement `Wire` for a type of your own. Read only bounded data and
  describe every part of the format in `schema`. Check the rules of the game again at the host.
- `Link` has a bounded queue. Two links model independent delays, jitter, loss, reordering and duplication.
- `stream::Stream` preserves order through loss. It carries at most 256 frames of at most 64 KiB with a
  combined limit of 256 KiB. The link may hold a later frame while it retries a missing one.
- `predict::Prediction` retains at most 128 inputs and replays at most 32 steps. Feed it only complete,
  canonical owner checkpoints. `Timing` adjusts the lead from the host's first arrival for each target.
- The `world` feature adds fixed-width `Wire` formats for `Transform` and `Transform2`.

- Only the `p2p` feature has a clock or sockets. `peer::Node` runs one worker per room. A connection
  gives the game a bounded control stream, separate one-way baseline stream and lossy datagrams.
  Each receive queue holds the last 64 datagrams in arrival order. Overflow evicts the oldest
  and increments `RouteStats::dropped`, without touching the reliable streams.
  Register a private interface or a configured HTTPS relay. An invitation is single-use and expires
  in at most ten minutes. Never put its text in logs, arguments or the game state. If the configured
  relay disconnects, `Node::ready` goes false and new invitations pause until it reconnects.

`cargo test -p agentengine-net` needs no sockets, graphics card or window.
`cargo test -p agentengine-net --features relay-tests` also runs authenticated loopback peers and
a temporary local TLS relay. The test roots and the relay server are absent from ordinary peer builds.
