<!-- Thank you. CONTRIBUTING.md says how a pull request is reviewed. -->

## What this changes

<!-- One or two sentences. What can someone do now that they could not, or what no longer goes wrong? -->

## Why

<!-- The issue it closes ("Closes #123"), or the problem in your own words. -->

## How I tested it

<!-- Commands you ran, and what you tried by hand. Say which OS. -->

- [ ] `npm run check` passes
- [ ] Tried in the app on: <!-- macOS / Windows / Linux, or "interface only: npm run demo:dev" -->

## Checklist

- [ ] Every commit is signed off (`git commit -s`)
- [ ] It does one thing
- [ ] New behaviour has a test, or I said above why it cannot
- [ ] A new command has a wrapper in `src/store.ts` and an answer in `demo/main.ts`
- [ ] A new dependency: I ran `npm run licenses` and say below why it is needed

## Anything a reviewer should know

<!--
Say so here if this change:
- sends anything off the machine, or talks to a new host
- reads a new file of another tool's, or writes outside ~/.openprompt
- changes what the MCP server exposes to agents
- changes the build, the release workflow or the updater
-->
