# Shipping updates to installed copies

> Doing a release right now? Follow **[RELEASING.md](../RELEASING.md)**.

A user who downloaded the DMG has no way to get the next version unless the app
fetches it. This is how to give it one, with `tauri-plugin-updater`.

Everything below is verified against the toolchain in this repo (Tauri CLI
2.11.4): `createUpdaterArtifacts`, `TAURI_SIGNING_PRIVATE_KEY`,
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` and `tauri signer generate` all exist here.

## Status: steps 1-3 and 5 are done

Wired up in the repo already:

- both plugins in `src-tauri/Cargo.toml` and `package.json`, registered in
  `src-tauri/src/lib.rs`
- `plugins.updater` (pubkey + GitHub `latest.json` endpoint) and
  `bundle.createUpdaterArtifacts` in `tauri.conf.json`
- `updater:default` and `process:allow-restart` in
  `src-tauri/capabilities/default.json`
- a **Check for updates** button in Settings (`src/components/settings-view.tsx`)
- `scripts/release.sh` - builds one platform locally, signs and notarizes the
  macOS build, and merges the result into `latest.json` for you to upload by
  hand
- `.github/workflows/release.yml` - the same thing for every platform at once,
  on a tag push, publishing straight to the releases repo. Tauri cannot
  cross-compile, so each platform gets its own runner

The keypair lives at `~/private_keys/openprompt-updater.key` (+ `.pub`), in the
same folder as every other release key ([RELEASING.md Part 3](../RELEASING.md#part-3--put-the-keys-into-this-codebase)).
It has **no password** - it was generated non-interactively; regenerate with
`-p` if you want one. Back it up before shipping anything: lose it and
installed copies can never be updated.

**macOS code signing is now set up** - the Apple Developer account exists, and
`release.sh` loads the Developer ID keys from
`~/private_keys/openprompt-signing.env` and refuses to build an unsigned macOS
artifact. Do [6. macOS](./6-mac-distribution.md) first if that file is not
filled in yet.

Windows builds are still unsigned (SmartScreen warning) - that needs a separate
Authenticode certificate, see [9. Windows](./9-windows-distribution.md). Linux
needs no such thing. The updater works without any of it - it verifies its own
signature - the OS warnings are only about how the OS greets a new binary.

## Releasing by hand, on all three platforms

Tauri cannot cross-compile: a macOS build needs a Mac, a Windows build needs
Windows, a Linux build needs Linux. So run the same script once per OS.

```bash
./scripts/release.sh
```

| Host               | Updates via                                             | First download |
| ------------------ | ------------------------------------------------------- | -------------- |
| macOS              | `.app.tar.gz`                                           | `.dmg`         |
| Windows (Git Bash) | `*-setup.exe` (NSIS - the installer is also the update) | same `.exe`    |
| Linux              | `.AppImage` (the only format the updater handles)       | `.deb`         |

Each run signs its artifact and **merges** its platform into `latest.json`,
leaving the others intact - so carry `latest.json` from machine to machine
(copy it in before running, take the updated one away after). Skipping a
platform is fine; its users just see no update.

Same `~/private_keys/openprompt-updater.key` on every machine - copy the whole
`~/private_keys` folder across. One public key is baked into every build, so a
Windows update signed by a different key is rejected by the Windows app just as
hard as by the Mac one.

Then create a release at
`github.com/alansaix/openprompt-releases/releases/new`, tag it `v<version>`
matching `tauri.conf.json`, upload every artifact plus the merged
`latest.json`, and publish it - the endpoint resolves to the latest
**published** release, so a draft updates nobody.

## Releases live in a separate public repo

Binaries are not published to the source repo, `alansaix/openprompt`. They go
to the public `alansaix/openprompt-releases`, which has to stay public: the
updater downloads release assets **anonymously**, and GitHub answers 404 for a
private repo's assets, which the app reports as _"Could not fetch a valid
release JSON from the remote"_.

That repo needs nothing in it but releases. The name is in two places and they
have to agree: `plugins.updater.endpoints` in `tauri.conf.json`, and `REPO` in
`scripts/release.sh` (override per-run with `RELEASES_REPO=...`).

Sanity check any time the button errors - this must print JSON, not `Not
Found`:

```bash
curl -sL https://github.com/alansaix/openprompt-releases/releases/latest/download/latest.json
```

Bump `version` in `tauri.conf.json`, `package.json` and `src-tauri/Cargo.toml`
first; the updater compares against the first.

`npm run tauri build` on its own now fails with "private key not set" -
`createUpdaterArtifacts` needs the key. Use the script, or export
`TAURI_SIGNING_PRIVATE_KEY` yourself.

The original five steps, for reference:

## 1. Generate the signing keypair

This is **separate from the Apple certificate**. Apple's signature proves the
app came from you; this one proves an _update_ came from you. Both are required

- Gatekeeper checks the first, the updater checks the second.

```bash
mkdir -p ~/private_keys && chmod 700 ~/private_keys
npx tauri signer generate -w ~/private_keys/openprompt-updater.key
```

It prints a **public key**, writes the private key to that path and the public
key to `openprompt-updater.key.pub` beside it. Set a password when prompted.

> ⚠️ **Back the private key up somewhere you would still have after losing this
> machine.** Lose it and you can never update the copies already installed -
> every existing user has to find and download the new version by hand. The
> public key is baked into every shipped build, and only the matching private
> key can sign an update it will accept.

Private key and password go in your password manager and in CI secrets. Never in
the repo.

## 2. Install the plugin

```bash
cd src-tauri && cargo add tauri-plugin-updater && cd ..
npm install @tauri-apps/plugin-updater @tauri-apps/plugin-process
```

`plugin-process` is what relaunches the app once an update is installed.

## 3. Configure

**`src-tauri/tauri.conf.json`** - add to the existing `bundle` block, and a new
`plugins` block:

```json
{
  "bundle": {
    "createUpdaterArtifacts": true
  },
  "plugins": {
    "updater": {
      "pubkey": "PASTE_THE_PUBLIC_KEY_FROM_STEP_1",
      "endpoints": ["https://github.com/YOUR_ORG/openprompt/releases/latest/download/latest.json"]
    }
  }
}
```

`createUpdaterArtifacts` makes the build emit `.app.tar.gz` and
`.app.tar.gz.sig` next to the DMG. Those two are the update; the DMG stays the
first-time download.

**`src-tauri/capabilities/default.json`** - add to `permissions`:

```json
"updater:default",
"process:allow-restart"
```

**`src-tauri/src/lib.rs`** - register both plugins next to the dialog one:

```rust
.plugin(tauri_plugin_updater::Builder::new().build())
.plugin(tauri_plugin_process::init())
```

## 4. Build, signed twice

Apple's keys for Gatekeeper, yours for the update:

```bash
export TAURI_SIGNING_PRIVATE_KEY="$(cat ~/private_keys/openprompt-updater.key)"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="your-key-password"
# …plus the APPLE_* variables from docs/6-mac-distribution.md
npm run tauri build -- --target universal-apple-darwin
```

`./scripts/release.sh` does both halves for you: it exports the updater key from
`~/private_keys/openprompt-updater.key` and loads the Apple keys from
`~/private_keys/openprompt-signing.env`.

Then publish a `latest.json` alongside the artifacts:

```json
{
  "version": "0.2.0",
  "notes": "What changed in this release",
  "pub_date": "2026-08-17T00:00:00Z",
  "platforms": {
    "darwin-aarch64": {
      "signature": "CONTENTS_OF_THE_.sig_FILE",
      "url": "https://github.com/YOUR_ORG/openprompt/releases/download/v0.2.0/OpenPrompt.app.tar.gz"
    },
    "darwin-x86_64": {
      "signature": "CONTENTS_OF_THE_.sig_FILE",
      "url": "https://github.com/YOUR_ORG/openprompt/releases/download/v0.2.0/OpenPrompt.app.tar.gz"
    }
  }
}
```

Hand-writing that per release is a mistake waiting to happen, which is why
`scripts/release.sh` generates and merges it. `tauri-action` does the same thing
in CI (`uploadUpdaterJson` is on by default), reading the `latest.json` already
attached to the release and merging its own platform in - which is exactly why
the build matrix in `release.yml` is `max-parallel: 1`. Two jobs finishing
together both read the pre-merge copy, and the loser's platform vanishes from
the manifest with no error. The secrets are listed in
[RELEASING.md Part 4](../RELEASING.md#part-4--release-with-github-actions-all-platforms).

## 5. Check for updates from the app

```ts
import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';

