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

# Apple Developer ID signing + notarization. Those values are build-machine
# secrets, so they live outside the repo: copy .env.signing.example to
# ~/.openprompt/signing.env (override the path with SIGNING_ENV=...).
# Full walkthrough: docs/6-distribution.md.
SIGNING_ENV=${SIGNING_ENV:-$HOME/.openprompt/signing.env}
if [ -f "$SIGNING_ENV" ]; then
  set -a; . "$SIGNING_ENV"; set +a
  echo "signing env: $SIGNING_ENV"
fi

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

# ---------------------------------------------------------------------------
# macOS preflight. Everything here is cheap and catches the mistakes that only
# show up later as "OpenPrompt is damaged" on somebody else's Mac.
SIGN_MAC=0
case "$TARGET" in
*apple-darwin)
  if [ "$TARGET" = universal-apple-darwin ] && command -v rustup >/dev/null; then
    for t in aarch64-apple-darwin x86_64-apple-darwin; do
      rustup target list --installed | grep -qx "$t" ||
        { echo "missing rust target $t - run: rustup target add $t"; exit 1; }
    done
  fi

  if [ -z "${APPLE_SIGNING_IDENTITY:-}" ] && [ -z "${APPLE_CERTIFICATE:-}" ]; then
    if [ "${ALLOW_UNSIGNED:-0}" != 1 ]; then
      cat >&2 <<'MSG'
APPLE_SIGNING_IDENTITY is not set, so this build would be unsigned - macOS
tells anyone who downloads it that the app is damaged and refuses to open it.

  cp .env.signing.example ~/.openprompt/signing.env   # then fill it in
  docs/6-distribution.md

Building unsigned on purpose (local testing only)?
  ALLOW_UNSIGNED=1 ./scripts/release.sh
MSG
      exit 1
    fi
    echo "warning: building UNSIGNED - do not ship this artifact"
  else
    SIGN_MAC=1
    if [ -n "${APPLE_SIGNING_IDENTITY:-}" ] &&
       ! security find-identity -v -p codesigning | grep -qF "$APPLE_SIGNING_IDENTITY"; then
      echo "no certificate in this keychain matches APPLE_SIGNING_IDENTITY:" >&2
      echo "  $APPLE_SIGNING_IDENTITY" >&2
      echo "what is installed:" >&2
      security find-identity -v -p codesigning >&2
      exit 1
    fi
    # Signed but not notarized still trips Gatekeeper, so treat missing
    # notarization credentials as an error rather than a silent downgrade.
    if [ -n "${APPLE_API_KEY:-}" ]; then
      [ -n "${APPLE_API_ISSUER:-}" ] && [ -f "${APPLE_API_KEY_PATH:-/nonexistent}" ] ||
        { echo "APPLE_API_KEY is set but APPLE_API_ISSUER or APPLE_API_KEY_PATH is missing (or the .p8 is not at that path)" >&2; exit 1; }
    elif [ -n "${APPLE_ID:-}" ]; then
      [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] ||
        { echo "APPLE_ID is set but APPLE_PASSWORD or APPLE_TEAM_ID is missing" >&2; exit 1; }
    else
      echo "signing but NOT notarizing - users would still see a Gatekeeper warning." >&2
      echo "Set APPLE_ID + APPLE_PASSWORD + APPLE_TEAM_ID, or" >&2
      echo "APPLE_API_KEY + APPLE_API_ISSUER + APPLE_API_KEY_PATH. docs/6-distribution.md" >&2
      exit 1
    fi
    echo "signing as: ${APPLE_SIGNING_IDENTITY:-<APPLE_CERTIFICATE>}"
    echo "notarizing via: ${APPLE_API_KEY:+App Store Connect API key}${APPLE_API_KEY:-Apple ID ${APPLE_ID:-}}"
    echo "(notarization uploads to Apple and blocks the build for 2-15 min)"
  fi
  ;;
esac

VERSION=$(node -p "require('./src-tauri/tauri.conf.json').version")
npm run tauri build -- --target "$TARGET"

OUT=src-tauri/target/$TARGET/release/bundle
ART=$(ls $OUT/$UPDATER)   # on Windows the installer IS the update artifact

# ---------------------------------------------------------------------------
# Verify what was just produced, before it is offered for upload. Each of these
# failing is something a downloader would see as a warning.
if [ "$SIGN_MAC" = 1 ]; then
  APP=$(ls -d $OUT/macos/*.app 2>/dev/null | head -1 || true)
  if [ -n "$APP" ]; then
    echo
    echo "verifying $APP"
    codesign --verify --deep --strict --verbose=2 "$APP"
    spctl -a -vvv -t exec "$APP"          # expect: source=Notarized Developer ID
    xcrun stapler validate "$APP"
    for d in $OUT/dmg/*.dmg; do
      [ -f "$d" ] || continue
      xcrun stapler validate "$d"
    done
    echo "verified: signed, notarized and stapled"
  fi
fi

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
