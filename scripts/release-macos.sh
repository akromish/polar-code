#!/bin/sh
set -eu

usage() {
  cat >&2 <<'USAGE'
usage: scripts/release-macos.sh [--unsigned]

Builds the Mac app and zips it for a GitHub release. Uploads nothing to GitHub.

Signed and notarized by Apple, set both of these:
  POLAR_CODE_SIGN_AS         "Developer ID Application: Name (TEAMID)"
  POLAR_CODE_NOTARY_PROFILE  the name given to `xcrun notarytool store-credentials`

With --unsigned neither is needed, but macOS stops the app on other Macs until
its user allows it in System Settings, Privacy & Security.
USAGE
  exit 64
}

fail() {
  echo "$1" >&2
  exit 1
}

signed=yes
case "$#:${1:-}" in
  0:) ;;
  1:--unsigned) signed=no ;;
  *) usage ;;
esac

cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || fail "The Mac app can only be built on a Mac."

if [ "$signed" = yes ]; then
  [ -n "${POLAR_CODE_SIGN_AS:-}" ] && [ -n "${POLAR_CODE_NOTARY_PROFILE:-}" ] || usage
  case "$POLAR_CODE_SIGN_AS" in
    "Developer ID Application: "*) ;;
    *) fail "Apple only notarizes an app signed with a \"Developer ID Application\" certificate." ;;
  esac
  security find-identity -v -p codesigning | grep -qF "\"$POLAR_CODE_SIGN_AS\"" ||
    fail "The Keychain has no \"$POLAR_CODE_SIGN_AS\". See: security find-identity -v -p codesigning"
  xcrun notarytool history --keychain-profile "$POLAR_CODE_NOTARY_PROFILE" >/dev/null ||
    fail "notarytool cannot sign in with the profile \"$POLAR_CODE_NOTARY_PROFILE\"."
else
  export POLAR_CODE_SIGN_AS=-
fi

[ -z "$(git status --porcelain)" ] || fail "There are changes that are not committed. Commit them first."
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
tag="v$version"
git fetch --quiet --tags origin
tagged="$(git rev-parse --quiet --verify "refs/tags/$tag^{commit}" || true)"
commit="$(git rev-parse HEAD)"
[ -z "$tagged" ] || [ "$tagged" = "$commit" ] ||
  fail "$tag is already another commit. Raise the version in Cargo.toml first."

scripts/one-at-a-time.sh scripts/bundle-macos.sh

out="${CARGO_TARGET_DIR:-target}/bundle"
app="$out/Polar Code.app"
program="$app/Contents/MacOS/polar-code"
[ -z "$(git status --porcelain)" ] || fail "The build changed files in the repository. Look at git status."

foreign="$(otool -L "$program" | tail -n +2 | awk '{ print $1 }' | grep -v -e '^/System/' -e '^/usr/lib/' || true)"
[ -z "$foreign" ] || fail "The app needs libraries that other Macs do not have: $foreign"

arch="$(lipo -archs "$program" | tr ' ' '-')"
name="Polar-Code-$version-$arch"
[ "$signed" = yes ] || name="$name-unsigned"
zip="$out/$name.zip"
rm -f "$zip" "$zip.sha256"
ditto -c -k --keepParent "$app" "$zip"

if [ "$signed" = yes ]; then
  echo "Sending the app to Apple to be notarized. This can take some minutes."
  xcrun notarytool submit "$zip" --keychain-profile "$POLAR_CODE_NOTARY_PROFILE" --wait
  rm -f "$zip"
  xcrun stapler staple "$app" ||
    fail "Apple did not accept the app. For the reason: xcrun notarytool log <id above> --keychain-profile \"$POLAR_CODE_NOTARY_PROFILE\""
  spctl --assess --type execute --verbose "$app"
  ditto -c -k --keepParent "$app" "$zip"
fi
(cd "$out" && shasum -a 256 "$name.zip" > "$name.zip.sha256")

echo
echo "Built $zip"
echo "Open \"$app\" and try it. Then publish it:"
echo
if [ -z "$tagged" ]; then
  echo "  git tag $tag $commit"
fi
echo "  git push origin $tag"
echo
echo "and on GitHub make a release from $tag with the zip and its .sha256 attached."