const update = await check();
if (update) {
  await update.downloadAndInstall();
  await relaunch();
}
```

Put this behind a button in Settings before you consider checking on launch. An
update that fails silently at startup is painful to diagnose; one behind a
button that a user pressed tells you exactly when it ran.

## Traps

**macOS: notarize before packaging.** The `.app.tar.gz` has to contain the _already
notarized_ app. The Tauri build does this in the right order when the `APPLE_*`
variables are set. Notarize separately afterwards and the archive holds an
un-notarized app - the DMG is fine, and everyone who updates gets a Gatekeeper
warning instead.

**The platform key must be one the installed app asks for.** (`release.sh`
derives it for you.) An installed app looks up only its own
`darwin-aarch64` or `darwin-x86_64` (after `…-app`); `tauri-plugin-updater` has
no `darwin-universal` fallback. So a `--target universal-apple-darwin` build is
published under **both** keys, pointing at the same archive. A manifest keyed
only `darwin-universal` updates no Mac at all - `check()` returns nothing, with
no error, and the update simply never appears. v0.1.5 shipped exactly that.

**Bump the version in `tauri.conf.json`.** That is what the updater compares
against, not `package.json`. `npm version` only touches the latter, so they
drift unless you change all three: `tauri.conf.json`, `package.json` and
`src-tauri/Cargo.toml`.

## Order to do this in

1. Get the notarized DMG working end to end first — `docs/6-mac-distribution.md`.
2. Ship one version that way.
3. Then add the updater and ship a second.

Doing it in that order means a failed update check is unambiguously the
updater's fault rather than the signing setup's. And add it **before** you have
real users: anyone on a build with no update path has to be told to re-download,
which is a message you only get to send so many times.
