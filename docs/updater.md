# Shipping updates to installed copies

A user who downloaded the DMG has no way to get the next version unless the app
fetches it. This is how to give it one, with `tauri-plugin-updater`.

Everything below is verified against the toolchain in this repo (Tauri CLI
2.11.4): `createUpdaterArtifacts`, `TAURI_SIGNING_PRIVATE_KEY`,
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` and `tauri signer generate` all exist here.

## Where this repo starts

Nothing is wired up yet:

- no `tauri-plugin-updater` in `src-tauri/Cargo.toml`
- no `@tauri-apps/plugin-updater` in `package.json`
- `src-tauri/capabilities/default.json` grants only `core:default` and
  `dialog:default`
- no `plugins.updater` block in `tauri.conf.json`

So this is a from-scratch add, in five steps.

## 1. Generate the signing keypair

This is **separate from the Apple certificate**. Apple's signature proves the
app came from you; this one proves an _update_ came from you. Both are required

- Gatekeeper checks the first, the updater checks the second.

```bash
npx tauri signer generate -w ~/.tauri/openprompt.key
```

It prints a **public key** and writes the private key to that path. Set a
password when prompted.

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
export TAURI_SIGNING_PRIVATE_KEY="$(cat ~/.tauri/openprompt.key)"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="your-key-password"
# …plus the APPLE_* variables from docs/distribution.md
npm run tauri build -- --target universal-apple-darwin
```

Then publish a `latest.json` alongside the artifacts:

```json
{
  "version": "0.2.0",
  "notes": "What changed in this release",
  "pub_date": "2026-08-17T00:00:00Z",
  "platforms": {
    "darwin-universal": {
      "signature": "CONTENTS_OF_THE_.sig_FILE",
      "url": "https://github.com/YOUR_ORG/openprompt/releases/download/v0.2.0/OpenPrompt_0.2.0_universal.app.tar.gz"
    }
  }
}
```

Hand-writing that per release is a mistake waiting to happen. The workflow in
`.github/workflows/release.yml` already uses `tauri-action`; add
`includeUpdaterJson: true` to its `with:` block and it generates and uploads
this file itself. Add the two `TAURI_SIGNING_*` values to the repository secrets
at the same time.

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

## Three traps, all macOS-specific

**Notarize before packaging.** The `.app.tar.gz` has to contain the _already
notarized_ app. The Tauri build does this in the right order when the `APPLE_*`
variables are set. Notarize separately afterwards and the archive holds an
un-notarized app - the DMG is fine, and everyone who updates gets a Gatekeeper
warning instead.

**The platform key must match the target.** `--target universal-apple-darwin`
produces `darwin-universal`, not `darwin-aarch64`. Get it wrong and `check()`
returns nothing at all, with no error - the update simply never appears.

**Bump the version in `tauri.conf.json`.** That is what the updater compares
against, not `package.json`. `npm version` only touches the latter, so they
drift unless you change both.

## Order to do this in

1. Get the notarized DMG working end to end first - `docs/distribution.md`.
2. Ship one version that way.
3. Then add the updater and ship a second.

Doing it in that order means a failed update check is unambiguously the
updater's fault rather than the signing setup's. And add it **before** you have
real users: anyone on a build with no update path has to be told to re-download,
which is a message you only get to send so many times.
