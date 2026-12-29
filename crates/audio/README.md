# agentengine-audio

Stereo audio for games. The game supplies player IDs, source buffers and
listener transforms. The simulation has no audio dependency.

- `Mixer::new(rate)` returns a single `Controller` and the real-time mixer.
  Send `play`, `update`, `pause`, `seek`, `stop`, `listener` and `bus` from presentation.
  A `Playback` reports playing state and source position in seconds. Use
  `play_together` and `seek_together` to keep score stems on the same sample.
  Set `Player.start_seconds` when submitting a play with an offset. The first
  mix preserves the attack. Later gain changes ramp over 512 frames.
- `Clip::wav` reads RIFF PCM including smpl loops. `Clip::pcm` takes signed
  8-bit or little-endian 16-bit AudioStreamWAV bytes. `Clip::qoa` takes the
  complete imported QOA payload. `Clip::generated` takes stereo f32 frames.
  Set loop points in source frames with `looping`. Godot can include the
  upper loop point when a run crosses it inside a 128-frame decode block.
- `Music` is a Vorbis file, from a path or from an `Arc` of anything that owns
  its bytes, such as `Arc<[u8]>` or a loaded `agentengine_assets::Sound`. Keep it and
  pass clones to share the page index as well.
- `Source::ogg_group(stems, looping, start_seconds)` opens and primes the
  stems concurrently. Poll the returned receiver with `try_recv`. Single
  `Source::ogg` calls read headers synchronously and decode on a worker.
  Vorbis seeks use a page and preroll for exact overlap. Live underruns
  advance the transport and discard stale samples on recovery. Offline
  rendering waits for the decoder outside the callback.
- `Spatial` uses a 0.5 global panning strength. Supply an orthonormal listener basis. `Bus` zero is master. Each other
  bus sends to an earlier bus. There are 16 buses, 256 voices and 1024 command slots. Full queues return a Fault.
  Overlapping plays of one ID fade the oldest voices first.
  A 257th voice replaces one that fades out, else the one with the least left to play, else the oldest loop.
- `Controller::room(slot, Some(Place::Network(Reverb::CAVE)))` puts a place into one
  of two slots. Each has early reflections and a tail of sixteen delays with a decay
  time for low, middle and high tones. `sized` and `lasting` fit one of the eight
  places to a size or a time. Networks fade out before replacement.
- `Place::Response` takes `Response::from_samples(stereo, rate)` or
  `Response::from_energy(&energy, &bounces, rate, seconds)`. It uses up to six
  seconds at 48 kHz with automatic rate conversion. Leave the direct sound out of
  the samples of a room, as the mixer plays the dry one beside them. During play, call
  `Response::prepare(energy, bounces, rate, seconds, controller.load())` and poll
  `try_recv`. Above half device load, a new response lasts at most two seconds.
  `controller.response_stats(slot)` gives the accepted seconds and limit flag.
  Up to eight responses may be active, waiting or being returned. A full queue
  leaves the last request in place. Retry next frame.
- Responses crossfade over 150 ms. At equal response rates the new one also answers to the last six seconds, so tails
  stay, also with `for_room()`. `None` forgets them: send it first for a teleport, a cut or a load. The part after
  8192 frames follows within 24 blocks of 512 response frames, 0.26 s at 48 kHz and 1.5 s at 8 kHz. A further change
  waits for up to 16 of them. Early taps turn with the listener. `turn_room(slot, direction)` steers the whole return
  in world space. A zero vector spreads it around the listener and a unit vector puts it on one side.
- `Player.air` sets the initial sound. Call `Playback::set_air` each picture without a command. `Air.rooms` sends a
  share to each room. `Air::behind(wall)` sets gain and cutoff together. `Air.from` replaces a spatial player's
  position. `Air.pitch` multiplies its pitch by 0.5 to 2 and glides over 1024 frames.
- `Player.at` begins a play at a `Moment`, when another player reaches a point in its source. `stop_at` ends several
  there, to the sample. `Player.after` adds up to ten seconds after the moment. Pause freezes that delay. The countdown
  for `stop_after(id, delay, fade)` continues during pause. `stop(id)` cancels the wait. `Player.glide` sets the
  duration of a volume change.
- `live(rate, seconds)` returns a mono input and a source. Gaps fade over 5 ms.
  `push` returns the accepted prefix and `waiting` counts queued samples. For
  speech, if the ring fills, call `clear()` and retry the newest packet. Also
  clear on mute, block and speaker reuse. Paused voices discard live samples.
  A refill during a block waits for the next one. The mixer filters the input
  before downsampling. Dropping the input ends the sound. Live sources ignore seeks.
- `controller.tap()` copies the final mix to mono. Each tap reads independently
  at `tap.rate()`. `tap.lost()` counts frames lost to overruns and rate changes.
- `Bus.duck` makes a bus quieter while a higher one is loud: music under speech.
- What comes out never goes over 1. When many loud sounds together would, all of it is turned down for a moment and
  comes back in a fifth of a second. Below 1 no bit changes.
- `Output::advance(frames)` drives `Silent`, appends to `Offline.frames` or
  services `Cpal`. Call it every presentation frame even with a live stream.
  CPAL uses the default device rate, retries after loss and advances silently
  without a device. Tests select silence without probing the hardware.
  On Linux CPAL uses ALSA. For PipeWire install its ALSA plugin, `pipewire-alsa`
  on Ubuntu. See [Linux.md](../../docs/Linux.md) for the build packages.
- The callback receives preallocated voices over a wait-free SPSC queue.
  Every accepted play and room reserves a return slot for deferred destruction.
  Call `Controller::collect` periodically if sending no commands. Filter
  history, cubic resampling and 512-frame gain ramps survive callback splits.

```rust
use agentengine_audio::{Air, Mixer, Player, live};

fn main() -> agentengine_core::Result<()> {
    let (mut controller, mut mixer) = Mixer::new(48000);
    let (mut input, source) = live(24000, 0.1);
    let play = controller.play(Player { after: 0.01, ..Player::default() }, source)?;
    input.push(&[0.1; 480]);
    play.set_air(Air::behind(0.25));
    mixer.mix(&mut [[0.; 2]; 960]);
    Ok(())
}
```

Run `cargo test -p agentengine-audio`. For longer timing runs use
`AGENTENGINE_MIX_SECONDS=20 cargo test -p agentengine-audio positional_32 -- --nocapture`.

`sixty_four_voices_in_two_rooms -- --nocapture` tells what a block costs with everything on
(a tenth of its time or less, without optimization too).

Nobody has to listen for the rest: the tests measure the decay time in each band, the loudness of tails and
walls, the largest step between two samples while something changes, and count allocations and frees on the
callback thread.
