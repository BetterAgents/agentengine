#!/bin/sh
# Type check everything for Linux on a Mac, with options for clippy at the end.
# This does not check C code, link libraries or start a game.
exec sh "$(dirname "$0")/check-target.sh" linux x86_64-unknown-linux-gnu "$@"
