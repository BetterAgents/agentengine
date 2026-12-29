# agentengine-voice

Voice works independently of the window, game ticks and network implementation.
The game supplies a nonblocking [`Line`] for packets and an [`Ear`] that takes
48 kHz mono samples by speaker. The room host decides who can hear each speaker.

## In a room

- [`Voice::start`] takes an optional microphone, the shared line, the ear, an
  optional [audio](../audio) output tap for echo cancellation, and [`How`]. [`Voice::headset`] leaves that out.
  With no microphone the worker still receives speech. Dropping its handle joins it.
- Obtain local consent before the first `talk(true)`. That press arms capture,
  including with `How { open: true }`. Push to talk keeps a 200 ms tail on release.
  Call [`Voice::alive`] with every step or picture. After 1 s without it capture closes
  and push to talk needs a fresh press.
  Use `input(None, None, How::default())` to stop without the tail. Installing a
  new input needs another press. Input failures leave the listener running.
- `set(slot, volume)` uses linear gain from 0 to 2. Zero mutes and clears the
  decoder, pending speech and measurements. A temporary mute keeps the newest
  discarded packet number so delayed copies stay silent. When a player leaves,
  close reception and call [`Voice::reset`]. It clears
  the old queue before returning and forgets the packet number so a
  replacement can start at zero. Clear saved discard numbers before
  enabling the new peer. The slot stays muted until a positive
  `set`. A later mute applies to the replacement even between worker steps.
- Slot 0 is the host. Slots 1 through 7 identify current guests. Resolve them
  against the active roster. A slot alone cannot distinguish a delayed packet
  from a former occupant. Reject stale memberships in both [`Line::next`]
  and [`Line::clear`] before handing packets to the listener.
  Call [`Voice::set`] and [`Voice::reset`] outside adapter locks. Keep adapters
  bounded and avoid calling back into the worker from them.
  Buffered adapters must implement [`Line::clear`] and [`Ear::clear`]. Detach that
  slot's bounded packet queue and release any locks before passing the removed
  packets to `discarded`. Clear queued audio even on a quick mute and unmute.
- [`Voice::state`] returns local input diagnostics, a fault if one occurred and
  [`Speaker`] measurements per slot. Lower the music while [`Capture::talking`].
  The speaking level comes from decoded samples after gain. Keep speech out of simulation, saves, recordings, logs and film.

## Capture

[`Mic`] supplies mono samples at 48 kHz. `Cpal::default()` and `Cpal::named(name)`
select an input lazily. `Cpal::devices()` lists names. `allowed()` asks macOS for the
right without waiting, and `Right::now()` only reads it. Elsewhere the device alone tells:
a refusal needs a new source, and zeros for a second can also be a mute switch.

Buffered inputs implement [`Mic::read_block`] to discard stale samples on a
missed deadline or overrun. Report an interruption so the worker drops partial
packets and realigns echo cancellation. [`Mic::close`] also clears pending input.
For live capture the worker tracks the lowest queue depth over two seconds.
It adjusts the conversion rate by at most 0.2% to keep a small reserve as
the device clock drifts. A missed deadline or overrun resets the correction.

`File::wav(bytes)` accepts mono and stereo WAV with 8, 16, 24 or 32-bit PCM or
32-bit float samples. `Tone::new(hz, amplitude)` supplies a generated signal.
[`Talker`] cleans 10 ms at a time and sends 20 ms mono Opus packets. Each
[`Packet`] has 1 to 250 bytes, a level from 0 to 15 and a wrapping 16-bit number
that advances through silence. The final audio packet has `last` set.

## Playout

[`Listener`] takes at most 64 packets from [`Line::next`] per 10 ms step, buffers up to 16 per slot
and decodes at most one per slot per step. The target is the 97th percentile
of transit above the fastest arrival in ten seconds plus one packet for repair,
bounded to 20–200 ms. Delay excludes network travel on the fastest path.

In the first second the jitter is unknown. The listener then waits up to 100 ms for a late packet, or to the
target once later ones are there. If it is lost, what was concealed counts for it. So the first word is nearly
whole: 94 to 97 % with 80 ms of jitter. After five seconds of silence each steady packet lowers the last target.

During speech the listener matches overlapping waves 5–15 ms apart to change
duration by up to 15% without shifting pitch. This limit covers the whole
talkspurt, including early reads and the end of the last packet.
The listener follows [`Ear::waiting`] in samples at 48 kHz. An unbuffered
sink returns zero. [`Ear::read_bound`] limits the total samples the sink can
take in the next 10 ms. The default of 1,504 covers variable callbacks up
to 1,024 samples. A sink guaranteed to consume 480 samples per step can
return 480 to leave more time for repair.

The listener waits for a missing packet until its target playout time.
Pausing reads does not move that deadline. To cover a larger read it can
release the unplayed end of a wave or, before the packet's earliest arrival,
stretch the preceding wave within the same 15% limit. If the next read still
needs more samples, the wait ends early. The listener then uses repair data
from the following packet or up to 100 ms of fading Opus concealment.
A gap after `last` is silence. A jump over five seconds starts anew.
The first packet supplies 960 samples. A sink that may
read more before the next worker step should prime its output with enough
silence to cover the difference and include it in `waiting`.

## Tests

Call [`Talker::step`] and [`Listener::step`] once per 10 ms for a headless run.
The regular suite and the longer randomized decode exercise need no devices,
network connections or private recordings.

```sh
turn -- cargo test -p agentengine-voice
turn --long -- cargo test -p agentengine-voice --lib listen::tests::random_decode_for_sixty_seconds -- --ignored --exact --nocapture
```
