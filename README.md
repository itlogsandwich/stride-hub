<p align="center"><img src="https://raw.githubusercontent.com/itlogsandwich/stride-hub/main/src-tauri/icons/128x128@2x.png" width="96" alt="Stride logo: a winding path leading to a warm light"></p>

# Stride

[![CI](https://github.com/itlogsandwich/stride-hub/actions/workflows/ci.yml/badge.svg)](https://github.com/itlogsandwich/stride-hub/actions/workflows/ci.yml)

**Tired of Windows, but can't switch to Linux or macOS?** Stride is a cozy, keyboard-first app launcher for Windows, inspired by [Walker](https://github.com/abenz1267/walker).

Press <kbd>Win</kbd>+<kbd>Space</kbd>, type a few letters, hit <kbd>Enter</kbd>. Stride sits next to Windows instead of replacing anything: the Start menu, Windows Search and every other <kbd>Win</kbd> shortcut keep working as usual.

<p align="center"><img src="https://raw.githubusercontent.com/itlogsandwich/stride-hub/main/docs/screenshots/search.png" width="600" alt="Stride's frosted-glass panel searching for 'win', listing Windows apps with their icons and Alt+1 to Alt+8 quick-pick hints"></p>

## Features

- **Opens instantly on <kbd>Win</kbd>+<kbd>Space</kbd>** (or any hotkey you choose).
- **Finds every installed app**: regular programs and Microsoft Store apps, the same list as the Start menu, with their icons and who makes them.
- **Does quick maths and conversions**: type `128*3.5`, `sqrt(2)` or `10 km in mi` and the answer is on top; Enter copies it.
- **Finds your files**: `/budget` searches your folders by name, without the Windows Search index; light, and gone from memory when you're not using it.
- **Switches windows**: `w ` lists your open windows, the one you came from first.
- **Runs commands** like Win+R: `> code .`, `> ms-settings:display`; <kbd>Ctrl</kbd>+<kbd>Enter</kbd> runs one in a terminal that stays open.
- **Searches the web**: anything that isn't an app is one Enter away from your browser, and `yt cats` searches one site.
- **Fuzzy search that learns**: apps you open often rise to the top, but a good match always beats a habit.
- **Vim-style keys**: type to search, then `jk` to switch to normal mode and move with `j`/`k`.
- **Frosted-glass panel** in a calm dark theme, with quiet hints that stay out of the way.
- **One settings file** for the hotkey, every key, colours, fonts and sizes. A typo never breaks it.
- **Stays out of your way**: skips full-screen games and videos, lives in the tray, starts at login.
- **Keeps itself current**: signed updates, installed only when you click.

## Install

1. Download `Stride_x.y.z_x64-setup.exe` from the [releases page](https://github.com/itlogsandwich/stride-hub/releases).
2. Run it. It installs for your user only and needs no admin rights.
3. Press <kbd>Win</kbd>+<kbd>Space</kbd>.

From 0.3.0 on, Stride updates itself from the tray. Coming from 0.2.0 or older, install 0.3.0 once by hand and pick **Do not uninstall** when asked.

The installer isn't code-signed yet, so Windows SmartScreen may warn about a downloaded copy. Click **More info**, then **Run anyway**.

Or build it with Cargo (needs [Rust](https://rustup.rs) with the MSVC toolchain):

```sh
cargo install stride-hub
stride
```

This installs `stride.exe` into `~/.cargo/bin`. Turn on **Start at login** from its tray menu. A Cargo copy doesn't update itself: run `cargo install stride-hub` again for a new version.

Requires **Windows 11 22H2 or later**.

## More than apps

The start of what you type decides what Stride searches:

| Start with | Stride searches | Enter does |
|---|---|---|
| anything | your apps; also a calculator answer when you type maths, and a web search as the last row | opens the app (or copies the answer, or searches the web) |
| `=` | the calculator only | copies the answer |
| `w` and a space | your open windows, the one you came from first | switches to the window |
| `>` | a command to run, plus your recent commands | runs it, like Win+R |
| `/` | your files and folders, by name | opens it; <kbd>Ctrl</kbd>+<kbd>Enter</kbd> opens its folder |
| a shortcut and a space, like `yt cats` | one site: `yt` YouTube, `gh` GitHub, `wiki` Wikipedia, `maps` Google Maps, or your own | searches that site |

**Calculator:**
- `+ - * / % ^`, parentheses and decimals.
- The functions `sqrt abs round floor ceil sin cos tan log ln` (trigonometry in radians, `log` is base 10).
- The constants `pi` and `e`.
- Results are tidy: `0.1+0.2` is `0.3`, and `sin(pi)` is `0`.
- App names like `7-Zip` or `2048` never turn into sums.

**Unit conversion:** type `10 km in mi`, `72 f to c` or `1.5 gb in mb` (`in` or `to`), and the answer is on top; Enter copies the number.
- Length (mm cm m km in ft yd mi), weight (g kg oz lb), temperature (c f k), volume (ml l floz cup gal, US), data (b kb mb gb tb, 1024-based like Explorer), time (s min h day week) and speed (kmh mph ms, where `ms` is metres per second).

**Files:** `/budget` finds files and folders by name, without the Windows Search index (it can stay off).
- Searched: your Desktop, Documents, Downloads, Pictures, Music and Videos (both the OneDrive ones and the old local ones in your user folder), plus any folders or drives in `[files] folders`. Network folders aren't searched.
- Stride lists names the first time you search, in about a second, keeps that list in memory (a few megabytes for most people, about 15 MB at the very most: it stops at 100,000 files), and drops it 30 minutes after your last file search. Nothing runs in the background and nothing is written to disk.
- OneDrive files that are online only are found by name but never downloaded.
- Add a folder with `/` or `\` to match the path too: `/docs/personal/resume`.

**Windows:** `w`, Space, then Enter takes you back to the window you were just in, like Alt+Tab. Minimized windows are restored, and windows running as administrator can be switched to as well.

**Commands:**
- They run the way Win+R runs them: programs, folders, URLs, `ms-settings:` links, and `%VARIABLES%`.
- Stride never runs anything as administrator; a program that needs it gets Windows' own prompt. While that prompt is up the panel closes, so if you cancel it, nothing seems to happen.
- **To read a command's output,** press <kbd>Ctrl</kbd>+<kbd>Enter</kbd> instead of Enter (or `o` in normal mode). It runs in a terminal that stays open, in your default terminal app. Choose `cmd`, `powershell` or `pwsh` with `[run] shell`.
- Stride remembers your last 50 successful commands.

## Keys

Stride opens ready for typing (**INSERT** mode).

| Insert mode | |
|---|---|
| type | filter the list |
| <kbd>↑</kbd> <kbd>↓</kbd> | move |
| <kbd>Enter</kbd> | open the selected app |
| <kbd>Alt</kbd>+<kbd>1</kbd>–<kbd>9</kbd> | open the app in that row |
| <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | second action: run a command in a terminal, or open a file's folder |
| `jk` (quickly) | switch to normal mode |
| <kbd>Esc</kbd> | close |

| Normal mode | |
|---|---|
| `j` / `k` (or <kbd>↓</kbd> / <kbd>↑</kbd>) | move |
| `gg` / `G` | first / last row |
| `l`, <kbd>→</kbd> or <kbd>Enter</kbd> | open the selected app |
| `1`–`9` | open the app in that row |
| `o` or <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | second action: run a command in a terminal, or open a file's folder |
| `i` | back to typing, keeping your search |
| `?` | show every key |
| `,` | open the settings file |
| <kbd>Esc</kbd> | close |

Clicking outside the panel, or pressing the hotkey again, also closes it.

<p align="center">
  <img src="https://raw.githubusercontent.com/itlogsandwich/stride-hub/main/docs/screenshots/normal-mode.png" width="420" alt="Normal mode: the green NORMAL badge, number hints on each row, and 'l open' on the selected row">
  <img src="https://raw.githubusercontent.com/itlogsandwich/stride-hub/main/docs/screenshots/keys.png" width="420" alt="The key list shown by pressing ?, with insert-mode and normal-mode keys side by side">
</p>

## Settings

Everything lives in `%APPDATA%\stride\config.toml`. To open it, type `stride` in the panel and pick **Stride settings**, press `,` in normal mode, or use **Edit config** in the tray menu. The file is created on first run, with a comment on every setting. Changes apply the next time you open Stride, with no restart.

```toml
hotkey = "win+space"            # e.g. "alt+space", "ctrl+shift+k"
start_mode = "insert"           # or "normal"

[keys]
normal_sequence = "jk"          # letters that switch to normal mode
sequence_timeout_ms = 300

[keys.normal]
down = ["j", "Down"]            # remap anything

[search]
web = "https://www.google.com/search?q={}"   # any engine; {} is your search; "" turns it off

[search.shortcuts]              # "yt cats" searches YouTube; add your own, "" removes one
yt = "https://www.youtube.com/results?search_query={}"
ddg = "https://duckduckgo.com/?q={}"

[files]
folders = ['D:\Projects']       # searched with / on top of your usual folders
skip = ["node_modules", ".git", "target"]

[run]
shell = "cmd"                   # Ctrl+Enter terminal: "cmd", "powershell" or "pwsh"

[updates]
check = true                    # look for a new Stride once a day

[theme]
width = 580
blur = true                     # frosted glass
opacity = 0.80
background = "#1c1c24"
font = "Segoe UI Variable Text"
```

If you make a mistake, Stride uses the default for that part and shows a one-line error naming it.

## Custom styles

For anything `config.toml` doesn't cover, such as row height, icon size, spacing or fonts, create `%APPDATA%\stride\style.css`. Stride applies it on top of its own styles every time the panel opens. Delete the file to get the default look back.

```css
/* A warmer highlight and roomier rows */
:root { --selected: #e9a54b33; }
.row  { padding: 12px 14px; }
.icon { width: 36px; height: 36px; }
```

The colours and sizes from `config.toml` are CSS variables you can override too: `--radius`, `--opacity`, `--bg`, `--text`, `--muted`, `--selected`, `--insert-accent`, `--normal-accent`, `--font`, `--mono-font` and `--query-size`. Set the panel width in `config.toml`, because the window is sized from it. For safety, `style.css` can use images and fonts embedded as `data:` URLs, but not ones loaded from the internet. To see every class Stride uses, read [`src-tauri/ui/style.css`](src-tauri/ui/style.css).

## Good to know

- **Admin windows:** Windows doesn't let normal apps see keys typed into windows running as administrator, so the hotkey does nothing while one of those has focus. Once Stride is open, you can still switch *to* an admin window with `w`.
- **Command history** is kept in `%APPDATA%\stride\history.json`. To edit it, quit Stride first (tray → Quit), since Stride rewrites the file as you use it.
- **Keyboard layouts:** <kbd>Win</kbd>+<kbd>Space</kbd> normally switches keyboard layouts. Stride takes it over; <kbd>Ctrl</kbd>+<kbd>Shift</kbd> still switches layouts, or choose another hotkey.
- **Full screen:** while the window you're using is full screen (a game, video or presentation), the hotkey is left alone. A full-screen app on another monitor doesn't block it.
- **Updates:** the installed Stride checks GitHub once a day. When a new version is out, the tray shows **Update to x.y.z** and the panel shows a quiet line; nothing installs until you click it. Updates are signed, and Stride refuses one that isn't. **Check for updates** in the tray checks right away; `[updates] check = false` stops the daily check.
- **Upgrading by hand:** when the installer asks, pick **Do not uninstall**. Stride also turns start-at-login back on by itself if a reinstall removed it. If you turned it off, in the tray or in Windows' Startup apps, it stays off.
- **Uninstalling** keeps your settings in `%APPDATA%\stride`; delete that folder for a clean slate.

## Build from source

You need [Rust](https://rustup.rs) (stable, MSVC) and the Tauri CLI:

```sh
cargo install tauri-cli --version "^2" --locked
cargo tauri build --no-sign  # installer in src-tauri/target/release/bundle/nsis/
```

Plain `cargo tauri build` also signs the update files, which needs Stride's update key (`TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`); `--no-sign` skips that. `cargo build`, `cargo test` and `cargo install` never need it.

Run the tests:

```sh
cargo test --manifest-path src-tauri/Cargo.toml
node --test src-tauri/ui/*.test.js
```

The window is plain HTML/CSS/JS in `src-tauri/ui/`. Everything that talks to Windows is Rust in `src-tauri/src/`:

| File | Job |
|---|---|
| `hotkey.rs` | the global hotkey |
| `apps.rs` | finding apps, icons, launching |
| `search.rs` | ranking |
| `config.rs` | settings |
| `window.rs`, `tray.rs` | the window and the tray |
| `update.rs` | update checks and installs |

The hotkey runs in a small helper copy of the program, because Windows stops delivering key events to an app while its own web-view window has focus ([tauri-apps/wry#1761](https://github.com/tauri-apps/wry/issues/1761)).

## Credits

Inspired by [Walker](https://github.com/abenz1267/walker) for Linux, and by macOS Spotlight. Stride is an independent project, not affiliated with either. Built with [Tauri](https://tauri.app).

## License

[MIT](LICENSE)
