#!/usr/bin/env bash
# The crate `game` with what a game can switch on and no other check builds: rooms over the network, voice and mods.
#
#   check-features.sh          both parts
#   check-features.sh lint     clippy
#   check-features.sh test     the tests of these parts
#   check-features.sh keep     only what the next runs can go on from
set -euo pipefail
game="-p agentengine-game --lib"
all=mods,voice,p2p
part=${1:-both}
tests="mods:: net:: sound:: speak:: voice::"
# These seven take four times as long as all others together, so they wait for the night like `at_night!`.
[ "${AGENTENGINE_TESTS:-}" = all ] || tests="$tests --skip mods::runner::tests::extreme::"
failed=0
if [ "$part" != test ]; then
  # Rooms alone too, because mods can hide that they lack something.
  for features in p2p $all; do
    # shellcheck disable=SC2086
    cargo clippy $game --no-deps --features $features -- -D warnings || failed=1
  done
fi
# shellcheck disable=SC2086
case $part in
keep) cargo test $game --features $all --no-run || failed=1 ;;
both | test) cargo test $game --features $all --no-fail-fast -- $tests || failed=1 ;;
esac
exit $failed
