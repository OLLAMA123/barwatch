// Demo backend for previewing the UI in a plain browser: open index.html#mock (popover; also
// #mock-net, #mock-proc, #mock-tools) or #mock-settings / #mock-welcome. Never active inside the
// app (window.__TAURI__ exists there).
(() => {
  if (window.__TAURI__ || !location.hash.startsWith("#mock")) return;
  const h = location.hash.slice(6);
  window.__VIEW = h === "settings" || h === "welcome" ? "settings" : "popover";
  if (h === "welcome") window.__WELCOME = true;
  if (h.startsWith("focus-")) window.__FOCUS = h.slice(6);
  if (["net", "proc", "tools"].includes(h)) window.__TAB = h;
  let t = 0, cpu = 22, down = 4e5, up = 6e4;
  const H = { cpu: [], mem: [], gpu: [], down: [], up: [], p1: [], p2: [] };
  const push = (a, v) => { a.push(v); if (a.length > 90) a.shift(); };
  const walk = (v, lo, hi, s) => Math.min(hi, Math.max(lo, v + (Math.random() - 0.5) * s));
  for (let i = 0; i < 90; i++) tick();
  function tick() {
    t++; cpu = walk(cpu, 3, 95, 18); down = walk(down, 0, 9e6, 1.6e6); up = walk(up, 0, 1.4e6, 3e5);
    push(H.cpu, cpu); push(H.mem, walk(H.mem.at(-1) ?? 58, 50, 70, 2)); push(H.gpu, walk(H.gpu.at(-1) ?? 12, 0, 60, 14));
    push(H.down, down); push(H.up, up);
    push(H.p1, t % 29 === 0 ? null : walk(H.p1.at(-1) ?? 14, 9, 40, 6)); push(H.p2, walk(H.p2.at(-1) ?? 18, 12, 60, 8));
  }
  setInterval(tick, 1000);
  const sum = (host, hist) => { const ok = hist.filter(v => v != null);
    return { host, last: hist.at(-1), min: Math.min(...ok), avg: ok.reduce((a, b) => a + b, 0) / ok.length, max: Math.max(...ok),
      jitter: 2.4, loss: 100 * (hist.length - ok.length) / hist.length, samples: hist.length, hist: [...hist] }; };
  const GB = 1073741824;
  let settings = { bar: ["cpu", "mem", "ping"], bar_mode: "items", bar_labels: true, bar_interval_s: 2, widgets: { cpu: "line" }, ping_hosts: ["1.1.1.1", "8.8.8.8"], ping_interval_s: 2,
    ping_warn_ms: 200, loss_window: 50, loss_mode: "passive", active_interval_s: 30, active_burst: 5, dns_probe: true, captive_check: true, dns_auto_revert: false, public_ip: false,
    battery_interval_s: 0, bar_text_only: false, ui_keep_s: 5, update_check: true, lid: { action: "poweroff", delay_s: 1, when: "any", ignore_external: false, notify: false, dry_run: false, arm_at_launch: false, armed: false, hook_enabled: false, hook: "", hook_timeout_s: 5, cancel_on_open: true, sound: false, page_enabled: false, page_url: "", page_secs: 25 }, paused: false, dock_icon: false, material: "solid", awake: { display: true, notify: true, start_at_launch: false, low_battery: 15, on_power: false, apps: ["Xcode"], wifi: [], battery_above: 0, cpu_above: 0, lid: false, default_minutes: 0, end_action: "none", timer: false, max_temp_c: 0 }, clocks: ["America/New_York", "Europe/Berlin", "Asia/Tokyo"],
    alerts: { enabled: false, cpu_pct: 90, cpu_secs: 30, mem_critical: true, disk_free_pct: 10, battery_low: 20, battery_full: false, temp_c: 95, ping_ms: 0, loss_pct: 20, outage: true, captive: true, cooldown_min: 10 },
    hide: { enabled: false, auto_rehide_s: 10, visible: ["com.apple.Safari"], always_hidden: ["com.spotify.client"], system_items: [0, 1, 2, 3, 4, 5, 6, 7, 8], hover: false, hover_delay_ms: 300, middle_click: true, empty_click: false, click_away: true, chevron: true, chevron_style: "chevron" } };
  let awake = false, timer = null, hideMode = "all";
  const charge = { supported: true, limit: 80, limits: [80, 85, 90, 95, 100] };
  const lid = { supported: true, helper: false, armed: false, armed_left: null, pending_left: null, skip_next: false, action: "power off", log: ["14:02:11  armed: closing the lid will power off", "14:05:40  lid closed: ignored, an external display is connected"] };
  const api = {
    dash: () => ({ version: "0.12.0", paused: false, lid, awake, awake_left: awake ? 1500 : null, awake_trigger: awake, awake_why: "Claude Code is working", agents: [{ name: "Claude Code", pid: 4211, working: true }, { name: "OpenCode", pid: 5120, working: false }], awake_stats: [2, 5400], timer: timer ? [Math.max(1, timer - Math.floor(Date.now() / 1000)), 300] : null, hide: hideMode,
      outages: [{ start: Math.floor(Date.now() / 1000) - 7200, end: Math.floor(Date.now() / 1000) - 7100 }, { start: Math.floor(Date.now() / 1000) - 86400, end: Math.floor(Date.now() / 1000) - 86400 + 45 }],
      snap: {
      host: "MacBook-Pro", os: "macOS 27.2.1", uptime: 191000, cpu: H.cpu.at(-1), cpu_user: H.cpu.at(-1) * 0.7, cpu_system: H.cpu.at(-1) * 0.3, cpu_idle: 100 - H.cpu.at(-1),
      cores: Array.from({ length: 14 }, () => walk(H.cpu.at(-1), 1, 99, 50)), pcores: 10, ecores: 4,
      load: [2.31, 2.02, 1.88], cpu_hist: [...H.cpu], mem_used: 41 * GB, mem_total: 96 * GB, mem_app: 24 * GB, mem_wired: 6 * GB, mem_compressed: 11 * GB, mem_cached: 19 * GB, mem_free: 36 * GB,
      swap_used: 1.2 * GB, swap_total: 3 * GB, mem_pressure: 1, mem_hist: [...H.mem],
      gpu: H.gpu.at(-1), gpu_name: "Apple M3 Max", gpu_hist: [...H.gpu], gpu_temp: null, cpu_temp: 67.5, disk_used: 288 * GB, disk_total: 994 * GB, disk_read: 1.2e6, disk_write: 340e3,
      disks: [{ name: "Macintosh HD", mount: "/", used: 288 * GB, total: 994 * GB, removable: false }, { name: "Backup SSD", mount: "/Volumes/Backup", used: 410 * GB, total: 931 * GB, removable: true }],
      net_down: down, net_up: up, down_hist: [...H.down], up_hist: [...H.up], session_down: 3.2 * GB, session_up: 0.4 * GB, today_down: 8.9 * GB, today_up: 1.1 * GB, apps_today: [["Google Chrome", 4.1 * GB, 0.3 * GB], ["Claude", 1.2 * GB, 0.2 * GB], ["Steam", 2.0 * GB, 0.01 * GB], ["Safari", 0.4 * GB, 0.05 * GB]], apps_total: [7.7 * GB, 0.56 * GB],
      ifaces: [{ name: "en0", ips: ["192.168.1.24", "2a02:8109::24"] }],
      wifi: { on: true, ssid: null, rssi: -63, noise: -93, tx_rate: 288, channel: 44, band: 5, name_access: "ask" },
      battery: { percent: 83, charging: true, plugged: true, full: false, cycles: 497, health: 89.3, temp_c: null, adapter_watts: 96, watts: 38.6, minutes: 47 },
      cycles: { actual_cycles: 497, design_cycles: 1000, used_pct: 49.7, saved_cycles: 12.43, energy_wh: 666.2, ac_hours: 27.1, avg_ac_w: 24.6, per_30d: 110.3, today_saved: 0.16, tracked_days: 41.2, since: "2026-10-25", samples: 11842, reset_gaps: 3 },
      temps: [{ label: "PMU tdie1", c: 65.8 }, { label: "PMU tdie2", c: 68.3 }, { label: "PMU tdev1", c: 56.2 }, { label: "NAND CH0 temp", c: 43 }, { label: "gas gauge battery", c: 34 }],
      bluetooth: [{ name: "Magic Keyboard", percent: 72 }, { name: "Magic Trackpad", percent: 15 }],
      sensors: { fans: [{ rpm: 2410, min: 2317, max: 6898 }, { rpm: 0, min: 2502, max: 7450 }], power: [["System total", 18.4], ["Power adapter", 52.9], ["GPU", 0.18]], voltage: [["Power adapter", 19.5]], current: [["Power adapter", 2.7]], system_w: 18.4, cpu_mhz: [["Efficiency cores", 1648], ["Performance cores", 3204]], gpu_mhz: 444 } },
      ping: { targets: [sum("1.1.1.1", H.p1), sum("8.8.8.8", H.p2)],
        dns: [{ server: "192.168.1.1", ms: 6.2, system: true }, { server: "1.1.1.1", ms: 11.4, system: false }, { server: "8.8.8.8", ms: 14.9, system: false }, { server: "9.9.9.9", ms: null, system: false }],
        captive: { state: "ok", url: null }, public_ip: null } }),
    settings_get: () => settings, settings_set: ({ settings: s }) => (settings = s),
    settings_export: () => JSON.stringify(settings, null, 2), settings_import: () => settings, settings_reset: () => settings,
    procs: () => ({ cpu: [{ pid: 412, name: "WindowServer", cpu: 18.2, mem: 6.1e8, io: 0 }, { pid: 9921, name: "Xcode", cpu: 12.7, mem: 3.4e9, io: 1e6 }, { pid: 301, name: "kernel_task", cpu: 6.4, mem: 1.1e9, io: 0 }],
      mem: [{ pid: 9921, name: "Xcode", cpu: 12.7, mem: 3.4e9, io: 0 }, { pid: 5521, name: "Google Chrome", cpu: 3.1, mem: 2.2e9, io: 0 }, { pid: 412, name: "WindowServer", cpu: 18.2, mem: 6.1e8, io: 0 }],
      disk: [{ pid: 9921, name: "Xcode", cpu: 12.7, mem: 3.4e9, io: 4.2e6 }, { pid: 77, name: "mds_stores", cpu: 1, mem: 1e8, io: 1.1e6 }] }),
    procs_stop: () => null,
    top_net: () => [{ name: "Google Chrome", pid: 5521, bps: 2.4e6 }, { name: "Dropbox", pid: 88, bps: 3.1e5 }], top_energy: () => [{ name: "Xcode", pid: 9921, power: 41.2 }, { name: "WindowServer", pid: 412, power: 12.8 }],
    smart: () => "Verified", traceroute: ({ host }) => [{ n: 1, ip: "192.168.1.1", ms: 2.4 }, { n: 2, ip: null, ms: null }, { n: 3, ip: host, ms: 14.1 }],
    speed_test: () => new Promise((r) => setTimeout(() => r({ down_mbps: 582, up_mbps: 45, rtt_ms: 39, down_lat_ms: 141, up_lat_ms: 656, rpm: 91, grade: "F", iface: "en0", kind: "wifi", data_mb: 1245, wifi_link: 1441, wifi_rssi: -50, wifi_band: 5,
      verdict: "Wi-Fi is not the limit (link 1441 Mbit/s): this is what your internet line delivers. Latency jumps from 39 to 656 ms while uploading (bufferbloat, grade F): calls and games lag when the line is busy. Turn on SQM or Smart Queue in the router." }), 1500)),
    charge_get: () => charge, charge_set: ({ limit }) => Object.assign(charge, { limit }), charge_full: () => charge, wifi_power: () => null, wifi_name_access: () => "asked", update_check: () => ({ latest: "v0.7.0", url: "https://github.com/OLLAMA123/barwatch", newer: false }),
    dns_info: () => ({ servers: ["192.168.1.1"], service: "Wi-Fi", interface: "en0", presets: ["default", "cloudflare", "google", "quad9", "114dns", "dnscrypt-proxy"] }),
    dns_set: ({ preset }) => `DNS for Wi-Fi: ${preset}`, dns_set_custom: ({ servers }) => `DNS for Wi-Fi: ${servers}`, dns_flush: () => "DNS cache flushed",
    hide_status: () => ({ supported: true, active: false, mode: hideMode, backend: "assessment", note: "Experimental: hides the menu bar items of apps you do not keep visible. Uses a private macOS 27 API (same approach as Dimble)." }),
    hide_mode: ({ mode }) => { hideMode = mode; return { supported: true, active: mode !== "all", mode, backend: "assessment", note: "" }; },
    running_apps: () => [{ id: "com.apple.systemuiserver", name: "System extras (Siri, Time Machine, VPN…)" }, { id: "com.apple.Safari", name: "Safari" }, { id: "com.tailscale.ipn.macos", name: "Tailscale" }, { id: "com.spotify.client", name: "Spotify" }],
    lid_status: () => lid, lid_preview: () => Object.assign(lid, { pending_left: 5 }), lid_test: () => lid, lid_report: () => "Top Frame lid report (mock)", lid_arm: ({ minutes }) => Object.assign(lid, { armed: true, armed_left: minutes ? minutes * 60 : null }), lid_disarm: () => Object.assign(lid, { armed: false, armed_left: null, pending_left: null }),
    lid_skip: ({ on }) => Object.assign(lid, { skip_next: on }), lid_cancel: () => Object.assign(lid, { pending_left: null }), lid_hook_test: () => "The script finished in 0.2 s.", lid_helper_install: () => Object.assign(lid, { helper: true }), lid_helper_remove: () => Object.assign(lid, { helper: false, armed: false }), menubar_restart: () => "Restarted", update_install: () => "up to date", usage_history: () => ({ days: [["2026-11-24", 3.1e9, 4e8], ["2026-11-25", 5.2e9, 6e8], ["2026-11-26", 1.4e9, 2e8], ["2026-11-27", 8.8e9, 1.2e9], ["2026-11-28", 2.2e9, 3e8], ["2026-11-29", 6.1e9, 9e8]],
      app_days: [["2026-11-28", [["Google Chrome", 1.5e9, 1e8], ["Steam", 4e8, 1e7]]], ["2026-11-29", [["Claude", 2e9, 3e8], ["Google Chrome", 3e9, 2e8]]]] }),
    awake_set: ({ on }) => (awake = on), awake_start: () => (awake = true), awake_lid_set: ({ on, agents }) => { settings.awake[agents ? "agent_lid" : "lid"] = on; return on; }, timer_start: ({ secs }) => { timer = Math.floor(Date.now() / 1000) + secs; return null; }, timer_stop: () => { timer = null; return null; },
    icon_spacing_set: () => "Saved. Log out and back in to apply.", icon_spacing_get: () => 8, diagnostics: () => "Top Frame 0.7.0\nmacOS 27.2.1",
    autostart_get: () => false, autostart_set: () => null, open_url: () => null, open_settings: () => null, quit: () => null, open_menubar_settings: () => null,
  };
  window.__TAURI__ = { core: { invoke: async (name, a) => { const { cmd, args } = a || {}; return api[cmd || name] ? api[cmd || name](args || {}) : null; } } };
})();
