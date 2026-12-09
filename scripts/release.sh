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
#
# Every key it needs is read from ~/private_keys (KEYS_DIR below). Keep that
# folder identical on each machine you release from.
set -euo pipefail
cd "$(dirname "$0")/.."

# Artifacts go to a PUBLIC repo: this one is private, and the updater fetches
# release assets anonymously - a private repo 404s it. Must match the endpoint
# in tauri.conf.json.
REPO=${RELEASES_REPO:-alansaix/openprompt-releases}

# A fresh clone or a new worktree has no node_modules, and the build would only
# fail after the signing checks with "tauri: command not found".
[ -x node_modules/.bin/tauri ] || {
  echo "Tauri CLI not installed in this checkout - run: npm ci" >&2
  exit 1
}

# ---------------------------------------------------------------------------
# Every release secret lives in ONE folder outside the repo, the same on every
# build machine: ~/private_keys (override with KEYS_DIR=/elsewhere). Not a
# dotfile on purpose - Tauri itself searches ~/private_keys for the App Store
# Connect .p8. What goes in it, and which CI secret each file becomes, is in
# RELEASING.md Part 3:
#
#   openprompt-signing.env        every variable below (template: .env.signing.example)
#   openprompt-updater.key(.pub)  Tauri updater keypair - signs every update, all OSes
#   AuthKey_<KEYID>.p8            App Store Connect API key - macOS notarization
#   apple-developer-id.p12        Developer ID export - CI only; locally the keychain signs
#   windows-codesign.pfx          Authenticode certificate, only if yours is an old exportable one -
#                                 a token or cloud HSM needs no file here (docs/9, Route 2)
KEYS_DIR=${KEYS_DIR:-$HOME/private_keys}
export KEYS_DIR
SIGNING_ENV=${SIGNING_ENV:-$KEYS_DIR/openprompt-signing.env}
KEY=${TAURI_KEY_PATH:-$KEYS_DIR/openprompt-updater.key}

[ -d "$KEYS_DIR" ] || { echo "folder not found: $KEYS_DIR" >&2; exit 1; }
[ -f "$SIGNING_ENV" ] || { echo "file not found: $SIGNING_ENV" >&2; exit 1; }
[ -f "$KEY" ] || { echo "file not found: $KEY" >&2; exit 1; }

# Apple identity + notarization ids, updater key password, Windows signing.
# Build-machine secrets: never in the repo, never in .env (Vite inlines that).
set -a; . "$SIGNING_ENV"; set +a
echo "signing env: $SIGNING_ENV"
# Same key on every machine: one pubkey is baked into every build, so all three
# platforms' updates must be signed by its pair.
export TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"

# Git Bash hands POSIX paths to Windows tools; PowerShell wants C:\ ones.
winpath() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s\n' "$1"; fi; }

