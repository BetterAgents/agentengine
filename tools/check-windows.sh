#!/bin/sh
# Type check everything for Windows on a Mac or on Linux, with options for clippy at the end.
# A mistake in C code, and everything that happens when a game runs, shows only on Windows. See docs/Windows.md.
exec sh "$(dirname "$0")/check-target.sh" windows x86_64-pc-windows-msvc "$@"
