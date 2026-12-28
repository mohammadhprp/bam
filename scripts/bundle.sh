#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
app=dist/BAM.app
icons=target/bam.iconset
mkdir -p "$icons" "$app/Contents/MacOS" "$app/Contents/Resources"
for n in 16 32 128 256 512; do
    sips -Z "$n" assets/icon.png --out "$icons/icon_${n}x${n}.png" >/dev/null
    sips -Z "$((2*n))" assets/icon.png --out "$icons/icon_${n}x${n}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/bam.icns"
cp assets/Info.plist "$app/Contents/"
install -m 644 LICENSE "$app/Contents/Resources/LICENSE.txt"
install -m 644 THIRD_PARTY_NOTICES.md "$app/Contents/Resources/THIRD_PARTY_NOTICES.md"
plutil -lint "$app/Contents/Info.plist"
python3 scripts/collect-licenses.py "$app/Contents/Resources/ThirdParty"
cp target/release/bam "$app/Contents/MacOS/"
codesign --force --options runtime --sign "${SIGN_IDENTITY:--}" "$app"
codesign --verify --deep --strict "$app"
