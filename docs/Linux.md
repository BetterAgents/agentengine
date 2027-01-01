# Linux

The engine draws with Vulkan. A game for an agent needs neither a window nor a sound device.
On a computer without a graphics card, Mesa's lavapipe draws on the processor.

## From a checkout

Install [Rust](https://rustup.rs). The checkout selects the version. On Ubuntu 24.04 install these packages.

```sh
sudo apt install build-essential git pkg-config libasound2-dev libudev-dev libvulkan1 vulkan-tools mesa-vulkan-drivers
cargo install --locked --path crates/cli
export AGENTENGINE_GPU=software  # for lavapipe, also when a card is present
agentengine doctor
```

For a card, install its Vulkan driver and unset `AGENTENGINE_GPU`. `vulkaninfo --summary` should name the card.
Mesa may call lavapipe `llvmpipe`. On a server without a login session, give `XDG_RUNTIME_DIR` a private folder
owned by the user, with mode 700. Pictures work with both `DISPLAY` and `WAYLAND_DISPLAY` unset.

```sh
engine=$PWD
cd ..
agentengine new example --start puzzle --engine "$engine"
cd example
agentengine run "step 60; inspect; shot"
agentengine record first.replay "step 30"
agentengine film "step 60" strip.png --clip video.mp4  # optional, needs ffmpeg
agentengine quit
agentengine replay first.replay
agentengine test
cargo run -- --export dist
```

When the tool says a build goes on, `agentengine wait` gets the answer. `--no-gpu` is for steps without pictures.
With software Vulkan, `critic` times simulation ticks. To judge how fast a card draws, run it on that card.

## With little space

On a fresh Ubuntu 24.04 ARM64 root filesystem, a game made with `agentengine new example --space` built,
stepped 60 ticks and drew a 1280×720 picture. The limit was 8 GB of memory without swap, on a 10 GB disk.
The peak memory charge was 5.25 GB. The system, Rust, Cargo, engine source, tool and game together took
3.76 GB on disk after the picture. That is for one game, without the tests of the whole engine.

Use the minimal rustup profile, the Rust version in `rust-toolchain.toml` and a copy of the engine source.
The trial used these settings before installing the tool and building the game.

```sh
export CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0
export AGENTENGINE_GPU=software LP_NUM_THREADS=3
```

## Reuse a build in another worktree

`agentengine worktree NAME` tries to clone a small file between the two folders first. On Btrfs or
XFS with reflinks enabled, the copies can share blocks until one changes. Each worktree has its own
`target`. On ext4 or across file systems a plain copy takes space immediately. The tool copies at
most 20 GB this way and must leave 15 GiB free on the destination. If the build will not fit, it
skips the copy and says why. You can still build in the new worktree when there is room.

### When space runs low

1. Check `df -h . ..` for the checkout and its parent. For a worktree elsewhere, check its parent too.
   Below 15 GiB a short turn warns and `agentengine turn --long` refuses by default.
   `AGENTENGINE_FREE_GB` sets this threshold. Zero disables it. The gate and plain copies have their own limits.
2. Use `git worktree list` and `agentengine turn` to find a finished worktree of yours on that disk.
   Save any logs you need from its `target`. The size shown can include blocks shared with other copies.
3. From another checkout, `agentengine worktree --clean NAME` removes that worktree's `target`, and the
   cooked files of its games.
   The branch must be merged and the worktree clean, with no job there, no busy Cargo lock and no
   build activity in the last 24 hours. A command keeps its worktree lock even if its quiet time
   runs out or it uses another line. Cleanup refuses links and mount points, including bind mounts.
   A squash counts when the whole change matches a commit on `main`. The tool checks local history
   and leaves the build alone if it cannot establish the merge.
   Only `--clean` reserves the linked worktree's Git index and missing Cargo profile locks.
   An existing `index.lock` or a custom `GIT_INDEX_FILE` stops cleanup. Suggestions take neither reservation.
   Leave the checkout idle until cleanup finishes. The tool checks Git again after inspecting the build
   and checks each recorded file's identity, size and timestamps before removing it. Concurrent edits can
   fall between checks or within the file system's clock resolution. If removal stops, earlier files can
   already be gone.
   Ctrl-C and SIGTERM let cleanup release its locks. After a crash, power loss or SIGKILL, use
   `git rev-parse --git-path index.lock` in the affected worktree. Before removing any stale lock,
   verify that neither Git nor cleanup is running there and that the lock belongs to the interrupted operation.
4. If cleanup was refused, choose another finished build. Check `df` again before retrying the job.

Keep individual object files with their build for backtraces. `--remove` deletes the whole worktree,
including ignored files. It first refuses for saved games and the like in `.x`, and names them. See `agentengine help worktree` for both commands.

## On a desktop

- For `agentengine run --window`, use Wayland or X11. On a small Ubuntu installation add
  `libwayland-client0 libwayland-cursor0 libxkbcommon0` for Wayland and
  `libx11-xcb1 libxkbcommon-x11-0 libxi6 libxcursor1 libxrandr2 libxfixes3 libxinerama1` for X11.
  The clipboard needs Wayland data control, XWayland or X11.
- ALSA plays sound. With PipeWire use `pipewire-alsa`. Without an output the mixer advances in silence.
  The player needs read and write access to the controller's input device. Some drivers expose only
  `FF_RUMBLE`. The current version of gilrs does not enable the motors on those.
- `fontconfig` supplies `fc-match` for letters missing from the fonts of the game.
  `agentengine film --clip` needs `ffmpeg` with `libx264`. A player needs no encoder.
- Only the packaged game opens the player's data in `$XDG_DATA_HOME` or, when unset, empty or relative,
  `$HOME/.local/share`. It keeps the saves in a folder named after the game.

## One run to prove it

On a Mac at the same commit, with nothing changed, run

```sh
CARGO_TARGET_DIR="$PWD/target" agentengine turn --long -- cargo run --release -p kits -- --prove ../mac
```

Copy `mac` without `games` to Linux. From the Linux checkout run

```sh
CARGO_TARGET_DIR="$PWD/target" agentengine turn --long -- cargo run --release -p kits -- --prove ../linux ../mac
```

Leave out `../mac` to check Linux alone. On a server, install `xvfb xauth` and the X11 libraries above and
put `xvfb-run -a -s '-screen 0 1600x1000x24'` before `cargo`. Only the exported players need a screen.
The shared target folder lets the new games reuse each other's builds.

The test that checks build reuse needs **more than 10.5 GiB free** on the file system for temporary
files, even after the other builds. If necessary, set `TMPDIR` to a private folder on a larger file
system that allows running programs.

Building `kits` for this proof takes much more memory than building one game. On Ubuntu ARM64 with
28 GiB and no swap, Linux killed the compiler at 26.8 GiB of resident memory in the usual release build.
On an ARM64 Mac the same build finished. A sample during the build showed 37 GiB for the compiler alone.

To fit the build in 28 GiB, compile the test programs one job at a time. Then build `kits` with two
jobs and a lower optimisation level. The compiler peaked at 24.5 GiB with these settings. The engine
and exported games keep their usual settings.

```sh
export CARGO_TARGET_DIR="$PWD/target" CARGO_INCREMENTAL=0 RUST_TEST_THREADS=2
CARGO_BUILD_JOBS=1 agentengine turn --long -- cargo test --workspace --no-run
option=profile.release.package.kits.opt-level=1
CARGO_BUILD_JOBS=2 agentengine turn --long -- cargo --config "$option" build --release --locked -p kits
agentengine turn --long -- env -u CARGO_BUILD_JOBS \
  cargo --config "$option" run --release -p kits -- --prove ../linux ../mac
```

Read `linux/report.txt` and the output of any `BAD` step in `linux/outputs`. Every state in `hashes.txt`
must agree to the last bit and each recording from the Mac must play to its end. To find a difference, save
both games at the first differing tick and use `agentengine compare A B`. Compare `pictures/*-difference.png`
by eye. Two drivers can round colors differently. `-player` only proves that the game stayed open for eight seconds.

On a Mac, `sh tools/check-linux.sh` type checks Rust for x86-64 Linux. It cannot check C code, linking or play.
For a virtual desktop install `xvfb xauth openbox x11-utils xdotool sway imagemagick` and the desktop libraries.
Run `cargo build -p agentengine-game --example cameras` and `sh tools/check-linux-desktop.sh`.
This opens X11 inside Xvfb and a Wayland desktop inside that. All key and mouse events stay there.

## A folder for players

Send the whole `dist`, for example with `tar -czf player.tar.gz dist` to keep the program executable.
For a game with maps, keep `map-shaders.json` and the `far` folder beside `assets.pack`.
The program starts from any directory. The title comes from the game settings. The `identifier` under
`[package.metadata.bundle]` in `Cargo.toml` names the desktop entry and the 512 pixel PNG. Give it a name
such as `org.example.Game`. Put `icon.png` beside `Cargo.toml` or in `assets`, or let the engine make an icon.

For a place in the applications menu, unpack the folder where it will stay. Inside it, replace
`org.example.Game` with the name before `.desktop` and make two links.

```sh
id=org.example.Game
case $XDG_DATA_HOME in
  /*) data=$XDG_DATA_HOME ;;
  *)  data=$HOME/.local/share ;;
esac
apps=$data/applications
icons=$data/icons/hicolor/512x512/apps
mkdir -p "$apps" "$icons" &&
  ln -sT -- "$PWD/$id.png" "$icons/$id.png" &&
  ln -sT -- "$PWD/$id.desktop" "$apps/$id.desktop"
```

The launcher uses `/bin/sh` and `readlink -e` to find the original folder. If the desktop gives no local
filename for [`%k`](https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html), it
follows the link in `applications`. Remove both links to uninstall or make them again after a move.
If nothing opens from the menu, start the program in a terminal to read its error and suggested fix.

### Which systems can run it

The computer that builds the game sets its library requirements. With `readelf` from `binutils` installed,
the export tells the highest numbered `GLIBC_` version in the program. An older glibc cannot start it.
Run `sh tools/inspect-linux-export.sh dist/PROGRAM` to see the processor, loader, libraries and symbol versions.

The ARM64 player built on Ubuntu 24.04 needs **glibc 2.39 or newer**. It links to `libasound.so.2`,
`libudev.so.1`, `libstdc++.so.6`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6` and the ARM64 loader.
On Ubuntu, `libudev` also needs `libcap.so.2`. The window, Vulkan driver, fonts and sound load more files
at runtime. Check the desktop packages above and run `ldd` on your own player on the destination system.

[Debian 13](https://packages.debian.org/trixie/libc6) has glibc 2.41.
[Debian 12](https://packages.debian.org/bookworm/libc6) has 2.36 and
[Ubuntu 22.04](https://packages.ubuntu.com/jammy/arm64/libc6) has 2.35. Those last two are too old for
this build. [Steam Linux Runtime 3 (sniper)](https://repo.steampowered.com/steamrt3/images/latest-public-stable/com.valvesoftware.SteamRuntime.Platform-amd64%2Ci386-sniper.manifest.dpkg)
ships glibc 2.31 for x86. Build for the processor of the player, on the oldest system you support or
in the matching [Steam Runtime SDK](https://github.com/ValveSoftware/steam-runtime), then try the archive there.

## What was tried

Ubuntu 24.04.5 on ARM64 in a virtual machine with Mesa 25.2.8 and no graphics card. Both automatic selection
and `AGENTENGINE_GPU=software` chose lavapipe. With the driver hidden, both named the missing packages.
Without a display the workspace tests, physics with threads and the separate test of all starts passed.
For each of the 16 starts a new game stepped 60 ticks, showed its state, drew a picture, recorded 30 ticks,
played them back, ran its tests and produced an export.

On ARM64 macOS and Ubuntu the 2,088 state hashes matched byte for byte. That covers 261 games and
scenes at eight ticks each, through tick 600. Linux replayed all four Mac recordings to the end.
All 16 exported players opened on a virtual X11 display and stayed open for eight seconds.

Of the 20 pairs of pictures, three looked the same to `agentengine compare`. The other 17 had pixels
that differed by more than 3 in at least one channel. Ground textures looked softer on lavapipe, and
some 3D surfaces showed dark speckles along the edges of triangles.

On virtual screens, X11 with Openbox and native Wayland with Sway both resized, changed scale, went full
screen and back, took and lost focus, captured and released the mouse, and closed. Clipboard text passed
both ways on each. Fontconfig found a Cyrillic font. A virtual controller sent buttons, sticks and both
triggers, including a first full press after plugging it in. It received rumble commands. Sound advanced
in silence and played into ALSA and a PipeWire monitor at 48 kHz. A one-second H.264 clip had 60 frames
at 1280×720.

The same archive started on Ubuntu 24.04.5 and in a Debian 13 user space on the same ARM64 kernel.
Both ran 60 ticks without a window, drew with lavapipe in X11 and launched from the menu with the icon.
The exported player also drew on Wayland on Ubuntu. With the ARM64 libraries from Steam Linux Runtime 4
it ran 60 ticks without graphics. The virtual machine denied the Steam launcher's request for a user
namespace, so the Steam client and its container still need a trial.

On the same commit the ARM64 compiler in Ubuntu built `kits` for `x86_64-unknown-linux-gnu`.
Only `kits --hashes` ran for x86-64 under Rosetta on an Apple processor.
All 2,088 lines matched the two ARM64 files byte for byte.
That run did not draw pictures or open a window. No physical x86-64 processor or real graphics
card has been tested on Linux.

## Dark speckles in sunlight

On a new driver try `cargo run -p agentengine-gpu --example shadow_edges` first. On Linux the proof
includes it as `shadow-edges`. A lit diagonal warns that the sun can leave dark speckles between
triangles. The proof saves the counts in `outputs/shadow-edges.txt` and continues.

The [probe](../crates/gpu/examples/shadow_edges.rs) draws two triangles. Each pixel sums one or two
copies of 1 and divides by the count. Red marks a difference from a neighbour, green a value other
than 1. The picture should be black. On Metal it was. On lavapipe 25.2.8 the differences lit 32
pixels on the diagonal and none elsewhere, even though every covered pixel had the right value.

- The [WGSL check](https://www.w3.org/TR/WGSL/#uniformity-statements) “assumes a return to uniform control flow”
  after an `if` or loop whose only outcome is to go on to the next statement. That is where the probe takes
  [derivatives](https://www.w3.org/TR/WGSL/#derivatives). Inside a branch that some pixels skip the
  result is an “indeterminate value”.
- The probe enters the loop together and all paths leave through its declared merge block. In
  [SPIR-V](https://registry.khronos.org/SPIR-V/specs/unified1/SPIRV.html#UniformControlFlow)
  “control flow reconverges to be uniform at that merge block”. Both fine derivatives are in it.
  [Vulkan](https://docs.vulkan.org/spec/latest/chapters/shaders.html#shaders-derivative-operations)
  requires uniform control flow across the primitive here, with helpers for neighbours outside
  the triangle. Even without maximal reconvergence, the permission to
  ignore [helpers](https://docs.vulkan.org/spec/latest/chapters/shaders.html#shaders-helper-invocations)
  applies to group operations “other than derivative and quad group operations”. The probe exposes
  a fault in this version of lavapipe.
- Early returns that bypass the merge have no such guarantee. With [maximal reconvergence](https://github.khronos.org/SPIRV-Registry/extensions/KHR/SPV_KHR_maximal_reconvergence.html#_divergence),
  “function call return acts as reconvergence point” and [helpers](https://docs.vulkan.org/spec/latest/chapters/shaders.html#shaders-helper-invocations)
  “must remain active for all instructions” in their quad's lifetime. The engine does not request
  this mode.

In the [sun filter](../crates/gpu/shaders/include/soft.wgsl), `soft_map` and `soft_shadow` now each
have one return. In the generated SPIR-V both return at their declared merge blocks, before
`quad_mean` takes the two fine derivatives. Neither function now relies on an early return to
bring neighbouring pixels back together. No picture has been shown to improve. On lavapipe
the Ember and Valley pictures still matched their earlier versions byte for byte, speckles
included. No real Vulkan card was tried.

On an Apple M5 Pro the Mac pictures kept every bit. One quiet run at 1920×1080 with four samples
per pixel and a 4096 shadow map timed the solid pass on the GPU, where the shader applies the shadows.
With the original 10 search and 20 filter samples the median went from 0.8048 to 0.8042 ms (−0.08%).
With 6 and 12 it went from 0.6000 to 0.6017 ms (+0.25%, about 1.6 µs). The percentages are the
median changes across 60 pairs, alternating which version drew first.

In a separate trial the shader worked out both paths before choosing one with `select`. At 1280×720,
counting pixels whose mean RGB was more than 10 of 255 darker than on Metal, Ember went from 1,542
to 139 and Valley from 5,705 to 93. In Ember 138 of the remaining pixels had a contrast above 10 in
their 3×3 neighbourhood on Metal. Their exact cause is unknown. The trial does extra texture reads.

## By hand

- Run the proof on AMD, Intel and NVIDIA with `AGENTENGINE_GPU` unset. Record the driver and card.
  Record the `shadow-edges` counts. Enlarge `pictures/ember.png` around the legs below the menu
  and the pot on the right, and `pictures/valley.png` around the figure in the middle. Look for
  dark single pixels tracing triangles, even when the probe was black.
  Check the pictures in motion and look for missing shadows, flicker and black frames.
- On X11 and Wayland drag the window between screens of different scales, resize, minimise, switch to full screen
  and back. Alt+Tab while the mouse is captured. Check even turns and that the pointer is free outside the game.
- Type with an input method, copy and paste text in both directions, check fallback fonts, change keys and restart.
  Listen for clicks or delay, unplug headphones, plug a controller back in and feel both motors.
- Try the native export on a Steam Deck in desktop and gaming modes. Check the icon, controller hints, sleep,
  wake and saves. Try the same game exported on Windows through Proton, including its first launch and a replay.
  Record the Steam runtime and Proton version separately.
