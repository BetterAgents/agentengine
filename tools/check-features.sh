#!/usr/bin/env bash
# The crate `game` with what a game can switch on and no other check builds: rooms over the network, voice and mods.
# With `--no-run` only what the next run can go on from.
set -euo pipefail
game="-p agentengine-game --lib"
all=mods,voice,p2p
tests="mods:: net:: sound:: speak:: voice::"
# These seven take four times as long as all others together, so they wait for the night like `at_night!`.
[ "${AGENTENGINE_TESTS:-}" = all ] || tests="$tests --skip mods::runner::tests::extreme::"
failed=0
# Alone too, because each one can hide that another lacks something.
for features in p2p $all; do
  # shellcheck disable=SC2086
  cargo clippy $game --no-deps --features $features -- -D warnings || failed=1
done
# shellcheck disable=SC2086
if [ "${1:-}" = --no-run ]; then
  cargo test $game --features $all --no-run || failed=1
else
  cargo test $game --features $all --no-fail-fast -- $tests || failed=1
fi
exit $failed
