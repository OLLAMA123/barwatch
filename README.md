<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="src-tauri/icons/128x128@2x.png">
    <img src="src-tauri/icons/dock-light.png" width="112" alt="Top Frame icon">
  </picture>
</p>

<h1 align="center">Barwatch</h1>

<p align="center">
  <b>One tiny menu bar app: hide icons, watch your network, monitor your Mac.</b><br>
  Rust + Tauri 2. About 21 MB of memory while idle, and zero web view until you open the dashboard.
</p>

<p align="center">
  <a href="https://github.com/OLLAMA123/barwatch/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OLLAMA123/barwatch/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="macOS 12+" src="https://img.shields.io/badge/macOS-12%2B-blue">
  <img alt="License GPL-3.0-or-later" src="https://img.shields.io/badge/license-GPL--3.0--or--later-green">
</p>

Top Frame merges three open-source menu bar apps into one lean native-feeling tool and adds a lot on top:

| Idea | From | In Top Frame |
| --- | --- | --- |
| A calm menu bar that hides icons until you ask | [Dimble](https://github.com/fif7y/dimble) | **Hide**: per-app sections, hotkeys, hover reveal, chevron |
| Network and DNS monitoring at a glance | [PingBar](https://github.com/jedisct1/pingbar) | **Ping**: latency, loss, jitter, DNS, captive portals |
| System monitor in the menu bar | [Stats](https://github.com/exelban/Stats) | **Stats**: CPU, GPU, memory, disks, network, Wi-Fi, battery, sensors |
| A configurable action when you close the lid | [Lidkill](https://github.com/samckaplan/lidkill) | **Lid action**: power off or restart on lid close, countdown, conditions |

A **Keep awake** cup can live in the menu bar too (click it, or press ⌥⌘A), and the Network tab keeps 30 days of data usage. Every Stats module becomes its own menu bar item with a tiny live graph and a value, like Stats. Click one for the dashboard.

<p align="center">
  <img src="docs/screenshots/ov.png" width="260" alt="Overview">
  <img src="docs/screenshots/proc.png" width="260" alt="Processes">
  <img src="docs/screenshots/tools.png" width="260" alt="Tools">
</p>
<p align="center"><em>Screenshots use sample data.</em></p>

## Why it is light

- **The menu bar process never loads a web view.** It is Rust plus AppKit status items. Measured on an M3 Max, macOS 27.2: **21-22 MB physical footprint**, 9 threads, about 2% of one core with three live graph items at a 2 s interval (about 0.3% with a single text item).
- **The dashboard is a second, short-lived process.** Click an item and `barwatch --ui popover` starts; close the window and the process, its WebKit helpers and every byte they held are gone. The tray process stays at 21 MB no matter how often you open it. (Open: about 31 MB for the window process plus about 60 MB of WebKit helpers; closed: 0.)
- Sampling is selective: sensors, Wi-Fi, Bluetooth and the process table are only read while the dashboard is open. History lives in fixed-size ring buffers. The heap is trimmed back to the OS after start-up and after every close.
- Status item graphs are 36 px template images drawn in plain Rust (no font, image or chart library), redrawn at most every 6 s; titles update every tick.
- No telemetry, no account. See [Privacy](#privacy).

Details and the measurement method: [docs/RAM.md](docs/RAM.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Install

Easiest, on any Mac (also updates an existing install):

```bash
curl -fsSL https://raw.githubusercontent.com/OLLAMA123/barwatch/main/scripts/install.sh | bash
```

It downloads the latest release, checks its SHA-256, puts Top Frame in Applications, clears the download quarantine and opens it. After that Top Frame keeps itself up to date: it checks every 6 hours and installs new versions on its own while you are not using it (Settings › General).

Or download the latest `.dmg` from [Releases](https://github.com/OLLAMA123/barwatch/releases), drag **Top Frame** to Applications and open it. Builds are not notarized yet: on first launch macOS asks you to confirm: open **System Settings › Privacy & Security** and click **Open Anyway**, or run `xattr -dr com.apple.quarantine "/Applications/Top Frame.app"` once.

macOS 26 and later also ask you to allow every app's menu bar items under **System Settings › Menu Bar**. If nothing appears, that is the reason (Settings › Top Frame has a shortcut button).

**Trouble on another Mac?** "Top Frame is damaged" or "cannot be opened" means the download quarantine: use the install command above, or run `xattr -dr com.apple.quarantine "/Applications/Top Frame.app"`. No icons: allow Top Frame under System Settings › Menu Bar, and make room (a full menu bar hides the newest icons). Hiding other apps' icons needs macOS 27; everything else runs on macOS 12 or later, Apple silicon or Intel.

Automatic updates replace the app in place, so an existing copy may still be named `Barwatch.app` in Finder. Run the installer above to switch to `Top Frame.app`. If you move the app manually, toggle **Launch at login** off and back on to refresh its path.

Optional, to set up or refresh the `barwatch` command in a terminal:

```bash
ln -sf "/Applications/Top Frame.app/Contents/MacOS/barwatch" /opt/homebrew/bin/barwatch
```

Maintainers: run **Actions › Release › Run workflow** (or push a `v*` tag) to build the universal `.dmg` and attach it to a GitHub release.

Build from source:

```bash
git clone https://github.com/OLLAMA123/barwatch && cd barwatch
npm install && npm run tauri build      # needs Rust (rustup) and Xcode command line tools
```

## Features

### Stats (menu bar monitor)

- **CPU**: total, user / system / idle, per core grouped into efficiency and performance cores, load average, uptime, temperature, top processes.
- **Memory**: App / Wired / Compressed / Cached / Free exactly as Activity Monitor counts them, swap, pressure level, top processes.
- **GPU**: utilization (and temperature where the Mac exposes a GPU sensor).
- **Disks**: every volume with usage bars, read / write speed, SMART health, top disk-activity processes.
- **Network**: download / upload speed with history, usage today and since launch, interface and addresses, optional public IP, **Wi-Fi** on/off switch, signal quality, noise, link speed, channel and band (the network name needs a one-time Location Services permission: click **Show name**), top network processes.
- **Battery**: level, state, time left, power draw, charger wattage, maximum capacity, cycles, temperature, top energy users. **Cycle care** adds the exact cycle count against the pack's rated life, an estimate of the cycles avoided by running from the adapter (from the controller's accumulated system energy), the measured AC energy behind it, and a 30-day projection assuming 8 hours a day on the adapter. The totals persist in `battery_cycles.json`; only observed time on AC counts.
- **Sensors**: grouped temperatures (CPU cores, SSD, battery, power management) with a "show all" list. **Bluetooth** peripheral batteries. **Clocks** for any time zones.
- **Menu bar widgets** per module: history bars, history line, bar, ring or number only, and a global **Numbers only** switch (also in the right-click menu) for just the percentages. Choose modules, order and labels. One item per module or a single combined item.
- **Dashboard**: **Simple** view (large or compact number tiles that turn orange or red when high, no graphs; click one for its details, or copy them all as text) or **Detailed** cards; pick the tiles and cards in Settings › Dashboard.

### Ping (network monitor)

- ICMP latency to up to four hosts, **no root needed**; optional `tcp:host:443` probes for hosts that drop ping.
- Packet loss, jitter, min / avg / max, a quality grade, a sparkline with loss marks. Loss is **passive** (regular probes) or **active** (short bursts, like PingBar).
- Latency of your DNS resolvers plus 1.1.1.1 / 8.8.8.8 / 9.9.9.9. **One-click DNS** presets (Cloudflare, Google, Quad9, 114DNS, **dnscrypt-proxy**), custom servers, flush cache.
- **Captive portal** detection with an "Open login" button and optional DNS auto-revert.
- **Outage log** that survives restarts, a warning marker in the menu bar above your latency threshold.

### Hide (menu bar manager)

macOS 27 only. **Experimental**: see [limits](#limits-and-honest-notes).

- Three sections like Dimble: **Visible** (never hidden), **Hidden** (back on a reveal) and **Always hidden** (only on "reveal all"), assigned per app, plus the system items that stay visible.
- Reveal with the **chevron** (click: reveal or hide, double-click: everything), **⌥⌘,** and **⌃⌥⌘,**, **hover** in the right part of the menu bar, or the menu. Hide again after a delay or when you click elsewhere.
- Chevron styles: chevrons, arrow, dots, eye. Experimental tighter icon spacing.

### More than the originals

Alerts (CPU, memory pressure, disk space, battery, temperature, latency, loss, outage, captive portal) · **keep awake** · **timer** with menu bar countdown · **speed test** (Apple `networkQuality`) · **traceroute** · Wi-Fi on / off · per-process network and energy · diagnostics report · settings export, import and reset · update check · Dock icon option · launch at login · a **command line and `barwatch://` URLs** for Shortcuts, Raycast or BetterTouchTool:

```bash
barwatch toggle | hide | reveal | reveal-all | open | settings
barwatch awake on | off          barwatch timer 25 | stop
barwatch charge 80 | off | full  (battery charge limit)
barwatch pause | resume | status | quit
open "barwatch://toggle"         open "barwatch://timer?minutes=25"
```

Any web page can open a `barwatch://` link, so links cannot arm the lid action or change the charge limit (disarming, skipping and cancelling work); use the menu or the command line for those.

### Keep awake (Amphetamine-style)

- Sessions of any length up to 24 h, until a clock time (type `18:30`) or open-ended, from the dashboard, the menu (**Keep awake for…**), `barwatch awake 30` or `barwatch://awake?minutes=30`.
- Option to let the display sleep while the Mac stays awake; notifications when a session starts or ends; start a session at launch.
- **Triggers**: stay awake while on the power adapter, while the battery is above a level, while the CPU is busy, while chosen apps run, on chosen Wi-Fi networks, while an external display is connected, or while a download or upload runs (held a minute after it slows). Stopping by hand pauses the trigger until its condition clears. The dashboard says which trigger keeps the Mac awake.
- **AI agents**: stays awake while Claude Code, OpenCode, Kilo Code, Codex, Gemini CLI, Aider (or any command you list) is working, and lets the Mac sleep once it is done. "Working" is output in its terminal (they all animate a spinner while busy) or 2% CPU or more from the agent and everything it started (builds, tests); "done" is quiet for 1-30 minutes. Then a notification ("Claude Code finished"), and optionally the display or the whole Mac goes to sleep. Agents can keep working with the lid closed (power helper). The screen may sleep while an agent works. One process scan every 5 s, in-process (no `pgrep`), about 2 ms.
- **End on low battery**, countdown, and session count / time since launch.

### Charge limit (from AlDente)

- Stop charging at 80, 85, 90 or 95% (Tools tab, or `barwatch charge 80`), or charge to 100% once before a trip (`barwatch charge full`).
- Uses macOS's own charge limit (macOS 26.4 or later on Mac laptops): recent firmware dropped the SMC keys AlDente-style tools write, and the limit now lives in macOS's power daemon. So it holds while the Mac sleeps and while Top Frame is not running, and needs no administrator password or helper. The private framework is only loaded by a short-lived child process, never by the menu bar process.

### Lid action (from Lidkill)

- Arm it from the menu bar (**Lid Action**), Settings › Lid action, the dashboard's Tools tab or `barwatch lid on` (`lid 60` for an hour, `lid off`, `lid skip`, `lid cancel`, `lid status`).
- While armed, closing the lid powers the Mac off, restarts it, or does a hard shut down / hard restart (no app save prompts).
- The lid must stay shut for the delay (0-60 s); opening it cancels. Cancel a countdown from the menu, or skip the next close.
- Only on battery or only on the adapter, ignore while an external display is connected, notification, dry run, presets (Default, Safe, Desk, Guard, Battery), activity log.
- Lid events come straight from IOKit (no polling), and the lid and conditions are checked again at the moment of action.
- The first arm asks for the administrator password once: it installs a small root helper that switches sleep off (so the Mac stays on with the lid shut) and runs only the allow-listed actions. From then on the lid action arms itself every time Top Frame starts, with no password and a notification; disarm it from the menu, or remove the helper to stop that. Disarming needs no password; sleep comes back when nothing needs it, when Top Frame quits or if it crashes. Optional hook script (off by default): runs a script of yours, as you and never as administrator, right before the action, with a 1-30 s limit and ownership/permission checks before every run.
- Also from Lidkill: **cut power** (`halt -nq`, no disk flush), keep counting when the lid reopens (option), notification sound, **Lid Page** (a website with the countdown and Cancel, locked to that site), **preview countdown**, **lid test** (`barwatch lid test 30`, logs only) and a **diagnostic report** (`barwatch lid report`). Everything stays off until you arm it.

### Newer extras

- Dashboard opens on the card of the menu bar item you clicked; `⌘1`–`⌘4` switch tabs, `⌘,` opens Settings, `Esc` closes.
- The dashboard is always solid: the Liquid Glass and frosted materials were removed in 0.9 (about 200 MB more graphics memory while open).
- **Power & fans** (Stats' Sensors): fan speeds, Mac power draw, adapter / battery / GPU watts, voltages, currents, CPU cluster and GPU clocks. Menu bar modules **Power draw** and **Fan speed** read three SMC keys per tick and cost no measurable CPU.
- **Extras** (Dimble): app launchers with the app's icon, Shortcut buttons, separators, AirDrop and Lock screen items. `barwatch layout [set JSON|FILE]`, `barwatch move <app> visible|hidden|always-hidden`, `barwatch://move?icon=X&to=hidden`.
- **Quit** a process from the Processes tab (asks twice).
- **Sleep display** and **Sleep Mac** buttons.
- Temperature in °C or °F, network speeds in bytes or bits.
- **Speed test** measures download and upload one after the other, shows latency while each runs, grades bufferbloat (A+ to F), and explains what limits you: the Wi-Fi link (compared with its link speed, signal and band), the internet line, or latency under load. History of recent results, and click-to-copy for IP addresses.
- **Data usage per app**: today, 7 or 30 days, from `nettop`'s per-connection counters every 5 s while traffic flows and once a minute when idle (about 20 ms of CPU each; the system's own per-socket statistics need an Apple-private entitlement). Helpers count for their app (Chrome's helpers as Chrome, WebKit's networking process as Safari). Local (loopback) traffic is ignored; connections that open and close between two readings show as "Other".

## Feature parity

Legend: ✅ done, 🟡 partly, ❌ not implemented.

<details>
<summary><b>Dimble</b></summary>

| Dimble feature | Top Frame |
| --- | --- |
| Hide and reveal menu bar icons on macOS 27 | ✅ same system mechanism |
| Visible / Hidden / Always hidden sections | ✅ per app |
| Layout editor with app icons and drag and drop | ✅ three sections with app icons; drag, the › button or ← → |
| Reveal: hotkeys ⌥⌘, and ⌃⌥⌘, | ✅ |
| Reveal on hover with delay | ✅ |
| Reveal by clicking empty menu bar space, middle click | ✅ both (empty-space click is opt-in; clicks that open a menu or hit an icon are ignored) |
| Auto-hide after a delay or on click elsewhere | ✅ |
| Animation styles (instant, smooth, fade) | ❌ macOS' own animation |
| Panel or row with hidden icons, type to find | 🟡 type-to-find list of menu bar apps (Tools tab); picking one reveals its icon |
| Search the menu bar (⌥⌘K) | 🟡 ⌥⌘K opens that finder |
| Keep Live Activities | ❌ |
| Shortcuts actions, `dimble://` links | ✅ CLI and `barwatch://` links incl. `layout` get / set and `move` (use them from Shortcuts with "Open URLs" or "Run Shell Script") |
| Per-display behavior | ❌ |
| Built-in replacements (media, AirDrop, camera pill, focus...) | 🟡 AirDrop, Lock screen, Shortcut buttons, keep-awake and timer; no media, Focus or camera pill (private or polling APIs) |
| Separators, app launchers | ✅ |
| Menu bar icon styles | ✅ six chevron styles |
| Tighter icon spacing | 🟡 experimental, with a "Restart menu bar" button to apply it to the system's icons |
| Update checks | ✅ daily check with a notification (can be switched off), plus a one-line installer |
</details>

<details>
<summary><b>PingBar</b></summary>

| PingBar feature | Top Frame |
| --- | --- |
| Latency in the menu bar, loss ring | ✅ ring widget |
| Packet loss passive / active, window, thresholds | ✅ |
| Sparkline with avg / min / max | ✅ plus jitter and grade |
| Interface addresses, DNS resolvers | ✅ plus resolver latency |
| One-click DNS presets incl. dnscrypt-proxy | ✅ plus custom servers and flush |
| Captive portal detection, DNS auto-revert | ✅ |
| Preferences (interval, host, thresholds, login item) | ✅ |
| HTTP HEAD probes of a URL | ✅ `https://` targets: time to first byte of a HEAD reply, 5xx counts as down |
</details>

<details>
<summary><b>Stats</b></summary>

| Stats feature | Top Frame |
| --- | --- |
| CPU (usage, split, cores, load, uptime, top processes) | ✅ |
| CPU frequency | ✅ per cluster, plus GPU clock (IOReport, no privileges) |
| GPU utilization | ✅ |
| Memory (breakdown, swap, pressure, top processes) | ✅ |
| Disk (usage, I/O, SMART, top processes) | ✅ |
| Network (speed, totals, Wi-Fi, public IP, top processes) | ✅ |
| Battery (health, cycles, power, adapter, top energy) | ✅ |
| Sensors: temperatures | ✅ |
| Sensors: voltage, power, fans | ✅ SMC + IOReport, menu bar modules for power and fans |
| Fan control | ❌ needs a root helper writing the SMC (unmaintained in Stats too) |
| Bluetooth device batteries | 🟡 Apple HID peripherals |
| Multiple time zone clock | ✅ |
| Widgets: mini, line, bar, pie, text, speed, battery | ✅ bars, line, gauge, ring, text (monochrome) |
| Notifications and thresholds | ✅ |
| Update interval, Dock icon, launch at login | ✅ |
| Remote dashboard, macOS desktop widgets | ❌ by design: no account, no server |
</details>

## Privacy

Everything stays on your Mac. The only traffic Top Frame generates:

- ICMP / TCP probes and DNS queries to the hosts and resolvers you configure (defaults 1.1.1.1, 8.8.8.8, 9.9.9.9 and your system resolver);
- an HTTP request to `captive.apple.com` once a minute for portal detection (switch off in Settings);
- `api.ipify.org` every 10 minutes **only if** you turn on "Show public IP";
- `api.github.com` **only when** you press "Check for updates".

Changing DNS or flushing the cache goes through macOS's own administrator dialog. Top Frame never stores a password. The tray and UI processes talk over a Unix socket (mode 0600) in your per-user temp folder.

## Limits and honest notes

- **Hiding uses a private macOS 27 API** (`MenuBarClientCore` assessment mode, the same mechanism Dimble relies on). The call is accepted on macOS 27.2.1 and the Hidden / Revealed / All switching works, but the author could not look at the screen while developing (no screen-recording or accessibility access), so the visual result, including whether Top Frame's own items stay visible while others are hidden, is **unverified**. Hotkeys, `barwatch reveal` and `barwatch://reveal-all` always work even if the icons are gone. Apple may change the API in any point release, and it cannot be offered on older systems (the old "push icons off screen" trick no longer works on macOS 27). Hiding can only work per app, as in Dimble. Run from a bundled `.app`: an unbundled dev binary has no bundle id and hides its own items too.
- Some Control Center extras (AirDrop, Focus, a running timer) are removed by macOS itself while hiding is active and return when it ends.
- Notifications are delivered with `osascript`, so macOS attributes them to *Script Editor*.
- Wi-Fi network names need a one-time Location Services permission (macOS rule); Top Frame never reads your location. Fan control is not offered. On macOS 27 the CPU / Neural Engine / DRAM energy counters read zero for apps; GPU power and all clocks work.
- Apple Silicon first. Release builds are universal but only tested on arm64. Not notarized yet.
- Menu bar space is finite: macOS silently drops items that do not fit. Show fewer modules or use the Hide feature.

## Development

```bash
cargo test --manifest-path src-tauri/Cargo.toml --features custom-protocol
cargo run  --manifest-path src-tauri/Cargo.toml --features custom-protocol          # tray process
BARWATCH_DEBUG=1 cargo run ... -- --show                                           # + settings, logs status items
python3 -m http.server -d ui 8000   # then open http://localhost:8000/#mock to design the UI with fake data
```

See [CONTRIBUTING.md](CONTRIBUTING.md). `scripts/measure-ram.sh` reproduces the memory numbers above.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). Top Frame contains no code from Dimble (GPL-3.0), PingBar (MIT) or Stats (MIT); it reimplements their ideas in Rust. Thanks to their authors.

Barwatch is now called **Top Frame**.
