# The hosted API the app talks to

Everything the app does on your machine works with no account and no network:
capture, the project index, the MCP server, skills, batches and commits, usage,
git. Five things need a server: **sign-in**, **push and fetch**, **teams**,
**Enhance and commit messages**, and **bug reports**.

That server is OpenPrompt web, which the code calls Pithub. It is a separate,
closed service, and its source is not in this repository. This page is the
whole of what the app knows about it: every request the app sends and every
answer it reads. Nothing else is assumed.

It is here for three reasons:

- so you can read exactly what leaves your machine, and when;
- so a change to `pithub.rs`, `pithub_sync.rs` or `hosted.rs` can be reviewed
  without the other side's code;
- so you can point the app at a server of your own that answers the same way.

The code is the source of truth. Where this page and the code disagree, the
page is wrong: fix it in the same pull request.

| What                 | Code                                                   |
| -------------------- | ------------------------------------------------------ |
| Where the server is  | `src-tauri/src/pithub.rs` (`SITE`, `site_url`)         |
| Sign-in, the session | `src-tauri/src/pithub.rs`, `src-tauri/src/auth.rs`     |
| Push, fetch, restore | `src-tauri/src/pithub_sync.rs`, `src-tauri/src/pit.rs` |
| Teams                | `src-tauri/src/pithub.rs` (`teams`, `link_github`)     |
| Enhance, commit text | `src-tauri/src/hosted.rs`                              |
| Bug reports          | `src-tauri/src/pithub.rs` (`report_bug`)               |

## 1. Where the server is

`https://openprompt.tech`, compiled in. There is no setting for it.

The `PIT_URL` environment variable replaces it for one run:

```sh
PIT_URL=http://localhost:3000 npm run tauri dev
```

A development build also reads `PIT_URL` from `.env`. A release build reads
only the real environment. The address must start with `http://` or `https://`.

The sign-in server and the data API found at sign-in are stored with the
session, so after changing `PIT_URL`, disconnect and connect again.

## 2. Discovery

```
GET <site>/api/desktop/auth-config
```

No authentication. The answer is JSON:

```json
{
  "domain": "auth.example.com",
  "clientId": "abc123",
  "scopes": ["openid", "email", "profile"],
  "graphqlUrl": "https://api.example.com/graphql"
}
```

| Field        | Meaning                                                                    |
| ------------ | -------------------------------------------------------------------------- |
| `domain`     | Host of the OAuth 2 server, no scheme. The app always calls it over https. |
| `clientId`   | A public OAuth client. There is no client secret anywhere.                 |
| `scopes`     | Optional. Defaults to `openid email profile`.                              |
| `graphqlUrl` | The data API. Must be `https://`, or `http://` on this machine.            |

`{ "error": "…" }` instead, with any status, is shown to the person as is.

Nothing about the backend is compiled into the app but the site's address: a
server that moves its sign-in or its API changes this answer, not the app.

## 3. Sign-in

OAuth 2 authorization code with PKCE (S256), in the system browser. The hosted
service uses Amazon Cognito's hosted UI; any server with the same three
endpoints works.

1. The app listens on `127.0.0.1:17891` and opens

   ```
   https://<domain>/oauth2/authorize?response_type=code&client_id=…
     &redirect_uri=http://localhost:17891&scope=…&state=…
     &code_challenge=…&code_challenge_method=S256
   ```

   The server must list `http://localhost:17891` as a redirect URI of the client.

2. The browser comes back to `http://localhost:17891/?code=…&state=…`. The app
   checks `state`, then sends the browser on to `<site>/desktop/signed-in`.

