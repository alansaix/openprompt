# AI-Pub Agent - Implementation Guide

AI-Pub Agent is a **local-only** Tauri desktop app that organizes the prompts you
type in Claude Desktop into projects. All state lives in one JSON file on disk,
and all "AI IDE" integration is done natively on macOS.

---

## Architecture

```mermaid
graph TD
    subgraph Desktop
        UI[Dashboard window\nReact 19 + shadcn/ui]
        Core[Tauri core\nRust]
        Tray[Menu-bar tray item\n📁 active project]
        Watcher[Watcher thread\nlsappinfo + AX poll]
        Tap[CGEventTap\nlisten-only, Enter key]
    end
    Store[(~/.aipub-agent/store.json)]
    Claude[Claude Desktop\nElectron]

    UI <--> Core
    Core <--> Store
    Tray <--> Core
    Watcher -->|AXManualAccessibility, focused input| Claude
    Tap -->|Enter pressed in Claude| Core
    Core -->|append prompt| Store
```

Everything communicates through **`~/.aipub-agent/store.json`** (last-writer-wins).
The dashboard polls it every 2s; the Rust watcher rebuilds the tray whenever the
file's mtime changes. See the schema in the [README](../README.md).

---

## Components

### 1. Local store (`src-tauri/src/lib.rs`)

A single JSON file, read/written by small Rust commands exposed to the frontend:
`get_store`, `create_project`, `delete_project`, `set_active_project`,
`set_settings`, `ax_trusted`. No database, no migrations.

### 2. Dashboard (`src/`)

React + shadcn/ui. A sidebar (create project, project list with per-project
delete/set-active, Settings) and a main pane that shows prompts as a masonry grid
of cards, filtered by the selected project and a search box. Settings has two
toggles: **Run on boot** and **Keep running in background**.

### 3. Prompt capture (macOS)

The closed Electron Claude Desktop app can't be injected into, so capture is done
through the OS:

- **Watcher thread** - polls the frontmost app via `lsappinfo` (needs no
  permission). When Claude is frontmost it sets Electron's `AXManualAccessibility`
  on Claude's process and reads the focused text field's value via the
  Accessibility API, keeping the latest draft in memory.
- **Enter tap** - a listen-only `CGEventTap` on key-down. A prompt is logged
  **only** on a real Return/Enter press in Claude. Shift+Enter (newline), chat
  switching, clearing the input, and `/command` palette picks are all ignored.

Both require the macOS **Accessibility** permission; the dashboard shows a warning
banner (`ax_trusted`) until it's granted.

### 4. Menu-bar tray (`tray-icon` feature)

A 📁 menu-bar item shows the active project and lists all projects for one-click
switching, plus Open and Quit. It's visible even when Claude is fullscreen or the
dashboard window is closed. Rebuilt from the store whenever the file changes.

### 5. Background / autostart

- **Run on boot** - `tauri-plugin-autostart` (LaunchAgent).
- **Keep running in background** (default on) - closing the window calls
  `prevent_close` + `hide`, so capture and the tray keep running; you quit from
  the tray. When off, the close button exits the app.

---

## Build & run

```sh
npm install
npm run tauri dev     # dev
npm run tauri build   # release bundle
```

Rust deps (macOS): `tauri` (`tray-icon`), `tauri-plugin-opener`,
`tauri-plugin-autostart`, `serde`, `serde_json`, `core-foundation`.

---

## Verification

- **Capture** - focus Claude, type a normal message, press Enter → it appears in
  the dashboard under the active project. Type `/goal …` and press Enter → it is
  **not** logged. Switching chats or clearing the input logs nothing.
- **Tray** - pick a project from 📁; the dashboard reflects the change within ~2s.
- **Background** - close the window; the tray stays and capture keeps working;
  Quit from the tray fully exits.

---

## Possible future work (not built)

Prompt enhancement, chat-context bootstrapping, local file RAG, and multi-IDE
support (Cursor, etc.) are all plausible extensions. If any needs an LLM, call one
directly from Rust/Node - a full AWS Amplify + Bedrock backend is not required for
this app's local, single-user design.
