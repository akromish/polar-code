#!/bin/sh
set -eu

rust=1.101.0
rustup=1.29.4
zig=0.17.1
libclang=18.1.1
cmake=4.5.2
ninja=1.13.2

cd "$(dirname "$0")/.."

if [ "$(uname -s)" != Linux ]; then
  echo "This sets up Linux. On a Mac, run: brew install zig cmake" >&2
  exit 1
fi

missing=
for program in curl git sha256sum tar unzip xz flock; do
  command -v "$program" > /dev/null || missing="$missing $program"
done
if [ -n "$missing" ]; then
  echo "Install these first:$missing" >&2
  exit 1
fi

wheels=https://files.pythonhosted.org/packages
machine=$(uname -m)
case "$machine" in
  x86_64)
    zig_machine=x86
    rustup_sum=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13
    zig_sum=3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a
    libclang_sum=c533091d8a3bbf7460a00cb6c1a71da93bffe148f172c7d03b1c31fbf8aa2a0b
    libclang_url=$wheels/1d/fc/716c1e62e512ef1c160e7984a73a5fc7df45166f2ff3f254e71c58076f7c/libclang-$libclang-py2.py3-none-manylinux2010_x86_64.whl
    cmake_sum=5e0d6b0a0e2a1feef1d9e6d5b902cc50778adffd5f1b0117981a50da08cb01cb
    cmake_url=$wheels/fe/82/22f487c08968f1d3251f1afbe2dc2261f1bf3f92d99297f664868526a16c/cmake-$cmake-py3-none-manylinux2014_x86_64.manylinux_2_17_x86_64.whl
    ninja_sum=65a24341b5ac09fcadcc37082660be40a94174e51a937fabf6e2cae26225fa2c
    ninja_url=$wheels/6e/53/ebfed7b689c338dd8ebeec9c0730c8d56821292f14e2536e5f3ef1a05744/ninja-$ninja-py3-none-manylinux2014_x86_64.manylinux_2_17_x86_64.whl
    ;;
  aarch64)
    zig_machine=aarch64
    rustup_sum=62688ed6e38d7331725d3d7d6029811188350be85d74f07f6edf22929a8a9125
    zig_sum=a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795
    libclang_sum=54dda940a4a0491a9d1532bf071ea3ef26e6dbaf03b5000ed94dd7174e8f9592
    libclang_url=$wheels/3c/3d/f0ac1150280d8d20d059608cf2d5ff61b7c3b7f7bcf9c0f425ab92df769a/libclang-$libclang-py2.py3-none-manylinux2014_aarch64.whl
    cmake_sum=604b73941c2aea0996cdde82b60aaf010fc2b2af20a576d0ad1c60aa8f0accc2
    cmake_url=$wheels/95/0a/097d388b755be8a563693e054e60c5f7f4cecf010f189d7b962ff262679b/cmake-$cmake-py3-none-manylinux2014_aarch64.manylinux_2_17_aarch64.whl
    ninja_sum=d775a5e43e9088f507a6250d57fcf5678eb31268c545feb5064ffeee33735622
    ninja_url=$wheels/35/54/7368ce188625e39acc03ee362bb86cc9bfa6ad15e25c50889ae36e2889b3/ninja-$ninja-py3-none-manylinux2014_aarch64.manylinux_2_17_aarch64.whl
    ;;
  *)
    echo "There is no toolchain here for $machine." >&2
    exit 1
    ;;
esac