3. The app exchanges the code:

   ```
   POST https://<domain>/oauth2/token
   Content-Type: application/x-www-form-urlencoded

   grant_type=authorization_code&client_id=…&code=…
     &redirect_uri=http://localhost:17891&code_verifier=…
   ```

   and reads `access_token`, `refresh_token`, `id_token` and `expires_in`.
   Both tokens are JWTs. The account's id is the `sub` claim of the access
   token (the ID token's if it has none); the address shown in Settings is the
   ID token's `email`.

4. Two minutes before the access token expires, the app renews it:
   `grant_type=refresh_token&client_id=…&refresh_token=…` to the same endpoint.
   An answer of `invalid_grant` or `invalid_client` ends the session. Any
   other failure, such as no network, leaves it as it was.

5. Disconnecting sends `token=<refresh token>&client_id=…` to
   `POST https://<domain>/oauth2/revoke`, and forgets the session whether or
   not that worked.

The session is kept in `~/.openprompt/pithub.json`, encrypted with a key held
by the system's credential store (`secrets.rs`). It is never in `store.json`.

## 4. The data API

GraphQL over HTTP. Every operation is one request:

```
POST <graphqlUrl>
Authorization: <access token>
Content-Type: application/json

{ "query": "…", "variables": { … } }
```

The token is sent bare, with no `Bearer` in front. An answer with a top-level
`errors` array is a refusal, and the first `message` in it is what the person
is shown. Write those messages for people.

Several fields answer with **a string that is itself JSON**. They are marked
_JSON string_ below.

### 4.1 Parts

What a push sends is cut into parts. A part is one row: the account it belongs
to, a `key` that says what it is, a `hash` of its body, and the `body`, a JSON
string. The app compares hashes with what it sent last time and sends only the
parts that changed.

| Key                              | Body        | What it is                                          |
| -------------------------------- | ----------- | --------------------------------------------------- |
| `device:<device>`                | `Device`    | When this copy of the app last pushed               |
| `project:<project>:<device>`     | `Project`   | The project as this device has it                   |
| `repo:<repo>:<device>`           | `Repo`      | A folder of the project: its name and its remote    |
| `prompt:<project>:<at>:<prompt>` | `Prompt`    | One prompt, in short: the start of it, files, usage |
| `detail:<prompt>`                | `Detail`    | The prompt's full text and the patches of its files |
| `pit-batch:<project>:<batch>`    | `Batch`     | A batch someone made, and the prompts in it         |
| `pit-commit:<project>:<commit>`  | `PitCommit` | A pit commit: a message over prompts of a batch     |

- `<device>` is a random id made on first run. It names the install, not the
  machine or the person.
- `<project>` is the project's account-wide id, the same on every device.
- `<at>` is the prompt's time in epoch milliseconds, padded to 13 digits, so a
  query by key prefix returns prompts in order.
- `<prompt>` is the first 8 characters of the device id, a dash, and the
  prompt's row number on that device.
- A project's `main` batch has no part: it is every prompt in no other batch.
- Nothing of git's is in any part: no git commit, no branch, no file that no
  prompt changed.

```ts
type Device = { syncedAt: number };

type Project = {
  id: string;
  name: string;
  since?: number; // when the id was made; of two devices' ids the older wins
  repoIds: string[];
  prompts: number; // how many the device holds; it syncs only the newest 300
};

type Repo = {
  id: string;
  name: string;
  remote: string; // "github.com/owner/repo", or "" with no remote. Never a local path.
};

type Prompt = {
  id: string;
  projectId: string;
  source: string; // the tool: "cursor", "claude-code", "codex", …
  text: string; // the first 600 characters
  at: number;
  usage: { model: string; input: number; output: number; cached: number; requests: number }[];
  changes: {
    repoId: string;
    files: {
      path: string; // relative to the repository
      status: 'added' | 'modified' | 'deleted';
      additions: number;
      deletions: number;
    }[];
  }[];
};

type Detail = {
  text: string; // up to 20,000 characters
  // `patch` is unified-diff hunks: "@@ -<old line> +<new line> @@", then lines
  // that start with "+", "-" or a space, with 3 lines of context.
  files: { repoId: string; path: string; patch: string }[];
};

type Batch = {
  id: string;
  projectId: string;
  device: string; // the device that pushed it last
  title: string;
  createdAt: number;
  pushedAt: number | null;
  promptIds: string[];
};

type PitCommit = {
  id: string;
  projectId: string;
  batchId: string | null; // null for main
  device: string;
  message: string;
  at: number;
  promptIds: string[];
};
```

**What is left out.** A file whose name marks it as a credential (`.env`,
`*.pem`, `id_rsa`, anything with `secret` in its name, and the rest of
`context::is_secret_path`) is listed by path, and its lines are never sent:
its `patch` is empty. A `Detail` is kept under 300,000 bytes: a file whose
lines do not fit is listed with an empty `patch`, and files past the budget
are left out of the `Detail` (they are still counted in the `Prompt`).
Prompts copied here from another device are that device's to push, and are
not sent back.

**What is sent.** A push sends the lines each prompt changed. It is not a copy
of the repository, but it is your code: push a project only to a server you
would give those lines to.

### 4.2 Operations

**Write parts**

```graphql
mutation Push($project: String, $parts: String!) {
  pushParts(project: $project, parts: $parts)
}
```

`parts` is a _JSON string_: an array of `{ "key", "hash", "body" }`, at most 25
to a request, each `body` at most 350,000 bytes. The answer is a _JSON string_
`{ "owner": string, "team": string | null }`.

This is the only way a part is written. The server decides who may: the
account that pushed the project first, or a member of the team the project is
shared with. Anyone else is refused, with a reason.

**Delete a part**

```graphql
mutation Part($input: DeleteSyncPartInput!) {
  deleteSyncPart(input: $input) {
    key
  }
}
```

with `input: { account: <sub>, key }`. Only the account's own parts.

**Read parts**

```graphql
query Parts($account: String!, $prefix: String!, $nextToken: String) {
  listSyncParts(
    account: $account
    key: { beginsWith: $prefix }
    limit: 1000
    nextToken: $nextToken
  ) {
    items {
      key
      body
      updatedAt
    }
    nextToken
  }
}
```

`listSyncPartsByTeam(team: $team, …)` is the same for a project shared with a
team: every member's parts of it. The app pages until `nextToken` is null.

**Teams**

```graphql
mutation Team {
  team(action: "mine")
}
```

Answers a _JSON string_: the caller's teams, invitations and plan (`Teams` in
`src/store.ts`). The app only reads teams. They are made, joined, paid for and
managed on the website.

