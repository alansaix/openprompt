# Shipping OpenPrompt on Linux

Linux distribution for OpenPrompt. macOS is
[6. macOS](./6-mac-distribution.md). Windows is
[9. Windows](./9-windows-distribution.md). The release that builds all three is
[RELEASING.md](../RELEASING.md).

Nothing has to be bought or notarized. The two things that actually break a
Linux build are **missing runtime libraries** and **Wayland**, and only the
first is solved by a build setting.

## What the user sees

| Build                          | What happens when they run it                                                                                |
| ------------------------------ | ------------------------------------------------------------------------------------------------------------ |
| `.AppImage`                    | Runs on any glibc distro, no install, no root. The user has to `chmod +x` it. This is the update artifact.   |
| `.deb` with declared `depends` | `apt install ./OpenPrompt_x.y.z_amd64.deb` pulls the webview and tray libraries with it. Nothing to explain. |
| `.deb` **without** them        | Installs fine, then starts into a blank window or with no tray icon. Worse than refusing to install.         |
| `.rpm`                         | Same as the deb, Fedora package names.                                                                       |

## What is already done

No action needed for these; they are in the repo.

- **Runtime dependencies** — `bundle.linux.deb.depends` / `.rpm.depends` in
  `tauri.conf.json`. Tauri infers most of what a binary links, but the two that
  go missing on a clean desktop are declared explicitly:
  `libwebkit2gtk-4.1-0` (the webview the whole UI renders in) and
  `libayatana-appindicator3-1` (the tray icon — without it the app runs with no
  tray at all).
- **Optional dependencies** — `recommends` carries `python3-gi` +
  `gir1.2-atspi-2.0` (Enhance reads the IDE's draft through AT-SPI) and
  `xdotool` (focusing the IDE back before the write-back). They are recommends,
  not depends, because everything except Enhance works without them.
- **Desktop entry** — `bundle.category` puts the launcher in Development rather
  than a generic catch-all.
- **Release script** — `scripts/release.sh` already maps
  `x86_64-unknown-linux-gnu` → `linux-x86_64` and `aarch64-unknown-linux-gnu` →
  `linux-aarch64`, signs the AppImage for the updater, and merges the entry into
  `latest.json` without touching the macOS or Windows entries.
- **Platform code** — `src-tauri/src/platform/linux/` (Enhance via AT-SPI),
  and the Linux branches in `paths.rs`, `commands/system.rs`, `platform/paste.rs`
  and `platform/shared.rs`.

## Build prerequisites

Tauri cannot cross-compile, so the Linux build has to run on Linux — a VM or a
container is fine.

**Debian / Ubuntu**

```bash
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

**Fedora**

```bash
sudo dnf install webkit2gtk4.1-devel openssl-devel curl wget file libappindicator-gtk3-devel librsvg2-devel && sudo dnf group install "C Development Tools and Libraries"
```

**Arch**

```bash
sudo pacman -S --needed webkit2gtk-4.1 base-devel curl wget file openssl appmenu-gtk-module libappindicator-gtk3 librsvg
```

Plus Rust and Node as on the other platforms — see [1-setup.md](1-setup.md).

## Building

```bash
npm install
npm run tauri build
```

Artifacts land in `src-tauri/target/release/bundle/`:

- `deb/OpenPrompt_<version>_amd64.deb`
- `rpm/OpenPrompt-<version>-1.x86_64.rpm`
- `appimage/OpenPrompt_<version>_amd64.AppImage`

For a release that the in-app updater can consume, use the script instead — it
signs the AppImage with the same key the other platforms use and updates
`latest.json`:

```bash
./scripts/release.sh
```

Carry `latest.json` between machines as described in
[7-updater.md](7-updater.md); each run merges only its own platform.

## Signing

There is no Linux equivalent of Developer ID or Authenticode, and no OS warning
to remove. What is worth doing:

- **The updater signature is not optional.** `TAURI_SIGNING_PRIVATE_KEY` must be
  the same key as on macOS and Windows — one public key is baked into every
  build, so an update signed by a different pair is rejected.
- **Publish checksums** next to the release assets so a user can verify a
  download: `sha256sum *.AppImage *.deb *.rpm > SHA256SUMS`.
- **GPG-signing a `.deb`** only matters if you host an apt repository. For a
  release-page download it buys nothing — apt does not check it for a local file.

## What is degraded on Linux

Be straight about this in the release notes rather than letting users find it.

- **Enhance needs AT-SPI.** `platform/linux/mod.rs` shells out to `python3` with
  `gi.repository.Atspi` to read the focused text box. Without `python3-gi` and
  `gir1.2-atspi-2.0` the watcher finds no focus and logs
  `enhance linux: no AT-SPI focus` once to `~/.openprompt/openprompt.log`.
  Everything else — capture, projects, Git Mode — is unaffected.
- **Wayland.** The clipboard (`arboard`) and the synthetic paste (`enigo`) both
  speak X11. Under XWayland they work; on a pure Wayland session the write-back
  can silently do nothing. Prompt _capture_ is file-based and does not care.
- **Window activation** is best-effort `xdotool`, X11 only for the same reason.
- **Tray behaviour** varies by desktop. GNOME needs an AppIndicator extension to
  show tray icons at all; KDE, XFCE and Cinnamon show it natively.

## Verify before shipping

Test on a machine or container that has never built the app — a local build has
its dependencies already installed, which is exactly what this is checking.

```bash
# a clean Ubuntu container
docker run --rm -it -v "$PWD":/out ubuntu:24.04 bash
apt update && apt install -y ./out/OpenPrompt_*_amd64.deb
```

The install must pull `libwebkit2gtk-4.1-0` and `libayatana-appindicator3-1`
without being asked. Then, on a real desktop session:

1. Launch from the applications menu, not the terminal — that exercises the
   `.desktop` entry.
2. Confirm the tray icon appears.
3. Sign in; the OAuth redirect opens the browser via `xdg-open`.
4. Add a project folder and type a prompt in an IDE — it should appear in the
   capture chat.
5. Toggle autostart in Settings and confirm
   `~/.config/autostart/OpenPrompt.desktop` appears.
6. Run the AppImage from a writable directory and take an update — the updater
   replaces the AppImage in place and cannot do that from a read-only mount.
