# Shipping OpenPrompt on Windows

The Windows counterpart to [6-distribution.md](6-distribution.md). Branding is
solved in the repo; the SmartScreen warning is not something a build setting can
remove — it needs a **code-signing certificate**, which costs money and has to be
issued to you.

## What the user sees, with and without

| Build                                 | What Windows says when they run the installer                                                                                                                      |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Unsigned                              | **"Windows protected your PC"** — a full-screen blue SmartScreen dialog. The Run button is hidden behind "More info", and the publisher reads _Unknown publisher_. |
| Signed with an **OV** certificate     | The Unknown-publisher line becomes your company name. SmartScreen **still** warns until the certificate earns reputation — some downloads, over some weeks.        |
| Signed with an **EV** certificate     | Usually nothing. EV carries SmartScreen reputation from the first build.                                                                                           |
| Signed via **Azure Artifact Signing** | Usually nothing, and rented monthly instead of bought outright. See the caveat below.                                                                              |

Reputation is the thing you are actually buying. It accrues to the **identity on
the certificate**, not to the app, so an OV certificate leaves your early users
looking at a scary dialog for weeks — which is most of what makes it the false
economy it looks like.

> **On Azure Artifact Signing and "no warning on day one":** Microsoft operates
> the CA and its root is already trusted by Windows, so signed builds normally
> clear SmartScreen quickly. Microsoft does not actually promise an instant pass,
> and developers do report a warning on the first handful of downloads with a
> brand-new identity. Treat it as "EV-like", not as a guarantee.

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

## How the Windows build is produced

`.github/workflows/release.yml` builds x64 and arm64 installers on a
`windows-latest` runner and uploads them to the releases repo, because Tauri
cannot cross-compile from a Mac. Those builds are **unsigned** - everything
below is what would change that. `scripts/release.sh` also runs on Windows under
Git Bash if you would rather build on your own machine.

## Removing the SmartScreen warning

