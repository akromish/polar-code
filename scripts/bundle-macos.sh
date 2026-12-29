#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-target}"
bundle="$target/bundle/Polar Code.app"
contents="$bundle/Contents"
plist="$contents/Info.plist"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
sign_as="${POLAR_CODE_SIGN_AS:--}"

cargo build --release --package polar-code
scripts/build-hosts.sh

rm -rf "$bundle"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp "$target/release/polar-code" "$contents/MacOS/polar-code"
cp crates/app/assets/brand/AppIcon.icns "$contents/Resources/AppIcon.icns"
cp LICENSE "$contents/Resources/LICENSE"
cp -R "$target/hosts" "$contents/Resources/hosts"
python3 scripts/notices.py "$contents/Resources/Third-Party Licenses.txt"
rust_licenses="$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html"
if [ -f "$rust_licenses" ]; then
  cp "$rust_licenses" "$contents/Resources/Rust Library Licenses.html"
else
  echo "This Rust has no COPYRIGHT-library.html, so the app goes without the Rust library's licenses." >&2
fi
cp crates/app/Info.plist "$plist"

put() {
  plutil -insert "$1" "$2" "$3" "$plist"
}

sign() {
  if [ "$sign_as" = "-" ]; then
    codesign --force --sign - "$@"
  else
    codesign --force --options runtime --timestamp --sign "$sign_as" "$@"
  fi
}

put CFBundleIdentifier -string "${POLAR_CODE_BUNDLE_ID:-dev.polarcode.app}"
put CFBundleName -string "Polar Code"
put CFBundleDisplayName -string "Polar Code"
put CFBundleExecutable -string "polar-code"
put CFBundleIconFile -string "AppIcon"
put CFBundlePackageType -string "APPL"
put CFBundleInfoDictionaryVersion -string "6.0"
put CFBundleShortVersionString -string "$version"
put CFBundleVersion -string "$version"
put LSApplicationCategoryType -string "public.app-category.developer-tools"
put NSPrincipalClass -string "NSApplication"

for host in "$contents"/Resources/hosts/*-apple-darwin/polar-code-host; do
  sign "$host"
done
if [ "$sign_as" = "-" ]; then
  sign "$bundle"
else
  sign --entitlements crates/app/Entitlements.plist "$bundle"
fi
codesign --verify --strict "$bundle"
echo "$bundle"
