#!/usr/bin/env bash
# Makes keeper-forge-macos-universal.dmg: the Keeper Forge window as a macOS app that runs on Intel
# and Apple silicon, with the command line tool beside it. Run on a Mac, from the repository root.
# Usage: make-macos-dmg.sh <version> <output dmg>
#
# Needs cargo-about (for the licence notices that must come with the program).
# Without Apple credentials the app is signed ad hoc: Gatekeeper then says it cannot verify the app
# and the person must allow it by hand in System Settings. With these variables set, the app and the
# disk image are signed with a Developer ID Application certificate and the image is notarized and
# stapled, so it opens with no warning:
#   CK_APPLE_CERT_P12_BASE64  the certificate and its key, a .p12 file in base64
#   CK_APPLE_CERT_PASSWORD    the .p12 password
#   CK_APPLE_ID, CK_APPLE_TEAM_ID, CK_APPLE_APP_PASSWORD   for notarytool (an app-specific password)
set -euo pipefail

version=$1
# CK_MAC_STEP splits the work over runners: build:<target> only compiles one architecture (the output
# argument is then unused), assemble expects both compiled programs already in target/, and the default
# does everything on this machine.
step=${CK_MAC_STEP:-all}
case "$step" in
  all) targets=(aarch64-apple-darwin x86_64-apple-darwin) ;;
  build:*) targets=("${step#build:}") ;;
  assemble) targets=() ;;
  *) echo "unknown CK_MAC_STEP: $step" >&2; exit 1 ;;
