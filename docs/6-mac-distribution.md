# Shipping OpenPrompt on macOS

You can hand people a `.dmg` they download, drag and run, with no warning and no
right-click-Open trick, on **any** Mac — Apple Silicon or Intel, macOS 13 or
later. It takes three things: a **Developer ID certificate**, **notarization**,
and **stapling**.

This doc is macOS only. Windows is [9. Windows](./9-windows-distribution.md).
Linux is [10. Linux](./10-linux-distribution.md). The shared release — keys,
GitHub Actions, then one platform at a time — is
**[RELEASING.md](../RELEASING.md)**.

## What the user sees, with and without

| Build                        | What macOS says when they open it                                                                                                        |
| ---------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| Unsigned                     | _"OpenPrompt is damaged and can't be opened."_ — or on some versions, blocked outright. Looks like malware to them.                      |
| Signed, not notarized        | _"Apple could not verify OpenPrompt is free of malware."_ Openable only via right-click → Open, or System Settings → Privacy & Security. |
| Signed + notarized + stapled | **Nothing.** It opens like any other app, offline too.                                                                                   |

Only the third is worth shipping. The stapling matters: without it the check
needs a network round-trip to Apple, so a user on a bad connection is back to a
warning.

## What "works on every Mac" actually requires

Four separate things, and missing any one of them breaks a subset of machines:

| Requirement                                      | Machines it covers                     | Where it is set                                            |
| ------------------------------------------------ | -------------------------------------- | ---------------------------------------------------------- |
| Developer ID signature + notarization + stapling | every Mac that did not build the app   | steps 1–4 below                                            |
| `--target universal-apple-darwin`                | Intel Macs as well as Apple Silicon    | step 5                                                     |
| `minimumSystemVersion: 13.0`                     | Ventura and later; older Macs are out  | `src-tauri/tauri.conf.json` → `bundle.macOS` (already set) |
| Hardened runtime entitlements                    | notarization refuses the build without | `src-tauri/Entitlements.plist` (already set)               |

The last two are already correct in the repo. The first two are what you are
setting up now.

---

# One-time setup

## 0. Prerequisites on the build machine

```bash
xcode-select -p                 # must print a path; if not: xcode-select --install
xcrun --find notarytool         # must print a path
node -v && rustc -vV            # Tauri needs both
```

Command Line Tools are enough — full Xcode is not required for a Developer ID
build. (Xcode only makes step 2 easier; there is a no-Xcode route below.)

## 1. Apple Developer Program — $99/year

<https://developer.apple.com/programs/>. An individual account is fine; you do
not need an organisation. Note your **Team ID** (10 characters, on the
membership page) — you will need it twice below.

## 2. Create the Developer ID Application certificate

> **Not** "Apple Development", "Apple Distribution" or "Mac Installer" —
> Gatekeeper accepts only **Developer ID Application** for direct downloads.
> Picking the wrong one is the single most common way to lose an afternoon.

**With Xcode:** Settings → Accounts → your Apple ID → Manage Certificates → **+**
→ **Developer ID Application**. It generates the key and CSR for you.

**Without Xcode** (this machine has only Command Line Tools):

1. Keychain Access → menu **Keychain Access → Certificate Assistant → Request a
   Certificate From a Certificate Authority**
2. Enter your email and name, choose **Saved to disk**, and tick **Let me
   specify key pair information**. Key size 2048, algorithm RSA. Save the
   `.certSigningRequest`.
3. <https://developer.apple.com/account/resources/certificates/add> →
   **Developer ID Application** → upload the CSR → download the `.cer`
4. Double-click the `.cer` to install it into the **login** keychain

Either way, confirm it landed:

```bash
security find-identity -v -p codesigning
```

You want a line reading `Developer ID Application: Your Name (TEAMID)`. That
whole string — without the leading hash and without the quotes — is your
`APPLE_SIGNING_IDENTITY`.

