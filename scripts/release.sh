#!/usr/bin/env bash
# Build a release on THIS machine and merge it into latest.json.
#
#   ./scripts/release.sh
#
# Tauri cannot cross-compile, so run this once per OS you ship (macOS, Windows
# via Git Bash, Linux), carrying latest.json between them - each run merges its
# own platform in and leaves the others alone. Then create a release at
# github.com/alansaix/openprompt-releases/releases/new (public repo - see REPO
# below), tag it v<version> matching tauri.conf.json, upload every artifact plus
# the merged latest.json, publish.
#
# Universal macOS build (runs on Intel too):
#   rustup target add x86_64-apple-darwin
#   TARGET=universal-apple-darwin ./scripts/release.sh
set -euo pipefail
cd "$(dirname "$0")/.."

# Artifacts go to a PUBLIC repo: this one is private, and the updater fetches
# release assets anonymously - a private repo 404s it. Must match the endpoint
# in tauri.conf.json.
REPO=${RELEASES_REPO:-alansaix/openprompt-releases}

KEY=${TAURI_KEY_PATH:-$HOME/.tauri/openprompt.key}
[ -f "$KEY" ] || { echo "no signing key at $KEY - see docs/7-updater.md"; exit 1; }
# Same key on every machine: one pubkey is baked into every build, so all three
# platforms' updates must be signed by its pair.
export TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"

TARGET=${TARGET:-$(rustc -vV | sed -n 's/^host: //p')}
# The key in latest.json has to match the target or check() silently finds
# nothing: universal-apple-darwin is darwin-universal, not darwin-aarch64.
# UPDATER is the archive the app installs; INSTALLER is the first-time download.
case "$TARGET" in
  universal-apple-darwin) PLATFORM=darwin-universal; UPDATER=macos/*.app.tar.gz; INSTALLER=dmg/*.dmg ;;
  aarch64-apple-darwin)   PLATFORM=darwin-aarch64;   UPDATER=macos/*.app.tar.gz; INSTALLER=dmg/*.dmg ;;
  x86_64-apple-darwin)    PLATFORM=darwin-x86_64;    UPDATER=macos/*.app.tar.gz; INSTALLER=dmg/*.dmg ;;
  x86_64-pc-windows-msvc) PLATFORM=windows-x86_64;   UPDATER=nsis/*-setup.exe;   INSTALLER= ;;
  aarch64-pc-windows-msvc) PLATFORM=windows-aarch64; UPDATER=nsis/*-setup.exe;   INSTALLER= ;;
  x86_64-unknown-linux-gnu) PLATFORM=linux-x86_64;   UPDATER=appimage/*.AppImage; INSTALLER=deb/*.deb ;;
  aarch64-unknown-linux-gnu) PLATFORM=linux-aarch64; UPDATER=appimage/*.AppImage; INSTALLER=deb/*.deb ;;
  *) echo "unhandled target $TARGET"; exit 1 ;;
esac

VERSION=$(node -p "require('./src-tauri/tauri.conf.json').version")
npm run tauri build -- --target "$TARGET"

OUT=src-tauri/target/$TARGET/release/bundle
ART=$(ls $OUT/$UPDATER)   # on Windows the installer IS the update artifact

node -e '
const [version, platform, art, sig, repo] = process.argv.slice(1);
const fs = require("fs");
// Merge, so a build on another OS does not wipe this platform out.
let json = { version: "", platforms: {} };
if (fs.existsSync("latest.json")) json = JSON.parse(fs.readFileSync("latest.json", "utf8"));
if (json.version !== version) json = { version, platforms: {} };
json.pub_date = new Date().toISOString();
json.platforms[platform] = {
  signature: fs.readFileSync(sig, "utf8").trim(),
  url: `https://github.com/${repo}/releases/download/v${version}/${art.split(/[\\\\/]/).pop()}`,
};
fs.writeFileSync("latest.json", JSON.stringify(json, null, 2) + "\n");
console.log("latest.json now covers:", Object.keys(json.platforms).join(", "));
' "$VERSION" "$PLATFORM" "$ART" "$ART.sig" "$REPO"

echo
echo "v$VERSION ($PLATFORM) - upload to github.com/$REPO/releases/new (tag v$VERSION):"
echo "  $ART"
[ -n "$INSTALLER" ] && ls $OUT/$INSTALLER | sed 's/^/  /'
echo "  $(pwd)/latest.json"