esac
if ((${#targets[@]})); then
  rustup target add "${targets[@]}"
  for target in "${targets[@]}"; do
    cargo build --release --locked --target "$target" -p ck-forge --target-dir target
    CK_FORGE_VERSION=$version cargo build --release --locked --target "$target" --manifest-path app-egui/Cargo.toml --target-dir target
  done
fi
[[ $step == build:* ]] && exit 0
output=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")

# Both architectures must be there, whichever runner built them.
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  for program in ck-forge ck-forge-egui; do
    test -x "target/$target/release/$program" || { echo "missing target/$target/release/$program" >&2; exit 1; }
  done
done

work=$(mktemp -d)
# Kept apart from $work, which becomes the disk image.
icons=$(mktemp -d)
# The certificate and its keychain: never inside $work, or the private key would ship in the image.
keys=$(mktemp -d)
# The keychain must not outlive the script on a machine that is not thrown away after the job.
trap '[[ -z "${keychain:-}" ]] || security delete-keychain "$keychain"; rm -rf "$work" "$icons" "$keys"' EXIT
app="$work/Keeper Forge.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
tools/make-egui-licences.sh "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"
cp LICENSE "$app/Contents/Resources/LICENSE.txt"

# The app icon: a rounded square with the Keeper Forge monitor, drawn like the system icons (the
# 824 point shape on a 1024 canvas), at every size the icon file holds.
master="app-egui/installer/keeper-forge-macos.png"
mkdir "$icons/keeper-forge.iconset"
# The file names are the ones iconutil expects: each size, and its double for Retina screens.
for spec in "16 icon_16x16" "32 icon_16x16@2x" "32 icon_32x32" "64 icon_32x32@2x" \
  "128 icon_128x128" "256 icon_128x128@2x" "256 icon_256x256" "512 icon_256x256@2x" \
  "512 icon_512x512" "1024 icon_512x512@2x"; do
  read -r pixels name <<<"$spec"
  sips -z "$pixels" "$pixels" "$master" --out "$icons/keeper-forge.iconset/$name.png"
done
iconutil -c icns "$icons/keeper-forge.iconset" -o "$app/Contents/Resources/keeper-forge.icns"

lipo -create -output "$app/Contents/MacOS/keeper-forge" \
  target/aarch64-apple-darwin/release/ck-forge-egui \
  target/x86_64-apple-darwin/release/ck-forge-egui
lipo -create -output "$app/Contents/MacOS/ck-forge" \
  target/aarch64-apple-darwin/release/ck-forge \
  target/x86_64-apple-darwin/release/ck-forge

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Keeper Forge</string>
  <key>CFBundleDisplayName</key><string>Keeper Forge</string>
  <key>CFBundleIdentifier</key><string>org.contest-keeper.forge</string>
  <key>CFBundleExecutable</key><string>keeper-forge</string>
  <key>CFBundleIconFile</key><string>keeper-forge</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${version}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocationUsageDescription</key><string>macOS shows the name of the Wi-Fi network only to apps that may use Location. Keeper Forge uses it to copy the network this Mac is on onto a contest stick. Your location is not read.</string>
  <key>NSLocationWhenInUseUsageDescription</key><string>macOS shows the name of the Wi-Fi network only to apps that may use Location. Keeper Forge uses it to copy the network this Mac is on onto a contest stick. Your location is not read.</string>
</dict>
</plist>
PLIST

identity=
# Sign and notarize only when all five credentials are set: a partial set falls back to ad hoc signing
# instead of failing at the notarization step.
if [[ -n "${CK_APPLE_CERT_P12_BASE64:-}" && -n "${CK_APPLE_CERT_PASSWORD:-}" && -n "${CK_APPLE_ID:-}" &&
  -n "${CK_APPLE_TEAM_ID:-}" && -n "${CK_APPLE_APP_PASSWORD:-}" ]]; then
  keychain="$keys/ck.keychain"
  # Random per run, so a leftover keychain cannot be opened with a known password. Made before the
  # certificate is written, so a missing openssl stops the script with no key on disk.
  # shortcut: security takes the password only as an argument, so ps shows it for the length of the run.
  kcpass=$(openssl rand -hex 16)
  base64 --decode <<<"$CK_APPLE_CERT_P12_BASE64" > "$keys/cert.p12"
  security create-keychain -p "$kcpass" "$keychain"
  security set-keychain-settings "$keychain"
  security unlock-keychain -p "$kcpass" "$keychain"
  security import "$keys/cert.p12" -P "$CK_APPLE_CERT_PASSWORD" -A -t cert -f pkcs12 -k "$keychain"
  security set-key-partition-list -S apple-tool:,apple: -s -k "$kcpass" "$keychain" >/dev/null
  # Put the new keychain first and keep the others: the list is not restored afterwards.
  chain=("$keychain")
  while IFS= read -r known; do chain+=("$known"); done < <(security list-keychains -d user | sed 's/^ *"//; s/"$//')
  security list-keychains -d user -s "${chain[@]}"
  identity=$(security find-identity -v -p codesigning "$keychain" | sed -n 's/.*"\(Developer ID Application:[^"]*\)".*/\1/p' | head -1)
  [[ -n "$identity" ]] || { echo "No Developer ID Application certificate in the .p12" >&2; exit 1; }
  # Hardened runtime and a secure timestamp are what notarization requires. Inner programs first.
  # Under the hardened runtime the window may read the Wi-Fi name (CoreLocation) only with this
  # entitlement; the usage text in Info.plist is not enough.
  cat > "$keys/forge.entitlements" <<ENTITLEMENTS
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.personal-information.location</key><true/>
</dict>
</plist>
ENTITLEMENTS
  codesign --force --options runtime --timestamp --sign "$identity" "$app/Contents/MacOS/ck-forge"
  for file in "$app/Contents/MacOS/keeper-forge" "$app"; do
    codesign --force --options runtime --timestamp --entitlements "$keys/forge.entitlements" --sign "$identity" "$file"
  done
  codesign --verify --deep --strict "$app"
else
  codesign --force --deep --sign - "$app"
fi
# The disk image shows the app next to a shortcut to Applications, to drag it there.
ln -s /Applications "$work/Applications"
rm -f "$output"
hdiutil create -volname "Keeper Forge" -srcfolder "$work" -format UDZO -ov "$output"
if [[ -n "$identity" ]]; then
  codesign --force --timestamp --sign "$identity" "$output"
  # --wait ends with an error when Apple rejects the image, and stapling then does not run.
  xcrun notarytool submit "$output" --apple-id "$CK_APPLE_ID" --team-id "$CK_APPLE_TEAM_ID" --password "$CK_APPLE_APP_PASSWORD" --wait
  xcrun stapler staple "$output"
fi
echo "Wrote $output"
