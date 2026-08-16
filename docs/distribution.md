# Shipping OpenPrompt outside the App Store

Yes - you can hand people a `.dmg` they download, drag and run, with no warning
and no right-click-Open trick. It takes three things: a **Developer ID
certificate**, **notarization**, and **stapling**. This is the same route
Docker, Figma and every other non-App-Store Mac app uses.

## What the user sees, with and without

| Build                        | What macOS says when they open it                                                                                                        |
| ---------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| Unsigned                     | _"OpenPrompt is damaged and can't be opened."_ — or on some versions, blocked outright. Looks like malware to them.                      |
| Signed, not notarized        | _"Apple could not verify OpenPrompt is free of malware."_ Openable only via right-click → Open, or System Settings → Privacy & Security. |
| Signed + notarized + stapled | **Nothing.** It opens like any other app, offline too.                                                                                   |

Only the third is worth shipping. The stapling matters: without it the check
needs a network round-trip to Apple, so a user on a bad connection is back to a
warning.

## One-time setup

### 1. Apple Developer Program — $99/year

<https://developer.apple.com/programs/>. An individual account is fine; you do
not need an organisation. Note your **Team ID** (10 characters, on the
membership page) — you will need it twice below.

### 2. Create the Developer ID Application certificate

Certificates → Identifiers → Profiles → **+** → **Developer ID Application**.

Do it from Xcode (Settings → Accounts → Manage Certificates → **+**) if you have
it; it handles the CSR for you. Otherwise generate a CSR in Keychain Access
(Certificate Assistant → Request a Certificate From a Certificate Authority),
upload it, download the `.cer`, double-click to install.

Check it landed:

```bash
security find-identity -v -p codesigning
```

You want a line reading `Developer ID Application: Your Name (TEAMID)`. That
whole string is your `APPLE_SIGNING_IDENTITY`.

> **Not** "Apple Development" or "Apple Distribution" — those are for Xcode
> testing and the App Store. Gatekeeper only accepts Developer ID for direct
> downloads.

### 3. Credentials for notarization

Notarization uploads the app to Apple, which scans it and signs a ticket. Two
ways to authenticate — pick one.

**App-specific password** (simplest):

1. <https://account.apple.com> → Sign-In and Security → App-Specific Passwords
2. Generate one, call it `notarytool`, copy the `xxxx-xxxx-xxxx-xxxx` value

**App Store Connect API key** (better for CI — no personal Apple ID in secrets):

1. <https://appstoreconnect.apple.com/access/integrations/api> → **+**
2. Access: **Developer**. Download the `.p8` — you get one chance
3. Note the Key ID and Issuer ID

### 4. Build targets for Intel Macs

The app must run on Apple Silicon _and_ Intel or half your downloads break:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
```

## Building a release

Set the environment, then build. Tauri signs, notarizes and staples in one pass
when these are present:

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
export APPLE_API_KEY_PATH="/absolute/path/AuthKey_KEYID.p8"
```

The DMG lands in
`src-tauri/target/universal-apple-darwin/release/bundle/dmg/`.

Notarization takes 2–15 minutes and the build blocks on it. A failure prints a
submission id; get the reason with:

```bash
xcrun notarytool log <submission-id> --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_PASSWORD"
```

## Verify before you publish

Run all three against the built DMG. If any fails, users will see a warning:

```bash
spctl -a -vvv -t install "src-tauri/target/universal-apple-darwin/release/bundle/macos/OpenPrompt.app"
```

Expect `source=Notarized Developer ID`.

```bash
codesign --verify --deep --strict --verbose=2 "src-tauri/target/universal-apple-darwin/release/bundle/macos/OpenPrompt.app"
```

Expect `satisfies its Designated Requirement`.

```bash
xcrun stapler validate "src-tauri/target/universal-apple-darwin/release/bundle/dmg/OpenPrompt_0.1.0_universal.dmg"
```

Expect `The validate action worked!`.

The real test: copy the DMG to a Mac that has never seen the app, download it
**through a browser** (so it carries the quarantine flag — AirDrop and `scp` do
not, and will pass even when something is wrong), and open it.

## Publishing

Anywhere that serves a file over HTTPS works — the notarization ticket travels
inside the app, so the host is not part of the trust.

- **GitHub Releases** — free, versioned, and what `.github/workflows/release.yml`
  in this repo publishes to when you push a `v*` tag. It needs the secrets
  listed at the top of that file before it will do anything.
- **S3 + CloudFront** — if you would rather keep downloads on your own domain.

Whichever you choose, link the DMG from the website next to the privacy policy,
and say which macOS versions it supports: this build sets
`minimumSystemVersion` to **13.0**, so Ventura and later.

## Updating

Users who downloaded a DMG have no update path unless you give them one.
`tauri-plugin-updater` is the usual answer: the app checks a JSON manifest you
publish alongside the DMG and updates itself. It needs its own signing key pair
(separate from Apple's), so it is a small piece of work rather than a config
line — worth doing before you have many users, not after.

## When the certificate expires

Developer ID certificates last 5 years; membership is yearly. If membership
lapses, **already-notarized builds keep working** — the ticket does not expire.
You just cannot sign new ones until you renew.
