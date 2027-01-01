#!/usr/bin/env bash
# The crate `game` with what a game can switch on and no other check builds: rooms over the network, voice and mods.
#
#   check-features.sh          all, and the builds for players of games with these, as every night
#   check-features.sh mods     the tests of mods, about half of the time
#   check-features.sh rooms    clippy, the build for players, and the tests of rooms, sound and voice
#   check-features.sh keep     only what the next runs can go on from
set -euo pipefail
game="-p agentengine-game --lib"
all=mods,voice,p2p
part=${1:-all}
rooms="net:: sound:: speak:: voice::"
case $part in
all) tests="mods:: $rooms" ;;
mods) tests="mods::" ;;
rooms) tests=$rooms ;;
keep) tests="" ;;
*) echo "no part \`$part\`: all, mods, rooms or keep" >&2 && exit 2 ;;
esac
failed=0
if [ "$part" != mods ]; then
  # Rooms alone too, because mods can hide that they lack something.
  for features in p2p $all; do
    # shellcheck disable=SC2086
    cargo clippy $game --no-deps --features $features -- -D warnings || failed=1
  done
  # What a game gets by `--export`, with the features of a new one. Nothing else builds it, so every export can fail unseen.
  # shellcheck disable=SC2086
  cargo check $game --no-default-features --features packaged,physics,physics-flat || failed=1
fi
if [ "$part" = all ]; then
  # The same for games with more, and each alone, because one can hide what another lacks. Only the night has the time.
  for features in $all multiplayer voice mods; do
    # shellcheck disable=SC2086
    cargo check $game --no-default-features --features packaged,physics,physics-flat,$features || failed=1
  done
fi
# These seven take four times as long as all others together, so they wait for the night like `at_night!`.
[ "${AGENTENGINE_TESTS:-}" = all ] || skip="--skip mods::runner::tests::extreme::"
# shellcheck disable=SC2086
if [ "$part" = keep ]; then
  cargo test $game --features $all --no-run || failed=1
else
  cargo test $game --features $all --no-fail-fast -- $tests ${skip:-} || failed=1
fi
exit $failed
