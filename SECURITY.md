# Security

OpenPrompt reads your prompts and the code they changed, holds your sign-ins,
and runs an MCP server your IDE agents talk to. A flaw in it matters. Thank
you for telling us about one privately.

## Reporting a vulnerability

**Do not open a public issue or pull request.**

- Preferred: [report it privately on GitHub](https://github.com/alansaix/openprompt/security/advisories/new)
  (the repository's Security tab → Report a vulnerability).
- Or write to **support@openprompt.tech** with "Security" in the subject.

Say what you found, how to reproduce it, the app version and operating
system, and what someone could do with it. A proof of concept helps. Please do
not include other people's data.

What happens next:

- you get an answer within **5 working days**;
- we tell you whether we can reproduce it and what we plan to do;
- we aim to release a fix within **90 days**, sooner for anything being
  exploited, and tell you when it ships;
- we credit you in the advisory, unless you would rather we did not.

Please give us that time before you publish. If you hear nothing within 10
working days, write again; a mail can be lost.

There is no bug bounty.

## What is in scope

The desktop app in this repository, in its latest release:

- reading a file, a credential, or another project's data that the app should
  not have exposed, through the MCP server, a transcript, or the interface;
- running a command, or writing a file, that a transcript, a repository, an
  MCP call or a web page chose;
- leaking or mishandling the sign-ins the app stores (`~/.openprompt`);
- sending prompts or code anywhere [docs/api-contract.md](docs/api-contract.md)
  does not describe;
- the updater accepting something it should not;
- the release pipeline in `.github/workflows/`.

The hosted service at openprompt.tech is run separately and its code is not
here. Report problems with it to the same address. Please do not test it in a
way that touches other people's accounts or its availability.

Not vulnerabilities, though still worth an ordinary issue:

- what another program running as you can already do: read `~/.openprompt`,
  or your AI tools' own transcripts;
- an agent in your IDE reading the project it is working in through the MCP
  server: that is what the server is for. Turning it off is in Settings;
- problems that need a modified build, or an operating system that is out of
  support.

## Supported versions

Only the latest release gets fixes. The app updates itself; a fix reaches
people as a new version.

## For contributors

A pull request that fixes a security problem should not describe how to
exploit it. Report it privately first, and we will work on the fix together
in a private fork.
