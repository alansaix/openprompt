# Mac App Store: what ships today, and what blocks a sandboxed build

This is the state of macOS packaging in the repo, and an honest account of what
stands between it and a Mac App Store submission. It is written so nobody
spends a day on entitlements before finding the real problem.

## What is in the repo now

| File                               | What it does                                                                                                                                                                                        |
| ---------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src-tauri/Info.plist`             | Purpose strings macOS shows in its own permission prompts (Documents, Desktop, Downloads, Apple Events). Tauri merges it at bundle time.                                                            |
| `src-tauri/PrivacyInfo.xcprivacy`  | Apple's privacy manifest: no tracking, the data types we collect and why, and the required-reason APIs (file timestamps, user defaults) with their reason codes. Bundled into `Contents/Resources`. |
| `src-tauri/Entitlements.plist`     | **Hardened-runtime** entitlements for a notarized Developer ID build.                                                                                                                               |
| `tauri.conf.json` → `bundle.macOS` | Points at the entitlements, sets `minimumSystemVersion` to 13.0.                                                                                                                                    |

That set is complete and correct for **direct distribution**: sign with a
Developer ID, notarize, staple - which is what
[6. Distribution](./6-distribution.md) now walks through end to end, and what
`scripts/release.sh` does. It is also the content App Review wants to see - the
privacy manifest and purpose strings are needed either way.

Note the certificates are not interchangeable. A direct download is signed with
**Developer ID Application**; the App Store wants **Apple Distribution** plus
**Mac Installer Distribution** and a provisioning profile, and it re-signs the
upload on its own end. Having one says nothing about having the other.

## Why this is not yet a Mac App Store build

The Mac App Store requires **App Sandbox**
(`com.apple.security.app-sandbox`). Four things OpenPrompt does are things the
sandbox is specifically designed to prevent. None is a configuration problem;
each needs a product decision.

**1. It runs programs it does not ship.** `git`, `npx`, `claude-agent-acp`,
`cursor-agent`, `agy` — see `src-tauri/src/git.rs` and `src-tauri/src/acp.rs`.
A sandboxed app may only execute binaries inside its own bundle. There is no
entitlement that lifts this, and "the user installed it themselves" is not an
exception. Committing, cloning, Enhance-via-CLI and all of Agent Mode run this
way.

**2. It watches paths the user never picked in an open panel.** Prompt capture
reads the session files IDEs write, in fixed locations like
`~/.gemini/antigravity/brain` (`src-tauri/src/capture/watch.rs`). The sandbox
grants access to files chosen through `NSOpenPanel` and remembered as
security-scoped bookmarks. A path the app knows by convention is exactly what it
denies, so capture would silently record nothing.

**3. The tray Enhance action reads the focused text field** through the
Accessibility API (`src-tauri/src/platform/macos/`). Under the sandbox this
needs entitlements Apple does not grant to App Store apps.

**4. Autostart installs a LaunchAgent** (`MacosLauncher::LaunchAgent` in
`lib.rs`). App Store apps must use `SMAppService` login items instead. This one
_is_ a straightforward fix, unlike the three above.

## The routes, honestly

- **Notarized direct download.** Everything works, nothing has to be cut, and
  what is in the repo now covers it. This is what the app is built for.
- **A reduced App Store build.** Ship the sandboxed app without local CLI
  support, without disk-based prompt capture, and without tray Enhance -
  i.e. hosted Enhance and commit messages, projects opened through an open
  panel, and the dashboard - with no Agent Mode, which runs only on local
  CLIs. That is a genuinely different product, and it should be decided as
  one rather than discovered during review.
- **Both.** Feature-gate the sandbox-hostile paths behind a build flag and ship
  two binaries. The most work, and it doubles what has to be tested.

If the App Store route is chosen, tell me which of the three and I will do the
work; the second and third need the capture, ACP and autostart layers changed,
not just the plists.

## Checklist for the notarized build

`TARGET=universal-apple-darwin ./scripts/release.sh` does the first three and
verifies them; the list is here so you know what it is doing.

- [ ] `codesign` with a Developer ID Application certificate, `--options runtime`
- [ ] `xcrun notarytool submit --wait`
- [ ] `xcrun stapler staple`
- [ ] Universal binary, so Intel Macs work: `lipo -archs` prints `x86_64 arm64`
- [ ] Confirm the privacy policy URL on the listing matches
      <https://openprompt.tech/privacy>
- [ ] Keep `PrivacyInfo.xcprivacy`, `src/lib/legal.ts` and
      `openprompt-web/lib/legal.ts` saying the same thing