triple=$machine-unknown-linux-gnu
folder=${POLAR_CODE_TOOLCHAIN:-${XDG_CACHE_HOME:-$HOME/.cache}/polar-code/toolchain}
case "$folder" in
  /*) ;;
  *) echo "POLAR_CODE_TOOLCHAIN has to be a whole path." >&2; exit 64 ;;
esac
case "$folder" in
  *[!A-Za-z0-9/._-]*) echo "The toolchain cannot be in $folder: use a path of plain letters, set with POLAR_CODE_TOOLCHAIN." >&2; exit 1 ;;
esac

mkdir -p "$folder"
exec 8>> "$folder/setup.lock"
flock 8
work=$(mktemp -d "$folder/unfinished.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

fetch() {
  curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$work/$1" "$2"
  echo "$3  $work/$1" | sha256sum --check --quiet
}

get_zig() {
  [ ! -d "$folder/zig-$zig" ] || return 0
  fetch zig.tar.xz "https://ziglang.org/download/$zig/zig-$machine-linux-$zig.tar.xz" "$zig_sum"
  tar -xJf "$work/zig.tar.xz" -C "$work"
  mv -T "$work/zig-$machine-linux-$zig" "$folder/zig-$zig"
}

get_libclang() {
  [ ! -d "$folder/libclang-$libclang" ] || return 0
  fetch libclang.whl "$libclang_url" "$libclang_sum"
  unzip -q "$work/libclang.whl" -d "$work/libclang"
  mv -T "$work/libclang/libclang-$libclang.data/platlib/clang/native" "$folder/libclang-$libclang"
}

get_cmake() {
  [ ! -d "$folder/cmake-$cmake" ] || return 0
  fetch cmake.whl "$cmake_url" "$cmake_sum"
  unzip -q "$work/cmake.whl" -d "$work/cmake"
  chmod 755 "$work"/cmake/cmake/data/bin/*
  mv -T "$work/cmake/cmake/data" "$folder/cmake-$cmake"
}

get_ninja() {
  [ ! -d "$folder/ninja-$ninja" ] || return 0
  fetch ninja.whl "$ninja_url" "$ninja_sum"
  unzip -q "$work/ninja.whl" -d "$work/ninja"
  found=$(find "$work/ninja" -type f -name ninja)
  mkdir "$work/ninja-bin"
  mv "$found" "$work/ninja-bin/ninja"
  chmod 755 "$work/ninja-bin/ninja"
  mv -T "$work/ninja-bin" "$folder/ninja-$ninja"
}

get_rust() {
  export RUSTUP_HOME="$folder/rustup" CARGO_HOME="$folder/cargo"
  if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
    fetch rustup-init "https://static.rust-lang.org/rustup/archive/$rustup/$triple/rustup-init" "$rustup_sum"
    chmod 755 "$work/rustup-init"
    "$work/rustup-init" -y -q --no-modify-path --profile minimal --default-toolchain none
  fi
  "$CARGO_HOME/bin/rustup" -q toolchain install "$rust" --profile minimal --component clippy,rustfmt --no-self-update
}

echo "Setting up the toolchain in $folder"
running=
for part in zig libclang cmake ninja rust; do
  "get_$part" > "$work/$part.log" 2>&1 &
  running="$running $part:$!"
done
failed=
for one in $running; do
  part=${one%%:*}
  if ! wait "${one#*:}"; then
    echo "Could not set up $part:" >&2
    cat "$work/$part.log" >&2
    failed=1
  fi
done
[ -z "$failed" ] || exit 1

mkdir -p "$folder/bin"
wrap() {
  cat > "$work/$1" << WRAPPER
#!/bin/bash
arguments=()
for argument in "\$@"; do
  case "\$argument" in
    --target=$triple) argument=--target=$machine-linux-gnu ;;
    -Wl,--no-undefined-version) continue ;;
  esac
  arguments+=("\$argument")
done
exec "$folder/zig-$zig/zig" $2 "\${arguments[@]}"
WRAPPER
  chmod 755 "$work/$1"
  mv "$work/$1" "$folder/bin/$1"
}
wrap cc cc
wrap c++ c++
wrap ar ar

libc="$folder/zig-$zig/lib/libc/include"
clang="-nostdinc -isystem $folder/zig-$zig/lib/include"
for headers in "$zig_machine-linux-gnu" generic-glibc "$zig_machine-linux-any" any-linux-any; do
  clang="$clang -isystem $libc/$headers"
done

cat > "$work/env" << ENV
export RUSTUP_HOME="$folder/rustup" CARGO_HOME="$folder/cargo" RUSTUP_TOOLCHAIN=$rust
export PATH="$folder/bin:$folder/cargo/bin:$folder/zig-$zig:$folder/cmake-$cmake/bin:$folder/ninja-$ninja:\$PATH"
export ZIG_GLOBAL_CACHE_DIR="$folder/zig-cache"
export LIBCLANG_PATH="$folder/libclang-$libclang"
export CMAKE_GENERATOR=Ninja
export BINDGEN_EXTRA_CLANG_ARGS_$(echo "$triple" | tr - _)="$clang"
ENV
mv "$work/env" "$folder/env"

if [ ! -e vendor/ghostty/build.zig ]; then
  git submodule update --init --depth 1
fi

echo "Done. scripts/test.sh uses it by itself. For cargo in your own shell:"
echo "  . $folder/env"

packages=
command -v pkg-config > /dev/null || packages="$packages pkg-config"
if [ -z "$packages" ] && pkg-config --exists alsa; then
  exit 0
fi
echo
echo "The app and the speech engine also need ALSA's development files, which only root can install."
echo "On Ubuntu and Debian:"
echo "  sudo apt install$packages libasound2-dev"
