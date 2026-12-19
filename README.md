<p align="center">
  <img src="assets/banner.svg" alt="LumeDesk — All-in-One Windows Desktop Suite in Pure Rust" width="100%"/>
</p>

<p align="center">
  <a href="https://github.com/kristianNatalis/lumedesk/actions/workflows/ci.yml">
    <img src="https://github.com/kristianNatalis/lumedesk/actions/workflows/ci.yml/badge.svg" alt="CI Status"/>
  </a>
  <a href="https://github.com/kristianNatalis/lumedesk/releases">
    <img src="https://img.shields.io/github/v/release/kristianNatalis/lumedesk?include_prereleases&color=38BDF8&label=Release" alt="Latest Release"/>
  </a>
  <a href="https://github.com/kristianNatalis/lumedesk/releases">
    <img src="https://img.shields.io/badge/Windows-10%20%7C%2011%20(incl.%2024H2%2B)-0078D6?logo=windows&logoColor=white" alt="Windows 10 & 11"/>
  </a>
  <a href="https://www.rust-lang.org/">
    <img src="https://img.shields.io/badge/Rust-Pure%20Native%20Win32-DEA584?logo=rust&logoColor=white" alt="Pure Rust"/>
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-34D399.svg" alt="MIT License"/>
  </a>
</p>

<p align="center">
  <b>Turn Windows 10 &amp; 11 into an ultra-fast Linux-style riced desktop + GPU live wallpaper — in a single ~4.5 MB standalone <code>.exe</code> using &lt; 15 MB RAM.</b>
</p>

<p align="center">
  <a href="https://github.com/kristianNatalis/lumedesk/releases">Download Installer / Portable</a> •
  <a href="#-why-lumedesk">Why LumeDesk?</a> •
  <a href="#-import-any-ui-template-from-google">UI Templates</a> •
  <a href="#-keyboard-shortcuts">Shortcuts</a> •
  <a href="#-build-from-source">Build from Source</a>
</p>

---

## ✨ Why LumeDesk?

Most Windows customization setups force you to stack **3–4 separate heavy apps** (Wallpaper Engine / Lively + Komorebi / GlazeWM + YASB / Rainmeter + Electron settings dashboards) that eat **300–700 MB RAM** and hundreds of megabytes of disk space.

**LumeDesk replaces all of them with one pure-Rust Win32 executable:**

- **🎬 GPU Live Wallpaper (Zero External DLLs)** — Hardware-accelerated `.mp4` playback via **Windows Media Foundation + Direct3D 11** (`IMFMediaEngine` + `IMFDXGIDeviceManager` + `IDXGISwapChain1`). Works on both classic Windows 10/11 `WorkerW` and **Windows 11 24H2 / 25H2 / 26H2 Raised Desktop (`Progman`)**, with automatic boot persistence & Z-order recovery after restarts.
- **🧩 Event-Driven Tiling Window Manager** — Zero-CPU idle hooking (`SetWinEventHook`), atomic window movement (`BeginDeferWindowPos`) with invisible 7px DWM border compensation, **BSP** & **Master-Stack** layouts, customizable inner/outer gaps, and **9 Virtual Workspaces**.
- **📊 Native Direct2D + DirectWrite Top Status Bar** — Docked via `SHAppBarMessage` with 3 visual styles (**Docked Full**, **Floating Pill**, and **3 Segmented Islands**), clickable workspace pills (`1 2 3`, `I II III`, `● ◉ ○`, `一 二 三`), active window title, live wallpaper status, CPU/RAM/Battery, and Clock.
- **⚡ Instant Fuzzy Quick Launcher (`Alt + Space`)** — One-time async Start Menu `.lnk` indexer with fast fuzzy search and `ShellExecuteW` launching. Direct2D surface is freed immediately on dismiss.
- **🎨 Universal UI Template & Google Font Importer** — Grab themes directly from Google / GitHub (Windows Terminal JSON, VS Code JSON, Waybar/YASB CSS, Base16 YAML, Alacritty TOML, Hex palettes, and `.ttf`/`.otf` Google Fonts) and import them in **1 click from your clipboard**.
- **🧠 Dual-Mode Zero-Overhead Settings GUI (`--gui`)** — Modern `eframe`/`egui` dashboard runs strictly in an on-demand child process. Closing Settings frees **100% of GUI & OpenGL RAM** immediately.
- **🛡️ Safety Panic Hook & Fullscreen Auto-Pause** — Automatically drops GPU/CPU to **0%** and hides the Top Bar during fullscreen games (`SHQueryUserNotificationState` + DWM occlusion check). Even on a crash, a global panic hook immediately reveals all hidden workspace windows, unregisters the AppBar, and restores your desktop wallpaper.

