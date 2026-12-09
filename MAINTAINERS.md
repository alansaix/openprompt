# Maintaining OpenPrompt

How a contribution is reviewed, merged, and shipped, and how the repository is
set up so that only a maintainer can do the last two.

The contributor's side is [CONTRIBUTING.md](CONTRIBUTING.md). Building and
signing a release, step by step, is [RELEASING.md](RELEASING.md).

## The flow

```
 contributor                          maintainer
 ───────────                          ──────────
 fork → branch → commits (-s)
 open pull request ───────────────►   allow CI to run (first-time contributor)
                                      CI: no secrets, read-only token
 push fixes  ◄──── review ─────────   read the diff, run it, ask for changes
                                      approve
                                      squash and merge to main
                                           │
                                      bump the version, tag vX.Y.Z
                                           │
                                      approve the `release` environment
                                           │
                                      release.yml: build → sign → notarize
                                           │        → draft → publish
                                           ▼
                                      users are offered the update
```

Two gates need a maintainer, and nothing gets past either without one:

1. **Merge.** `main` is protected: a change reaches it only through a pull
   request that a code owner approved and CI passed.
2. **Release.** Installers are built only by `release.yml`, only from a `v*`
   tag, and only after a maintainer approves the run. The signing keys exist
   only there.

A pull request can never start a release, read a secret, or write to the
repository, whatever it changes: workflows from forks run with a read-only
token and no secrets, and `ci.yml` uses the `pull_request` trigger, which
keeps it that way.

## Who can do what

| Role                 | Can                                                               |
| -------------------- | ----------------------------------------------------------------- |
| Anyone               | Open issues and pull requests from a fork                         |
| Triage (optional)    | Label, close and reopen issues and pull requests                  |
| Maintainer (`write`) | Review and approve. **Can also read Actions secrets** (see below) |
| Admin                | Merge, tag, approve releases, change these settings               |

Keep `write` access as small as the list of people you would hand the signing
keys to. Anyone who can push a branch to this repository can push a workflow
that prints its secrets. Outside contributors work from forks and need no
access at all. Give helpers `triage` instead.

Maintainers are listed in [`.github/CODEOWNERS`](.github/CODEOWNERS). Adding
one is a pull request to that file, approved by an admin.

## One-time repository setup

Do this once, on GitHub, before the first outside pull request. Every item
closes a way around the flow above.

### 1. Protect `main`

Settings → Rules → Rulesets → New branch ruleset, target `main`:

- **Restrict deletions**, **Block force pushes**
- **Require a pull request before merging**
  - Required approvals: **1**
  - **Require review from Code Owners**
  - **Dismiss stale approvals when new commits are pushed**: an approval is
    for the code that was read
  - **Require approval of the most recent reviewable push**
  - **Require conversation resolution**
- **Require status checks to pass**, and **require branches to be up to date**.
  Add these checks (they appear after CI has run once):
  `web`, `rust (macos-latest)`, `rust (ubuntu-22.04)`, `rust (windows-latest)`
