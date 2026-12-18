<div align="center">

<img src="./images/latch_logo.svg" alt="Latch Logo" width="112" />

# Latch

**Native Rust MCP Workspace Manager & Local Coding Harness**

[![Releases](https://img.shields.io/github/v/release/hardcode404/latch?include_prereleases&style=flat-square)](https://github.com/hardcode404/latch/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg?style=flat-square)](https://opensource.org/licenses/MIT)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-orange.svg?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey.svg?style=flat-square)](https://github.com/hardcode404/latch)

<p align="center">
  Connect your local project folders, terminal, headless browser, project rules, skills, and external AI/MCP tools to ChatGPT, Claude, Gemini, or DeepSeek with a single native executable and one MCP URL.
</p>

</div>

---

## Screenshots

### Night Mode (Workspace, Conversations & Docked Markdown Preview)
<img src="./images/screenshot_dark.png" alt="Latch Night Mode Workspace" width="100%" />

### Day Mode (Light Theme)
<img src="./images/screenshot_light.png" alt="Latch Day Mode Workspace" width="100%" />

<details>
<summary>More screenshots: Archived Conversations &amp; Settings</summary>

#### Archived Conversations &amp; Cross-Instance Restore
<img src="./images/screenshot_archive.png" alt="Latch Archived Conversations" width="100%" />

#### Settings (Brand Identity, System Instructions, Context &amp; Skills)
<img src="./images/screenshot_settings.png" alt="Latch Settings" width="100%" />

</details>

---

## Overview

Latch is a standalone desktop MCP workspace manager built 100% natively in **Rust** with **GPUI** (`gpui-kit`) and pure-Rust audio synthesis (`rodio`) — zero WebView2 / WebKitGTK / WKWebView runtime dependencies, shipping as a single ~31 MB portable binary with hardened security defaults, multi-folder workspace isolation, persistent living conversations, encrypted tunnels, and LAN mobile control.

- **Ultra-Lean Native GPU UI & Tray Unloading:** Renders directly on DirectX 11 / Metal / Vulkan with no `msedgewebview2.exe` multi-process tree. Minimizing to the system tray unloads the GPUI window and frees its GPU swapchain/atlases (recreating cleanly on tray click or toast focus), keeping real-world Windows Task Manager usage around **~16 MB idle in tray** and **~30 MB active/maximized** with a live MCP server (~70.2 MB peak working set during `--smoke-test`, ~721 ms cold start).
- **On-Demand External MCP Spawning:** External proxy-mode and idle stdio/HTTP MCP connectors stay dormant (0 MB idle child-process overhead) until actually inspected or invoked, and disconnect immediately when disabled.

> **Platform Testing Note:** Only the **Windows** version has been tested end-to-end, as the creator mainly uses Windows. macOS and Linux binaries are built via GitHub Actions CI when available and are provided untested/as-is — community testing, bug reports, and PRs for macOS and Linux are welcome.

---

## What Latch Does

### Workspace, Multi-Folder & Commands
- **One Instance, Multiple Folders, Multiple Conversations:** Run separate native MCP servers side-by-side (each with its own local port, Bearer auth token, and tunnel), create instances with multiple folders and a custom name, and work across all attached folders simultaneously (`<folderName>/<path>` and explicit `cwd`/`folder` targeting) so parallel chats never collide. Every folder includes quick **Open Folder**, **Terminal**, **VS Code**, and **Git branch/dirty** indicators.
- **All Folders Chat Scope & Command Hygiene:** Scope conversations to a single folder or **All Folders**, filter command history per folder, clear exited commands in one click, and automatically reconcile stale/dead commands after PC sleep or hibernation.
- **Multi-Pin Conversations & Live Agent Activity:** Pin one or multiple active conversations so edits, commands, and plan milestones coming from parallel web chats stay attached to the right thread automatically, with a live header indicator while tools are running.
- **Docked Markdown Preview, Sidebars & Themes:** Click any conversation, checkpoint, rule, or skill to read formatted Markdown, unified file diffs, or plan checklists in the docked right panel. Includes a frameless custom titlebar with quick left/right sidebar toggles (`Ctrl+B` / `Ctrl+\`), instant wake when resuming from the system tray, and neutral charcoal **Night Mode**, **Day Mode**, or **Match System**.
- **Desktop Toast Notifier & Bundled Chrome Extension:** Built-in always-on-top transparent native GPUI toast overlay with pure-Rust PCM chime synthesis (`marimba`, `cadence`, `kalimba`, `ripple`, `bowl` via `rodio`, `127.0.0.1:3789`) — clicking a toast focuses Latch or jumps straight to the matching browser tab — plus an embedded **Latch Chat Notifier** Chrome extension that syncs automatically to `~/.latch/chrome-extension/` so Gemini, Claude, and ChatGPT approval prompts and finished responses alert you immediately.

### Living Memory, Diffs & Automatic Storage Hygiene
- **Permanent Living Conversations (`CONV-XXXX`) & Per-Folder Isolation:** Every conversation gets a short Resume ID (e.g., `CONV-E100`) that survives restarts. Multi-folder instances strictly isolate conversations, context meters, commands, and background jobs per folder — even over pooled/stateless HTTP sessions — and report passive `context_budget` telemetry.
- **Per-Conversation Diffs, Rollback & Slimmed Archives:** Inspect red/green unified diffs per edit, revert an individual step, or roll back an entire conversation with disk-backed snapshots (`~/.latch/gui-snapshots/`). Deleting an instance automatically archives its conversations, checkpoints, and slimmed unified diffs so you can restore them into another instance later.
- **Automatic Storage Hygiene:** Built-in caps keep `~/.latch/` lean over time:
  - `trash/` auto-prunes entries older than **7 days** or exceeding **250 MB** (oldest first), and automatically bypasses cache/temp folders (`.qa-profile`, `_edge_*`, `_chrome_*`, `DawnWebGPUCache`, `node_modules`, `.cache`, etc.) and single items over **100 MB**.
  - Active rollback snapshots enforce **32 MB per conversation** and **128 MB global** budgets; archiving or deleting conversations/instances removes active snapshot folders automatically.
- **Context Settings (512k Default) & Safer Directory Listing:** Live context meter in the header (`128k / 256k / 512k / 1M / Off`), configurable thresholds, image token estimates, and a per-folder cap on `list_directory` (25 items by default) so asset folders do not flood your chat context.

### Remote Access, LAN Mobile & Host Controls
- **Cloudflare Quick Tunnel or Tailscale Funnel:** Use Cloudflare for zero-setup temporary links, or Tailscale Funnel for a permanent URL that stays the same across restarts — backed by periodic remote/local health probes with automatic recovery, one-click Tailscale hostname rotation (`latch-xxxxxx`), live auth token rotation, and a weekly security check-in popup.
- **LAN Mobile Control & Host PC Power Controls:** Optionally serve a password-protected (`scrypt`), mobile-friendly web dashboard on your home Wi-Fi or private Tailscale IP (with virtual-adapter filtering and 30-day automatic sign-in) so you can approve prompts, start/stop instances, rotate tokens, inspect chats/logs, or trigger host PC **Sleep / Hibernate / Shutdown** from desktop or mobile.

### Rules, Skills, Native CDP Browser & External MCP Hub
- **App-Level & Instance-Level System Instructions + Custom Branding:** Define global instructions in **Settings -> System Instructions** and add folder-targeted instructions under **Rules & Skills** (**All Folders** or specific attached folders). Customize the MCP display name and icon (`.svg`, `.png`, or `.webp`).
- **Auto-Loaded Project Rules & PC/Project Skills:** Automatically injects `.latchrules`, `AGENTS.md`, `CLAUDE.md`, or `.cursorrules` from the active folder, and auto-discovers `SKILL.md` skills from user PC folders (`~/.latch/skills`, `~/.gemini/skills`, `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, plus custom paths) and project folders (`read_skill`).
- **Native CDP Headless Browser & External MCP / Local LLM Hub:** Inspect local pages using system Edge/Chrome over direct Chrome DevTools Protocol (`browser_navigate`, `browser_screenshot`, `browser_interact`, `read_image`), and connect external stdio/HTTP/OAuth 2.0 PKCE MCP servers (such as Tripo Studio or `blender-mcp`) or local OpenAI-compatible LLM servers (`llama.cpp`, Unsloth, Ollama, LM Studio) through the same URL.

---

## Quick Start (Desktop App)

Download a prebuilt standalone binary from [GitHub Releases](https://github.com/hardcode404/latch/releases), or build from source with **Rust (stable)**:

```bash
git clone https://github.com/hardcode404/latch.git
cd latch
cargo run -p latch-desktop
```

To build, test, smoke-test, and package the standalone Windows executable (`dist/Latch.exe`, `dist/Latch-<version>-win-x64.exe`, and `dist/SHA256SUMS.txt`):

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-win.ps1
```

### Connecting to Your AI Chat Client

1. Click **+ New Instance** in the sidebar, pick one or more project folders, and optionally give the instance a custom name.
2. Wait a few seconds until the status cluster turns green (**Server Online · Tunnel Online**).
3. Click **Copy MCP URL** and paste it into your AI client's MCP / connector settings (Claude, ChatGPT, Gemini, DeepSeek, or any standard MCP client).
4. Optional: add folder-targeted instructions in **Rules & Skills**, configure **LAN & Mobile**, or customize your MCP name and icon in **Settings -> Branding & Appearance**.

> **Tip for reducing confirmation prompts in Gemini:** Use a permanent **Tailscale Funnel** URL (so Gemini remembers your permissions across restarts), set every action under **Gemini -> Customize -> Connectors -> Latch -> App actions** to **Always allow**, and enable **Relaxed MCP Client Permission Hints** under **Settings -> System Instructions**.

---

## Tailscale Funnel Setup (Optional Permanent URL)

Cloudflare Quick Tunnels work immediately with zero setup, but Cloudflare issues a new temporary URL on every restart. If you want a permanent URL:

1. Install [Tailscale](https://tailscale.com/download) and sign in.
2. In the [Tailscale Admin Console -> DNS](https://login.tailscale.com/admin/dns), turn on **MagicDNS** and **HTTPS Certificates**.
3. Open **Configure** on an instance (or **Settings -> General & Tunnels**) and select **Tailscale Funnel**. Click **Setup Guide** anytime to verify status or pick `tailscale.exe`.
4. On first use, if Funnel is not yet enabled on your tailnet, Latch displays an activation link — open it once in your browser.
5. On Windows, if Tailscale reports a permissions error, run `tailscale set --operator=%USERNAME%` once in an Administrator terminal.

Tailscale Funnel supports up to **3 concurrent instances** per machine (HTTPS ports `443`, `8443`, and `10000`). Additional instances can continue using Cloudflare. You can rotate your Tailscale hostname prefix (`latch-xxxxxx`) or MCP auth tokens anytime — or via the built-in **Weekly Security Check-In** reminder popup.

---

## LAN Mobile Control (Phone & Tablet Access)

Control Latch from your phone or tablet on your local network without exposing the control panel to the public internet:

1. Open **Settings -> LAN & Mobile** in the desktop app.
2. Set an **Access Password** (stored locally as a salted `scrypt` hash) and check **Enable LAN Mobile Control** (default port `3790`), then click **Save Settings**.
3. Open the displayed **Wi-Fi LAN** URL (`http://192.168.x.x:3790`) or encrypted **Tailscale Private** URL (`http://100.x.y.z:3790`) in your mobile browser and sign in once.

- **30-Day Auto-Login:** Uses an `HttpOnly`, `SameSite=Strict` session cookie backed by `~/.latch/lan-sessions.json` with strict `Content-Security-Policy` headers.
- **Brute-Force Protection & Instant Revoke:** Locks out an IP for 10 minutes after 5 failed password attempts, and includes a **Sign Out All Devices** button in Settings.
- **Full Mobile Controls:** Approve or deny pending prompts, start/stop instances, re-sync tunnels, switch approval modes, copy/rotate auth tokens, inspect conversation memory or roll back edits, monitor live commands and logs, and put the host PC to **Sleep**, **Hibernate**, or **Shut Down**.

---

## Conversations, Context Checkpoints & Archive

1. **Live Context Meter & Passive Budget Telemetry:** Shown in the workspace header (`148k / 512k`). Adjust budget, warning/urgent percentages, idle auto-reset, image token estimates, and `list_directory` caps under **Settings -> Context & Skills**.
2. **Updating Living Memory (`compact_context`):** Updates the active conversation's persistent Markdown memory in place with a clear title, short **Resume ID** (`CONV-XXXX`), plan checklist, edited files, recent commands, running background jobs, and `git status`.
3. **Resuming in a New Chat (`resume_context`):** Click **Copy Resume Prompt** on any conversation or checkpoint card and paste it into a fresh chat. Latch loads that conversation and activates its attached workspace folder automatically.
4. **Archive & Cross-Instance Restore:** Archiving a conversation — or deleting an instance — moves its conversations, checkpoints, and slimmed unified diffs into **Archived Chats** while cleaning up active snapshot folders.

---

## Approval Modes & Security Architecture

| Mode | Reads | Writes / Edits | Normal Commands | Deletes, Destructive Git, Secret Files | Harmful Commands |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Default** | Allowed | Allowed | Allowed | Asks | Always blocked |
| **Auto** | Allowed | Allowed | Allowed | Asks, except recoverable `delete_file`/`delete_files` and build/cache folders | Always blocked |
| **Review** | Allowed | Asks | Asks | Asks | Always blocked |
| **Turbo** | Allowed | Allowed | Allowed | Allowed | Always blocked |

- **Strict folder jail & symlink defense:** Every path is canonicalized before access; traversal, dangling symlinks, `.git` writes, sensitive filenames (`.env`, `.pem`, `.key`, `id_rsa`, `credentials.json`), and workspace root deletions are blocked.
- **Chaining-resistant command policy:** Always-allow prefixes reject shell chaining, pipes, subshells, and redirection; PowerShell backtick and `cmd.exe` caret escapes are normalized; and `secret` / `delete-other` checks are prioritized so allowlists can never bypass secret approval.
- **Always blocked MCP commands:** Disk formatting, host shutdown/reboot/sleep/hibernate, privilege elevation (`sudo`/`runas`), registry/boot edits, firewall/Defender tampering, piped remote scripts, and encoded shell payloads.
- **DNS-pinned SSRF protection:** Both `fetch_web_documentation` and OAuth 2.0 discovery/token requests validate `https://` targets, block private/loopback/link-local IPs, pin resolved addresses against DNS rebinding, disable automatic redirects, and enforce streaming response caps.
- **Native desktop shell & locked-down local servers:** The desktop GUI runs natively via GPUI (zero browser engine or JS IPC bridge), release builds serve embedded LAN mobile assets exclusively with strict CSP headers, notifier CORS is restricted to extension/loopback origins, OS launches use Win32 `ShellExecuteW` instead of `cmd.exe /C start`, and MCP servers bind to `127.0.0.1` with constant-time Bearer token auth.

---

## Headless MCP Server CLI

The same `Latch.exe` (or `latch-desktop`) binary can also run directly as a standalone stdio or HTTP MCP server without launching the GUI:

```bash
Latch.exe --mcp-server /path/to/your/project --http 3737 --token <secret>
```

| Option / Env Var | Default | What it does |
| :--- | :--- | :--- |
| `--http <port>` | stdio | Starts the Streamable HTTP + SSE MCP server on `127.0.0.1:<port>`. |
| `--token <secret>` / `LATCH_TOKEN` | auto-generated | Bearer auth token required on all HTTP MCP endpoints. |
| `--approval-mode=<default\|auto\|review\|turbo>` | `default` | Sets the command/edit approval mode. |
| `--context-budget <tokens>` / `LATCH_CONTEXT_BUDGET` | `512000` | Sets the context meter budget (`0` disables notices). |
| `LATCH_BRAND_TITLE` | `Latch` | Custom MCP server display name. |
| `LATCH_LIST_DIR_MAX_PER_FOLDER` | `25` | Caps entries returned per folder by `list_directory` (`0` = unlimited). |
| `LATCH_RELAXED_TOOL_HINTS` | `0` | Set to `1` to relax non-readonly MCP hints for lower-friction chat approvals. |
| `--disable-shell` | off | Disables shell execution and build-runner diagnostics while keeping file tools active. |
| `--read-only` | off | Disables all write, edit, delete, and screenshot-save operations. |

---

## Workspace Structure & Tests

```text
latch/
├── crates/
│   ├── latch-protocol/   # Shared IPC, settings, toast & NDJSON control schemas
│   ├── latch-core/       # Instance manager, tunnels, LAN server, notifier & storage
│   ├── latch-mcp/        # Native MCP server, batch file tools (read/edit/write/delete_files), policy, CDP browser & External MCP Hub
│   └── latch-desktop/    # Native GPUI desktop UI, system tray, transparent toast overlay & rodio PCM chime synth
├── ui/                   # Embedded LAN mobile web UI (mobile.html, md-diff.js)
├── chrome-extension/     # Embedded Latch Chat Notifier (MV3)
├── images/               # Latch SVG, PNG & multi-resolution ICO brand assets
└── scripts/              # Windows release packaging & smoke-test script
```

Run the full Rust workspace test suite:

```bash
cargo build -p latch-desktop
cargo test --workspace
```

---

## License

Distributed under the **MIT License** — see `LICENSE` for details.