```graphql
mutation Link($token: String) {
  team(action: "github", token: $token)
}
```

Sent only when you are on a team, have connected GitHub in Settings, and the
server does not have your GitHub login yet. **This sends your GitHub token to
the server**, which asks GitHub whose it is and keeps the login, not the
token, so a team's owner can add you to the project's repositories.

**Delete the account**

```graphql
mutation DeleteAccount {
  deleteAccount
}
```

**Enhance and commit messages**

```graphql
query Enhance(
  $prompt: String
  $context: String
  $language: String
  $targetWords: Int
  $mode: String
) {
  enhanceWithContext(
    prompt: $prompt
    context: $context
    language: $language
    targetWords: $targetWords
    mode: $mode
  )
}

query Commit($diff: String) {
  generateCommitMessage(diff: $diff)
}
```

Both answer a _JSON string_ `{ "text": string }`. `mode` is `wording` for Quick
Enhance, which sends no context, or `full`. These run only when you press
Enhance or ask for a commit message, and send the draft with the context the
app picked, or the diff. The server limits how many each account may ask for,
and says when to try again in the error.

## 5. Bug reports

```
POST <site>/api/bug-report
Content-Type: application/json

{ "summary": "…", "details": "…", "email": "…",
  "app": "desktop", "version": "3.0.6", "platform": "macos aarch64" }
```

No authentication, since a report can be about signing in. `{ "ok": true }`
with a 2xx status means it was taken. Anything else, the app shows `error`.
The app attaches nothing: what you typed is what is sent.

## 6. When each request is made

| Request                       | When                                                                  |
| ----------------------------- | --------------------------------------------------------------------- |
| `auth-config`, `/oauth2/*`    | Signing in or out in Settings → Connections; renewing the session     |
| `pushParts`, `deleteSyncPart` | Pressing Push in a project's Batches pane                             |
| `listSyncParts…`              | Pull in the Batches pane; Settings → Connections; restoring a project |
| `team`                        | Opening Settings → Team or Connections; pushing a team's project      |
| `enhanceWithContext`          | Pressing Enhance                                                      |
| `generateCommitMessage`       | Asking for a commit message                                           |
| `deleteAccount`               | Settings → Connections → Delete account, after confirming             |
| `bug-report`                  | Sending the bug report dialog                                         |

Signed out, the app makes none of these. Capture never makes any.

The app makes other requests that are not to this server: GitHub (the sign-in
you connect, and git over https), the update check
([7. Updater](./7-updater.md)), and each AI tool's own usage endpoint for
plans and limits ([4. MCP server](./4-mcp-server.md)).

## 7. A server of your own

The smallest server that lets a build of yours push and fetch:

1. `GET /api/desktop/auth-config`, answering as in section 2.
2. An OAuth 2 server with `/oauth2/authorize`, `/oauth2/token` and
   `/oauth2/revoke`, a public client with PKCE, `http://localhost:17891` as a
   redirect URI, and JWT access tokens carrying `sub`.
3. A GraphQL endpoint with `pushParts`, `deleteSyncPart` and `listSyncParts`
   over one table of parts keyed by (account, key).

Add `team(action: "mine")` for the Team page, and the two model queries for
Enhance. Each is independent: without one, that feature shows the server's
error, and the rest work.

Changing the contract itself is a change to both sides. Open an issue first:
the hosted service has to ship its half before the app's can be released.
