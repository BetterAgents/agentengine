#!/usr/bin/env bash
# Ask the gate what the checks on GitHub have to run, for ci.yml. The answer goes to stdout, the question to stderr.
#
# A pull request runs all that it reaches. The merge queue compiles everything and runs the tests of what was changed
# itself. After the merge `main` runs all that was reached since it last passed. So a mistake stays red until it is
# repaired, whatever is merged after it.
set -euo pipefail
gate=${GATE:-./gate}
here=repos/$GITHUB_REPOSITORY
runs=$here/actions/workflows/ci.yml/runs

# The commit as which the pull request with the number $1 has passed. Its first parent was `main` at that time.
tested() {
  local head run commit
  head=$(gh api "$here/pulls/$1" --jq .head.sha) && [ -n "$head" ] || return 1
  run=$(gh api "$runs?event=pull_request&status=success&head_sha=$head" --jq '.workflow_runs[0].id // empty') || return 1
  [ -n "$run" ] || return 1
  commit=$(gh api "$here/actions/runs/$run/jobs?per_page=100" \
    --jq '.jobs[].name | select(startswith("changes ")) | ltrimstr("changes ")') && [ -n "$commit" ] || return 1
  git fetch -q --depth=2 origin "$commit" || return 1
  echo "$commit"
}

case $GITHUB_EVENT_NAME in
push)
  green=$(gh api "$runs?branch=main&event=push&status=success&per_page=1" --jq '.workflow_runs[0].head_sha // empty') ||
    green=
  if [ -z "$green" ] || ! git fetch -q --depth=1 origin "$green"; then
    echo "No commit of main that has passed was found, so only the last merge is checked" >&2
    green=$BEFORE
    git fetch -q --depth=1 origin "$green"
  fi
  set -- "$green" --main
  # Nothing is new if the pull request was checked on top of that very commit. On top of another one, which may have
  # been broken, its check proves too little.
  if number=$(gh api "$here/commits/$GITHUB_SHA/pulls" --jq '.[0].number // empty') && [ -n "$number" ] &&
    commit=$(tested "$number") && [ "$(git rev-parse "$commit^1")" = "$(git rev-parse "$green")" ]; then
    set -- "$@" --tested "$commit"
  fi
  ;;
merge_group)
  set -- HEAD^1 --queue
  number=${GITHUB_REF##*/pr-}
  if commit=$(tested "${number%%-*}"); then
    set -- "$@" --tested "$commit"
  else
    echo "The check of the pull request was not found, so nothing is left out for it" >&2
  fi
  ;;
# To try the builds that `main` keeps.
workflow_dispatch) set -- HEAD^1 --main ;;
*) set -- HEAD^1 ;;
esac
echo "$@" >&2
exec "$gate" jobs "$@"
