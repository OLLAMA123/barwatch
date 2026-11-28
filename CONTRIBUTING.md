# Contributing

Thanks for helping. Barwatch stays small on purpose: every feature has to justify its memory and CPU.

## Setup

```bash
npm install                      # only for the Tauri CLI
cargo test --manifest-path src-tauri/Cargo.toml --features custom-protocol
cargo run  --manifest-path src-tauri/Cargo.toml --features custom-protocol
```

Needs Rust (stable) and the Xcode command line tools. macOS only for now.

## Layout

| Path | What |
| --- | --- |
| `src-tauri/src/app.rs` | tray process: state, sampler thread, menu, hide logic, command dispatcher |
| `src-tauri/src/bar.rs`, `widget.rs` | status items and the tiny template-image renderer |
| `src-tauri/src/stats.rs`, `mach.rs`, `iokit.rs`, `wifi.rs` | system sampling |
| `src-tauri/src/ping.rs`, `dns.rs`, `history.rs`, `alerts.rs`, `tools.rs` | network monitor and on-demand tools |
| `src-tauri/src/hide.rs`, `mouse.rs` | hide menu bar icons |
| `src-tauri/src/ui.rs`, `rpc.rs` | UI process and the socket between both processes |
| `ui/` | plain HTML, CSS and JS (no framework, no build step) |

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first.

## Rules of thumb

- Idle memory and wake-ups matter more than features. Measure with `scripts/measure-ram.sh` before and after.
- New logic gets a unit test; parsers of system tool output get a sample of the real output.
- Prefer the standard library, an existing dependency, or a system tool over a new crate.
- `cargo fmt`, `cargo clippy -- -D warnings` and `cargo test` must pass (CI runs them).
- Design the UI without the app: serve `ui/` and open `/#mock` or `/#mock-settings`.
- `BARWATCH_DEBUG=1` logs UI calls, status item rectangles and status item call timings.
