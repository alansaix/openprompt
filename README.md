# AI-Pub Agent

Desktop app (Tauri + React) that organizes the prompts you type in Claude Desktop into local projects.

## How it works

1. **Create projects** in the AI-Pub Agent dashboard.
2. **Pick the active project** from the 📁 menu-bar item - it always shows the current project and lists all of them (visible even when Claude is fullscreen or this window is closed).
3. **Send prompts in Claude Desktop as usual.** A prompt is logged only when you actually press Enter in Claude (listen-only key tap - Shift+Enter newlines, chat switching, clearing the input, and `/command` palette picks are all ignored). It appears in the dashboard under the active project - searchable, timestamped, click-to-copy.

Capture reads Claude Desktop's input field through the macOS Accessibility API (Electron's `AXManualAccessibility`). No keylogging of other apps, nothing leaves your machine - there is **no cloud backend**. Everything is stored in a single local JSON file, `~/.aipub-agent/store.json`:

```jsonc
{
  "projects": [
    {
      "id": "…",
      "name": "My Project",
      "createdAt": 0,
      "prompts": [{ "id": "…", "text": "…", "source": "claude", "at": 0 }],
    },
  ],
  "activeProjectId": "…",
  "settings": { "autostart": false, "background": true },
}
```

## Stack

- **Tauri 2** (Rust) - the desktop shell, menu-bar tray, and all native integration.
- **React 19 + Vite + Tailwind v4 + shadcn/ui** - the dashboard window.
- **macOS Accessibility API + a listen-only `CGEventTap`** - reading Claude's input and detecting Enter.

## Settings

- **Run on boot** - starts AI-Pub Agent at login (via launch agent).
- **Keep running in background** (default on) - closing the window keeps capture and the menu-bar item alive; quit from the 📁 menu-bar item. Turn off to make the window close button quit the app.

## Run

```sh
npm install
npm run tauri dev     # dev
npm run tauri build   # release bundle
```

On first launch macOS asks for **Accessibility** permission (System Settings → Privacy & Security → Accessibility) - required to read Claude's input field and detect Enter. The dashboard shows a warning until it's granted.

## Known limits

- macOS only (frontmost detection via `lsappinfo`, capture via the AX API + a listen-only CGEventTap on Enter).
- A button inside Claude's own UI isn't possible (closed Electron app); the menu-bar item is the deliberate equivalent (see `doc/project_implementation_steps.md`).
