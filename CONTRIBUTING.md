# Contributing to LumeDesk

Thank you for your interest in contributing to **LumeDesk**!

## Guiding Principles
LumeDesk is built around four strict engineering targets:
1. **Ultra-Low Daemon RAM (< 30 MB)** — Never introduce WebView, Electron, Tauri, or heavy background runtimes. Keep Settings GUI (`eframe`/`egui`) strictly isolated behind `--gui`.
2. **0% CPU/GPU When Idle or Gaming** — Prefer blocking `GetMessageW`, `Condvar` waits, and DXGI trim over busy-wait loops.
3. **Small Standalone Binary (< 5 MB)** — Avoid unnecessary crate dependencies and keep `windows` crate feature flags minimal.
4. **Desktop Safety First** — Keep `WorkerW` / `Progman` desktop attachment cleanly tracked in `src/safety.rs` so normal exit or panic recovery always restores the user's native Windows desktop cleanly.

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
You can export your custom LumeDesk UI template via **Settings → UI Templates & Theme → Export (.toml / .json)** and open a Pull Request or Discussion to share it with the community!
