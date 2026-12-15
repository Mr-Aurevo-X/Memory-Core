# Set up Memory Core with an AI assistant

Paste one of these prompts into your coding assistant (Claude Code or any other that can run commands on
your Windows PC). Each prompt stands on its own: it names the repository, says what to do, and says what the
assistant must not do. Replace the example paths in `<angle brackets>` with your own.

Repository: <https://github.com/Mr-Aurevo-X/Memory-Core>

## 1. Install and build from GitHub

```text
Install Memory Core from https://github.com/Mr-Aurevo-X/Memory-Core on this Windows PC.
1. Check the requirements from the README: Windows 10/11, Rust stable (MSVC), the Tauri CLI v2
   (cargo install tauri-cli --version "^2" --locked), the Microsoft C++ Build Tools and the WebView2 Runtime.
   Tell me what is missing and ask before installing anything.
2. Clone the repository into <C:\Projects\Memory-Core> (ask me if that folder already exists).
3. In the clone run: cargo build --release -p memcore-hook, then cargo tauri build.
4. Tell me the path of the installer in target\release\bundle\nsis\ and of target\release\memory-core.exe,
   and offer to run the installer. Do not install the hooks: that is a separate step I will ask for.
Rules: change nothing outside the clone and %LOCALAPPDATA%\MemoryCore. Do not edit ~/.claude/settings.json.
Do not push, fork or open anything on GitHub.
```

## 2. Run it as an app

```text
Start Memory Core (https://github.com/Mr-Aurevo-X/Memory-Core) as a desktop app.
Use the installed program %LOCALAPPDATA%\Memory Core\memory-core.exe if it exists, otherwise
target\release\memory-core.exe in my clone <C:\Projects\Memory-Core> (build it first as the README says if
neither exists). Start it without arguments and without waiting for it to exit. Then tell me: the tray icon
switches between the corner view and the full view, and Ctrl+Alt+M does the same.
If I ask for it, install the hooks from the app (the "Install hooks" button in the top bar of the full view,
or the tray menu "Install / Repair / Remove hooks…"; the button reads "Repair hooks" when old entries are
stale and "Remove hooks" when they are up to date): first copy ~/.claude/settings.json to a dated backup next to it, then let the app make the change.
Rules: change nothing outside the clone and %LOCALAPPDATA%\MemoryCore, except the hook install above.
Never edit ~/.claude/settings.json by hand.
```

## 3. Run it in the browser

```text
Start Memory Core (https://github.com/Mr-Aurevo-X/Memory-Core) in browser mode.
Use %LOCALAPPDATA%\Memory Core\memory-core.exe if it exists, otherwise target\release\memory-core.exe in my
clone <C:\Projects\Memory-Core>. Run it with --browser (add --port <N> only if port 3636 is taken) and do
not wait for it to exit. It opens http://127.0.0.1:3636 in my default browser with live data; if the app was
already running, the running app serves the page. Check that the page answers, give me the address, and
remind me that Memory Core keeps running in the tray after I close the tab.
Rules: do not bind or expose anything beyond 127.0.0.1. Change nothing outside the clone and
%LOCALAPPDATA%\MemoryCore. Do not edit ~/.claude/settings.json.
```

## 4. Add a code folder

```text
Add <C:\Projects\my-app> as a code folder of Memory Core (https://github.com/Mr-Aurevo-X/Memory-Core), so its
files grow the brain.
Use %LOCALAPPDATA%\Memory Core\memory-core.exe, or target\release\memory-core.exe in my clone. It is a
Windows GUI program, so run it from PowerShell and wait for it:
  Start-Process <exe> -ArgumentList 'roots','add','"<C:\Projects\my-app>"' -Wait -NoNewWindow
Then run "<exe> roots list" and show me the list. A path that does not exist or is not a folder, a network
share or mapped network drive, a drive root (like E:\), a folder inside one already listed, or a duplicate
is refused (exit code 1, nothing saved): if so, tell me the message and suggest a better folder.
A running app reloads the list by itself.
Rules: do not edit settings.json by hand, do not touch the code folder itself. Change nothing outside
%LOCALAPPDATA%\MemoryCore. Do not edit ~/.claude/settings.json.
```

## 5. Remove a code folder

