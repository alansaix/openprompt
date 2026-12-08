# Contributing to OpenPrompt

Thank you for looking. This is how a change gets from your machine into a
release.

- **You** fork the repository, make a change on a branch, and open a pull request.
- **CI** checks it: formatting, types, lints, tests, licences. It needs no
  secret and cannot publish anything.
- **A maintainer** reviews it, asks for changes or approves, and merges it.
- **A maintainer** tags a release. Only that builds, signs and publishes the
  installers. A pull request never does.

The maintainers' side of this is in [MAINTAINERS.md](MAINTAINERS.md).

## Before you start

- **A bug**: open an issue with what you did, what you expected and what
  happened, and the app version and operating system. A pull request that fixes
  it is welcome without asking first.
- **A feature, or a change to how something works**: open an issue first and
  say what you want to build. It saves you writing something that will not be
  merged. Small additions that follow an existing pattern (a new capture
  source, an MCP tool, a Settings card: [docs/12-extending.md](docs/12-extending.md))
  rarely need discussion.
- **A security problem**: do not open an issue. See [SECURITY.md](SECURITY.md).

## What is in this repository, and what is not

This repository is the desktop app, all of it, under the
[Apache License 2.0](LICENSE). You can build it, run it, change it and ship
your own version (under another name: [TRADEMARKS.md](TRADEMARKS.md)).

The website the app can sign in to, OpenPrompt web (the code calls it Pithub),
is a separate, closed service. Push and fetch, teams, and the model behind
Enhance run there. Its code is not here and is not needed to work on the app:

- everything else works with no account and no network: capture, the project
  index, the MCP server, skills, batches and commits, usage, git;
- what the app sends to it and expects back is written down in
  [docs/api-contract.md](docs/api-contract.md). Setting `PIT_URL` points the
  app at any server that speaks it, including one you write.

Pull requests that add billing, licence checks or paywalls to the app are not
merged: the app is free to use on your own, and what is paid for lives in the
service.

## Set up

You need Node 20 or newer, a recent stable Rust (`rustup update stable`), and
Tauri's system packages for your OS. [docs/1-setup.md](docs/1-setup.md) has the
full list and the permissions the app asks for.

```sh
npm install
npm run tauri dev      # the app, with hot reload
npm run demo:dev       # the interface alone, in a browser, on sample data
```

`npm run demo:dev` needs no Rust and no permissions. It is the quickest way to
work on the interface: every backend command is answered by `demo/main.ts` from
`demo/data.json`.

A build of your own has no signing keys, which is fine:

```sh
npm run tauri build -- --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

## Make the change

- Branch from `main`. One pull request does one thing.
- Read the code around what you change and write yours the same way. Comments
  say why, not what.
- **A comment that starts with `ponytail:`** marks a deliberate shortcut: the
  simple thing was done on purpose, and the comment says what the fuller
  version would be. Do not "fix" one in passing. If you think its time has
  come, say so in the pull request.
- No component calls Tauri's `invoke` itself. A command gets a typed wrapper in
  `src/store.ts`, and an answer in `demo/main.ts` so the browser demo still
  works.
- New behaviour comes with a test. Rust tests sit at the bottom of the file
  they test (`#[cfg(test)] mod tests`).
- A new dependency needs a reason in the pull request. After adding one, run
  `npm run licenses` and commit `THIRD-PARTY-NOTICES.md`. Licences outside the
  list in `scripts/third-party-notices.mjs` (GPL, AGPL, anything non-commercial
  or source-available) are not accepted.
- The app reads other tools' files on the user's machine. A change that reads
  something new, sends something new off the machine, or writes into another
  tool's configuration must say so in the pull request, and usually needs a
  switch in Settings and a line in the privacy text (`src/lib/legal.ts`).

## Check it

```sh
npm run format     # prettier
npm run check      # types, cargo fmt, clippy with warnings as errors, cargo test
```

CI runs the same, plus the licence check and a build of the interface. A pull
request that is red is not reviewed until it is green.

For anything a test cannot see (capture from a real tool, the Enhance popup,
permissions), say in the pull request what you tried by hand and on which OS.
[docs/11-test-cases.md](docs/11-test-cases.md) lists the cases.

## Sign off your commits

Every commit needs a `Signed-off-by` line:

```sh
git commit -s -m "Capture prompts from Zed"
```

That line is your statement of the [Developer Certificate of Origin](https://developercertificate.org/):
that you wrote the change, or otherwise have the right to submit it under the
project's licence. It is the whole legal step. There is no contributor
agreement to sign, and you keep the copyright in your work; it is licensed to
the project and its users under Apache-2.0, like the rest (section 5 of the
[LICENSE](LICENSE)).

Use your real name and an address you can be reached at. Forgot? Fix the whole
branch with `git rebase --signoff main` and push with `--force-with-lease`.

## Open the pull request

Fill in the template: what changed, why, how you tested it. Then:

1. CI runs. On your first pull request a maintainer has to allow it to start.
2. A maintainer reviews. Expect questions; pushing more commits to the same
   branch is the way to answer them. Do not force-push after a review has
   started, so the reviewer can see what changed.
3. Once approved and green, a maintainer merges it (squashed into one commit).
4. It ships in the next release. Releases are cut by maintainers, when they
   are ready; there is no schedule.

A pull request with no answer from its author for 30 days may be closed. It can
be reopened.

## Conduct

Be decent to each other. The short version, and who to write to, is in
[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
