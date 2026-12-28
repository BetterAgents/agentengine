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
  A controller needs access to its input device, including write access for rumble.
- `fontconfig` supplies `fc-match` for letters missing from the fonts of the game.
  `agentengine film --clip` needs `ffmpeg` with `libx264`. A player needs no encoder.
- Only the packaged game opens the player's data in `$XDG_DATA_HOME` or, when unset, empty or relative,
  `$HOME/.local/share`. It keeps the saves in a folder named after the game.

## One run to prove it

On a Mac at the same commit, with nothing changed, run

```sh
CARGO_TARGET_DIR="$PWD/target" agentengine turn --long -- cargo run --release -p kits -- --prove ../mac
```

Copy `mac` without `games` to Linux. With little memory, build the test programs first with
`CARGO_BUILD_JOBS=1 agentengine turn --long -- cargo test --workspace --no-run`.
From the Linux checkout run

```sh
CARGO_TARGET_DIR="$PWD/target" agentengine turn --long -- cargo run --release -p kits -- --prove ../linux ../mac
```

Leave out `../mac` to check Linux alone. On a server, install `xvfb xauth` and the X11 libraries above and
put `xvfb-run -a -s '-screen 0 1600x1000x24'` before `cargo`. Only the exported players need a screen.
The shared target folder lets the new games reuse each other's builds.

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

Run `sh tools/inspect-linux-export.sh dist/PROGRAM` with `binutils` installed. It reads the ELF header,
the libraries linked directly and their required symbol versions. The highest numbered `GLIBC_` requirement
is a lower bound for this particular build. Test the archive on the oldest distribution and processor you
support. There, `ldd` should find every library. The window, driver, fonts and sound also load files at runtime.

## What was tried

Ubuntu 24.04.5 on ARM64 in a virtual machine with Mesa 25.2.8 and no graphics card. Both automatic selection
and `AGENTENGINE_GPU=software` chose lavapipe. With the driver hidden, both named the missing packages.
Without a display the workspace tests, physics with threads and the separate test of all starts passed.
For each of the 16 starts a new game stepped 60 ticks, showed its state, drew a picture, recorded 30 ticks,
played them back, ran its tests and produced an export.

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