TARGET=${TARGET:-$(rustc -vV | sed -n 's/^host: //p')}
# The keys in latest.json are what an installed app looks up, and it only asks
# for its own darwin-aarch64 / darwin-x86_64 - tauri-plugin-updater has no
# darwin-universal fallback (see get_urls), so a manifest keyed only
# darwin-universal updates no Mac at all. A universal build is therefore
# published under both keys, which is what tauri-action does too.
# UPDATER is the archive the app installs; INSTALLER is the first-time download.
case "$TARGET" in
  universal-apple-darwin) PLATFORM=darwin-aarch64,darwin-x86_64; UPDATER=macos/*.app.tar.gz; INSTALLER=dmg/*.dmg ;;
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
  if [ "$TARGET" != universal-apple-darwin ]; then
    case "$TARGET" in aarch64-*) ONLY="Apple Silicon" ;; *) ONLY="Intel" ;; esac
    echo "note: $TARGET runs on $ONLY Macs only - ship TARGET=universal-apple-darwin for every Mac"
  fi
  if [ "$TARGET" = universal-apple-darwin ] && command -v rustup >/dev/null; then
    for t in aarch64-apple-darwin x86_64-apple-darwin; do
      rustup target list --installed | grep -qx "$t" ||
        { echo "missing rust target $t - run: rustup target add $t"; exit 1; }
    done
  fi

  if [ -z "${APPLE_SIGNING_IDENTITY:-}" ] && [ -z "${APPLE_CERTIFICATE:-}" ]; then
    if [ "${ALLOW_UNSIGNED:-0}" != 1 ]; then
      cat >&2 <<MSG
APPLE_SIGNING_IDENTITY is not set, so this build would be unsigned - macOS
tells anyone who downloads it that the app is damaged and refuses to open it.

  mkdir -p "$KEYS_DIR" && cp .env.signing.example "$SIGNING_ENV"   # then fill it in
  docs/6-mac-distribution.md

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
      # Apple names the file AuthKey_<KEYID>.p8. Tauri searches ~/private_keys
      # for that name, but not a KEYS_DIR override, so hand it the path.
      # APPLE_API_KEY_PATH is only for a file that lives somewhere else. A
      # leftover path (the old ~/.appstoreconnect layout) is ignored when the
      # file is already in KEYS_DIR.
      CANONICAL_P8="$KEYS_DIR/AuthKey_$APPLE_API_KEY.p8"
      if [ -n "${APPLE_API_KEY_PATH:-}" ] && [ ! -f "$APPLE_API_KEY_PATH" ] && [ -f "$CANONICAL_P8" ]; then
        echo "note: APPLE_API_KEY_PATH in $SIGNING_ENV does not exist:" >&2
        echo "  $APPLE_API_KEY_PATH" >&2
        echo "using $CANONICAL_P8. Delete the APPLE_API_KEY_PATH line from $SIGNING_ENV." >&2
        APPLE_API_KEY_PATH=$CANONICAL_P8
      fi
      : "${APPLE_API_KEY_PATH:=$CANONICAL_P8}"
      export APPLE_API_KEY_PATH
      [ -n "${APPLE_API_ISSUER:-}" ] ||
        { echo "APPLE_API_KEY is set but APPLE_API_ISSUER is missing" >&2; exit 1; }
      [ -f "$APPLE_API_KEY_PATH" ] || {
        echo "file not found: $APPLE_API_KEY_PATH" >&2
        echo "expected: $CANONICAL_P8" >&2
        echo "Keep Apple's AuthKey_<KEYID>.p8 name in $KEYS_DIR, or delete APPLE_API_KEY_PATH from $SIGNING_ENV." >&2
        exit 1
      }
    elif [ -n "${APPLE_ID:-}" ]; then
      [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] ||
        { echo "APPLE_ID is set but APPLE_PASSWORD or APPLE_TEAM_ID is missing" >&2; exit 1; }
    else
      echo "signing but NOT notarizing - users would still see a Gatekeeper warning." >&2
      echo "Set APPLE_ID + APPLE_PASSWORD + APPLE_TEAM_ID, or" >&2
      echo "APPLE_API_KEY + APPLE_API_ISSUER + APPLE_API_KEY_PATH. docs/6-mac-distribution.md" >&2
      exit 1
    fi
    echo "signing as: ${APPLE_SIGNING_IDENTITY:-<APPLE_CERTIFICATE>}"
    if [ -n "${APPLE_API_KEY:-}" ]; then
      echo "notarizing via: App Store Connect API key $APPLE_API_KEY"
    else
      echo "notarizing via: Apple ID ${APPLE_ID:-}"
    fi
    echo "(notarization uploads to Apple and blocks the build for 2-15 min)"
  fi
  ;;
esac

# ---------------------------------------------------------------------------
# Windows preflight. Unsigned is tolerated here, unlike macOS: there is no
# Authenticode certificate yet, and an unsigned installer still installs -
# SmartScreen just warns (docs/9-windows-distribution.md). What
# bundle.windows in tauri.conf.json asks for decides the route; this checks
# that the machine can actually do it, because Tauri would otherwise skip or
# fail signing without failing the build.
SIGN_WIN=0
case "$TARGET" in
*pc-windows-msvc)
  WINDOWS_CERTIFICATE_PATH=${WINDOWS_CERTIFICATE_PATH:-$KEYS_DIR/windows-codesign.pfx}
  # The program signCommand runs: its first word as a string, or `cmd` as an object.
  SIGN_TOOL=$(node -p "const s = require('./src-tauri/tauri.conf.json').bundle.windows.signCommand; (typeof s === 'string' ? s.trim().split(/\s+/)[0] : s && s.cmd) || ''")
  CONF_THUMB=$(node -p "require('./src-tauri/tauri.conf.json').bundle.windows.certificateThumbprint || ''")
  if [ -n "$SIGN_TOOL" ]; then
    # A sign command: Azure Artifact Signing (Route 1), or a cloud HSM driven
    # by your CA's own tool or relic (Route 2). Any AZURE_* variables come from
    # openprompt-signing.env and Tauri passes them through to the command.
    command -v "$SIGN_TOOL" >/dev/null 2>&1 ||
      { echo "bundle.windows.signCommand runs '$SIGN_TOOL', which is not installed on this machine - docs/9" >&2; exit 1; }
    if [ -n "${AZURE_CLIENT_ID:-}" ]; then
      [ -n "${AZURE_CLIENT_SECRET:-}" ] && [ -n "${AZURE_TENANT_ID:-}" ] ||
        { echo "AZURE_CLIENT_ID is set but AZURE_CLIENT_SECRET or AZURE_TENANT_ID is missing" >&2; exit 1; }
    fi
    SIGN_WIN=1
    echo "signing via: $SIGN_TOOL (bundle.windows.signCommand)"
  elif [ -n "${AZURE_CLIENT_ID:-}" ]; then
    echo "AZURE_* is set but bundle.windows.signCommand is not in tauri.conf.json - docs/9, step 9" >&2
    exit 1
  elif [ -f "$WINDOWS_CERTIFICATE_PATH" ]; then
    # Route 2 with an exportable .pfx - only certificates issued before June
    # 2023 come as one. Tauri signs with whatever
    # bundle.windows.certificateThumbprint names in the user's certificate
    # store, so import the file there and check the two agree - a renewed
    # certificate has a new thumbprint and would otherwise be silently skipped.
    [ -n "${WINDOWS_CERTIFICATE_PASSWORD:-}" ] ||
      { echo "found $WINDOWS_CERTIFICATE_PATH but WINDOWS_CERTIFICATE_PASSWORD is not set in $SIGNING_ENV" >&2; exit 1; }
    # Path and password travel as environment variables, not arguments, so the
    # password never shows up in a process listing.
    THUMB=$(WINDOWS_CERTIFICATE_PATH="$(winpath "$WINDOWS_CERTIFICATE_PATH")" powershell.exe -NoProfile -Command '
      $ErrorActionPreference = "Stop"
      $pw = ConvertTo-SecureString $env:WINDOWS_CERTIFICATE_PASSWORD -AsPlainText -Force
      (Import-PfxCertificate -FilePath $env:WINDOWS_CERTIFICATE_PATH -CertStoreLocation Cert:\CurrentUser\My -Password $pw).Thumbprint
    ' | tr -d '\r')
    [ -n "$THUMB" ] || { echo "could not import $WINDOWS_CERTIFICATE_PATH - wrong WINDOWS_CERTIFICATE_PASSWORD?" >&2; exit 1; }
    if [ "$CONF_THUMB" != "$THUMB" ]; then
      echo "bundle.windows.certificateThumbprint in tauri.conf.json is '${CONF_THUMB:-unset}', but the certificate" >&2
      echo "in $WINDOWS_CERTIFICATE_PATH has thumbprint $THUMB - set it to that (docs/9, Route 2) and commit." >&2
      exit 1
    fi
    SIGN_WIN=1
    echo "signing via: $WINDOWS_CERTIFICATE_PATH (thumbprint $THUMB)"
  elif [ -n "$CONF_THUMB" ]; then
    # Route 2 the way certificates come now: the key is on a USB token, or
    # behind a cloud HSM adapter (SSL.com eSigner CKA and the like) that puts
    # the certificate in the user store. Nothing to import - the certificate
    # is there while the token is plugged in or the adapter is signed in.
    FOUND=$(CONF_THUMB="$CONF_THUMB" powershell.exe -NoProfile -Command '
      $c = Get-Item -ErrorAction SilentlyContinue "Cert:\CurrentUser\My\$env:CONF_THUMB"
      if (-not $c) { "missing" } elseif (-not $c.HasPrivateKey) { "nokey" } else { "ok" }
    ' | tr -d '\r')
    case "$FOUND" in
      ok) ;;
      nokey) echo "certificate $CONF_THUMB is in Cert:\\CurrentUser\\My but Windows cannot reach its private key - plug in the token or sign in to your CA's signing adapter (docs/9, Route 2)" >&2; exit 1 ;;
      *) echo "tauri.conf.json names certificate $CONF_THUMB, but it is not in Cert:\\CurrentUser\\My - plug in the token or sign in to your CA's signing adapter (docs/9, Route 2)" >&2; exit 1 ;;
    esac
    SIGN_WIN=1
    echo "signing via: certificate $CONF_THUMB in the user store (hardware token or cloud HSM)"
  else
    echo "warning: no Windows signing credentials in $KEYS_DIR - the installer will be UNSIGNED and SmartScreen will warn (docs/9-windows-distribution.md)"
  fi
  ;;
esac

VERSION=$(node -p "require('./src-tauri/tauri.conf.json').version")

# The last step of a macOS build runs an AppleScript that tells Finder how to
# lay out the DMG window. That needs this terminal to be allowed to control
# Finder, and when it is not, the build dies AFTER notarization, leaving an
# rw.<pid>.*.dmg behind. PLAIN_DMG=1 skips the AppleScript (Tauri does this
# whenever CI is set): same app, same Applications link, no window layout.
[ "${PLAIN_DMG:-0}" = 1 ] && export CI=true
rm -f "src-tauri/target/$TARGET/release/bundle/macos/"rw.*.dmg

# A full template, not `-t <prefix>`: BSD mktemp (macOS) appends the random part
# to a -t prefix, but GNU mktemp (Linux, Git Bash on Windows) insists on the X's.
BUILD_LOG=$(mktemp "${TMPDIR:-/tmp}/openprompt-build.XXXXXX")
if ! npm run tauri build -- --target "$TARGET" 2>&1 | tee "$BUILD_LOG"; then
  case "$TARGET" in
  *apple-darwin)
    # Only a bundle_dmg.sh failure is the Finder problem, and never when the
    # Finder step was already skipped.
    if [ "${PLAIN_DMG:-0}" = 1 ] || ! grep -q "bundle_dmg.sh" "$BUILD_LOG"; then
      rm -f "$BUILD_LOG"
      exit 1
    fi
    rm -f "$BUILD_LOG"
    cat >&2 <<'MSG'

Signing and notarization succeeded - only the DMG window layout failed,
because this terminal is not allowed to control Finder. Either:

  - System Settings -> Privacy & Security -> Automation -> your terminal app
    -> turn on Finder, then run this again, or
  - PLAIN_DMG=1 ./scripts/release.sh   (skips the Finder step entirely)

MSG
    ;;
  esac
  rm -f "$BUILD_LOG"
  exit 1
fi
rm -f "$BUILD_LOG"

OUT=src-tauri/target/$TARGET/release/bundle
# Newest match only: Windows installer names carry the version and the bundler
# never clears old ones out, so a later release would otherwise match them all.
ART=$(ls -t $OUT/$UPDATER | head -1)   # on Windows the installer IS the update artifact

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
    # Only the app carries a ticket. Tauri builds the DMG around the already
    # stapled app and never submits the DMG, so stapler-validating the DMG
    # always fails - and needs not pass: Gatekeeper assesses the app on open.
    if [ "$TARGET" = universal-apple-darwin ]; then
      ARCHS=$(lipo -archs "$APP/Contents/MacOS/openprompt")
      echo "architectures: $ARCHS"
      case "$ARCHS" in *x86_64*arm64*|*arm64*x86_64*) ;; *)
        echo "universal build is missing an architecture - Intel or Apple Silicon Macs will not run it" >&2
        exit 1 ;;
      esac
    fi
    echo "verified: signed, notarized and stapled"
  fi
fi

# Tauri has historically swallowed Windows signing failures and reported a
# green build, so look at the installer rather than trust the exit code. Same
# checks as the workflow: unsigned is a warning (deliberate, for now), a bad
# or untimestamped signature is an error - the latter dies with the certificate.
case "$TARGET" in
*pc-windows-msvc)
  echo
  echo "verifying $ART"
  SIG=$(ART_WIN="$(winpath "$ART")" powershell.exe -NoProfile -Command '
    $s = Get-AuthenticodeSignature $env:ART_WIN
    "$($s.Status)|$([bool]$s.TimeStamperCertificate)|$($s.StatusMessage)"
  ' | tr -d '\r')
  case "$SIG" in
    "Valid|True|"*)  echo "verified: signed and timestamped" ;;
    "Valid|False|"*) echo "signed but NOT timestamped - the signature expires with the certificate; check timestampUrl in tauri.conf.json" >&2; exit 1 ;;
    "NotSigned|"*)
      if [ "$SIGN_WIN" = 1 ]; then
        echo "expected a signed installer but it is NOT signed - Tauri swallowed a signing failure; run the sign step by hand (docs/9, Verify before shipping)" >&2
        exit 1
      fi
      echo "warning: installer is unsigned - SmartScreen will warn" ;;
    *) echo "signature check failed: $SIG" >&2; exit 1 ;;
  esac
  ;;
esac

node -e '
const [version, platform, art, sig, repo] = process.argv.slice(1);
const fs = require("fs");
// Merge, so a build on another OS does not wipe this platform out.
let json = { version: "", platforms: {} };
if (fs.existsSync("latest.json")) json = JSON.parse(fs.readFileSync("latest.json", "utf8"));
if (json.version !== version) json = { version, platforms: {} };
json.pub_date = new Date().toISOString();
for (const p of platform.split(",")) json.platforms[p] = {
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
