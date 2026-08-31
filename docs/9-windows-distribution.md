# Shipping OpenPrompt on Windows

The Windows counterpart to [6-distribution.md](6-distribution.md). Branding is
solved in the repo; the SmartScreen warning is not something a build setting can
remove — it needs a **code-signing certificate**, which costs money and has to be
issued to you.

## What the user sees, with and without

| Build                                | What Windows says when they run the installer                                                                                                                      |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Unsigned                             | **"Windows protected your PC"** — a full-screen blue SmartScreen dialog. The Run button is hidden behind "More info", and the publisher reads _Unknown publisher_. |
| Signed with an **OV** certificate    | The Unknown-publisher line becomes your company name. SmartScreen may **still** warn until the certificate earns reputation — some downloads, over some weeks.     |
| Signed with an **EV** certificate    | **Nothing.** EV certificates carry SmartScreen reputation from the first build.                                                                                    |
| Signed via **Azure Trusted Signing** | **Nothing**, same as EV, and rented monthly instead of bought outright.                                                                                            |

Only the last two give the "no warning on day one" result. This is worth being
plain about: an OV certificate is cheaper and still leaves early users looking at
a scary dialog, because reputation is per-certificate and accrues with installs.

## What is already done

No action needed for these; they are in the repo.

- **Application icon** — `bundle.icon` in `tauri.conf.json` includes
  `icons/icon.ico` (16/24/32/48/64/256 px, 32-bit). `tauri_build::build()`
  compiles it into the exe as a resource, so Explorer, the taskbar and Alt-Tab
  all show the mark.
- **Installer branding** — `bundle.windows.nsis` sets `installerIcon` plus
  `headerImage` and `sidebarImage`, generated from the app icon by
  `src-tauri/installer/make-artwork.ps1`. NSIS does not scale these, so they are
  committed at the exact sizes it wants: header 150x57, sidebar 164x314, both
  24-bit BMP. Re-run the script after changing `icons/icon.png`.
- **No elevation prompt** — `installMode` is `currentUser`, so the installer
  writes under the user's profile and never triggers a UAC consent dialog.
  `perMachine` would put it in Program Files and require Administrator, which is
  a second security prompt on top of SmartScreen.

## Removing the SmartScreen warning

### 1. Get a certificate

Three routes, cheapest first:

| Option                    | Cost           | Removes the warning immediately?             |
| ------------------------- | -------------- | -------------------------------------------- |
| **Azure Trusted Signing** | ~$10/month     | Yes. Requires a legal entity 3+ years old.   |
| **OV code signing**       | ~$200–400/year | No — reputation has to build first.          |
| **EV code signing**       | ~$400–700/year | Yes. Ships on a hardware token or cloud HSM. |

Issuers include DigiCert, Sectigo, SSL.com and GlobalSign. All of them run an
identity check on the organisation, which takes days, so start before you need
it. Azure Trusted Signing is the cheapest path to a clean first run if the
eligibility rule fits you.

This step is yours: it involves payment and identity documents, and the private
key must stay with you.

### 2. Point Tauri at it

`digestAlgorithm` and `timestampUrl` are already set in `tauri.conf.json` —
timestamping is the important half, because a timestamped signature stays valid
after the certificate expires, and an untimestamped one dies with it. Add the
thumbprint to the same block:

```json
"windows": {
  "certificateThumbprint": "A1B2C3...",
  "digestAlgorithm": "sha256",
  "timestampUrl": "http://timestamp.digicert.com"
}
```

Get the thumbprint after importing the `.pfx` into the certificate store:

```bash
powershell -Command "Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Format-List Subject, Thumbprint"
```

For a token or HSM that cannot export a thumbprint — including Azure Trusted
Signing — use `signCommand` instead, which hands the file to any tool:

```json
"windows": {
  "signCommand": "trusted-signing-cli -e https://eus.codesigning.azure.net -a ACCOUNT -c PROFILE %1"
}
```

`%1` is the file being signed. Tauri signs the exe **and** the installer, so one
setting covers both.

### 3. Verify before shipping

```bash
powershell -Command "Get-AuthenticodeSignature 'src-tauri/target/release/bundle/nsis/OpenPrompt_0.1.0_x64-setup.exe' | Format-List Status, StatusMessage, SignerCertificate"
```

`Status` must be `Valid`. `NotSigned` means the thumbprint did not match anything
in the store; `UnknownError` usually means the timestamp server was unreachable
during the build, which leaves a signature that expires with the certificate.

Then run the installer on a machine that has never seen the build. Testing on the
build machine is misleading: files you compiled locally are not treated the same
way as ones that arrive with a mark-of-the-web from a download.

## Keeping the reputation you build

Reputation attaches to the **certificate**, not the app. Renewing early and
re-keying with the same CA carries it forward; switching issuers, or letting the
certificate lapse and buying a fresh one, starts you at zero and users see the
warning again. On an OV certificate this matters a lot — it is most of the value
you paid for.