---

## 📊 Real-World Benchmarks (Windows 11 26H2)

| Metric | **LumeDesk** | Typical Multi-App / Electron Stack |
| :--- | :---: | :---: |
| **Single Standalone Binary (`.exe`)** | **~4.5 MB** *(zero external DLLs)* | 150 – 450 MB |
| **Daemon RAM *(Task Manager Private Working Set)*** | **~6.5 – 18 MB** *(even with 4K MP4 loaded!)* | 250 – 700 MB |
| **Settings GUI RAM When Closed** | **0 MB** *(separate `--gui` process exits cleanly)* | Permanently resident |
| **CPU / GPU During Fullscreen Games** | **0% CPU / 0% GPU** *(Condvar sleep + DXGI Trim)* | 2 – 8% |
| **WebView2 / Chromium / FFmpeg / MPV Required?** | **None** *(100% native Windows APIs)* | Required |

---

## 🏗️ Dual-Mode Low-RAM Architecture

```text
                        lumedesk.exe (~4.5 MB)
                                  │
           ┌──────────────────────┴──────────────────────┐
           │ Default (Daemon)                            │ --gui (On-Demand)
           ▼                                             ▼
┌────────────────────────────────────────┐   ┌────────────────────────────────────┐
│ Background Daemon (< 20 MB RAM)        │   │ Modern Settings & Template GUI     │
│ • Pure Win32 blocking GetMessageW loop │   │ • eframe / egui (glow, no wgpu)    │
│ • NEVER initializes egui or OpenGL     │   │ • Live-adopts active UI template   │
│ • Lazy GPU D3D11 + MF Video Engine     │◄──┤ • 1-Click Clipboard Theme Import   │
│ • SetWinEventHook Tiling WM + 9 WS     │IPC│ • Writes unified config.toml       │
│ • Direct2D Top Bar & Fuzzy Launcher    │   │ • Sends WM_APP_RELOAD_CONFIG       │
│ • Auto-Pause + K32EmptyWorkingSet      │   │ • Exits on close → 0 MB RAM left   │
└────────────────────────────────────────┘   └────────────────────────────────────┘
```

---

## 🎨 Import Any UI Template from Google

Open **Settings (`lumedesk.exe --gui`) → UI Templates & Bar** to customize or import any community theme you find online:

| Format Found on Google / GitHub | Supported Sources | How to Import |
| :--- | :--- | :--- |
| **Windows Terminal JSON** | `windowsterminalthemes.dev`, Gogh, GitHub | Copy JSON → click **1-Click Import from Clipboard** |
| **VS Code Color Theme (`.json`)** | GitHub / VS Code themes | Download `.json` → **Import Template File...** |
| **Waybar / YASB / Web CSS (`.css`)** | `@define-color`, `--bg`, `border-radius`, `font-family` | Copy CSS or download `.css` → Import |
| **Base16 / Tinted-Theming (`.yaml`/`.toml`)** | `tinted-theming.github.io/tinted-gallery` | Copy/download scheme → Import |
| **Alacritty Themes (`.toml`)** | Alacritty community themes | Import `.toml` directly |
| **Any Hex Palette** | `coolors.co`, Lospec, blog posts | Copy `#RRGGBB` codes → **1-Click Import from Clipboard** |
| **Google Fonts (`.ttf` / `.otf`)** | `fonts.google.com` | Click **Import Google Font (.ttf / .otf)...** (no admin install!) |

