# Snapy

Snapy is a Windows screenshot utility with a fast annotation editor for highlighting, explaining, and polishing captures. It is designed for quick everyday use and keeps the workflow close to ShareX-style capture flows, while adding a modern editor and board workflow.

Written in Rust and built for Windows 10/11.

## Features

- Capture region, full screen, active window, selected window, last region, and hover-to-pick targets
- Annotation editor with pens, arrows, rectangles, ellipses, text, numbered steps, blur, pixelate, spotlight, crop, and more
- Infinite board canvas for composing screenshots and working with imported images
- Screen drawing mode for annotating the desktop directly
- Screen recording to MP4 (with system sound) or GIF, with a lightweight capture panel
- Text and QR codes off the screen (offline Windows OCR)
- Pins: a capture floating on top of everything; boards in a PureRef-like reference mode
- `snapy-cli` for scripts and AI agents: screenshots of covered windows, OCR, QR
- Clipboard and file output with automatic save to the Pictures folder
- Uploads to pomf.lain.la, qu.ax, tmpfiles.org or catbox.moe, or any ShareX custom uploader (`.sxcu`)
- History, tray integration, global hotkeys, startup options and self-update
- Russian and English interface support

## Screenshots and workflow

Snapy is optimized for a minimal but powerful loop:

1. Capture a screen, region, or window
2. Annotate it in the built-in editor
3. Copy, save, upload, or continue on a board
4. Reopen past captures from history for editing

The annotation system keeps the original pixels and annotations separate, so edited captures can be reopened without losing the original image.

## Hotkeys

| Action | Shortcut |
| --- | --- |
| Capture region | `Ctrl + PrintScreen` |
| Capture full screen | `PrintScreen` |
| Capture active window | `Alt + PrintScreen` |
| Pick a window | `Ctrl + Shift + PrintScreen` |
| Draw on screen | `Shift + PrintScreen` |
| Start / stop recording | `Ctrl + Alt + PrintScreen` |
| Board | `Ctrl + Alt + B` |
| Text from the screen | `Ctrl + Alt + T` |
| Pin a region | `Ctrl + Alt + P` |

Editor shortcuts include:

- `V P H L A R E T N B X S C` to switch tools
- `1`–`8` for colors
- `[` / `]` for size
- `Ctrl + Z` / `Ctrl + Y` for undo/redo
- `Ctrl + A` to select all
- `Ctrl + C` to copy
- `Ctrl + S` / `Ctrl + Shift + S` to save
- `Ctrl + U` to upload
- `Ctrl + mouse wheel` to zoom
- `Space + drag` or middle mouse drag to pan

## Installation

Each GitHub release includes:

- `snapy-<version>-setup.exe` — standard installer (per user, no admin rights; optionally puts `snapy-cli` on PATH)
- `snapy-<version>-portable.exe` — single-file portable build
- `snapy-cli-<version>.exe` — the command line tool on its own

With [Scoop](https://scoop.sh):

```powershell
scoop bucket add snapy https://github.com/kwlnd/snapy
scoop install snapy/snapy
```

Snapy checks for a newer release a minute after it starts and offers to update in one click (Settings turn this off).

After installation, you can open the tray menu to configure hotkeys, output folders, uploaders, and startup behavior.

## Building from source

Requirements:

- Rust 1.95+
- Windows 10/11

Build:

```bash
cargo build --release
```

## Command line

`snapy-cli --help` describes everything; a few examples:

```powershell
snapy-cli shot --window discord.exe --max 1600   # a window, even under others
snapy-cli text --region 100,200,600,80           # OCR of a screen rect
snapy-cli qr --screen                            # QR codes on the screen
snapy-cli windows                                # what can be captured
```

## Configuration

Settings are stored in `%APPDATA%\Snapy\config.toml`.

Useful configuration areas include:

- capture behavior after a screenshot
- file and folder naming patterns
- uploader configuration
- recording settings
- default editor look (`sketch` or `clean`)

## History and output

- Captures are saved to `Pictures\Snapy\YYYY-MM` as `snp_<date>_<time>.png`
- The history shows that folder and the boards you saved; deleting goes to the Recycle Bin
- Clipboard output supports image data and file-based workflows
- Uploaders may be configured using ShareX `.sxcu` files

## License

Snapy is licensed under the GNU General Public License v3.0 or later.

This project includes third-party code and assets from:

- ShareX (GPL-3.0)
- perfect-freehand (MIT)
- rough.js (MIT)
- Lucide icons (ISC)

## Contributing

Contributions are welcome. If you want to improve the editor, capture flow, UI, or docs, open an issue or submit a pull request.

## Project status

Snapy is active and focused on Windows capture and annotation workflows. The project is currently evolving around performance, editor quality, and polished capture UX.
