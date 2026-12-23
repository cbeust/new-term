# NewTerm

A modern, keyboard-first terminal emulator written in Rust, powered by [`libghostty-vt`](https://crates.io/crates/libghostty-vt), [`portable-pty`](https://crates.io/crates/portable-pty), [`vizia`](https://crates.io/crates/vizia), and [`ratatui`](https://crates.io/crates/ratatui).

`NewTerm` separates command entry from terminal output with a sticky bottom input bar, organizes output into visually distinct command blocks, supports multiple shells (e.g. bash and PowerShell) with per-tab icons and themes, and overlays Ratatui-rendered text-mode popups for smart Tab completion, interactive command history, and multi-shell tab selection.

---

## Install

```bash
cargo install NewTerm
```

This installs the standalone `NewTerm` executable into `~/.cargo/bin`.

---

## Features

### Sticky Input Bar, Command Blocks & Current Directory Divider

- **Sticky bottom input bar**: Type and edit commands in a dedicated UTF-8 single-line editor with readline-style shortcuts (`Ctrl+A`, `Ctrl+E`, `Ctrl+U`, `Ctrl+K`, `Ctrl+W`), clipboard paste (`Ctrl+V`), and `↑`/`↓` command history with draft preservation.
- **Horizontal divider with live current directory**: A divider row between the output area and the input bar displays the shell's current working directory flush-right (tracked live via OSC 7 with `~` home-directory shortening).
- **Alternating command blocks with centered headers**: Each executed command starts a new block with a horizontal rule, a centered command label, and subtly alternating background shades across scrollback so command boundaries are immediately scannable.
- **Streaming output**: PTY output streams progressively with frame-budgeted draining and coalesced UI wakeups so fast or long-running commands stay responsive.

![Command blocks, horizontal divider with current directory, and sticky input bar](docs/screenshots/overview-blocks.png)

---

### Error Output Highlighting

`NewTerm` captures each command's exit status via `OSC 133;D;<exit_code>` shell integration:

- Whenever a command exits with a **non-zero exit code**, both its centered command header and all of its output text are rendered in red (`#F38BA8`), making failures immediately stand out in scrollback.
- Subsequent commands that succeed (`exit code 0`) return to normal colors while earlier failed blocks remain highlighted in red.

![Failed command header and output rendered in red](docs/screenshots/error-output.png)

---

### Smart Tab Completion (`Tab`)

Press **`Tab`** in the input bar to complete commands (`PATH` executables and shell builtins) or filesystem paths relative to the active tab's current working directory:

- **Unique match**: Completes immediately into the input bar.
- **Multiple matches**: Opens a Ratatui-rendered text-mode listbox anchored above the input bar with rounded Unicode borders, match count (`Completions (i/N)`), and directory indicators (`/`).
- **Navigation**:
  - `↑` / `↓` (or `Shift+Tab` / `Tab`) — move selection
  - `Enter` — insert the selected completion into the input bar (without submitting)
  - `Esc` (or any edit) — close the popup with no selection

![Smart Tab completion Ratatui listbox](docs/screenshots/tab-completion.png)

---

### Interactive Command History (`Ctrl+H`)

Press **`Ctrl+H`** to open a Ratatui-rendered history listbox of past commands run in the current tab (newest first):

- **Live scroll preview**: Selecting or moving between past commands with `↑` / `↓` immediately scrolls the terminal output area to show that command and its output.
- **Paste without running**: Pressing `Enter` pastes the selected command into the input bar so you can inspect or edit it before pressing `Enter` to execute.
- **Dismiss**: Pressing `Esc` (or `Ctrl+H` again) closes the history box without modifying the input bar.

![Interactive Ctrl-H command history listbox](docs/screenshots/history-popup.png)

---

### Terminal Search (`Ctrl+F`)

Press **`Ctrl+F`** from either the input bar or the terminal area to open a floating `Find:` search box at the top-right of the viewport:

- **Live scrollback search**: Performs case-insensitive search across the active tab's full scrollback and screen as you type (or paste with `Ctrl+V`), showing a live match counter (`11/11`, or red `0/0` when unmatched).
- **Match highlighting & navigation**: Highlights all visible matches in soft yellow and frames the active match in peach, automatically scrolling the viewport to keep the active match in view.
  - `Enter` / `↓` — jump to next match
  - `Shift+Enter` / `↑` — jump to previous match
  - `Esc` / `Ctrl+F` — close the search box and clear highlights

![Ctrl-F floating search box with highlighted matches](docs/screenshots/search-find.png)

---

### Running Command Indicator

`NewTerm` tracks shell execution state via OSC 133 (`133;C` / `133;D` / `133;A`) shell integration:

- While a command is running, the input bar shows an animated dot spinner with `"Running..."` (or a pulsing caret if you start typing the next command).
- The active tab in the tab bar displays a `•` running indicator next to its title.

![Running command spinner and tab indicator](docs/screenshots/running-spinner.png)

---

### Multiple Tabs (`Ctrl+T`)

- **Top tab bar with shell icons**: Displays all open tabs with a shell icon badge (`Bash`, `PowerShell`, `Cmd`, `Zsh`, `Fish`, or generic), each titled with its **custom name** or the **last component of its current directory** (e.g. `1: Backend`, `2: src`), along with a running indicator (`•`), click-to-switch, per-tab close buttons (`×`), and a `+` button to open a new tab.
- **Same-directory new tabs**: Pressing **`Ctrl+T`** (or clicking `+`) opens a new tab whose shell starts in the active tab's current working directory (prompting with the TUI shell chooser when multiple shells are configured).
- **Right-click to rename tabs**: Right-clicking any tab title opens a context menu with **Rename**, letting you edit the tab's name inline (`Enter` or clicking outside commits, `Esc` cancels, clearing the name resets back to the directory basename).
- **Session persistence**: Open tabs, their working directories, configured shell (`shell_id`), active tab, and any custom tab names are saved in `config.json` and restored automatically on startup.
- **Independent sessions**: Each tab maintains its own PTY, scrollback, command blocks, completion/history popup state, shell theme, and working directory. Closing the last tab exits the window.

![Multiple tabs with directory basename titles](docs/screenshots/multi-tab.png)

![Tab bar displaying shell icon badges for Bash, PowerShell, Zsh, and Fish](docs/screenshots/tab-shell-icons.png)

![Right-click context menu on a tab title to rename it](docs/screenshots/tab-rename-menu.png)

---

### Multiple Shells, TUI Shell Picker & PowerShell Theme

- **Configurable shells (`config.json`)**: Define available shells with `id`, `name`, and `path`, and choose the default with `default_shell` (bash is the default on Windows and PowerShell is included automatically when available):

```json
{
  "font_size": 15.0,
  "shells": [
    {
      "id": 1,
      "name": "bash",
      "path": "C:\\Program Files\\Git\\bin\\bash.exe"
    },
    {
      "id": 2,
      "name": "PowerShell",
      "path": "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"
    }
  ],
  "default_shell": 1
}
```

- **Centered TUI shell chooser**: When more than one shell with a valid path is configured, pressing **`Ctrl+T`** (or clicking `+`) opens a centered Ratatui listbox (`New Tab — Select Shell`) with the default shell pre-selected and marked `(default)`. Use `↑` / `↓` (or `Tab` / `Shift+Tab`) to move, `Enter` to open the new tab in the active tab's current directory, and `Esc` (or `Ctrl+T` again) to cancel. When only one shell is configured, new tabs open immediately with that shell.
- **Per-tab shell persistence**: Each tab records its `shell_id` in `config.json` so mixed sessions (e.g. 2 bash tabs + 1 PowerShell tab) restore with the exact same shells and icons after restarting.
- **PowerShell blue color style**: PowerShell tabs automatically use the classic Windows PowerShell blue background (`#012456`) with alternating blue command-block shading (`#072E66`), blue separator rules (`#3B5B8A`), and a matching `#012456` active tab icon badge.

![Centered Ratatui multi-shell TUI chooser popup](docs/screenshots/shell-picker.png)

![PowerShell tab using classic blue background with alternating command blocks](docs/screenshots/powershell-theme.png)

---

### Mouse Support & Resizable File Sidebar

Hovering over URLs or paths in terminal output underlines clickable items and switches the cursor to a pointer. Click targets are routed through an extensible handler pipeline (`ClickTarget` / `ClickHandler` / `ClickRouter`):

- **Clickable URLs**: Hovering over any `http://` or `https://` URL underlines it (trimming surrounding delimiters and unbalanced trailing punctuation while preserving balanced parentheses and IPv6 brackets). Clicking opens the URL in your default web browser.
- **Clickable directories**: Clicking any directory (including `..`, relative paths, `~/`, or directories in earlier command blocks) runs `cd` into that directory in the active tab.
- **Clickable text files with syntax highlighting**: Clicking any UTF-8 text file opens it in a right-hand sidebar with line numbers and `syntect` syntax highlighting (supporting 50+ languages by extension and shebang, showing the detected language and line count in the header). Scroll with the mouse wheel or keyboard (`↑`/`↓`, `PageUp`/`PageDown`, `Home`/`End`), and close with `×` or `Esc`.
- **Clickable image files**: Clicking a raster image (PNG, JPEG, GIF, WebP, BMP, ICO — detected via magic header bytes) displays it centered and aspect-ratio fitted in the right-hand sidebar with its pixel dimensions (`W×H`) in the header.
- **Resizable sidebar**: Drag the left edge of the sidebar (which highlights blue with a horizontal resize cursor) to resize it smoothly while preserving minimum widths for both the terminal and sidebar.

![Hovering over a clickable URL in terminal output](docs/screenshots/clickable-url.png)

![Clickable text file with syntax highlighting in the resizable right sidebar](docs/screenshots/sidebar-text.png)

![Clickable image file displayed in the resizable right sidebar](docs/screenshots/sidebar-image.png)

---

### Right-Click File Context Menu

Right-clicking any existing file path in terminal output (text, image, or binary, resolved relative to that command block's working directory) opens a floating context menu:

- **Open file**: Opens text and image files in the right-hand preview sidebar (or launches the OS default app for non-previewable binary files).
- **Open in default app**: Opens the file externally in the operating system's default associated application.
- **Reveal in File Manager**: Reveals and selects the file in the system file manager (Windows Explorer, macOS Finder, or Linux file manager).
- **Copy path**: Copies the clean native file path to the system clipboard.
- **Mouse & keyboard navigation**: Hover and click any item with the mouse, or navigate with `↑` / `↓`, confirm with `Enter`, and dismiss with `Esc` or by clicking outside.

![Right-click context menu on a file in terminal output](docs/screenshots/file-context-menu.png)

---

## Keyboard Shortcuts & Mouse Controls

### Mouse & Sidebar
| Control | Action |
| --- | --- |
| Click URL in output | Open `http://` / `https://` URL in the default web browser |
| Click directory in output | `cd` into that directory in the active tab |
| Click text file in output | Open syntax-highlighted preview in the right sidebar |
| Click image in output | Display image preview in the right sidebar |
| Right-click file in output | Open context menu (`Open file`, `Open in default app`, `Reveal in File Manager`, `Copy path`) |
| `↑` `↓` / `Enter` / `Esc` (menu open) | Navigate, activate, or dismiss the right-click file context menu |
| Drag sidebar left edge | Resize the right sidebar |
| `Mouse Wheel` / `↑` `↓` `PgUp` `PgDn` `Home` `End` | Scroll text file in focused sidebar |
| Click `×` or press `Esc` | Close the right sidebar |

### Font Size & Preferences
| Shortcut | Action |
| --- | --- |
| `Ctrl++` (`Ctrl+=` or `Ctrl+Numpad+`) | Increase font size (saved automatically) |
| `Ctrl+-` (`Ctrl+Numpad-`) | Decrease font size (saved automatically) |
| `Ctrl+0` (`Ctrl+Numpad0`) | Reset font size to default (`15.0`) |

Font size changes apply across the terminal output, input bar, and right sidebar and are persisted in `config.json` inside your platform config directory (`%APPDATA%\NewTerm\config.json` on Windows, `~/Library/Application Support/NewTerm/config.json` on macOS, `~/.config/NewTerm/config.json` on Linux).

### Tabs
| Shortcut | Action |
| --- | --- |
| `Ctrl+T` | Open a new tab in the current directory (opens the TUI shell chooser when multiple shells are configured) |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Switch to next / previous tab |
| `Ctrl+1` … `Ctrl+9` | Jump directly to tab 1–9 |
| `Ctrl+Shift+W` | Close the active tab |
| Right-click tab title | Open context menu with **Rename** to edit the tab name inline (persisted in `config.json`) |

### Completion, History & Search
| Shortcut | Action |
| --- | --- |
| `Tab` | Smart Tab completion (opens listbox on multiple matches) |
| `Ctrl+H` | Open/toggle interactive command history listbox |
| `Ctrl+F` | Open/close floating terminal search box |
| `↑` / `↓` | Move selection in open popup, or jump to previous / next search match |
| `Enter` / `Shift+Enter` | Accept popup selection, or jump to next / previous search match |
| `Esc` | Dismiss popup or close search box |

### Input Bar Editing
| Shortcut | Action |
| --- | --- |
| `Enter` | Submit command to the active tab's shell |
| `↑` / `↓` | Cycle previous / next command in input history |
| `←` / `→`, `Home` / `End` | Move cursor |
| `Ctrl+A` / `Ctrl+E` | Jump to start / end of line |
| `Ctrl+U` / `Ctrl+K` | Clear before / after cursor |
| `Ctrl+W` | Delete previous word |
| `Ctrl+C` | Clear input bar if non-empty, otherwise send `SIGINT` (`^C`) to PTY |
| `Ctrl+D` | Send `EOF` (`^D`) to PTY when input bar is empty |
| `Ctrl+L` | Clear terminal screen (`^L`) |
| `Ctrl+V` (or `Cmd+V` on macOS) | Paste from clipboard |

---

## Building & Running

### Prerequisites
- Rust toolchain (`cargo` / `rustc`)
- `git` and `bash` (on Windows, Git Bash / MSYS2 `bash.exe` and Windows PowerShell / `pwsh` are detected automatically and configured in `config.json`; set `NEWTERM_SHELL` to override)
- **Zig `0.15.2`** (required by `libghostty-vt-sys`): `build.rs` automatically downloads, SHA-256-verifies, and installs Zig `0.15.2` into `$CARGO_HOME` if `zig` is not already on `PATH`. *(Note: on a fresh machine without `zig`, Cargo runs dependency build scripts in parallel with `build.rs`; if the first `cargo build` fails before Zig finishes downloading, simply re-run `cargo build`.)*

### Alternative Install Methods
On Windows, `ghostty-vt.dll` is embedded and delay-loaded automatically so no sidecar DLL is needed.

Prebuilt binary via [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall) (skips compiling Ghostty/Skia):
```bash
cargo binstall NewTerm
```

From Git:
```bash
cargo install --git https://github.com/cbeust/new-term
```

From a local checkout:
```bash
cargo install --path .
```

### Build & Run
```bash
cargo run
```

### Run Tests
```bash
cargo test
```

To regenerate the README screenshots in `docs/screenshots/`:
```bash
cargo test generate_readme_screenshots -- --ignored
```
