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

Linux on x86-64 has only been type checked. Rosetta translates instructions on ARM64 and cannot prove
that a game works on an x86-64 processor. No real graphics card has been tested on Linux.

## By hand

- Run the proof on AMD, Intel and NVIDIA with `AGENTENGINE_GPU` unset. Record the driver and card.
  Check the pictures in motion and look for missing shadows, flicker and black frames.
- On X11 and Wayland drag the window between screens of different scales, resize, minimise, switch to full screen
  and back. Alt+Tab while the mouse is captured. Check even turns and that the pointer is free outside the game.
- Type with an input method, copy and paste text in both directions, check fallback fonts, change keys and restart.
  Listen for clicks or delay, unplug headphones, plug a controller back in and feel both motors.
- Try the native export on a Steam Deck in desktop and gaming modes. Check the icon, controller hints, sleep,
  wake and saves. Try the same game exported on Windows through Proton, including its first launch and a replay.
  Record the Steam runtime and Proton version separately.
