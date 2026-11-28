# Changelog

## 0.1.0

First release: one menu bar app that merges Dimble, PingBar and Stats.

- **Stats**: CPU (split, efficiency / performance cores, load, temperature), memory breakdown and pressure, GPU, disks with I/O and SMART, network with totals and Wi-Fi details, battery, sensors, Bluetooth batteries, clocks, top processes (CPU, memory, disk, network, energy).
- **Ping**: ICMP and TCP probes, passive and active loss, jitter, resolver latency, DNS presets / custom / flush, captive portal detection with optional DNS revert, outage log.
- **Hide** (macOS 27): Visible / Hidden / Always hidden sections per app, chevron, hotkeys, hover reveal, auto-rehide, click-away.
- **Menu bar**: one item per module with bar, line, gauge, ring or text widgets, or a single combined item.
- **More**: alerts, keep awake, timer, speed test, traceroute, Wi-Fi switch, diagnostics, settings backup, command line and `barwatch://` URLs.
- **Architecture**: tray process without a web view (about 21 MB), dashboard in a short-lived second process.
