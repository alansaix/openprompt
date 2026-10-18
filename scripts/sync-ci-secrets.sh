#!/usr/bin/env bash
# Push every release key in ~/private_keys to GitHub Actions secrets, so the
# Release workflow (.github/workflows/release.yml) can build, sign, notarize
# and publish all three platforms with no machine of yours involved.
#
#   ./scripts/sync-ci-secrets.sh            # dry run: what would be set, what is missing
#   ./scripts/sync-ci-secrets.sh --apply    # set them
#
# Run it again whenever a file in ~/private_keys changes - a renewed .p8, a
# new PAT, the Windows certificate once there is one. Needs the GitHub CLI,
# signed in as someone with admin on the source repo:
#
#   brew install gh      (macOS)      winget install GitHub.cli   (Windows)
#   gh auth login
#
# Secrets go to the PRIVATE source repo - that is where the workflow runs.
# Artifacts go to the public releases repo, which needs no secrets of its own.
set -euo pipefail
cd "$(dirname "$0")/.."

SOURCE_REPO=${SOURCE_REPO:-alansaix/openprompt}
RELEASES_REPO=${RELEASES_REPO:-alansaix/openprompt-releases}
KEYS_DIR=${KEYS_DIR:-$HOME/private_keys}
SIGNING_ENV=${SIGNING_ENV:-$KEYS_DIR/openprompt-signing.env}
APPLY=0
case "${1:-}" in
  --apply) APPLY=1 ;;
  "") ;;
  *) echo "usage: $0 [--apply]" >&2; exit 2 ;;
esac

command -v gh >/dev/null 2>&1 ||
  { echo "gh (GitHub CLI) is not installed: brew install gh / winget install GitHub.cli" >&2; exit 1; }
gh auth status >/dev/null 2>&1 ||
  { echo "gh is not signed in - run: gh auth login" >&2; exit 1; }

[ -d "$KEYS_DIR" ] || { echo "no $KEYS_DIR - RELEASING.md Part 3" >&2; exit 1; }
if [ -f "$SIGNING_ENV" ]; then
  set -a; . "$SIGNING_ENV"; set +a
else
  echo "warning: no $SIGNING_ENV - only the key files can be synced" >&2
fi

# Portable base64 to one line: macOS base64 has no -w0, GNU wraps without it.
b64() { base64 < "$1" | tr -d '\n'; }

MISSING=()
SET=0
# sync NAME VALUE SOURCE [optional]
sync() {
  local name=$1 value=$2 from=$3 optional=${4:-}
  if [ -z "$value" ]; then
    if [ -n "$optional" ]; then
      echo "skip      $name  (empty - the workflow reads a missing secret as empty)"
    else
      MISSING+=("$name|$from")
    fi
    return
  fi
  if [ "$APPLY" = 1 ]; then
    printf '%s' "$value" | gh secret set "$name" --repo "$SOURCE_REPO"
    echo "set       $name  (${#value} chars, from $from)"
  else
    echo "would set $name  (${#value} chars, from $from)"
  fi
  SET=$((SET + 1))
}
file_or_empty() { [ -f "$1" ] && cat "$1" || true; }
b64_or_empty()  { [ -f "$1" ] && b64 "$1" || true; }

echo "source repo:   $SOURCE_REPO  (secrets go here)"
echo "releases repo: $RELEASES_REPO  (artifacts go here)"
echo "keys:          $KEYS_DIR"
echo

# --- the workflow itself ----------------------------------------------------
sync RELEASES_TOKEN "${RELEASES_TOKEN:-}" "openprompt-signing.env RELEASES_TOKEN= (fine-grained PAT, Contents: read+write on $RELEASES_REPO)"

# --- updater (every platform) ----------------------------------------------
sync TAURI_SIGNING_PRIVATE_KEY "$(file_or_empty "$KEYS_DIR/openprompt-updater.key")" "openprompt-updater.key"
sync TAURI_SIGNING_PRIVATE_KEY_PASSWORD "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" "openprompt-signing.env" optional

