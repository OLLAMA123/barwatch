# Architecture

Barwatch is one binary that runs in three modes.

```
                 ┌────────────────────────────── tray process (default) ──────────────────────────────┐
 menu bar  ◄──── │ status items (bar.rs, widget.rs)   sampler thread (stats.rs, mach.rs, iokit.rs ...) │
 items           │ native menu                         ping / DNS / captive tasks on 2 tokio workers   │
                 │ hide (hide.rs, mouse.rs)            alerts, timer, keep-awake, outage log           │
                 │ rpc server on a Unix socket  ◄──────────────────────────────────┐                   │
                 └──────────────────────────────────────────────────────────────────┼───────────────────┘
                                                                                    │ JSON, one request per connection
        barwatch toggle / timer 25 / status ... (command line mode) ────────────────┤
        barwatch --ui popover|settings (UI process, short-lived, owns the WebKit view) ─┘
```

## Why two processes

A WKWebView costs tens of megabytes and, once created, leaves framework state behind that never goes back to the OS. Measured with the web view inside the tray process: 21 MB idle, 37 MB after the first dashboard open and it stayed there, and two WebKit helper processes lingered. So the tray process never creates a web view. `ui::open` starts `barwatch --ui popover` (or `settings`); that process builds one Tauri window, talks to the tray process over the socket, and exits when the window closes (a blur closes the popover). The tray process learns about it from a waiter thread, switches the sampler to detail mode while a UI process exists and trims the heap afterwards.

## Sampling

One thread (`bw-sampler`) wakes every `bar_interval_s` seconds (1 s while a UI process or the timer is running) and builds an `Arc<Snapshot>`:

- CPU split from Mach tick counters, memory breakdown from `host_statistics64`, GPU / disks / network / sensors from `sysinfo` with selective refresh kinds, battery and Bluetooth from the IORegistry (`iokit.rs`), Wi-Fi from CoreWLAN.
- History is a handful of 90-sample ring buffers. The process table exists only while the Processes tab is open.
- Network totals for today are persisted every five minutes; the outage log whenever an outage opens or closes.

Ping, DNS probing, captive-portal checks and the public-IP lookup are async tasks on a two-worker tokio runtime (`ping.rs`). ICMP uses unprivileged datagram sockets, so no root and no helper tool.

## Status items

`bar.rs` creates one `TrayIcon` per module (newest item is leftmost on macOS, so they are created last to first). A face is a native title plus a 36 px template image drawn in `widget.rs`. The image is redrawn at most every 6 s and only when its pixels changed (measured cost of one status item update: about 7 ms of main-thread time, which is the bar's dominant CPU cost). The first item hosts the native right-click menu.

## Hide

macOS 27 hides menu bar items per app with a private "assessment mode" assertion in `MenuBarClientCore`. `hide.rs` loads it with `dlopen`, checks every selector before sending a message, and holds one assertion whose allow-list is the Visible section (Hidden mode) or every running app except Always Hidden (Revealed mode). Releasing the assertion shows everything. The assertion belongs to the process, so quitting or crashing never leaves the bar hidden. `mouse.rs` adds a global mouse monitor for hover reveal and click-away, only while those options are on.

## RPC

`rpc.rs` serves `{"cmd": ..., "args": ...}` on `$TMPDIR/barwatch.sock` (mode 0600). `app::dispatch` is the single place that implements commands; the UI process, the command line and `barwatch://` URLs all go through it. The same socket doubles as the single-instance guard.
