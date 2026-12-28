#!/bin/sh
set -eu

if [ "$#" -eq 0 ]; then
  echo "usage: scripts/one-at-a-time.sh <command> [arguments]" >&2
  exit 64
fi

if [ -n "${POLAR_CODE_HAS_TURN:-}" ]; then
  exec "$@"
fi

at_least_one() {
  if [ "$1" -lt 1 ]; then echo 1; else echo "$1"; fi
}

memory_gib() {
  if [ -r /proc/meminfo ]; then
    awk '/^MemTotal:/ { printf "%d\n", $2 / 1048576 + 0.5 }' /proc/meminfo
  else
    echo $(($(sysctl -n hw.memsize) / 1073741824))
  fi
}

default_turns() {
  by_cores=$((cores / 8))
  by_memory=$(($(memory_gib) / 7))
  if [ "$by_cores" -lt "$by_memory" ]; then
    at_least_one "$by_cores"
  else
    at_least_one "$by_memory"
  fi
}

try_lock() {
  if command -v flock >/dev/null 2>&1; then
    flock -n 9
  else
    lockf -s -t 0 9
  fi
}

take_turn() {
  waiting=
  while :; do
    turn=1
    while [ "$turn" -le "$turns" ]; do
      if [ "$turn" -eq 1 ]; then
        exec 9>>"$turn_file"
      else
        exec 9>>"$turn_file.$turn"
      fi
      if try_lock; then return; fi
      turn=$((turn + 1))
    done
    exec 9>&-
    if [ -z "$waiting" ]; then
      echo "Waiting for another worktree's check to finish." >&2
      waiting=1
    fi
    sleep 1
  done
}

compiles_before_it_runs() {
  [ "$1" = cargo ] && [ "${2:-}" = test ] || return 1
  for argument in "$@"; do
    case "$argument" in
      --) return 0 ;;
      --no-run | --doc | --help | -h) return 1 ;;
    esac
  done
}

cores=$(getconf _NPROCESSORS_ONLN)
turns=${POLAR_CODE_TURNS:-$(default_turns)}
if [ -d "$HOME/Library/Caches" ]; then
  caches=$HOME/Library/Caches
else
  caches=${XDG_CACHE_HOME:-$HOME/.cache}
fi
turn_file=${POLAR_CODE_TURN_FILE:-$caches/polar-code-checks.lock}
mkdir -p "$(dirname "$turn_file")"

if [ "$turns" -gt 1 ]; then
  share=$(at_least_one $((cores * 3 / 4)))
  export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$share}"
  export RUST_TEST_THREADS="${RUST_TEST_THREADS:-$(at_least_one $((cores / turns)))}"
fi

take_turn

if compiles_before_it_runs "$@"; then
  shift 2
  POLAR_CODE_HAS_TURN=1 nice -n 5 cargo test --no-run "$@"
  exec 9>&-
  exec cargo test "$@"
fi

export POLAR_CODE_HAS_TURN=1
exec nice -n 5 "$@"
