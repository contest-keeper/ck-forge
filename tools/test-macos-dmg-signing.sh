#!/usr/bin/env bash
# Checks the signing choices of make-macos-dmg.sh without a Mac or a certificate: every Apple tool is a
# stub that writes down how it was called. Run from the repository root.
# Usage: test-macos-dmg-signing.sh [script to test, default tools/make-macos-dmg.sh]
set -euo pipefail

script=$(cd "$(dirname "${1:-tools/make-macos-dmg.sh}")" && pwd)/$(basename "${1:-tools/make-macos-dmg.sh}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bin="$work/bin"
log="$work/calls.log"
mkdir -p "$bin"

# Each tool logs its own name and arguments. lipo and hdiutil also make the file they are asked for.
for tool in sips iconutil lipo codesign security xcrun hdiutil ln; do
  cat > "$bin/$tool" <<STUB
#!/usr/bin/env bash
echo "$tool \$*" >> "$log"
case "$tool" in
  lipo) touch "\$3" ;;
  # The files of the folder that becomes the image are written down, to check no key goes into it.
  hdiutil)
    prev=
    for arg in "\$@"; do
      [[ \$prev == -srcfolder ]] && (cd "\$arg" && find .) | sed 's/^/packed /' >> "$log"
      prev=\$arg
    done
    touch "\${@: -1}" ;;
  # The entitlements file is a temp file the script deletes, so its content is written down at signing time.
  codesign)
    prev=
    for arg in "\$@"; do
      [[ \$prev == --entitlements ]] && echo "entitlements \$(tr -d ' \\n' < "\$arg")" >> "$log"
      prev=\$arg
    done ;;
  # The real tool writes the keychain file; so does the stub, to see where it lands.
  security) [[ \$1 == create-keychain ]] && touch "\${@: -1}"
    [[ \$1 == find-identity ]] && echo '  1) AB12 "Developer ID Application: Example (TEAM1)"' || true ;;
esac
STUB
  chmod +x "$bin/$tool"
done

# A repository with just what the assemble step reads.
repo="$work/repo"
mkdir -p "$repo/tools" "$repo/app-egui/installer" "$repo/out"
cp "$script" "$repo/tools/make-macos-dmg.sh"
cat > "$repo/tools/make-egui-licences.sh" <<'LICENCES'
#!/usr/bin/env bash
touch "$1"
LICENCES
chmod +x "$repo/tools/make-egui-licences.sh"
touch "$repo/LICENSE" "$repo/app-egui/installer/keeper-forge-macos.png"
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  mkdir -p "$repo/target/$target/release"
  for program in ck-forge ck-forge-egui; do
    # A script line, so that `test -x` also holds where the file mode is judged by content (Windows).
    echo '#!/bin/sh' > "$repo/target/$target/release/$program"
    chmod +x "$repo/target/$target/release/$program"
  done
done

fail() { echo "test-macos-dmg-signing: $1" >&2; echo "--- calls:" >&2; cat "$log" >&2; exit 1; }

# Runs the script with the credentials named in $1 (a space-separated list) set to a dummy value.
run() {
  : > "$log"
  local vars=() name
  for name in $1; do vars+=("$name=ZHVtbXk="); done
  (cd "$repo" && env -i HOME="$HOME" PATH="$bin:$PATH" CK_MAC_STEP=assemble "${vars[@]}" \
    bash tools/make-macos-dmg.sh 1.2.3 out/x.dmg > "$work/out.txt" 2>&1) || { cat "$work/out.txt" >&2; fail "the script failed with: ${1:-no credentials}"; }
}

credentials="CK_APPLE_CERT_P12_BASE64 CK_APPLE_CERT_PASSWORD CK_APPLE_ID CK_APPLE_TEAM_ID CK_APPLE_APP_PASSWORD"

run "$credentials"
grep -q "^xcrun notarytool submit" "$log" || fail "the image was not notarized"
grep -q "^xcrun stapler staple" "$log" || fail "the ticket was not stapled"
# The image is public: the signing keychain and the decoded certificate must stay out of it.
grep -q "^packed .*Keeper Forge.app" "$log" || fail "the packed folder was not listed (test is blind)"
if grep -Eq "^packed .*(keychain|cert\.p12)" "$log"; then fail "the signing keychain or certificate is inside the disk image"; fi
# A fixed password would let anyone open a keychain that was left behind.
password=$(sed -n 's/^security create-keychain -p \([0-9a-f]\{32\}\) .*/\1/p' "$log")
[[ -n $password ]] || fail "the keychain password is not 32 random hex characters"
grep -q "^security unlock-keychain -p $password " "$log" || fail "unlock-keychain got another password than create-keychain"
grep -q "^security set-key-partition-list .* -k $password " "$log" || fail "set-key-partition-list got another password than create-keychain"
grep -q "^security delete-keychain" "$log" || fail "the keychain was left behind"
# The window (signed with its bundle) needs the Location entitlement under the hardened runtime; the tool does not.
grep -q "^codesign .*--options runtime .*--entitlements .*forge.entitlements .*Keeper Forge.app$" "$log" ||
  fail "the app bundle must be signed with the Location entitlement"
grep -q "^entitlements .*<key>com.apple.security.personal-information.location</key><true/>" "$log" ||
  fail "the entitlements file must allow Location"
grep -q "^codesign .*MacOS/ck-forge$" "$log" || fail "the command line tool was not signed"
if grep -q "^codesign .*--entitlements .*MacOS/ck-forge$" "$log"; then fail "the command line tool must not get the entitlements"; fi

for missing in $credentials; do
  run "${credentials/$missing/}"
  grep -Eq "^(security|xcrun) " "$log" && fail "$missing is missing but the signing path ran"
  grep -q "^codesign --force --deep --sign - " "$log" || fail "$missing is missing: no ad hoc signature"
done
echo "test-macos-dmg-signing: ok"
