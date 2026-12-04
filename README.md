# Fold

**Fold** is a local-first, zero-read desktop file organizer built with **Tauri v2 (Rust)** and **React + TypeScript + Tailwind CSS**. When new files finish downloading or saving in your watched folders, Fold pops up a compact corner overlay (`390px`, bottom-right or top-right), suggests destination folders or asks at most 1–2 concise questions via a local Ollama model, and atomically organizes files inside your `Archive Root`—**without ever reading user file contents**.

---

## Core Security & Architecture Invariants

1. **Strict Zero-Read Guarantee:** User files are never opened for reading, streamed, hashed, MIME-sniffed, or thumbnailed. Only OS directory metadata (`file_name`, `extension`, `size_bytes`, `created_at`, `source_folder`) is accessed.
   - `config.rs` reads only Fold's own `config.json`.
   - `tree_indexer.rs` scans directory names only (`std::fs::read_dir`, skipping non-directories and symlinks, capped at depth 3 and 120 directories).
   - `watcher.rs` verifies download completion via multi-probe `(size, modified)` stability, partial-download sibling filtering (`.part`, `.crdownload`, `.download`, `.aria2`, `.!qb`, `.!ut`, etc.), and active-writer handle checks (`OpenOptions::new().write(true).share_mode(1)` on Windows; `write(true)` without read/truncate on Unix).
2. **100% Local / Private-Network Execution:** `reqwest::Client` is built with `.no_proxy()` and strictly validated against local loopback (`127.0.0.1`, `localhost`, `[::1]`), private RFC 1918 LAN (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), RFC 6598 Tailscale/CGNAT (`100.64.0.0/10`), and IPv6 ULA (`fc00::/7`) endpoints only—blocking external domains and public IPs. Zero cloud APIs or telemetry exist.
3. **Sandboxed Path Execution (`sanitizer.rs` & `router.rs`):** Untrusted LLM outputs are stripped of control characters and illegal OS chars (`<>:"/\|?*`), guarded against `..` traversal, absolute/UNC/drive paths, and Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1–9`, `LPT1–9`), canonicalized against `archive_root`, and collision-versioned (`_v2`, `_v3`, ...).
4. **Sub-5s UX & Offline Fallback:** Ollama requests use a `3500ms` HTTP timeout and Ollama's structured JSON schema (`format`, with `"think": false` for Qwen 3/3.5 models). If Ollama is offline, disabled, slow, or emits invalid JSON, Fold immediately falls back to `FuzzyFallback.tsx` with smart local metadata folder suggestions.

---

## Prerequisites & Setup

### 1. Install Ollama & Pull a Model
Install [Ollama](https://ollama.com) on this machine (or on another machine on your private LAN / Tailscale network) and pull a fast small model:

```bash
ollama pull qwen2.5:3b
# or if using Qwen 3.5:
ollama pull qwen3.5:4b
```

Fold also works 100% offline via the fuzzy folder picker and local metadata suggestions if Ollama is disabled or unreachable.

### 2. How to Add or Change Your Ollama URL

Fold defaults to `http://127.0.0.1:11434` (`qwen2.5:3b`). To point Fold at a custom port or another device on your LAN / Tailscale network:

#### Option A — Using Preferences UI (Recommended)
1. Launch Fold, then right-click the **Fold** system tray icon → **Preferences...** (or click the gear icon in the top-right of the popup).
2. Under **Local LLM (Ollama)**, make sure **Enabled** is checked.
3. Enter your **Ollama Endpoint URL** — for example:
   - Same computer: `http://127.0.0.1:11434`
   - Another machine on your LAN / Tailscale: `http://<device-private-ip>:11434`
4. Enter your **Model Name** (e.g., `qwen2.5:3b` or `qwen3.5:4b`).
5. Press **Enter** (or click outside the input) to save. The status pill will automatically test `/api/tags` and display `Connected · <model>` once ready.

#### Option B — Editing `config.json` Directly
Edit Fold's config file (while Fold is closed or before launching):
- **Windows:** `%APPDATA%\fold\config.json`
- **macOS:** `~/Library/Application Support/fold/config.json`
- **Linux:** `~/.config/fold/config.json`

Update `"ollama_url"` and `"ollama_model"`:

```json
{
  "ollama_url": "http://127.0.0.1:11434",
  "ollama_model": "qwen2.5:3b",
  "ollama_enabled": true
}
```

#### Note for Remote LAN / Tailscale Hosts
If Ollama is running on a separate machine in your private network, start Ollama bound to all interfaces on that host so your client machine can reach port `11434`:

```bash
OLLAMA_HOST=0.0.0.0:11434 ollama serve
```

> **Security Note:** Public domains and public internet IP addresses are rejected by `validate_local_ollama_url` to preserve local/private-network-only execution.

### 3. Dependencies & Build

```bash
npm install
```

Run the frontend production build & type-check:

```bash
npm run build
```

Run the Rust unit test suite and compiler check (from `src-tauri/`):

```bash
cargo check
cargo test
```

Run in development or build the standalone desktop binary:

```bash
npm run tauri dev
npm run tauri build -- --no-bundle
```

---

## Keyboard Shortcuts & Workflow

| Key | Action |
| :--- | :--- |
| `Alt+Space` (Win/Linux) / `Cmd+Shift+O` (macOS) | Toggle corner organizer popup |
| `1` – `4` (with empty input) | Select quick option or suggested folder pill |
| Any character | Auto-focus input to answer or search folders |
| `Tab` | Toggle inline filename editing in the path preview bar |
| `↑` / `↓` (Fuzzy Mode) | Navigate matching archive folders |
| `Enter` | Submit answer / execute atomic move |
| `Esc` | Skip active file & hide popup (returns focus to previous app) |
| `Ctrl+Z` / `Cmd+Z` | Undo last move & clean up empty folders created by Fold |

---

## Platform-Specific Notes

### Windows 11 / Windows 10
- **Transparency & Rounded Corners:** Uses WebView2 per-pixel alpha transparency (`transparent: true`, `shadow: false`) so curved popup corners stay transparent without Windows DWM's rectangular Acrylic backdrop artifact.
- **GUI Subsystem:** `src-tauri/src/main.rs` sets `windows_subsystem = "windows"` so running `fold.exe` stays cleanly in the system tray without opening a console window.
- **Cross-Volume Moves:** `std::fs::rename` is used for atomic same-volume moves. When moving across volumes (`ERROR_NOT_SAME_DEVICE` / error `17`), `router.rs` delegates to Win32 `MoveFileExW` (`MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH`) inside the OS without opening or buffering file bytes in Fold.
- **Toolchain Note:** Supports both MSVC (`stable-x86_64-pc-windows-msvc` with Visual Studio C++ Build Tools) and `stable-x86_64-pc-windows-gnu` with WinLibs GCC (`mingw64\bin` ahead of legacy 32-bit MinGW on `PATH`).
- **PowerShell Execution Policy:** If `npm` fails with a `.ps1` execution policy error in PowerShell, invoke `npm.cmd` (or run via `cmd /c npm ...`).

### macOS
- **Vibrancy & Dock Behavior:** `lib.rs` sets `ActivationPolicy::Accessory` so Fold runs cleanly as a menu bar daemon without a Dock icon and restores focus to the active app on `hide()`, while applying `NSVisualEffectMaterial::HudWindow` (`16px` corner radius).
- **Autostart:** Configured via `tauri_plugin_autostart::MacosLauncher::LaunchAgent`.
- **Tray Icon:** Configured via `TrayIconBuilder::icon_templated` for automatic dark/light menu bar adaptation.
