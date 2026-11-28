# Memory and CPU

Numbers from an M3 Max MacBook Pro (96 GB), macOS 27.2.1, release build, default settings (CPU, RAM and ping items). "Footprint" is `footprint(1)`'s physical footprint, the number Activity Monitor calls Memory. `ps` RSS looks about four times larger because it counts shared framework pages.

| What | Footprint |
| --- | --- |
| Tray process, idle | **21-22 MB**, 9 threads |
| Tray process, single text item, ping every 60 s | 15 MB |
| Tray process while the dashboard is open | 22 MB (unchanged) |
| UI process (window) | about 31 MB |
| WebKit helpers (WebContent, GPU, Networking) | about 60 MB together |
| After closing the window | tray 22 MB, **no UI process, no WebKit helpers** |

CPU, three live graph items at 2 s: about 2% of one core. Single item with text only: about 0.3%. Almost all of it is AppKit redrawing status items (about 7 ms per image or title update, measured with `BARWATCH_DEBUG=1`), which is why graphs redraw at most every 6 s.

## What keeps it small

1. No web view in the tray process (see ARCHITECTURE.md).
2. `opt-level = "s"`, fat LTO, `panic = "abort"`, stripped: 5.3 MB binary.
3. Tauri without default features (no brotli, no dynamic ACL), two tokio workers, a 1 MB sampler stack.
4. Selective refreshes; heavy reads only while the UI is open.
5. `malloc_zone_pressure_relief` after start-up and after every UI close.

## Reproduce

```bash
cargo build --manifest-path src-tauri/Cargo.toml --release --features custom-protocol
scripts/measure-ram.sh src-tauri/target/release/barwatch
```
