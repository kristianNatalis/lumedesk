# Contributing to LumeDesk

Thank you for your interest in contributing to **LumeDesk**!

## Guiding Principles
LumeDesk is built around four strict engineering targets:
1. **Ultra-Low Daemon RAM (< 30 MB)** — Never introduce WebView, Electron, Tauri, or heavy background runtimes. Keep GUI (`eframe`/`egui`) strictly isolated behind `--gui`.
2. **0% CPU/GPU When Idle or Gaming** — Prefer Win32 event hooks (`SetWinEventHook`), blocking `GetMessageW`, and `Condvar` waits over polling loops.
3. **Small Standalone Binary (< 8 MB)** — Avoid unnecessary crate dependencies and keep feature flags minimal.
4. **Desktop Safety First** — Any feature that hides or repositions user windows must register with `src/safety.rs` so panic/exit recovery never leaves hidden windows or stuck AppBars.

## Local Development

```powershell
# Run all unit tests
cargo test --locked

# Build optimized standalone executable
cargo build --release --locked

# Run Settings GUI directly during development
cargo run -- --gui
```

## Sharing UI Templates
You can export your custom LumeDesk UI template via **Settings → UI Templates & Bar → Export (.toml / .json)** and open a Pull Request or Discussion to share it with the community!
