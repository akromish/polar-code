#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

if [ "$(uname -s)" != Linux ]; then
  exec scripts/one-at-a-time.sh cargo test --workspace "$@"
fi

toolchain=${POLAR_CODE_TOOLCHAIN:-${XDG_CACHE_HOME:-$HOME/.cache}/polar-code/toolchain}/env
if [ -r "$toolchain" ]; then
  . "$toolchain"
elif ! command -v cargo > /dev/null; then
  echo "There is no Rust here. Run scripts/setup-linux.sh first." >&2
  exit 1
fi

say_what_was_left_out() {
  echo "Not everything was tested. Left out on Linux:"
  if [ -z "$alsa" ]; then
    echo "  polar-code, polar-speech: need ALSA's development files (libasound2-dev) and pkg-config"
  fi
  echo "  polar-code: its window tests need a Mac"
  echo "  polar-browser: its test of a real web view needs a Mac"
}

alsa=
if command -v pkg-config > /dev/null && pkg-config --exists alsa; then
  alsa=1
fi

result=0
if [ -n "$alsa" ]; then
  scripts/one-at-a-time.sh cargo test --workspace "$@" || result=$?
else
  scripts/one-at-a-time.sh cargo test --workspace --exclude polar-code --exclude polar-speech "$@" || result=$?
fi

echo
say_what_was_left_out
if [ "$result" -eq 0 ]; then
  echo "Everything else passed."
else
  echo "The rest did not pass." >&2
fi
exit "$result"
