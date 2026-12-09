# Setup

Run the desktop app from a clean checkout, then configure GitHub sign-in if you
want fetch/push to private repos.

The product itself is summarised in the [README](../README.md). Capture and
indexing: [Git Mode](./2-git-mode.md). Shipping a signed build:
[macOS distribution](./6-mac-distribution.md).

## Run

```sh
npm install
npm run tauri dev     # dev
npm run tauri build   # release bundle
```

On first launch macOS may ask for **Accessibility** permission (System Settings
→ Privacy & Security → Accessibility) — required for Enhance, which reads and
writes the draft in the focused chat box. Capture works without it. The
dashboard shows a warning until it's granted.

## Configuration

Every build-time identifier lives in **`src/app-config.ts`**, each overridable
by the matching `VITE_…` variable in `.env` (see `.env.example`). Nothing else
reads `import.meta.env` directly.

**A `.env` file is not a secret store.** Vite inlines every `VITE_*` value into
the JavaScript bundle at build time, so anything you put there ships in
plaintext inside the distributed app and can be read by unzipping it. A `.env`
value and a hardcoded one are exactly as public as each other.

| value                   | ships in the app | safe?                                                   |
| ----------------------- | ---------------- | ------------------------------------------------------- |
| `VITE_GITHUB_CLIENT_ID` | yes              | yes — public identifier; the device flow has no secret  |
| `VITE_BUG_REPORT_EMAIL` | yes              | yes — a public mailbox, used only by "Email it instead" |

Neither has to be set. `VITE_GITHUB_CLIENT_ID` has OpenPrompt's own app as its
default. `VITE_BUG_REPORT_EMAIL` has none: no address is written in the code, and
unset the dialog offers no mail. Release builds take it from the repository
variable of the same name (Settings → Secrets and variables → Actions →
Variables), which `release.yml` passes to the build.

The bug button at the bottom of the sidebar sends a report through the site
(`POST <site>/api/bug-report`, `pithub.rs` `report_bug`), which needs no
sign-in. The hosted site decides the address it goes to,
so the app cannot be made to mail anyone else; with no address set there, the
site mails nothing and says reports are not set up. `VITE_BUG_REPORT_EMAIL` is
only the address of the mail the dialog offers when the site can't take it.

The app opens without signing in, and nothing limits it on your own. The one
OpenPrompt sign-in is Pithub's (Settings → Connections): the app discovers its
sign-in settings from the site (`GET <site>/api/desktop/auth-config`, see
[`api-contract.md`](./api-contract.md)), and `pithub.rs` runs authorization
code + PKCE against them. There is no client secret anywhere in the bundle.

Anything that costs money, signs something, or grants server-side access does
not belong in the desktop bundle — put it behind Pithub's backend, as Enhance
and commit messages are (`src-tauri/src/hosted.rs` calls two queries on the
hosted data API, see [`api-contract.md`](./api-contract.md)).

Release-signing secrets are the other half of that rule. The Apple Developer ID
keys, the updater key and (eventually) the Windows certificate are
**build-machine** credentials, never bundle contents: they all live in
`~/private_keys` (`openprompt-signing.env` there has the template
`.env.signing.example`), outside the repo and outside `.env`. See
[6. macOS](./6-mac-distribution.md). Windows and Linux are
[9. Windows](./9-windows-distribution.md) and
[10. Linux](./10-linux-distribution.md).

## App settings

Settings is split into Capture, Notch, Connections, Team, Appearance,
Permissions and App (`settings-view.tsx`).

- **Connections → OpenPrompt web** — the Pithub sign-in (push, pull, Enhance,
  commit messages, teams). **Delete account** is here too: the app asks the
  service to delete the account and what was pushed to it, removes this
  computer's OpenPrompt data, then restarts signed out.
- **Connections → GitHub** — sign in so fetch/push can authenticate (GitHub no longer accepts
  passwords for git). **Connect with GitHub** runs the OAuth device flow: the
  browser opens, you approve a short code, and the token is stored in
  `~/.openprompt/github.json` — never in `store.json`. Needs
  `VITE_GITHUB_CLIENT_ID` (below); a personal access token with the `repo` scope
  works as a fallback. Git ops send the token only to `github.com`.
- **Run on boot** — start OpenPrompt at login.
- **Keep running in background** (default on) — closing the window keeps capture
  and the tray alive; quit from the menu-bar item.
- **Team** — read only: the teams your account belongs to, as the service
  reports them. They are managed on OpenPrompt web (**Manage on the web** opens
  the page).
- **App → Uninstall OpenPrompt** (`uninstall.rs`, type `uninstall` to confirm) —
  removes prompt history, settings, sealed sign-ins and their key, the MCP
  server and its notes in every IDE, the Claude Code hooks, the login item and
  the app. OpenPrompt web is left as it is.

## Shipping a build (GitHub sign-in)

Register the OAuth app **once**, as the developer. Every user then signs in with
their own GitHub account through it, and their token stays on their own machine.

1. [github.com/settings/developers](https://github.com/settings/developers) →
   **OAuth Apps** → **New OAuth App**.
2. **Application name** is what users see on the consent screen. **Homepage URL**
   and **Authorization callback URL** are required fields but unused by the
   device flow — the homepage URL works for both.
3. Tick **Enable Device Flow**. It is off by default, and without it GitHub
   answers the sign-in request with `device_flow_disabled`.
4. **Register application**, then copy the **Client ID** into `GITHUB_CLIENT_ID`
   in `src/app-config.ts`. Don't generate a client secret; the device flow has
   no use for one.

That's it — `npm run tauri build` now produces a build where sign-in works for
every user, with no per-machine configuration. The client ID is public by design
and compiled into the bundle. `.env`'s `VITE_GITHUB_CLIENT_ID` overrides it for
forks or a staging app, and the build refuses to run when neither is set
(`ALLOW_NO_GITHUB_OAUTH=1` overrides, shipping token-only auth).

An OAuth App rather than a GitHub App on purpose: OAuth app tokens are
long-lived, while GitHub App user tokens expire after 8 hours.

Per user, at runtime: the token lives in `~/.openprompt/github.json`, `0600`,
never in `store.json`, and is re-checked at startup so an account revoked from
github.com shows as disconnected.

**Organization repos.** If a user's repo belongs to an org with OAuth app access
restrictions enabled, an org owner has to approve the app once before pushes to
it work. Personal repos are unaffected, and Settings → _Use a token instead_ is
the way around a locked-down org.

## Known limits

- Claude Desktop's plain chat is not captured. The macOS Accessibility
  permission is used only to read and write the focused draft for Enhance
  (`platform/macos/mod.rs`).
- Transcript capture (Cursor, Claude Code, Codex, Antigravity, VS Code, Copilot
  CLI) works on every platform from the files each tool writes, whether it is
  used in an IDE or in a terminal. OpenPrompt sends no prompt through any of
  them.
- Cursor is called Grok Build since November 2026. Both are supported, and
  the app shows the name of the one installed (Grok Build when both are).
  Prompts keep the `cursor` source id either way. Only the outside was
  renamed - `Grok Build.app`, the `grok-build` launcher, the app name macOS
  reports - so `~/.cursor`, `Application Support/Cursor` and the `Cursor`
  executable are read as before. The separate `grok` terminal CLI is not
  captured: where it writes its sessions is not known yet.
- Claude's closed Electron UI can't host an in-app button; the menu-bar item is
  the equivalent.