Two routes. Azure Artifact Signing is far cheaper and needs no hardware token,
but it has an eligibility gate that rules a lot of people out — check
[Step 0](#step-0--check-you-are-even-eligible) before doing anything else. If
you fail that gate, skip to
[Route 2](#route-2--a-traditional-ov-or-ev-certificate).

Either way this step involves payment and identity documents, and the private
key must stay with you. Nobody can do it on your behalf.

---

# Route 1 — Azure Artifact Signing (~$10/month)

> **This service was renamed.** It was "Azure Trusted Signing"; it is now
> **Azure Artifact Signing**. The old name is still all over the internet, and
> some tooling still uses it. Underneath, the Azure resource provider is still
> `Microsoft.CodeSigning` and the endpoints are still `*.codesigning.azure.net`,
> so seeing both names is normal and not a sign you are in the wrong place.

Product page: <https://azure.microsoft.com/en-us/products/artifact-signing>
Docs: <https://learn.microsoft.com/en-us/azure/artifact-signing/>

Microsoft holds the key; you call a signing service. There is no USB token to
own, lose, or plug into a build machine, which is the main reason this is worth
the eligibility hassle.

**Pricing:** Basic **$9.99/month** covers 5,000 signatures a month — far more
than this project will ever use. Premium is $99.99/month and you do not need it.
Both sit on top of a normal pay-as-you-go Azure subscription.

## Step 0 — Check you are even eligible

**Do this first. It is a hard gate, and everything else is wasted effort if you
fail it.** Public Trust certificates — the kind that make SmartScreen stop
warning — are geographically restricted:

| Validating as    | Allowed countries                                                                                      | Extra requirement                         |
| ---------------- | ------------------------------------------------------------------------------------------------------ | ----------------------------------------- |
| **Organization** | US, Canada, EU, UK, Australia, New Zealand, Japan, South Korea, Singapore, Switzerland, Norway, Israel | Verifiable **tax history of 3+ years**    |
| **Individual**   | **US or Canada only**                                                                                  | Individual onboarding has been **paused** |

Two consequences worth being blunt about:

- **If you are not in a listed country, this route is closed to you.** Not
  "harder" — closed. There is no workaround, and creating an Azure subscription
  in another region does not change it; validation is based on your legal
  identity and billing account, not your Azure region.
- **A company you registered last year does not qualify** for organization
  validation. The 3-year tax history is the rule that catches most small
  studios, and individual validation — the escape hatch — is not currently
  accepting new sign-ups.

Check the current list before you pay for anything; Microsoft expands it
periodically. It is in the Prerequisites of
<https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart>.

If you fail this gate, go to
[Route 2](#route-2--a-traditional-ov-or-ev-certificate).

## Step 1 — Azure subscription

You need a Microsoft Entra tenant and an Azure subscription. Signing up for
Azure creates both.

1. <https://azure.microsoft.com/free/> — or use an existing subscription
2. Make the billing account's **legal name and address exactly right**. For
   individual validation these fields are copied straight onto your certificate
   and cannot be edited during validation; a mismatch means starting over.

## Step 2 — Register the resource provider

The service is off by default on a new subscription.

1. <https://portal.azure.com> → search **Subscriptions** → pick yours
2. Left menu, under Settings → **Resource providers**
3. Find **`Microsoft.CodeSigning`** → select it → **Register**
4. Wait for the status to change from `NotRegistered` to `Registered`

Or, with the Azure CLI:

```bash
az login
az provider register --namespace Microsoft.CodeSigning
az provider show --namespace Microsoft.CodeSigning --query registrationState
```

## Step 3 — Create the Artifact Signing account

1. In the portal, search **Artifact Signing Accounts** → **Create**
2. **Subscription**: yours. **Resource group**: create a new one.
3. **Account name**: 3–24 alphanumeric characters, globally unique, starts with
   a letter, no consecutive hyphens
4. **Region**: pick one near you from the supported list — each has its own
   endpoint URI you will need in Step 8. For example East US is
   `https://eus.codesigning.azure.net`, West Europe is
   `https://weu.codesigning.azure.net`. The full table is in the
   [quickstart](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart).
5. **Pricing**: **Basic**
6. Review + Create

**Write down the account name and the region endpoint URI.** Both go into
`tauri.conf.json` later.

## Step 4 — Give yourself the Identity Verifier role

You cannot start validation without this, and the button is simply greyed out
with no explanation if you skip it.

1. Open the Artifact Signing account → **Access control (IAM)**
2. **Add** → **Add role assignment**
3. Role: **Artifact Signing Identity Verifier** → assign it to your own user

## Step 5 — Identity validation (the slow part)

This must be done in the **Azure portal**. There is no CLI for it.

1. In the account → under **Objects**, select **Identity validations**
2. Choose **Organization** or **Individual**, then **New Identity** → **Public**
   - **Public** is what you need. Private Trust is for internal enterprise
     signing and will not help with SmartScreen.
3. Fill in the form. For an organization: legal business name, website, two
   monitored email addresses on your own domain, business identifier and
   address. For an individual: the fields come from your billing account and are
   read-only.
4. Use **Certificate subject preview** to check what will appear on the
   certificate before submitting
5. Submit. Status goes to **In Progress**.
6. When it turns to **Action Required**, follow the emailed link and complete
   photo-ID verification through Microsoft's partner (AU10TIX) — you will need a
   government-issued ID and a phone with a camera

**Processing takes 1 to 20 business days.** Longer if more documents are asked
for. Start this well before you need it.

Gotchas that force a full restart: any wrong field (you cannot edit, only
resubmit), a failed email verification, or documents older than 12 months.

## Step 6 — Create the certificate profile

Once validation shows **Completed**:

1. In the account → **Objects** → **Certificate profiles** → **Create**
2. Type: **Public Trust**
   - **Public Trust Test** is for your own testing and is _not_ publicly
     trusted; it will not silence SmartScreen.
3. Name it (5–100 alphanumeric characters, unique in the account)
4. **Verified CN and O**: select the identity validation from Step 5
5. Program type: leave as **None**
6. Create

**Write down the certificate profile name.**

## Step 7 — Grant the signing role

Signing is a separate permission from managing the account. Owner is not enough.

1. Account → **Access control (IAM)** → **Add role assignment**
2. Role: **Artifact Signing Certificate Profile Signer**
3. Assign it to whoever or whatever will sign — your own user for local builds,
   and the service principal from Step 10 for CI

## Step 8 — Install the signing tool

On the Windows machine that builds. Prerequisites: **.NET 8**, the **Azure
CLI**, and **SignTool** from Windows 11 SDK 10.0.26100.0 or newer.

```powershell
cargo install artifact-signing-cli
```

Or download a binary from
<https://github.com/Levminer/trusted-signing-cli/releases>.

> The tool was renamed alongside the service: it used to be
> `trusted-signing-cli`. Older guides — and older versions of this file — use
> the old name. Whichever binary you install, use _that_ name in Step 9.

Authenticate for local signing:

```powershell
az login
```

## Step 9 — Point Tauri at it

`digestAlgorithm` and `timestampUrl` are already set in `tauri.conf.json`.
Add `signCommand` to the same `bundle.windows` block, filling in your endpoint
from Step 3, account name from Step 3, and profile name from Step 6:

```json
"windows": {
  "signCommand": "artifact-signing-cli -e https://eus.codesigning.azure.net -a MyAccountName -c MyProfileName %1",
  "digestAlgorithm": "sha256",
  "timestampUrl": "http://timestamp.digicert.com"
}
```

`%1` is the file being signed. Tauri calls this for the exe **and** the
installer, so one setting covers both.

Build and check it worked — see
[Verify before shipping](#verify-before-shipping).

## Step 10 — Wire it into GitHub Actions

CI cannot use `az login`, so it needs a service principal.

**a) Create one and grant it the signer role:**

```bash
az ad sp create-for-rbac --name openprompt-signing
```

Note the `appId`, `password` and `tenant` it prints — the password is shown
once. Then repeat Step 7 for this service principal, assigning it **Artifact
Signing Certificate Profile Signer**.

**b) Add three repository secrets** (Settings → Secrets and variables →
Actions), alongside the ones in [RELEASING.md](../RELEASING.md):

| Secret                | Value          |
| --------------------- | -------------- |
| `AZURE_CLIENT_ID`     | the `appId`    |
| `AZURE_CLIENT_SECRET` | the `password` |
| `AZURE_TENANT_ID`     | the `tenant`   |

**c) Uncomment the Windows signing blocks** in
`.github/workflows/release.yml` — the tool-install step and the three `AZURE_*`
env lines on `tauri-action`. They are already written, just disabled.

> Tauri's integration with this tool has broken and been fixed more than once
> upstream (see tauri-apps/tauri
> [#13991](https://github.com/tauri-apps/tauri/issues/13991)). If a signed local
> build works but CI produces an unsigned installer, check that issue before
> assuming your Azure setup is wrong — and note that Tauri has historically
> swallowed signing failures rather than failing the build, so **always** run
> the verification in the next section rather than trusting a green run.

---

# Route 2 — A traditional OV or EV certificate

Use this if Step 0 ruled you out, or if you would rather own the certificate.

| Option              | Cost           | Removes the warning immediately?                 |
| ------------------- | -------------- | ------------------------------------------------ |
| **OV code signing** | ~$200–400/year | No — reputation has to build first.              |
| **EV code signing** | ~$400–700/year | Usually. Ships on a hardware token or cloud HSM. |

Issuers include [DigiCert](https://www.digicert.com/signing/code-signing-certificates),
[Sectigo](https://www.sectigo.com/ssl-certificates-tls/code-signing),
[SSL.com](https://www.ssl.com/certificates/code-signing/) and
[GlobalSign](https://www.globalsign.com/en/code-signing-certificate). All run an
identity check on the organisation, which takes days, so start before you need
it.

An EV certificate lives on a hardware token or a cloud HSM, which is worth
thinking through **before** buying: a physical token cannot be plugged into a
GitHub-hosted runner, so EV plus CI means either a self-hosted runner or a cloud
HSM offering from the issuer.

## Point Tauri at it

Import the `.pfx` into the certificate store, then get its thumbprint:

```bash
powershell -Command "Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Format-List Subject, Thumbprint"
```

Add it to `bundle.windows` in `tauri.conf.json`:

```json
"windows": {
  "certificateThumbprint": "A1B2C3...",
  "digestAlgorithm": "sha256",
  "timestampUrl": "http://timestamp.digicert.com"
}
```

For a token or HSM that cannot expose a thumbprint, use `signCommand` instead,
exactly as in Step 9 but with your issuer's tool.

---

# Verify before shipping

Timestamping is the half people forget: a timestamped signature stays valid
after the certificate expires, and an untimestamped one dies with it. Both
routes above set `timestampUrl`, so this checks it took effect.

```bash
powershell -Command "Get-AuthenticodeSignature 'src-tauri/target/release/bundle/nsis/OpenPrompt_0.1.4_x64-setup.exe' | Format-List Status, StatusMessage, SignerCertificate, TimeStamperCertificate"
```

`Status` must be `Valid`.

- `NotSigned` — the thumbprint matched nothing in the store, or `signCommand`
  failed silently. Run the sign command by hand and read its output.
- `UnknownError` — usually the timestamp server was unreachable during the
  build, leaving a signature that expires with the certificate.
- Empty `TimeStamperCertificate` — same problem. Rebuild.

Then run the installer on a machine that has never seen the build. Testing on
the build machine is misleading: files you compiled locally are not treated the
same way as ones that arrive with a mark-of-the-web from a download.

# Keeping the reputation you build

Reputation attaches to the **signing identity**, not to the app, and it is the
expensive thing to lose.

**On a bought certificate (Route 2)**, that identity is the certificate itself.
Renewing early and re-keying with the same CA carries the reputation forward;
switching issuers, or letting it lapse and buying a fresh one, starts you at
zero and your users see the warning all over again. On an OV certificate this is
most of what you paid for.

**On Azure Artifact Signing (Route 1)**, the certificates are short-lived and
rotated for you, so there is nothing to renew — reputation follows the validated
identity behind them. What breaks it is changing that identity: redoing identity
validation with different details issues certificates with a different subject,
and reputation does not follow. Get the legal name and address right in Step 5
and leave them alone.

Either way, keep signing every release with the same identity. A gap does not
reset reputation, but a change of identity does.
