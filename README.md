# Soul Snip 0.2.4

I'm Kris from SoulFlux Studios. I built Soul Snip to make screenshots and visual feedback easier to share without a bunch of extra steps.

Grab part of your screen, mark what needs attention, type a note or record a quick voice memo, and share it with a teammate or an AI assistant. Soul Snip is free to use, with optional tips on itch.io if it saves you time.

## Download for Windows

- [Windows x64 installer](
https://github.com/SoulFlux-Dev/SoulSnip/releases/download/v0.2.4/Soul-Snip-Setup-v0.2.4-win64-unsigned.exe
)
- [Windows x64 portable ZIP](
https://github.com/SoulFlux-Dev/SoulSnip/releases/download/v0.2.4/Soul-Snip-Portable-v0.2.4-win64-unsigned.zip
)

Both downloads are unsigned. [Checksums and release notes](
https://github.com/SoulFlux-Dev/SoulSnip/releases/tag/v0.2.4
).

## How to Use

- Install or extract: run the setup file, or unzip the portable archive into any writable folder and launch `soulsnip.exe` (keep `.portable` beside it so settings and captures stay in that folder).
- Capture or open: press `F9` to grab a region, paste from the clipboard (`Ctrl+V`), or use File > Open Image (`Ctrl+O`). Clicking the tray icon brings up the main editor window.
- Mark it up: use Note for a rectangle or ellipse with a side-panel comment, Point for a point marker, line, or arrow, or Text for an on-canvas callout. Press `Ctrl+R` if it is faster to record a voice memo.
- Crop or slice: press `C` to crop, or `V` / `H` to cut out vertical or horizontal strips (`Ctrl+Z` undoes cuts too).
- Save or share: press `Ctrl+S` to save an editable Smart PNG you can reopen and tweak later, `Ctrl+C` to copy the image and notes together, or `Ctrl+Shift+M` to export Markdown.
- Settings: open Edit > Settings (`Ctrl+,`) to pick your output folders, microphone, capture shortcuts, and window-close behavior.

## Shortcuts

| Key | Action |
| --- | --- |
| F9 / Alt+F9 | Capture region / single window |
| Ctrl+Shift+F9 | Scrolling window capture |
| Ctrl+O | Open image |
| Space | Select tool |
| C / V / H | Crop / cut vertical / cut horizontal |
| Middle mouse drag | Pan canvas |
| F | Fit to window |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Ctrl+R | Start / stop voice memo |
| Ctrl+S / Ctrl+Shift+S | Save / Save As |
| Ctrl+C / Ctrl+Shift+C | Copy prompt bundle / copy flat image |
| Ctrl+Shift+M | Export Markdown |
| Ctrl+, | Settings |

## Before Sharing

Smart PNGs keep your notes and voice memos inside the PNG file so you can reopen them later. Check what is attached before sharing publicly, or copy a flat image (`Ctrl+Shift+C`) when you just want the pixels. Use Blackout to hide secrets (pixelation is not secure redaction).

Set `AirGappedMode=true` in the configuration to block external link launches and requests routed through the application's security guard. This is an application policy, not an OS firewall.

Smart PNG stores editable state in the `SmartCapture:State` metadata chunk. Windows setup packages are built from `installer.iss`; portable archives use the `.portable` marker described above.

## Support & License

Soul Snip on itch.io: https://kynous.itch.io/soulsnip

Made by [SoulFlux Studios](https://soulflux.io/). You can also follow my game,
[Whisper of the Divine](https://soulflux.io/wotd/).

Licensed under MIT OR Apache-2.0 (`LICENSE-MIT` and `LICENSE-APACHE`).

## Build from Source

Install Rust with rustup, then run `cargo build --locked --bin soulsnip`.
Windows builds need the Visual Studio C++ build tools and Windows SDK. macOS
builds need the Xcode command line tools. On Ubuntu, install `pkg-config`,
`libasound2-dev`, `libxkbcommon-dev`, `libwayland-dev`, `libx11-dev`,
`libxrandr-dev`, `libxi-dev`, `libxcursor-dev`, and `libgl1-mesa-dev` first.

The executable is written to `target/debug/`. Linux and macOS support is alpha:
screen capture, global capture shortcuts, and tray residency are Windows features.

## Architecture

Soul Snip is a single-binary Rust desktop application built on `eframe`/`egui`:

- `src/app/` and `src/app.rs`: window lifecycle, multi-tab sessions, settings, modals, and shortcut/command dispatch.
- `src/capture/`: multi-monitor GDI screen capture, window snapping, magnifier loupe, scrolling capture stitcher, global hotkey daemon, and snip overlay.
- `src/canvas/`: 2D viewport transforms, annotation geometry and hit-testing, raster layers, pointer interaction, and workspace painting.
- `src/review_margin/`: docked review panel, comment cards, drag-and-drop grouping, voice memo controls, and prompt bundle formatting.
- `src/smart_png/`: PNG chunk framing, state metadata serialization, and Smart PNG / Markdown export coordination.
- `src/clipboard/`: cross-platform clipboard snapshot encoders, Win32 FFI transactions, and background publication worker.
- `src/audio/`, `src/config.rs`, `src/security.rs`, `src/tray.rs`, `src/installer.rs`: voice memo codecs, portable INI configuration, air-gap policy guard, system tray daemon, and release packaging.