```text
Remove <C:\Projects\my-app> from the code folders of Memory Core
(https://github.com/Mr-Aurevo-X/Memory-Core).
Use %LOCALAPPDATA%\Memory Core\memory-core.exe, or target\release\memory-core.exe in my clone. First run
"<exe> roots list" and use the path exactly as listed. Then, from PowerShell:
  Start-Process <exe> -ArgumentList 'roots','remove','"<path as listed>"' -Wait -NoNewWindow
Run "<exe> roots list" again and show me the result.
Rules: this only removes the folder from Memory Core's list; never delete or modify the folder itself.
Change nothing outside %LOCALAPPDATA%\MemoryCore. Do not edit ~/.claude/settings.json.
```

## 6. Set a mascot from an image

```text
Set <C:\Pictures\logo.png> as the mascot of Memory Core (https://github.com/Mr-Aurevo-X/Memory-Core).
1. Check the file: PNG, GIF, SVG or WEBP, 2 MB at most. If it is bigger, offer to make a smaller copy in a folder I
   choose, by default %LOCALAPPDATA%\MemoryCore\mascot\ (create that folder first: the app does not make it).
   Never overwrite the original.
2. Tell me to open the full view, side panel, Settings tab, Mascot, choose "Custom file…", paste the full
   path of the file and press Apply. If Settings shows an error, read it to me and fix the cause.
Rules: do not edit settings.json by hand. Change nothing outside %LOCALAPPDATA%\MemoryCore. Do not edit
~/.claude/settings.json.
```

## 7. Make a pixel-art mascot

```text
Make a pixel-art mascot for Memory Core (https://github.com/Mr-Aurevo-X/Memory-Core): <a small green cat>.
Write it as JSON in %LOCALAPPDATA%\MemoryCore\mascot\<name>.json (create the mascot folder first: the app
does not make it), in the format of the README section
"Pixel sprite format" (the built-in example is ui/mascots/robot.json in the repository):
- "frames": "idle" (required), "blink" and "hop" (optional); each frame is a list of strings, one character
  per pixel, all rows the same width and all frames the same height; "." is transparent.
- "palette": each other character maps to a "#rrggbb" color.
- optional "scale": a positive number (default 1).
Keep it small (about 8 to 16 pixels wide), make "blink" the idle frame with the eyes closed and "hop" a
slightly different pose. Check the file parses as JSON and follows these rules, show me a text preview, then
tell me to choose Settings, Mascot, "Custom file…", paste the path and press Apply.
Rules: create only that folder and that file. Change nothing outside %LOCALAPPDATA%\MemoryCore. Do not edit
~/.claude/settings.json.
```

## 8. Update to the latest version

```text
Update my Memory Core clone <C:\Projects\Memory-Core> to the latest version from
https://github.com/Mr-Aurevo-X/Memory-Core.
1. Run git status. If I have local changes, stop and ask me what to do with them.
2. git pull --ff-only. If it cannot fast-forward, stop and tell me why.
3. Quit Memory Core if it runs (tray icon, Quit), then rebuild: cargo build --release -p memcore-hook, then
   cargo tauri build. Offer to run the new installer from target\release\bundle\nsis\.
4. If the app then shows "Repair hooks", tell me; before I repair, copy ~/.claude/settings.json to a dated
   backup next to it.
Rules: change nothing outside the clone and %LOCALAPPDATA%\MemoryCore. Never reset, stash or delete my local
changes. Do not push. Do not edit ~/.claude/settings.json by hand.
```

## 9. Uninstall cleanly

```text
Uninstall Memory Core (https://github.com/Mr-Aurevo-X/Memory-Core) cleanly, following the README section
"Uninstall", and ask me before each step:
1. Copy ~/.claude/settings.json to a dated backup next to it, then have me remove the hooks with the app
   (the "Remove hooks" button in the top bar of the full view, or the tray menu "Install / Repair / Remove
   hooks…"; if the button reads "Repair hooks", the entries are stale: repair, then remove). Check afterwards that no entry with
   "memcore-hook" is left in ~/.claude/settings.json and that the rest of the file is unchanged.
2. Have me untick "Launch at startup" in the tray menu, then quit the app.
3. Have me uninstall Memory Core from Windows Settings, Apps.
4. Ask whether to delete %LOCALAPPDATA%\MemoryCore (settings, event log, hook backups) and my clone
   <C:\Projects\Memory-Core>. Delete only what I confirm.
Rules: never touch ~/.claude/projects, memory files or CLAUDE.md files. Change nothing outside the clone,
%LOCALAPPDATA%\MemoryCore and the hook entries named "memcore-hook".
```
