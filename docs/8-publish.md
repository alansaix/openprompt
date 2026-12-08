# Publishing a release

Two ways to ship. GitHub Actions builds every platform from one tag and
publishes them to `alansaix/openprompt-releases`. A local `release.sh` run
builds the machine you are on: a Mac for the universal macOS app, a Windows PC
for the Windows installers.

Every release secret lives in **one folder outside the repo**, `~/private_keys`.
The folder is mode `700` and each file in it is mode `600`. Nothing in it is
committed, and nothing in it is read by Vite, so it does not ship inside the
app. Copy the whole folder when you move to another machine.

## What is in `~/private_keys`

| File                         | Contents                                                                                                                                    | Who reads it                                                                                               |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| `openprompt-signing.env`     | The variables below. Template: `.env.signing.example`.                                                                                      | `release.sh` and `sync-ci-secrets.sh`                                                                      |
| `openprompt-updater.key`     | Tauri updater **private** key. One line of text. Signs every update on macOS, Windows, and Linux.                                           | `release.sh`; the file's text is the `TAURI_SIGNING_PRIVATE_KEY` secret                                    |
| `openprompt-updater.key.pub` | The matching public key, the same string as `plugins.updater.pubkey` in `tauri.conf.json`.                                                  | Kept beside its pair. The app already has this string baked in.                                            |
| `AuthKey_<KEYID>.p8`         | App Store Connect API key used to notarize the Mac build. Keep the name Apple gave the download. `<KEYID>` is the value of `APPLE_API_KEY`. | Tauri, by that filename. `sync-ci-secrets.sh` base64-encodes it into `APPLE_API_KEY_BASE64`.               |
| `apple-developer-id.p12`     | Developer ID certificate plus its private key, exported from Keychain Access.                                                               | CI only. Your Mac signs from the login keychain. The workflow imports this file into a temporary keychain. |
| `windows-codesign.pfx`       | Windows Authenticode certificate, once you have one.                                                                                        | `release.sh` on Windows. Until the file exists, Windows installers are unsigned.                           |

`openprompt-updater.key` and `openprompt-signing.env` are specific to this app.
The `.p8`, `.p12`, and `.pfx` keep the names their issuers gave them.

### Lines inside `openprompt-signing.env`

```bash
APPLE_SIGNING_IDENTITY="Developer ID Application: Your Name (TEAMID)"
APPLE_API_KEY="KEYID"
APPLE_API_ISSUER="00000000-0000-0000-0000-000000000000"
RELEASES_TOKEN="github_pat_..."
APPLE_CERTIFICATE_PASSWORD="..."
```

| Variable                                                    | Contents                                                                                                     | Needed for              |
| ----------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ | ----------------------- |
| `APPLE_SIGNING_IDENTITY`                                    | The exact `Developer ID Application: … (TEAMID)` string from `security find-identity -v -p codesigning`.     | Local Mac builds and CI |
| `APPLE_API_KEY`                                             | The Key ID from the App Store Connect API key page. Also the `<KEYID>` in the `.p8` filename.                | Notarization            |
| `APPLE_API_ISSUER`                                          | The Issuer ID on that same page, a UUID.                                                                     | Notarization            |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`                        | Password for `openprompt-updater.key`, if you set one when generating it. Leave unset when the key has none. | Updater signing         |
| `RELEASES_TOKEN`                                            | Fine-grained GitHub token, **Contents: Read and write**, on `openprompt-releases` only.                      | CI publishing           |
| `APPLE_CERTIFICATE_PASSWORD`                                | Password you chose when exporting `apple-developer-id.p12`.                                                  | CI Mac signing          |
| `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`, `AZURE_TENANT_ID` | Azure Artifact Signing credentials. Empty until [9. Windows](./9-windows-distribution.md) Route 1.           | Signed Windows builds   |
| `WINDOWS_CERTIFICATE_PASSWORD`                              | Password for `windows-codesign.pfx`. Empty until Route 2 of that doc.                                        | Signed Windows builds   |

Leave `APPLE_API_KEY_PATH` unset. `release.sh` finds the `.p8` as `~/private_keys/AuthKey_$APPLE_API_KEY.p8`.

The workflow still needs three of these in the folder before it can publish:

| In `~/private_keys`                                            | GitHub secret                | What it is                                                                                                                                             |
| -------------------------------------------------------------- | ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `RELEASES_TOKEN="github_pat_..."` in `openprompt-signing.env`  | `RELEASES_TOKEN`             | Fine-grained token, **Contents: Read and write**, on `openprompt-releases` only. [Create one](https://github.com/settings/personal-access-tokens/new). |
| `apple-developer-id.p12`                                       | `APPLE_CERTIFICATE`          | Developer ID export. Keychain Access → My Certificates → right-click **Developer ID Application** → Export.                                            |
| `APPLE_CERTIFICATE_PASSWORD="..."` in `openprompt-signing.env` | `APPLE_CERTIFICATE_PASSWORD` | The password you set on that `.p12`.                                                                                                                   |

Linux needs nothing else. Windows publishes unsigned until you add a certificate
([9. Windows](./9-windows-distribution.md)); SmartScreen warns on those
installers.

## GitHub Actions — every platform

After those three are in the folder:

```bash
./scripts/sync-ci-secrets.sh            # lists what it would set, and anything still missing
./scripts/sync-ci-secrets.sh --apply    # writes the secrets to alansaix/openprompt
```

Then bump `version` in `src-tauri/tauri.conf.json`, `package.json` and
`src-tauri/Cargo.toml` to the same number, and push a matching tag:

```bash
git tag v0.1.5 && git push origin v0.1.5
```

That runs `.github/workflows/release.yml`, which builds four artifacts into one
draft on `openprompt-releases` and publishes the draft only if every build
succeeds:

- macOS universal (Apple Silicon and Intel)
- Linux x64
- Windows x64
- Windows ARM

Linux ARM stays off: its matrix entry is commented out in the workflow.

Replace `v0.1.5` with the version you just set. The tag has to be `v` plus the
`version` in `tauri.conf.json`, or the first job fails before it builds.

## Local release — this machine

Use this to build on hardware you control. Tauri cannot cross-compile, so the
Mac commands run on a Mac and the Windows commands run on Windows (Git Bash),
with `~/private_keys` copied onto that machine.

### macOS

```bash
rustup target add x86_64-apple-darwin
TARGET=universal-apple-darwin ./scripts/release.sh
```

`aarch64-apple-darwin` is already the native target on an Apple Silicon Mac.
The script refuses the universal build until the Intel target is installed too.
The result is a signed, notarized DMG plus an updater archive, merged into
`latest.json`.

### Windows

On the Windows PC, in Git Bash, from this repo:

```bash
rustup target add x86_64-pc-windows-msvc aarch64-pc-windows-msvc
TARGET=x86_64-pc-windows-msvc ./scripts/release.sh
TARGET=aarch64-pc-windows-msvc ./scripts/release.sh
```

Copy `latest.json` onto the PC before the first Windows run, and take the
updated file away after. Each run merges its own platform and leaves the others
alone. With no Windows certificate in `~/private_keys` the script warns and
builds an unsigned installer, which is what the GitHub workflow ships today.

Upload the artifacts the script prints, plus `latest.json`, to a release on
`alansaix/openprompt-releases` tagged `v<version>`. The updater only sees a
published release.
