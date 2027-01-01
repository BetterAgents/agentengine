# agentengine-net

The wire format, inputs and in-memory link for a game with peers. A game usually uses
[`agentengine_game::net`](../game/src/net.rs) and [`NetPlay`](../../docs/Multiplayer.md).

- In the protocol all time comes in as [`Tick`](../core/src/time.rs). The same seed, link settings and sends deliver the same bytes.
- A peer is the player on the admitted connection. An input packet never says who sent it.
- A packet carries the input of a tick and up to two preceding inputs. At most one input counts for a player in
  a tick. After a tick is finalized, even a packet that fills a gap is late.
- Each game datagram has a version, kind and tick, then one typed value in little endian. A single packet must fit
  in 1,000 bytes. The receiver checks a whole packet before admitting any input.
- Use `message!` to declare fixed fields, or implement `Wire` for a type of your own. Read only bounded data and
  describe every part of the format in `schema`. Check the rules of the game again at the host.
- `Link` has a bounded queue. Two links model independent delays, jitter, loss, reordering and duplication.
- `stream::Stream` preserves order through loss. It carries at most 256 frames of at most 64 KiB with a
  combined limit of 256 KiB. The link may hold a later frame while it retries a missing one.
- `predict::Prediction` retains at most 128 inputs and replays at most 32 steps. Feed it only complete,
  canonical owner checkpoints. `doubt` says that the world around has changed, so it replays once more. `Timing` adjusts the lead from the host's first arrival for each target.
- The `world` feature adds fixed-width `Wire` formats for `Transform` and `Transform2`.
- A `Quat` of another length goes out with a length of one, and as no turn if it has no direction. A receiver
  refuses every other one.

- Only the `p2p` feature has a clock or sockets. `peer::Node` runs one worker per room. A connection
  gives the game a bounded control stream, separate one-way baseline stream and lossy datagrams.
  Each game receive queue holds the last 64 datagrams in arrival order. Overflow evicts the oldest
  and increments `RouteStats::dropped`, without touching the reliable streams.
  QUIC takes 32 to 256 KiB before the guest reads it, as much as the link carries in two round trips.
  `RouteStats::queued` counts what waits behind that. Baselines share it, so they go before any control.
  A full queue ends the pipe at once. After admission a stream may be slow, but if a frame stands
  still for 10 seconds, that ends the pipe too. `Patience` counts for such limits: not while this computer stands still.
  Register a private interface or a configured HTTPS relay. An invitation is single-use and expires
  in at most ten minutes. Never put its text in logs, arguments or the game state. If the configured
  relay disconnects, `Node::ready` goes false and new invitations pause until it reconnects.
- `Node::join_as` takes the private random seed of a player, so that `Pipe::remote_key` tells the host each time that it
  is the same one. The key differs from game to game. Nobody but the host and the relay sees it in a plain room.

## Voice in a live room

Enable both `p2p` and `voice`. Use `Node::listen_voice` and `Node::join_voice` at both ends.
Plain rooms keep the original handshake and reject kind 40. The transport encrypts each leg
to the host. **The host can hear all speech sent to it**, even if its player is muted or absent.
Keep speech out of logs, state, recordings and reports.

1. A temporary key lasts one room. For durable blocks supply a private random seed for one
   game profile. Store only public identifiers with the block list. `Pipe::remote_key` identifies
   the authenticated peer. Guests rely on the host for the identities of other guests.
2. Take the host's switch from `node.switch()`. After READY and game admission call `switch.bind(&pipe, id)?`.
   Slots 1 to 7 last until the pipe drops. Slot 0 belongs to a playing host and stays empty on a
   dedicated host. Send `Switch::roster()` through reliable control whenever membership changes.
3. On each guest check `VoiceRoster::matches` against the active players and reset playout for
   changed slots. Call `pipe.set_voice(&roster, id, listen)?`, excluding muted and blocked speakers.
   Acknowledge the revision with the listen and block masks over reliable control. Repeat for
   preference changes. On the host call `pipe.confirm_voice(revision, listen, block)?` on that pipe.
4. Set `switch.allow(listener, speakers)` for every listener, including the host. Each set bit
   permits one slot. The host intersects this with confirmed membership, listener preferences
   and reciprocal blocks before selecting the four loudest in the last 200 ms. Clear both
   directions of a host block. The game starts with all routes closed.
5. After confirmations and policy changes send each affected guest its own `pipe.voice_grant()?`
   over reliable control, including a reply to each preference change. `VoiceGrant` names the
   listener, roster revision, allowed speakers and last excluded numbers on open routes.
   Match each reply to the outstanding control transaction, even at the same roster revision.
   A roster revision alone cannot distinguish two quick preference changes.
   Close revoked local routes and clear playout first. Apply the matching reply with
   `pipe.apply_voice_grant(&grant)?` before enabling its allowed routes. Keep reception closed
   on a missing, stale (`false`) or failed reply. A grant cannot undo a local mute.
   Once grants are in use, a new roster or a removed listen bit requires a fresh grant.
6. Use `pipe.voice()` on a guest and `switch.voice()` on a playing host. The worker forwards
   directly. Each speaker has a queue of 32 frames. A voice connection adds 8,000 bytes of
   send space and keeps the original 16,000 bytes available to the game. Voice leaves room
   for a snapshot, a checkpoint and nine sample datagrams, including queue overhead.
   The host accepts 60 packets per guest per second. Ten seconds of continuous
   excess mute that guest for a minute. `RouteStats` counts voice sends, receives, local drops,
   queue evictions and routing restrictions separately from game traffic.
7. For a temporary mute or block, first call `end.set_muted(slot, peer, true)` with the current
   `PeerId`. This stops local reception and detaches the queue under one lock. In `Line::clear`,
   validate the returned packets and pass them to the discard callback to advance the playout
   cutoff. Then update routing and send any control masks. While muted the transport keeps
   only sequence and arrival information from valid packets for this occupant. Each receiver
   tracks the latest 64 numbers even under contention. The host also remembers the newest
   number withheld from each listener. The regrant excludes delayed packets up to that number.
   After half a turn of silence the 16-bit number becomes ambiguous and its cutoff expires.
   Each grant carries the time left in milliseconds, so reopening after a long silence
   does not restart that interval. Closed routes disclose neither number nor time.
   Restore permissions, confirm the current roster and apply the guest's regrant before calling
   `end.set_muted(slot, peer, false)`. Unrelated joins preserve the mute and cutoff. A replacement
   starts fresh and ignores commands for the previous occupant.
   `take_queued(slot)` drains without muting. `clear(slot)` discards without inspection.

A frame has bytes `[1, 40, slot, level | last << 7, number_lo, number_hi]` followed by 1 to 250
bytes of speech. Level is 0 to 15. The host overwrites the slot from the connection. When
forwarding from a reused slot, it sets bit 7 of the slot byte and inserts the little-endian
`u32` player number after the header. The guest rejects old occupants and removes this extension.

`cargo test -p agentengine-net` needs no sockets, graphics card or window.
`cargo test -p agentengine-net --features p2p,voice` exercises voice on loopback without a microphone.
`cargo test -p agentengine-net --features relay-tests` also runs authenticated loopback peers and
a temporary local TLS relay. The test roots and the relay server are absent from ordinary peer builds.
