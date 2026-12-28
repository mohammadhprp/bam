#!/bin/bash
# Package the already-built, signed BAM app without touching /Applications.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(awk -F '"' '/^version = /{print $2; exit}' Cargo.toml)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid version" >&2; exit 1; }
app=dist/BAM.app
binary="$app/Contents/MacOS/bam"
[[ -x "$binary" ]] || { echo "Build and bundle BAM first" >&2; exit 1; }
[[ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist")" == "$version" ]]
[[ "$(lipo -archs "$binary")" == arm64 ]] || { echo "Expected arm64 build" >&2; exit 1; }
if [[ "${GITHUB_REF_TYPE:-}" == "tag" ]]; then
    [[ "${GITHUB_REF_NAME:-}" == "v$version" ]]
fi
codesign --verify --deep --strict "$app"
work=$(mktemp -d)
mounted=0
cleanup() {
    if [[ "$mounted" == 1 ]]; then hdiutil detach "$work/mount" >/dev/null || return; fi
    rm -rf "$work"
}
trap cleanup EXIT
mkdir "$work/image" "$work/mount"
ditto "$app" "$work/image/BAM.app"
ln -s /Applications "$work/image/Applications"
file="BAM-$version-macos-arm64.dmg"
hdiutil create -volname BAM -fs HFS+ -format UDZO -srcfolder "$work/image" "$work/$file"
hdiutil verify "$work/$file"
hdiutil attach -readonly -nobrowse -mountpoint "$work/mount" "$work/$file"
mounted=1
test "$(readlink "$work/mount/Applications")" = /Applications
test "$(lipo -archs "$work/mount/BAM.app/Contents/MacOS/bam")" = arm64
cmp "$binary" "$work/mount/BAM.app/Contents/MacOS/bam"
codesign --verify --deep --strict "$work/mount/BAM.app"
hdiutil detach "$work/mount"
mounted=0
mv "$work/$file" "dist/$file"
cd dist
shasum -a 256 "$file" > "$file.sha256"
shasum -a 256 -c "$file.sha256"
