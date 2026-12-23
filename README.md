<p align="center">
  <img src="assets/banner.svg" alt="LumeDesk — Ultra-Lightweight Windows Live Wallpaper & Quick Launcher in Pure Rust" width="100%"/>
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
  <b>Ultra-lightweight GPU Live Wallpaper, Quick App Launcher &amp; UI Theme Importer for Windows 10 &amp; 11 — in a single ~4.4 MB standalone <code>.exe</code> using &lt; 15 MB RAM.</b>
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

Most live wallpaper apps on Windows bundle Chromium, WebView2, Electron, or FFmpeg DLLs — eating **150–400 MB of RAM** and slowing down games.

**LumeDesk is written in 100% pure Rust + native Win32 APIs and stays completely out of your way:**

- **🎬 GPU Live Wallpaper (Zero External DLLs)** — Hardware-accelerated `.mp4` playback via **Windows Media Foundation + Direct3D 11** (`IMFMediaEngine` + `IMFDXGIDeviceManager` + `IDXGISwapChain1`). Works on both classic Windows 10/11 `WorkerW` and **Windows 11 24H2 / 25H2 / 26H2 Raised Desktop (`Progman`)**, with automatic boot persistence & Z-order recovery across restarts.
- **🎮 Smart Fullscreen Auto-Pause (`0%` CPU & GPU in Games)** — Automatically pauses video decoding, calls `IDXGIDevice3::Trim()`, and puts the render thread to sleep on a `Condvar` whenever a fullscreen game or maximized app covers the desktop (`SHQueryUserNotificationState` + DWM occlusion check). Resumes seamlessly the moment your desktop is visible again.
- **⚡ Unobtrusive Fuzzy Quick Launcher (`Alt + Space`)** — One-time async Start Menu `.lnk` indexer with instant fuzzy search and `ShellExecuteW` launching. Direct2D resources are freed immediately on dismiss, leaving your normal Windows workflow completely untouched.
- **🎨 Universal UI Template & Google Font Importer** — Grab color themes directly from Google / GitHub (Windows Terminal JSON, VS Code JSON, CSS, Base16 YAML, Alacritty TOML, Hex palettes, and `.ttf`/`.otf` Google Fonts) and import them in **1 click from your clipboard** to style both the Settings Dashboard and Quick Launcher.
- **🧠 Dual-Mode Zero-Overhead Settings GUI (`--gui`)** — Modern `eframe`/`egui` dashboard runs strictly in an on-demand child process. Closing Settings frees **100% of GUI & OpenGL RAM** immediately.
- **🛡️ Clean Desktop Safety Hook** — Even on an unexpected exit or panic, a global recovery hook cleanly detaches the wallpaper surface and refreshes your native Windows desktop.

---

## 📊 Real-World Benchmarks (Windows 11 26H2)

| Metric | **LumeDesk v0.2** | Typical Electron / WebView Wallpaper Apps |
| :--- | :---: | :---: |
| **Single Standalone Binary (`.exe`)** | **~4.4 MB** *(zero external DLLs)* | 120 – 350 MB |
| **Daemon RAM *(Task Manager Private Working Set)*** | **~6.5 – 15 MB** *(even with 4K MP4 loaded!)* | 150 – 450 MB |
| **Settings GUI RAM When Closed** | **0 MB** *(separate `--gui` process exits cleanly)* | Permanently resident |
| **CPU / GPU During Fullscreen Games** | **0% CPU / 0% GPU** *(Condvar sleep + DXGI Trim)* | 2 – 8% |
| **WebView2 / Chromium / FFmpeg / MPV Required?** | **None** *(100% native Windows APIs)* | Required |

---

## 🏗️ Dual-Mode Low-RAM Architecture

```text
                        lumedesk.exe (~4.4 MB)
                                  │
           ┌──────────────────────┴──────────────────────┐
           │ Default (Daemon)                            │ --gui (On-Demand)
           ▼                                             ▼
┌────────────────────────────────────────┐   ┌────────────────────────────────────┐
│ Background Daemon (< 15 MB RAM)        │   │ Modern Settings & Template GUI     │
│ • Pure Win32 blocking GetMessageW loop │   │ • eframe / egui (glow, no wgpu)    │
│ • NEVER initializes egui or OpenGL     │   │ • Live-adopts active UI template   │
│ • Lazy GPU D3D11 + MF Video Engine     │◄──┤ • 1-Click Clipboard Theme Import   │
│ • Direct2D Fuzzy Launcher (Alt+Space)  │IPC│ • Writes unified config.toml       │
│ • Auto-Pause + DXGI Trim + WS Trim     │   │ • Sends WM_APP_RELOAD_CONFIG       │
│ • Boot persistence & Z-order recovery  │   │ • Exits on close → 0 MB RAM left   │
└────────────────────────────────────────┘   └────────────────────────────────────┘
```

---

## 🎨 Import Any UI Template from Google

Open **Settings (`lumedesk.exe --gui`) → UI Templates & Theme** to customize or import any community theme you find online:

| Format Found on Google / GitHub | Supported Sources | How to Import |
| :--- | :--- | :--- |
| **Windows Terminal JSON** | `windowsterminalthemes.dev`, Gogh, GitHub | Copy JSON → click **1-Click Import from Clipboard** |
| **VS Code Color Theme (`.json`)** | GitHub / VS Code themes | Download `.json` → **Import Template File...** |
| **Web / Waybar / YASB CSS (`.css`)** | `@define-color`, `--bg`, `border-radius`, `font-family` | Copy CSS or download `.css` → Import |
| **Base16 / Tinted-Theming (`.yaml`/`.toml`)** | `tinted-theming.github.io/tinted-gallery` | Copy/download scheme → Import |
| **Alacritty Themes (`.toml`)** | Alacritty community themes | Import `.toml` directly |
| **Any Hex Palette** | `coolors.co`, Lospec, blog posts | Copy `#RRGGBB` codes → **1-Click Import from Clipboard** |
| **Google Fonts (`.ttf` / `.otf`)** | `fonts.google.com` | Click **Import Google Font (.ttf / .otf)...** (no admin install!) |

All imported templates are automatically saved to `%USERPROFILE%\.config\lumedesk\templates\` so you can switch looks anytime with one click.

---

## ⌨️ Keyboard Shortcuts

LumeDesk keeps hotkeys minimal and non-intrusive so they never clash with your editor, browser, or normal Windows window management:

| Shortcut | Action |
| :--- | :--- |
| `Alt + Space` | Open / close Quick App Launcher (fuzzy search) |
| `Alt + P` | Pause / Resume Live Wallpaper |
| `Alt + Shift + R` | Live-reload `config.toml` |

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

[theme]
template_name = "Catppuccin Mocha"
corner_radius = 12.0
border_width = 1.2
bg_color = "#1E1E2E"
surface_color = "#313244"
fg_color = "#CDD6F4"
accent_color = "#CBA6F7"
border_color = "#CBA6F7"
font_family = "Segoe UI"
font_size = 13.0

[keybindings]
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