All imported templates are automatically saved to `%USERPROFILE%\.config\lumedesk\templates\` so you can switch looks anytime with one click.

---

## ⌨️ Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Alt + H / J / K / L` | Focus Left / Down / Up / Right tiled window |
| `Alt + 1 .. 9` | Switch to Virtual Workspace `1` – `9` *(or click pills on Top Bar)* |
| `Alt + Shift + 1 .. 9` | Move currently focused window to Workspace `1` – `9` |
| `Alt + Q` | Gracefully close focused window (`WM_CLOSE`) |
| `Alt + F` | Toggle Floating / Tiled state on focused window |
| `Alt + Space` | Open / close Quick App Launcher (fuzzy search) |
| `Alt + P` | Pause / Resume Live Wallpaper |
| `Alt + Shift + R` | Live-reload `config.toml` and re-tile active workspace |

---

## 🚀 Installation

Download the latest build from [**GitHub Releases**](https://github.com/kristianNatalis/lumedesk/releases):

1. **Windows Installer (Recommended):** Download and run `LumeDesk-<version>-Setup.exe`
   - Per-user installation (no admin UAC prompt required).
   - Optional **Launch on Windows Startup** and **Create Desktop Shortcut**.
   - Clean uninstaller that automatically removes startup registry keys.
2. **Portable ZIP:** Extract `LumeDesk-<version>-Portable.zip` anywhere and launch `lumedesk.exe`.

> **Tip:** Right-click the **LumeDesk** System Tray icon (check the `^` overflow tray on Windows 11) → **Open Settings & UI Templates...**, or double-click `lumedesk.exe` anytime while running to open Settings.

---

## ⚙️ Unified Configuration (`config.toml`)

Stored at `%USERPROFILE%\.config\lumedesk\config.toml`:

```toml
[system]
run_on_startup = true

[wallpaper]
enabled = true
video_path = "C:\\Users\\You\\Videos\\loop.mp4"
fps_cap = 30
muted = true
auto_pause = true
span_all_monitors = false

[tiling]
enabled = true
layout = "bsp" # "bsp" or "master_stack"
inner_gap = 8
outer_gap = 10
master_ratio = 0.55
ignore_apps = ["lumedesk.exe", "Taskmgr.exe", "CalculatorApp.exe", "SnippingTool.exe"]

[bar]
enabled = true
template_name = "Hyprland Mocha Islands"
style = "segmented_islands" # "docked_full", "floating_pill", or "segmented_islands"
ws_style = "dots" # "numbers", "roman", "dots", or "kanji"
height = 32
opacity = 242
corner_radius = 12.0
border_width = 1.2
margin_x = 14
margin_top = 6
bg_color = "#1E1E2E"
surface_color = "#313244"
fg_color = "#CDD6F4"
accent_color = "#CBA6F7"
active_ws_color = "#89B4FA"
border_color = "#CBA6F7"
font_family = "Segoe UI"
font_size = 13.0
update_interval_secs = 2

[keybindings]
focus_left = "Alt+H"
focus_down = "Alt+J"
focus_up = "Alt+K"
focus_right = "Alt+L"
close_window = "Alt+Q"
toggle_floating = "Alt+F"
open_launcher = "Alt+Space"
toggle_wallpaper_pause = "Alt+P"
reload_config = "Alt+Shift+R"
```

---

## 🛠️ Build from Source

### Prerequisites
- Windows 10 (1903+) or Windows 11 (x64)
- [Rust toolchain](https://rustup.rs/) (`stable` MSVC, Rust 1.95+)
- *(Optional)* [Inno Setup 6](https://jrsoftware.org/isinfo.php) to compile `Setup.exe`

```powershell
git clone https://github.com/kristianNatalis/lumedesk.git
cd lumedesk

# Run unit tests
cargo test --locked

# Build size-optimized standalone executable (opt-level="z", LTO, stripped)
cargo build --release --locked
```

Output executable: `target\release\lumedesk.exe`

---

## 🤝 Contributing & License

Contributions, bug reports, and community UI templates are very welcome! See [CONTRIBUTING.md](CONTRIBUTING.md).

Licensed under the [MIT License](LICENSE). If **LumeDesk** made your Windows desktop cleaner and faster, consider giving this repo a ⭐!