If it prints `0 valid identities found`, the certificate is not in this
keychain: either the `.cer` was never double-clicked, or it was installed
against a private key that lives on a different Mac (see
[Moving to a second machine](#moving-to-a-second-machine)).

## 3. Credentials for notarization

Notarization uploads the app to Apple, which scans it and issues a ticket. Two
ways to authenticate — pick one.

**App-specific password** (simplest, fine for a personal build machine):

1. <https://account.apple.com> → Sign-In and Security → App-Specific Passwords
2. Generate one, call it `notarytool`, copy the `xxxx-xxxx-xxxx-xxxx` value

**App Store Connect API key** (better for CI or a shared machine — no personal
Apple ID in secrets, and revocable on its own):

1. <https://appstoreconnect.apple.com/access/integrations/api> → **+**
2. Access: **Developer**. Download the `.p8` — you get exactly one chance
3. Note the Key ID and the Issuer ID
4. Move the `.p8` to `~/private_keys/`, keeping Apple's `AuthKey_KEYID.p8`
   name. Tauri searches that folder for that name, so nothing else has to point
   at it.

## 4. Put the keys where the build finds them

The keys are build-machine secrets: they must not go in the repo, and they must
not go in `.env` (which Vite inlines into the shipped bundle — see
[1. Setup](./1-setup.md)). They all live in **one folder outside the working
tree, `~/private_keys`**, which is the same on every machine you release from:

| File                     | Contents                                                                                                                          |
| ------------------------ | --------------------------------------------------------------------------------------------------------------------------------- |
| `openprompt-signing.env` | the variables below (template `.env.signing.example`)                                                                             |
| `openprompt-updater.key` | Tauri updater private key, with `.pub` beside it — [7. Updater](./7-updater.md)                                                   |
| `AuthKey_KEYID.p8`       | App Store Connect API key from step 3                                                                                             |
| `apple-developer-id.p12` | the certificate export from [Moving to a second machine](#moving-to-a-second-machine); CI reads it, local builds use the keychain |
| `windows-codesign.pfx`   | Windows certificate, when there is one — [9. Windows](./9-windows-distribution.md)                                                |

```bash
mkdir -p ~/private_keys && chmod 700 ~/private_keys
cp .env.signing.example ~/private_keys/openprompt-signing.env
chmod 600 ~/private_keys/*
$EDITOR ~/private_keys/openprompt-signing.env
```

Fill in `APPLE_SIGNING_IDENTITY` plus **one** of the two credential blocks.
Leave `APPLE_API_KEY_PATH` unset. `release.sh` derives it as
`~/private_keys/AuthKey_$APPLE_API_KEY.p8`, which keeps the env file portable
between machines. A leftover `APPLE_API_KEY_PATH` that points at a missing
file (the old `~/.appstoreconnect/private_keys` layout) is ignored when that
`.p8` is already in `~/private_keys`. Use a different folder with
`KEYS_DIR=/some/folder ./scripts/release.sh`, or a different env file with
`SIGNING_ENV=/some/file`.

`*signing.env`, `*.key`, `*.p8`, `*.p12`, `*.pfx` and `private_keys/` are
gitignored, so a stray copy in the repo will not be committed by accident. Back
the whole folder up to your password manager now — a lost app-specific password
is regenerated in a minute, but a lost certificate private key is not (step 2
again, and old builds keep working), and a lost updater key cuts every
installed copy off from updates for good.

If `~/private_keys`, `openprompt-signing.env`, or `openprompt-updater.key` is
missing, `release.sh` stops with `folder not found` or `file not found` and
that path.

## 5. Build targets for Intel Macs

The app must run on Apple Silicon _and_ Intel or half your downloads break:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
```

`release.sh` refuses a universal build if either is missing.

---

# Building a release

```bash
TARGET=universal-apple-darwin ./scripts/release.sh
```

That script is the supported path. It loads `~/private_keys/openprompt-signing.env`
and the updater key beside it, checks the certificate is actually in the
keychain and that notarization credentials are complete, builds, verifies the
result, and merges the build into `latest.json` for the in-app updater
([7. Updater](./7-updater.md)).

It **fails before building** rather than quietly producing an unsigned artifact.
For a local unsigned build — testing only, never for distribution:

```bash
ALLOW_UNSIGNED=1 TARGET=universal-apple-darwin ./scripts/release.sh
```

Doing it by hand is the same thing without the checks. Tauri signs, notarizes
and staples in one pass when these are in the environment:

```bash
export APPLE_SIGNING_IDENTITY="Developer ID Application: Your Name (TEAMID)"
export APPLE_ID="you@example.com"
export APPLE_PASSWORD="xxxx-xxxx-xxxx-xxxx"
export APPLE_TEAM_ID="TEAMID"
npm run tauri build -- --target universal-apple-darwin
```

With an API key instead of an Apple ID, swap the middle three for:

```bash
export APPLE_API_KEY="KEYID"
export APPLE_API_ISSUER="ISSUER-UUID"
# APPLE_API_KEY_PATH only if the .p8 is not ~/private_keys/AuthKey_KEYID.p8
```

The DMG lands in
`src-tauri/target/universal-apple-darwin/release/bundle/dmg/`.

Notarization takes 2–15 minutes and the build blocks on it — the first build
after a `cargo clean` is 20 minutes of compiling on top of that. A failure
prints a submission id; get the reason with:

```bash
xcrun notarytool log <submission-id> --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_PASSWORD"
```

## Verify before you publish

`release.sh` runs these for you and stops if any fails. To check a build by
hand:

```bash
APP=src-tauri/target/universal-apple-darwin/release/bundle/macos/OpenPrompt.app

codesign --verify --deep --strict --verbose=2 "$APP"   # "satisfies its Designated Requirement"
spctl -a -vvv -t exec "$APP"                           # "source=Notarized Developer ID"
xcrun stapler validate "$APP"                          # "The validate action worked!"
lipo -archs "$APP/Contents/MacOS/openprompt"           # "x86_64 arm64"
```

Only the **app** carries a notarization ticket. Tauri builds the DMG around the
already-stapled app and never submits the DMG itself, so
`xcrun stapler validate` on the `.dmg` reports _does not have a ticket stapled_.
That is expected, not a failure: Gatekeeper assesses the app when it is opened,
and the ticket stapled inside it works offline.

That last one is the Intel half: a `universal` filename does not prove a
universal binary, and a build that skipped `x86_64-apple-darwin` fails on every
Intel Mac with no warning beforehand.

The real test: copy the DMG to a Mac that has never seen the app, download it
**through a browser** (so it carries the quarantine flag — AirDrop and `scp` do
not, and will pass even when something is wrong), and open it.

## Publishing

Anywhere that serves a file over HTTPS works — the notarization ticket travels
inside the app, so the host is not part of the trust.

- **GitHub Releases** — free and versioned. Artifacts go to the public
  `alansaix/openprompt-releases` repo, not this one; the updater fetches release
  assets anonymously and a private repo 404s it. See
  [7. Updater](./7-updater.md).
- **S3 + CloudFront** — if you would rather keep downloads on your own domain.

Whichever you choose, link the DMG from the website next to the privacy policy,
and say which macOS versions it supports: this build sets
`minimumSystemVersion` to **13.0**, so Ventura and later.

---

# Keeping it working

## Moving to a second machine

The certificate is useless without the private key that made the CSR, and that
key only exists in the keychain of the Mac from step 2. Downloading the `.cer`
again on a new Mac gives you a certificate that cannot sign anything.

To move it: **Keychain Access → My Certificates**, right-click the
`Developer ID Application` entry → **Export** → save as
`~/private_keys/apple-developer-id.p12`, set a strong password. On the other
Mac, double-click the `.p12` and enter that password. Store the `.p12` and its
password in your password manager as well — it is the one piece of this setup
that is genuinely hard to replace.

Never commit the `.p12` (it is gitignored) and never put it in the app bundle.

## Releasing from CI

`.github/workflows/release.yml` builds the universal macOS target on a macOS
runner, signs it with the Developer ID `.p12`, and notarizes with the API key
from `~/private_keys`. The tag, the secrets, and how that job sits next to the
Linux and Windows jobs are in
[RELEASING.md Part 4](../RELEASING.md#part-4--release-with-github-actions-all-platforms).

The runner writes `AuthKey_<KEYID>.p8` to `~/private_keys/` and Tauri finds it
there by name. `APPLE_CERTIFICATE` and `APPLE_CERTIFICATE_PASSWORD` stand in
for the login keychain: Tauri imports the `.p12` into a temporary one.

`scripts/release.sh` remains the way to test a signing change on this Mac
without pushing a tag.

## Troubleshooting

| Symptom                                                                    | Cause                                                                                                                                                                                    |
| -------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `0 valid identities found`                                                 | Certificate not installed, or its private key is on another Mac. Step 2 / export a `.p12`.                                                                                               |
| `errSecInternalComponent` during signing                                   | Keychain locked, or the key's access control is prompting. Unlock the login keychain.                                                                                                    |
| Build signs, then `spctl` says `source=Unnotarized Developer ID`           | Notarization credentials were missing, so Tauri skipped it. `release.sh` now refuses this.                                                                                               |
| `xcrun stapler validate` → `does not have a ticket stapled`                | Notarization failed or was skipped; read the `notarytool log`.                                                                                                                           |
| `bundle_dmg.sh` fails _after_ notarization succeeded                       | The Finder AppleScript that lays out the DMG window was refused. Allow your terminal to control Finder (System Settings → Privacy & Security → Automation), or rerun with `PLAIN_DMG=1`. |
| Notarization rejected: `The signature does not include a secure timestamp` | Signed without hardened runtime. Check `bundle.macOS.entitlements` still points at `Entitlements.plist`.                                                                                 |
| Users on Intel Macs report it will not open                                | Built for one arch. `lipo -archs` on the binary; rebuild with `universal-apple-darwin`.                                                                                                  |
| `"OpenPrompt" is damaged` on the downloader's Mac only                     | Unsigned or corrupted download. Verify with the four commands above on a fresh copy.                                                                                                     |

## When the certificate expires

Developer ID certificates last 5 years; membership is yearly. If membership
lapses, **already-notarized builds keep working** — the ticket does not expire.
You just cannot sign new ones until you renew.

## Updating installed copies

Users who downloaded a DMG have no update path unless you give them one.
`tauri-plugin-updater` is already wired into the app: it checks a JSON manifest
you publish alongside the DMG and updates itself. See
[7. Updater](./7-updater.md).
