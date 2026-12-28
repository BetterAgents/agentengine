#!/bin/sh
# On Ubuntu, besides the engine and lavapipe: xvfb xauth openbox x11-utils xdotool sway imagemagick
# cargo build -p agentengine-game --example cameras
# sh tools/check-linux-desktop.sh [path to the cameras executable]
set -eu
cd "$(dirname "$0")/.."
camera=${1:-${CARGO_TARGET_DIR:-target}/debug/examples/cameras}
if [ ! -x "$camera" ]; then
	echo "Cannot run $camera. Build it with cargo build -p agentengine-game --example cameras" >&2
	exit 1
fi
for tool in xvfb-run Xvfb xauth openbox xprop xdotool sway swaymsg import convert; do
	command -v "$tool" >/dev/null || { echo "Missing $tool. Install the packages at the top of $0" >&2; exit 1; }
done
camera=$(realpath "$camera")
cd crates/game
unset WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK I3SOCK
export AGENTENGINE_GPU=software
XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR
trap 'rm -rf "$XDG_RUNTIME_DIR"' EXIT
trap 'exit 1' HUP INT TERM

# Xvfb owns the only display that receives synthetic input.
timeout -k 5 180 xvfb-run -a -s '-screen 0 1280x800x24' bash -Eeu -s -- "$camera" <<'TEST'
dir=$XDG_RUNTIME_DIR
cleanup() {
	for pid in $(jobs -pr); do kill "$pid" 2>/dev/null || :; done
	wait
}
trap cleanup EXIT
trap 'echo "Desktop check failed at $BASH_COMMAND" >&2; tail -n 8 "$dir"/*.log >&2' ERR

# Wait for new submissions of the right size. The first one may still be in the compositor.
frames() {
	echo "$desktop: waiting for $1 x $2"
	local count
	count=$(timeout --foreground 35 tail --pid="$game" -n0 -s .1 -F "$dir/$desktop.csv" 2>/dev/null |
		grep -m 3 -E "^[0-9]+,[0-9]+,[^,]+,$1,$2," | wc -l)
	if [ "$count" -ne 3 ]; then
		tail -n 3 "$dir/$desktop.csv" >&2
		if [ "$desktop" = Wayland ]; then
			grep -E 'toplevel.*\.configure\(|\.set_window_geometry\(' "$trace" | tail -n 10 >&2
		fi
		return 1
	fi
}
picture() {
	# Sample the scene inside the window, away from borders, labels and the desktop.
	local colors
	colors=$(import -window "$1" png:- | convert - -gravity center -crop '60%x60%+0+0' \
		+repage -resize '32x32!' -colors 32 -format '%k' info:)
	echo "$desktop: $colors colors in the center"
	[ "$colors" -ge 8 ]
}
closed() {
	timeout --foreground 10 tail --pid="$game" -s .1 -f /dev/null
	wait "$game"
	echo "$desktop: closed"
}

mkfifo "$dir/ready"
exec 3<>"$dir/ready"
openbox --sm-disable --config-file /etc/xdg/openbox/rc.xml \
	--startup 'sh -c "echo ready > $XDG_RUNTIME_DIR/ready"' >"$dir/openbox.log" 2>&1 &
read -rt 10 -u 3 ready
# A nested output gives Sway a keyboard and a pointer even in a machine without input devices.
cat >"$dir/sway.conf" <<'CONFIG'
xwayland disable
output * mode 960x640
focus_follows_mouse no
# Keep decorations on the server. With "none" a client may draw its own title bar inside the requested size.
default_floating_border pixel 0
for_window [title="^Cameras$"] floating enable, resize set 400 256, move position center
exec echo "$WAYLAND_DISPLAY" "$SWAYSOCK" > "$XDG_RUNTIME_DIR/ready"
CONFIG
WLR_BACKENDS=x11 WLR_X11_OUTPUTS=1 WLR_RENDERER=pixman sway -c "$dir/sway.conf" >"$dir/sway.log" 2>&1 &
read -rt 10 -u 3 wayland SWAYSOCK
[[ -S $dir/$wayland && $SWAYSOCK == "$dir/"* && -S $SWAYSOCK ]]
export SWAYSOCK
# Sway is the first managed window. Leave part of the game in view when it loses focus.
read -r host < <(timeout --foreground 10 xprop -root -spy _NET_CLIENT_LIST | grep -m1 -oE '0x[[:xdigit:]]+')
xdotool windowmove "$host" 290 60

desktop=X11
# The example asks for 1280 by 720 logical units.
WINIT_X11_SCALE_FACTOR=0.75 "$1" --mute --root "$dir/$desktop" --frame-log "$dir/$desktop.csv" &
game=$!
frames 960 540
window=$(xdotool search --onlyvisible --all --pid "$game" --name '^Cameras$')
xdotool windowactivate --sync "$window" windowsize "$window" 512 320 windowmove "$window" 100 100
frames 512 320
xdotool key F11
frames 1280 800
picture "$window"
xdotool key F11
frames 512 320
# A captured pointer cannot leave this window, except while the other window has focus.
for focus in "$window" "$host" "$window"; do
	xdotool windowactivate --sync "$focus"
	frames 512 320
	xdotool mousemove 0 0
	at=$(xdotool getmouselocation --shell | grep '^X=')
	if [ "$focus" = "$window" ]; then [ "$at" != X=0 ]; else [ "$at" = X=0 ]; fi
done
xdotool key alt+F4
closed

desktop=Wayland
xdotool windowactivate --sync "$host" mousemove --window "$host" 480 320
trace=$dir/wayland.log
env -u DISPLAY WAYLAND_DISPLAY="$wayland" WAYLAND_DEBUG=client "$1" --mute --root "$dir/$desktop" \
	--frame-log "$dir/$desktop.csv" 2>"$trace" &
game=$!
frames 400 256
xdotool mousemove --window "$host" 470 320
swaymsg -q "[pid=$game] resize set 360 220, move position center"
frames 360 220
swaymsg -q 'focus parent'
frames 360 220
swaymsg -q "[pid=$game] focus"
frames 360 220
xdotool mousemove --window "$host" 540 330 key F11
frames 960 640
picture "$host"
xdotool key F11
frames 360 220
swaymsg -q 'output * scale 2'
frames 720 440
# Sway's kill command sends xdg_toplevel.close to this client.
swaymsg -q "[pid=$game] kill"
closed
awk '
	/zwp_locked_pointer_v1.*\.locked\(/ && !stage { stage=1 }
	/wl_keyboard.*\.leave\(/ && stage==1 { stage=2 }
	/zwp_locked_pointer_v1.*\.destroy\(/ && stage==2 { stage=3 }
	/wl_keyboard.*\.enter\(/ && stage==3 { stage=4 }
	/zwp_locked_pointer_v1.*\.locked\(/ && stage==4 { stage=5 }
	/zwp_relative_pointer_v1.*\.relative_motion\(/ && stage==5 { stage=6 }
	/xdg_toplevel.*\.close\(/ && stage==6 { stage=7 }
	END {
		if (stage!=7) print "Wayland got through", stage+0, "of 7 events (lock, leave, free, enter, lock, motion, close)"
		exit (stage!=7)
	}
' "$trace"
echo 'X11 and Wayland passed. Check smooth motion and changes between real displays by hand.'
TEST