- **Require linear history**
- Bypass list: empty, or only the repository admin role for emergencies. With
  a single maintainer, you cannot approve your own pull request, so put the
  admin role on the bypass list **for pull requests only** ("Allow for pull
  requests only"): your own changes still go through a pull request and CI,
  and you merge them without a second reviewer.

Settings → General → Pull Requests: allow **squash merging** only, and turn on
**Automatically delete head branches**.

### 2. Protect release tags

Settings → Rules → Rulesets → New tag ruleset, target `v*`:

- **Restrict creations**, **Restrict updates**, **Restrict deletions**
- Bypass list: the repository admin role only.

A `v*` tag is what starts a release. This makes it something only an admin
can push, and nobody can move a tag after a release was built from it.

### 3. Gate the release

Settings → Environments → New environment, named **`release`** (the name
`release.yml` uses):

- **Required reviewers**: the admins. Turn on **Prevent self-review** once
  there is a second admin.
- **Deployment branches and tags** → Selected → add the tag rule `v*`.

Every release run now stops at its first job until a maintainer presses
Approve, and can only run from a release tag. To start one by hand from the
Actions tab, pick the tag, not `main`, under "Use workflow from".

To go one step further, move the signing secrets from the repository into
this environment, and add `environment: release` to the `build` and `publish`
jobs too. Then no workflow on any branch can read them. Do it when a second
person gets `write` access.

### 4. Lock down Actions

Settings → Actions → General:

- **Fork pull request workflows from outside collaborators**: **Require
  approval for all outside collaborators**. CI on a stranger's pull request
  waits until you have looked at what it would run.
- **Workflow permissions**: **Read repository contents and packages
  permissions**. Leave **Allow GitHub Actions to create and approve pull
  requests** off.
- Allow actions: **Allow _owner_, and select non-_owner_, actions**, and list
  the ones the workflows use: `actions/*`, `dtolnay/rust-toolchain@*`,
  `swatinem/rust-cache@*`, `tauri-apps/tauri-action@*`.

Never add a workflow that uses `pull_request_target` or `workflow_run` to
build or run a pull request's code. Those run with secrets.

### 5. Security settings

Settings → Advanced Security (Code security):

- **Private vulnerability reporting**: on. [SECURITY.md](SECURITY.md) sends
  people there.
- **Dependabot alerts** and **security updates**: on.
- **Secret scanning** and **Push protection**: on.

### 6. The secrets

`release.yml` needs the signing keys as Actions secrets. Their list, and the
script that sets them from `~/private_keys`, is in
[RELEASING.md, Part 4](RELEASING.md). They are:

- the updater's private key: whoever holds it can ship an update to every
  installed copy;
- the Apple Developer ID certificate and notarization key;
- `RELEASES_TOKEN`: a fine-grained token that can write releases to the
  releases repository, and nothing else.

None of them is ever in this repository, in a `.env`, or in a pull request.

## Reviewing a pull request

1. **Look before CI runs.** For a first-time contributor, read the diff before
   pressing "Approve and run". Changes under `.github/`, to `package.json`
   scripts, `build.rs`, or anything that runs at install or build time deserve
   the closest look: that code runs on the CI machines, and later on yours.

2. **Check the contract with the contributor:**
   - every commit is signed off (CI checks it);
   - it does one thing, and the description says what and why;
   - new behaviour has a test, or the description says what was tried by hand.

3. **Read it for what this app is trusted with.** It reads people's prompts
   and code, and holds their sign-ins. Ask of every change:
   - Does it send anything new off the machine, or to a new host? It must be
     in [docs/api-contract.md](docs/api-contract.md) or the privacy text, and
     behind an action the person takes.
   - Does it read a new file, or write outside `~/.openprompt`?
   - Does it take a path, a URL or a command from a transcript, an MCP call
     or the interface, and use it without checking it?
   - Does it add a dependency? Look at what it is, who publishes it, and what
     it pulls in. `THIRD-PARTY-NOTICES.md` shows the whole change.
   - Does it touch `secrets.rs`, `auth.rs`, `pithub.rs`, `github.rs`,
     `mcp/install.rs`, `uninstall.rs`, the updater settings in
     `tauri.conf.json`, or `capabilities/`? Read those line by line.

4. **Run it.** Check the branch out and try the change:

   ```sh
   gh pr checkout 123
   npm ci
   npm run check
   npm run tauri dev
   ```

   For interface-only changes `npm run demo:dev` is enough.

5. **Decide.** Approve, or ask for changes and say exactly what would make it
   mergeable. If it will not be merged, say so early and say why.

6. **Merge** with "Squash and merge". Make the commit title say what changed
   for a user, since it is what the release notes are written from. Keep the
   `Signed-off-by` and `Co-authored-by` lines in the body.

Things to refuse, kindly: billing, licence checks or paywalls in the app;
telemetry; anything that makes the app need an account for what works today
without one; code copied from a project whose licence is not in the allowed
list.

## Releasing

Only after the changes you want are merged and `main` is green.

1. **Bump the version** in `src-tauri/tauri.conf.json`, `package.json` and
   `src-tauri/Cargo.toml`, in a pull request of its own. Merge it.
2. **Tag that commit** and push the tag:

   ```sh
   git switch main && git pull
   git tag v3.1.0
   git push origin v3.1.0
   ```

3. **Approve the run.** Actions → Release → the waiting run → Review
   deployments → `release` → Approve. Check it is the tag and the commit you
   meant.
4. **Wait about an hour.** The workflow checks the tag against the version,
   builds each platform, signs and notarizes, fills a draft release in the
   releases repository, and publishes it only if every platform built.
5. **Check it**, as [RELEASING.md, Part 6](RELEASING.md) describes: install
   the download on a clean machine, and let an older copy update itself.
6. **Write the release notes** on the published release: what changed, and
   thanks to whoever contributed it.

A bad release is fixed by releasing again with a higher version. Do not move
or delete a tag, and do not replace a published file: the updater has already
shown it to people.

## Security reports

Reports arrive under Security → Advisories, or by mail. Answer within the time
[SECURITY.md](SECURITY.md) promises. Fix in a private fork of the advisory,
release, then publish the advisory and credit the reporter if they want it.

## If a key leaks

- **Updater key**: there is no revoking it. Generate a new pair, ship a
  release signed with the **old** key whose `tauri.conf.json` carries the
  **new** public key, and only then retire the old one. Copies that never
  take that release must be reinstalled by hand. See
  [docs/7-updater.md](docs/7-updater.md).
- **Apple certificate**: revoke it in the developer account, issue a new one,
  and release with it straight away: macOS can refuse to open downloads
  signed with a revoked certificate.
- **`RELEASES_TOKEN`** or any other token: revoke it on GitHub first, then
  look at the releases repository for anything you did not publish.

Then find out how it leaked before releasing again.
