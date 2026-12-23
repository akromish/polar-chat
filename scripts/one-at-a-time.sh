#!/bin/sh
set -eu

if [ "$#" -eq 0 ]; then
  echo "usage: scripts/one-at-a-time.sh <command> [arguments]" >&2
  exit 64
fi

if [ -z "${POLAR_CODE_HAS_TURN:-}" ]; then
  exec 9>>"${POLAR_CODE_TURN_FILE:-$HOME/Library/Caches/polar-code-checks.lock}"
  if ! lockf -s -t 0 9; then
    echo "Waiting for another worktree's check to finish." >&2
    lockf 9
  fi
  export POLAR_CODE_HAS_TURN=1
fi

exec "$@"
