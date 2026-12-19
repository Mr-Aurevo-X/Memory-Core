# Memory Core

![Memory Core: the brain is your code, the spine and ribs are the AI's memory](docs/media/memory-core-demo.gif)

A live, local map of what your AI coding assistant remembers. Memory Core is an improved version of
[ai-brain-visualizer](https://github.com/Mr-Aurevo-X/ai-brain-visualizer) (same author): it keeps the
holographic brain and adds the **memory map**.

- **The brain is your code**: the folders you choose become a tree of files inside the brain; files that
  change light up, and with the optional [Neural Core brain link](#optional-neural-core-brain-link) every
  file the AI reads or writes does too.
- **The spine and ribs are the memory**: one vertebra per project, one bead per memory file. Beads flash when
  a memory is recalled, written or changed.
- **Dive in**: click a vertebra to open that project's memory galaxy; every memory has a card (type, links,
  recalls, sessions).
- **Health**: broken links, orphans, likely duplicates, vanished paths, memories never recalled. Memory Core
  only reports; it never edits your memories.
- **Two windows**: a small always-on-top corner view (compact) and a full inspection view.

Full video (MP4, about 1 minute): [docs/media/memory-core-demo.mp4](docs/media/memory-core-demo.mp4)

It reads the memory layout of [Claude Code](https://docs.claude.com/en/docs/claude-code/overview)
(`~/.claude/projects/*/memory/*.md` and `CLAUDE.md` files). Everything stays on your machine.

> Prefer to let an AI do the setup? [AI-SETUP.md](AI-SETUP.md) has copy-paste prompts for every step below.

## Requirements

- Windows 10 or 11 (64-bit), or Linux (see [Linux](#linux)). There is no macOS build.
- [Claude Code](https://docs.claude.com/en/docs/claude-code/overview), whose memory Memory Core shows.
- Microsoft Edge WebView2 Runtime (already installed on Windows 11 and on up-to-date Windows 10).
- To build: [Rust](https://rustup.rs/) (stable, MSVC toolchain), the Tauri CLI v2
  (`cargo install tauri-cli --version "^2" --locked`) and the
  [Tauri prerequisites for Windows](https://v2.tauri.app/start/prerequisites/) (Microsoft C++ Build Tools).
- Node.js 22 or later only to run the JavaScript tests.

## Build and install

```powershell
git clone https://github.com/Mr-Aurevo-X/Memory-Core.git
cd Memory-Core
cargo build --release -p memcore-hook
cargo tauri build
```

`memcore-hook` must be built first: it is the small hook relay that the installer bundles.
The result:

- `target\release\memory-core.exe`: the app, runnable without installing;
- `target\release\bundle\nsis\Memory Core_<version>_x64-setup.exe`: the installer (per user, by default
  in `%LOCALAPPDATA%\Memory Core\`). It is not code-signed, so Windows SmartScreen may ask for confirmation.

For development: `cargo tauri dev`.

## Linux

Memory Core builds and runs on Linux (tested on Arch/CachyOS, Wayland). Everything above applies, with these
differences:

- **Dependencies.** WebKitGTK 4.1 and GTK 3; `libayatana-appindicator` for the tray icon (without it Memory
  Core runs without an icon: use **Ctrl+Alt+M** or the browser mode).

  ```bash
  # Arch / CachyOS / Manjaro
  sudo pacman -S --needed webkit2gtk-4.1 gtk3 libayatana-appindicator base-devel
  # Debian / Ubuntu
  sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev build-essential
  # Fedora
  sudo dnf install webkit2gtk4.1-devel gtk3-devel libayatana-appindicator-gtk3-devel librsvg2-devel
  ```

- **Build.** The same commands; `cargo tauri build` makes `.deb`, `.rpm` and `.AppImage` packages in
  `target/release/bundle/`. The app alone is `target/release/memory-core`, with `target/release/memcore-hook`
  next to it.

  ```bash
  cargo build --release -p memcore-hook
  cargo build --release -p memory-core      # or: cargo tauri build, for the packages
  ./target/release/memory-core              # app
  ./target/release/memory-core --browser    # browser mode
  ```

- **Data folder.** `$XDG_DATA_HOME/MemoryCore/`, by default `~/.local/share/MemoryCore/` (in place of
  `%LOCALAPPDATA%\MemoryCore\`).
- **Hooks.** Install them from a stable location (a `.deb`/`.rpm` install, or the build folder). An AppImage is
  mounted at a new path on every launch, so its hooks show as **Repair hooks** each time.
- **Code folders.** Any absolute folder except `/`; `//server/share` paths are refused. The `roots` command
  prints its result and exit code normally in any terminal.
- **Launch at startup** adds a `.desktop` entry in `~/.config/autostart/`.
- **Wayland.** The global shortcut and the always-on-top corner view depend on the compositor; if the shortcut
  is refused, the log says so and the tray icon still works.

## Choose how to run it

| | **App** | **Browser** |
|---|---|---|
| Start | The Start menu entry, or `memory-core.exe` | `memory-core.exe --browser` |
| Where | Its own window, plus a corner view and a tray icon | Your default browser at `http://127.0.0.1:3636` |
| Data | Live | Live, the same data |

The installed program is `%LOCALAPPDATA%\Memory Core\memory-core.exe` (a build from source:
`target\release\memory-core.exe`). Below, `memory-core` stands for that path.

**App.** Start Memory Core normally. The notification-area (tray) icon switches between the compact corner
view and the full view, shows or hides the window, toggles click-through on the corner view and launch at
startup, and quits. **Ctrl+Alt+M** switches between compact and full.

**Browser.** `memory-core --browser` starts Memory Core without a window and opens
`http://127.0.0.1:3636` in your default browser, with the same live data. Options:

- `--port N`: another port (1-65535), for example `memory-core --browser --port 3737`;
- `--no-open`: serve the page without opening the browser.

The tray item **Open in browser** does the same from a running app. Only one Memory Core runs at a time:
`memory-core --browser` while the app is already running asks that app to serve the page instead of starting
a second copy. Close the tab whenever you like; quit Memory Core from the tray icon. The page is served on
`127.0.0.1` only, and requests that come from other websites are refused.

## Install the hooks

Memory Core watches the memory files on its own. The hooks add what only Claude Code knows: which `CLAUDE.md`
and memory files are loaded into a session (recalls), and when sessions start and end.

Install them from the app, with the hooks button in the top bar of the full view or the tray menu
**Install / Repair / Remove hooks…**. The button's label follows the state of the hooks:

- **Install hooks**: no Memory Core entry in `~/.claude/settings.json` yet;
- **Repair hooks**: Memory Core entries exist but are stale (app moved or reinstalled elsewhere, an entry
  missing, relay not found);
- **Remove hooks**: the entries are in place and up to date.

Installing:

1. backs up `~/.claude/settings.json` to `%LOCALAPPDATA%\MemoryCore\backups\`;
2. adds only Memory Core's entries, for the `InstructionsLoaded`, `SessionStart` and `SessionEnd` events.
   Each one runs `memcore-hook.exe`, which forwards the event to `127.0.0.1:3535`, prints nothing and always
   exits 0, so Claude Code is never slowed down or blocked;
3. leaves your other hooks alone;
4. refuses, and changes nothing, if `settings.json` is not valid JSON.

**Repair hooks** rewrites the path of Memory Core's entries in place, after the same backup.
**Remove hooks** removes only Memory Core's entries, after another backup. You can always restore a copy from the `backups\` folder.

## Code folders

The brain is drawn from the folders you choose. With none, the memory map works and the brain stays empty.

- **Settings**: full view, side panel, **Settings** tab, **Code folders**. Paste a path and press **Add**;
  each folder has a **Remove** button.
- **Command line** (`memory-core` stands for the full path of `memory-core.exe`, which the installer does not
  add to `PATH`):

  ```powershell
  memory-core roots list
  memory-core roots add "C:\Projects\my-app"
  memory-core roots remove "C:\Projects\my-app"
  ```

  The list is saved in `%LOCALAPPDATA%\MemoryCore\settings.json`, and a running app reloads it at once.
- **With an AI**: see prompts 4 and 5 in [AI-SETUP.md](AI-SETUP.md).

Rules: a new code folder must be an absolute path to an existing folder on a local drive. A path that does
not exist or is not a folder, a network share (`\\server\share`) or mapped network drive, a drive root (such
as `E:\`), a folder inside one already listed, and a duplicate are refused with a message: shown under the
list in Settings; `roots add` prints it, exits with code 1 and saves nothing. A folder already in the list
that is later deleted or moved stays listed and is skipped by the scan until you remove it.

Known limitation: `memory-core.exe` is a Windows (GUI) program. From `cmd.exe` the `roots` output appears,
but `cmd` does not wait for it and `%ERRORLEVEL%` is not reliable. In PowerShell, wait for it:

```powershell
$mc = "$env:LOCALAPPDATA\Memory Core\memory-core.exe"   # installed app; or target\release\memory-core.exe
Start-Process $mc -ArgumentList 'roots','add','"C:\Projects\my-app"' -Wait -NoNewWindow
& $mc roots list
```

`roots list` is the reliable way to check the result. Exit codes: 0 done, 1 refused, 2 usage error.

## Mascot

A small mascot can sit at the base of the brain, and it hops on activity. There is none by default.
Choose it in **Settings**, **Mascot**:

- **None**;
- **robot**: the built-in pixel robot;
- **Custom file…**: paste the path to your own file and press **Apply**.

A custom file is a PNG, GIF, SVG or WEBP image (your logo, a character) or a pixel sprite in JSON,
**2 MB at most**. If the file is missing, too big or of another type, Settings shows the error and the map
keeps working without a mascot.

### Pixel sprite format

```json
{
  "frames": {
    "idle":  ["....A....", "....D....", ".BBBBBBB.", ".BEBBBEB.", ".BBBBBBB.", ".BBAAABB.", "..BBBBB..", "..D...D.."],
    "blink": ["....A....", "....D....", ".BBBBBBB.", ".BBBBBBB.", ".BBBBBBB.", ".BBAAABB.", "..BBBBB..", "..D...D.."],
    "hop":   ["....A....", "....D....", ".BBBBBBB.", ".BEBBBEB.", ".BBBBBBB.", ".BBAAABB.", "..BBBBB..", ".D.....D."]
  },
  "palette": { "B": "#5fd4ff", "E": "#e8fbff", "A": "#2a7fff", "D": "#2f8fc4" }
}
```

This is the built-in robot (`ui/mascots/robot.json`).

- Each frame is a list of rows; each row is a string, one character per pixel.
- `.` is a transparent pixel; any other character is a color from `palette`.
- `palette` maps single characters to `#rrggbb` colors.
- `idle` is required; `blink` (shown briefly every few seconds) and `hop` (shown while it hops) are optional.
- Every row of every frame has the same width, and every frame the same height.
- Optional `"scale"`: a positive number that makes the sprite larger or smaller (default 1).

To add your own character to the list for everyone who builds the app, drop the JSON file in `ui/mascots/`:
its file name becomes its name in Settings.

## Optional: Neural Core brain link

If a Neural Core brain (from [ai-brain-visualizer](https://github.com/Mr-Aurevo-X/ai-brain-visualizer)) is
running on `127.0.0.1:3333`, Memory Core connects to it on its own and gets every tool call live: the files
the AI reads and writes light up in the code tree, the action stream fills, and the brain's project scan is
reused. The top bar shows **brain online** when it is connected. Without it, Memory Core still works from the
memory files and the hooks, and scans your code folders itself.

## Privacy

100 % local. No account, no telemetry, no update check, no connection outside your machine.

Network, loopback only (`127.0.0.1`):

| Port | What | When |
|---|---|---|
| 3535 | Hook receiver: events from `memcore-hook.exe`, and settings reload from the CLI | Always, while Memory Core runs |
| 3636 | Browser mode (`--port` changes it) | Only in browser mode |
| 3333 | Client of a Neural Core brain | Only if one is running |

Files **read**:

- `~/.claude/projects/**`: memory files, and from session transcripts only paths, timestamps, session and
  tool ids and session titles, never message content;
- `CLAUDE.md` files loaded by Claude Code;
- your code folders: file names, sizes and line counts;
- the mascot file you choose.

Files **written**:

- `%LOCALAPPDATA%\MemoryCore\` (Linux: `~/.local/share/MemoryCore/`): `settings.json`, `events.jsonl` (event log), `backups\`, `backfill.done`;
- `~/.claude/settings.json`: only when you install, repair or remove the hooks, always after a backup.

Your memories, your code and `CLAUDE.md` files are never modified.

## Uninstall

1. Remove the hooks: **Remove hooks** button (or **Repair hooks** first if that is what it shows), or the tray
   menu (a backup is made first).
2. Untick **Launch at startup** in the tray menu, so no startup entry points to a removed program.
3. Uninstall Memory Core from Windows Settings, Apps (Linux: remove the package, or delete the build folder).
4. Optional: delete `%LOCALAPPDATA%\MemoryCore\` (Linux: `~/.local/share/MemoryCore/`): settings, event log,
   backups.

## Development

```powershell
cargo test --workspace
node --test tests/js/*.test.mjs
cargo tauri dev
```

Layout: `crates/memcore-core` (pure logic), `crates/memcore-hook` (hook relay), `src-tauri` (the app),
`ui/` (vanilla JavaScript and three.js, the only bundled folder), `tests/js/` (JavaScript tests).

Roadmap: connectors for other coding assistants (GPT/Codex, Cursor).

## License

[GPL-3.0-or-later](LICENSE). Copyright (C) 2026 Mr-Aurevo-X. Third-party components:
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Security reports: [SECURITY.md](SECURITY.md).
