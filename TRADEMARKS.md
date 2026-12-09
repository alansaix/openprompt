# The OpenPrompt name and logo

The code in this repository is yours to use under the
[Apache License 2.0](LICENSE). The **name "OpenPrompt"** and the **OpenPrompt
logo and app icon** are not part of that licence (its section 6 says so).
They tell people that a build came from this project and is connected to its
service. This page says what you may do with them.

It is a policy, written to be fair and easy to follow, not legal advice.

## You may, without asking

- Say that your project is "based on OpenPrompt", "a fork of OpenPrompt", or
  "works with OpenPrompt", as long as that is true.
- Use the name to refer to this project: in articles, talks, reviews,
  tutorials, package descriptions.
- Build the app from this source, unmodified or with your own changes, **for
  yourself or inside your organisation**, and leave the name on it.
- Package an **unmodified** release for a distribution or package manager
  under the name OpenPrompt, as long as the package says who packaged it.

## You may not, without written permission

- Distribute a **modified** build to other people under the name OpenPrompt,
  or under a name close enough to be mistaken for it.
- Use the logo or app icon for your own product, service or company.
- Suggest that the maintainers of OpenPrompt made, endorse or support your
  build, product or service.
- Register the name, or anything confusingly like it, as a domain, trademark,
  app-store listing or social account.

## If you distribute a modified build

Change these, so nobody mistakes your build for ours and your users' data
goes where you say it does:

| What                             | Where                                                                                                                                                                                                      |
| -------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| The app's name                   | `productName` in `src-tauri/tauri.conf.json`, and where the interface shows it                                                                                                                             |
| The bundle identifier            | `identifier` in `src-tauri/tauri.conf.json` (`tech.openprompt.desktop` is ours)                                                                                                                            |
| The icons                        | `src-tauri/icons/`, `public/`                                                                                                                                                                              |
| The updater                      | `plugins.updater.endpoints` and `pubkey` in `src-tauri/tauri.conf.json`: your own releases, signed with your own key. Never ours: your users would be "updated" to our build                               |
| The GitHub sign-in app           | `VITE_GITHUB_CLIENT_ID` (see [docs/1-setup.md](docs/1-setup.md)): register your own OAuth app                                                                                                              |
| The hosted service               | `SITE` in `src-tauri/src/pithub.rs`: your own server ([docs/api-contract.md](docs/api-contract.md)), or remove the sign-in. A modified build may not present itself to openprompt.tech as the official app |
| The bug-report address           | `VITE_BUG_REPORT_EMAIL`, and `report_bug` in `src-tauri/src/pithub.rs`: bugs in your build are yours to hear about                                                                                         |
| The names and privacy statements | `src/lib/legal.ts`, `src-tauri/PrivacyInfo.xcprivacy`: they describe our build and our service                                                                                                             |

Keep the `LICENSE` and `NOTICE` files, and say what you changed, as the
licence asks.

## Asking

Write to **support@openprompt.tech** and say what you would like to do. Fair
uses that this page did not think of are usually fine.