# --- macOS: Developer ID signing + notarization ----------------------------
sync APPLE_SIGNING_IDENTITY "${APPLE_SIGNING_IDENTITY:-}" "openprompt-signing.env APPLE_SIGNING_IDENTITY="
sync APPLE_CERTIFICATE "$(b64_or_empty "$KEYS_DIR/apple-developer-id.p12")" "apple-developer-id.p12 (Keychain Access -> My Certificates -> Developer ID Application -> Export)"
sync APPLE_CERTIFICATE_PASSWORD "${APPLE_CERTIFICATE_PASSWORD:-}" "openprompt-signing.env APPLE_CERTIFICATE_PASSWORD= (the .p12 export password)"
sync APPLE_API_KEY "${APPLE_API_KEY:-}" "openprompt-signing.env APPLE_API_KEY="
sync APPLE_API_ISSUER "${APPLE_API_ISSUER:-}" "openprompt-signing.env APPLE_API_ISSUER="
CANONICAL_P8="$KEYS_DIR/AuthKey_${APPLE_API_KEY:-KEYID}.p8"
P8=${APPLE_API_KEY_PATH:-$CANONICAL_P8}
# A leftover APPLE_API_KEY_PATH (old ~/.appstoreconnect layout) must not hide
# the .p8 that now lives in KEYS_DIR.
if [ ! -f "$P8" ] && [ -f "$CANONICAL_P8" ]; then
  echo "note: APPLE_API_KEY_PATH is missing ($P8); using $CANONICAL_P8" >&2
  echo "      delete the APPLE_API_KEY_PATH line from $SIGNING_ENV" >&2
  P8=$CANONICAL_P8
fi
sync APPLE_API_KEY_BASE64 "$(b64_or_empty "$P8")" "$(basename "$P8")"

# --- Windows: only once docs/9 is done; both routes are optional today ------
sync AZURE_CLIENT_ID     "${AZURE_CLIENT_ID:-}"     "openprompt-signing.env" optional
sync AZURE_CLIENT_SECRET "${AZURE_CLIENT_SECRET:-}" "openprompt-signing.env" optional
sync AZURE_TENANT_ID     "${AZURE_TENANT_ID:-}"     "openprompt-signing.env" optional
PFX=${WINDOWS_CERTIFICATE_PATH:-$KEYS_DIR/windows-codesign.pfx}
sync WINDOWS_CERTIFICATE_BASE64   "$(b64_or_empty "$PFX")"            "$(basename "$PFX")" optional
sync WINDOWS_CERTIFICATE_PASSWORD "${WINDOWS_CERTIFICATE_PASSWORD:-}" "openprompt-signing.env" optional

# --- sanity checks that cost nothing ---------------------------------------
echo
VIS=$(gh repo view "$RELEASES_REPO" --json visibility --jq .visibility 2>/dev/null || echo unknown)
case "$VIS" in
  PUBLIC) echo "ok        $RELEASES_REPO is public (the updater downloads anonymously)" ;;
  unknown) echo "warning:  could not read $RELEASES_REPO - does it exist, and can this gh account see it?" ;;
  *) echo "warning:  $RELEASES_REPO is $VIS - the in-app updater needs a PUBLIC repo (docs/7-updater.md)" ;;
esac
if [ -n "${RELEASES_TOKEN:-}" ]; then
  if GH_TOKEN=$RELEASES_TOKEN gh api "repos/$RELEASES_REPO/commits?per_page=1" --jq 'length' 2>/dev/null | grep -qx 1; then
    echo "ok        RELEASES_TOKEN can read $RELEASES_REPO and it has a commit to tag"
  else
    echo "warning:  RELEASES_TOKEN cannot read $RELEASES_REPO, or the repo has no commits (a release needs one - add a README)"
  fi
fi

echo
if [ "${#MISSING[@]}" -gt 0 ]; then
  echo "MISSING - the Release workflow fails its first step until these exist:"
  for m in "${MISSING[@]}"; do
    printf '  %-28s <- %s\n' "${m%%|*}" "${m#*|}"
  done
  echo
  echo "Add them to $KEYS_DIR and run this again. RELEASING.md Part 2 explains each."
  exit 1
fi

if [ "$APPLY" = 1 ]; then
  echo "done - $SET secrets set on $SOURCE_REPO:"
  gh secret list --repo "$SOURCE_REPO"
else
  echo "dry run - $SET secrets ready. Re-run with --apply to set them on $SOURCE_REPO."
fi
