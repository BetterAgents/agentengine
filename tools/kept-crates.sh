#!/usr/bin/env bash
# Go on with the crates of the engine as `main` has built them, for the checks on GitHub.
#
# Cargo builds a crate again if one of its files is newer than the build, and a checkout makes all files new. So all
# files become old here but those that differ from the commit of the build. A local worktree does the same.
#
#   kept-crates.sh files PART   the paths for the cache, as an output of a step
#   kept-crates.sh take PART    after the cache was restored
#   kept-crates.sh keep PART    before it is saved
set -euo pipefail
case $2 in
lint-linux) folders="target/linux/debug target/linux/x86_64-unknown-linux-gnu/debug" ;;
lint-windows) folders="target/windows/debug target/windows/x86_64-pc-windows-msvc/debug" ;;
*) folders=target/debug ;;
esac
commit=target/kept-commit
own() {
  local folder name
  for folder in $folders; do
    for name in 'agentengine*' freetype-sys ember lantern skirmish valley kits recipes; do
      echo "$folder/build/$name"
    done
  done
}

case $1 in
files)
  echo "files<<END"
  echo "$commit"
  own
  echo END
  ;;
take)
  if [ -s "$commit" ] && git fetch -q --depth=1 origin "$(cat "$commit")"; then
    from=$(cat "$commit")
    find . \( -path ./target -o -path ./.git \) -prune -o \( -type f -o -type d \) -print0 | xargs -0 touch -d 2001-01-01
    changed=0
    while IFS= read -r -d '' file; do
      changed=$((changed + 1))
      # Of a file that is gone, the folder tells it to a build script that looks at the folder.
      [ -e "$file" ] && touch "$file"
      while [ "$file" != "$(dirname "$file")" ] && file=$(dirname "$file") && [ "$file" != . ]; do
        [ -d "$file" ] && touch "$file"
      done
    done < <(git diff --name-only --no-renames -z "$from" HEAD)
    echo "Goes on from $from, with $changed other files"
  else
    echo "Nothing is kept, so all crates are built"
    # shellcheck disable=SC2046
    rm -rf $(own)
  fi
  rm -f "$commit"
  ;;
keep)
  # The large test program of `game` changes with nearly every merge.
  for unit in target/debug/build/agentengine-game/*; do
    compgen -G "$unit/fingerprint/test-lib-*" > /dev/null && rm -rf "$unit"
  done
  for folder in $folders; do
    find "$folder"/build -name '*.rcgu.o' -delete
  done
  git rev-parse HEAD > "$commit"
  # No part has built all of them, and `du` fails for a folder that is not there.
  # shellcheck disable=SC2046
  { du -shc $(own) 2> /dev/null || true; } | tail -1
  ;;
esac
