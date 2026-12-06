"use strict";
(() => {
  const VIEW = window.__VIEW === "settings" ? "settings" : "popover";
  const NS = "http://www.w3.org/2000/svg";
  const HIST = 90;
  const root = document.getElementById("root");

  // ------------------------------------------------------------ helpers
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => [...r.querySelectorAll(s)];
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };
  const wrapEl = (cls, ...kids) => { const d = el("div", cls); d.append(...kids); return d; };
  /** Builds an element from a trusted static template (never put data into these). */
  const tpl = (html) => { const d = document.createElement("div"); d.innerHTML = html.trim(); return d.firstElementChild; };
  const refs = (node) => { const r = {}; $$("[data-r]", node).forEach((n) => (r[n.dataset.r] = n)); return r; };
  const call = async (cmd, args) => {
    try { return await window.__TAURI__.core.invoke("rpc", { cmd, args: args || null }); } catch (e) { return { __error: String(e) }; }
  };
  /** Commands of the window process itself (not the tray process). */
  const native = (name) => { try { return window.__TAURI__.core.invoke(name).catch(() => {}); } catch (_) { return null; } };
  const closeWindow = () => native("close_window");
  const ok = (v) => v != null && !v.__error;
  const errText = (v) => (v && v.__error) || "Failed";
  // View preferences live in web storage, shared by the dashboard and the settings window.
  const pref = (k, d) => { try { return localStorage.getItem("bw-" + k) || d; } catch (_) { return d; } };
  const setPref = (k, v) => { try { localStorage.setItem("bw-" + k, v); } catch (_) { /* private mode */ } };
  const bits = pref("units", "bytes") === "bits", fahrenheit = pref("temp", "c") === "f";
  const tmp = (c, d = 0) => (fahrenheit ? (c * 9) / 5 + 32 : c).toFixed(d) + " °" + (fahrenheit ? "F" : "C");
  const rate = (b) => {
    let v = Math.max(0, b || 0) * (bits ? 8 : 1), i = 0; const base = bits ? 1000 : 1024;
    while (v >= base && i < 3) { v /= base; i++; }
    return (i === 0 || v >= 10 ? v.toFixed(0) : v.toFixed(1)) + (bits ? ["b", "Kb", "Mb", "Gb"] : ["B", "K", "M", "G"])[i];
  };
  const toast = (t) => { const e = $("#toast"); if (!e) return; e.textContent = t; e.classList.add("on"); clearTimeout(toast.t); toast.t = setTimeout(() => e.classList.remove("on"), 1300); };
  const size = (b) => { let v = Math.max(0, b || 0), i = 0; while (v >= 1024 && i < 4) { v /= 1024; i++; } return v.toFixed(i > 2 ? 1 : v >= 100 || i === 0 ? 0 : 1) + " " + ["B", "KB", "MB", "GB", "TB"][i]; };
  const gb = (b) => (b / 1073741824).toFixed(1) + " GB";
  const gbn = (b) => (b / 1073741824).toFixed(b >= 1.07e11 ? 0 : 1);
  const ms = (v) => (v == null || !isFinite(v) ? "—" : (v < 10 ? v.toFixed(1) : v.toFixed(0)) + " ms");
  const pct = (v) => Math.round(v || 0) + "%";
  const uptime = (s) => { const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60); return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : `${m}m`; };
  const mmss = (s) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  const dur = (s) => (s >= 3600 ? `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m` : s >= 60 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${s}s`);
  const clean = (n) => String(n).replace(/\.app$/i, "");
  /** "45" → 45 minutes; "18:30" or "6:30 pm" → minutes until that time (tomorrow if it has passed). 1-1440, else null. */
  function minutesFrom(text, now = new Date()) {
    const t = String(text).trim().toLowerCase();
    let m = null;
    if (/^\d{1,4}$/.test(t)) m = Number(t);
    else {
      const c = t.match(/^(\d{1,2})[:.](\d{2})\s*(am|pm)?$/);
      if (c) {
        let h = Number(c[1]); const min = Number(c[2]);
        if (c[3]) { if (h < 1 || h > 12) return null; h = (h % 12) + (c[3] === "pm" ? 12 : 0); }
        if (h > 23 || min > 59) return null;
        const at = new Date(now); at.setHours(h, min, 0, 0);
        if (at <= now) at.setDate(at.getDate() + 1);
        m = Math.round((at - now) / 60000);
      }
    }
    return m != null && m >= 1 && m <= 1440 ? m : null;
  }
  window.__minutesFrom = minutesFrom; // for the UI self-test
  const set = (node, t) => { if (node && node.textContent !== t) node.textContent = t; };
  /** Rebuilds `node`'s children only when `key` changed: no DOM churn on quiet ticks. */
  const swap = (node, key, build) => { if (node.dataset.k !== key) { node.dataset.k = key; node.replaceChildren(...build()); } };

  async function copyText(t) {
    try { await navigator.clipboard.writeText(t); return true; } catch (_) { /* fall through */ }
    const ta = el("textarea"); ta.value = t; ta.style.cssText = "position:fixed;opacity:0"; document.body.append(ta); ta.select();
    let done = false; try { done = document.execCommand("copy"); } catch (_) { /* ignore */ }
    ta.remove(); return done;
  }

  // ------------------------------------------------------------ icons (24px, stroked)
  const ICON = {
    gauge: '<path d="M4.6 17a8.5 8.5 0 1 1 14.8 0"/><path d="M12 13.5l3.6-4.2"/><circle cx="12" cy="14.6" r="1.2"/>',
    globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.9 3 2.9 15 0 18M12 3c-2.9 3-2.9 15 0 18"/>',
    list: '<path d="M9 6h11M9 12h11M9 18h11"/><circle cx="4.6" cy="6" r=".9"/><circle cx="4.6" cy="12" r=".9"/><circle cx="4.6" cy="18" r=".9"/>',
    sliders: '<path d="M4 6h7M17 6h3M4 12h3M13 12h7M4 18h9M19 18h1"/><circle cx="14" cy="6" r="2.2"/><circle cx="10" cy="12" r="2.2"/><circle cx="16" cy="18" r="2.2"/>',
    cpu: '<rect x="6.5" y="6.5" width="11" height="11" rx="2.5"/><path d="M9.5 3v3.5M14.5 3v3.5M9.5 17.5V21M14.5 17.5V21M3 9.5h3.5M3 14.5h3.5M17.5 9.5H21M17.5 14.5H21"/>',
    mem: '<rect x="2.5" y="7" width="19" height="9" rx="2"/><path d="M6.5 16v2.5M10.5 16v2.5M14.5 16v2.5M18.5 16v2.5M6.5 10.5v2M10.5 10.5v2M14.5 10.5v2M18.5 10.5v2"/>',
    gpu: '<rect x="2.5" y="6.5" width="19" height="11" rx="2.5"/><circle cx="9" cy="12" r="2.8"/><path d="M15 10.2h3M15 13.8h3"/>',
    disk: '<rect x="3" y="4.5" width="18" height="15" rx="3.2"/><path d="M3 14h18"/><circle cx="17.2" cy="16.9" r=".8"/>',
    net: '<path d="M8 20V5M8 5L4.8 8.2M8 5l3.2 3.2M16 4v15M16 19l-3.2-3.2M16 19l3.2-3.2"/>',
    wifi: '<path d="M2.6 9.2a14 14 0 0 1 18.8 0M5.7 12.6a9.4 9.4 0 0 1 12.6 0M8.9 16a4.8 4.8 0 0 1 6.2 0"/><circle cx="12" cy="19.2" r="1.1"/>',
    batt: '<rect x="2.5" y="7" width="17" height="10" rx="2.6"/><path d="M22 10.4v3.2M6 10.5v3"/>',
    temp: '<path d="M10 14.4V5.2a2 2 0 0 1 4 0v9.2a4 4 0 1 1-4 0z"/>',
    bt: '<path d="M7 7.5l10 9-5 4.2V3.3L17 7.5l-10 9"/>',
    clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5.2l3.2 1.9"/>',
    gear: '<circle cx="12" cy="12" r="3.2"/><path d="M12 2.8v2.5M12 18.7v2.5M2.8 12h2.5M18.7 12h2.5M5.5 5.5l1.8 1.8M16.7 16.7l1.8 1.8M5.5 18.5l1.8-1.8M16.7 7.3l1.8-1.8"/>',
    pause: '<path d="M9 6v12M15 6v12"/>',
    play: '<path d="M8 5.5v13l10.5-6.5z"/>',
    laptop: '<rect x="4.5" y="5" width="15" height="10.5" rx="1.6"/><path d="M2.5 19h19"/>',
    power: '<path d="M12 3v8.5"/><path d="M6.6 6.9a8 8 0 1 0 10.8 0"/>',
    bell: '<path d="M6 16.5V11a6 6 0 1 1 12 0v5.5l1.6 2H4.4z"/><path d="M10 21a2.2 2.2 0 0 0 4 0"/>',
    eyeoff: '<path d="M3.5 3.5l17 17"/><path d="M10.7 5.1c.4-.1.8-.1 1.3-.1 5 0 8.4 3.9 9.5 7a14.5 14.5 0 0 1-2.6 3.8M6.2 6.9C4.4 8.3 3.2 10.2 2.5 12c1.1 3.1 4.5 7 9.5 7 1.4 0 2.7-.3 3.8-.8"/>',
    archive: '<rect x="3" y="4" width="18" height="5" rx="1.6"/><path d="M5 9v9a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V9M10 13h4"/>',
    info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5.5M12 7.6v.1"/>',
    menubar: '<rect x="2.5" y="4" width="19" height="16" rx="2.6"/><path d="M2.5 8.6h19M6.5 6.3h.1M9.3 6.3h.1"/>',
    activity: '<path d="M3 12h4l3-8 4 16 3-8h4"/>',
  };
  const icon = (name) => `<svg class="ic" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">${ICON[name] || ""}</svg>`;
  const badge = (name, a, b) => `<div class="ib" style="--a:var(${a});--b:var(${b})">${icon(name)}</div>`;

  // ------------------------------------------------------------ small components
  let gid = 0;
  function ringEl(a, b) {
    const id = "rg" + ++gid, C = 2 * Math.PI * 38;
    const e = tpl(`<div class="ring"><svg viewBox="0 0 92 92"><defs><linearGradient id="${id}" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="var(${a})"/><stop offset="1" stop-color="var(${b})"/></linearGradient></defs><circle class="trk" cx="46" cy="46" r="38"/><circle class="prg" cx="46" cy="46" r="38" stroke="url(#${id})" stroke-dasharray="${C}" stroke-dashoffset="${C}" transform="rotate(-90 46 46)"/></svg><div class="mid"><b data-r="v"></b><small data-r="s"></small></div></div>`);
    const r = refs(e), prg = $(".prg", e);
    e.set = (frac, big, unit, small) => {
      prg.style.strokeDashoffset = C * (1 - Math.min(1, Math.max(0, frac || 0)));
      r.v.innerHTML = ""; r.v.append(document.createTextNode(big)); if (unit) r.v.append(el("i", "", unit));
      set(r.s, small || "");
    };
    return e;
  }
  function sparkEl(color) {
    const id = "sg" + ++gid;
    const w = el("div", "sparkwrap"); w.style.setProperty("--c", color);
    const svg = document.createElementNS(NS, "svg");
    svg.setAttribute("class", "spark"); svg.setAttribute("viewBox", "0 0 180 40"); svg.setAttribute("preserveAspectRatio", "none");
    svg.innerHTML = `<defs><linearGradient id="${id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="currentColor" stop-opacity=".34"/><stop offset="1" stop-color="currentColor" stop-opacity="0"/></linearGradient></defs><path class="area" fill="url(#${id})"/><path class="line"/><g class="marks"></g>`;
    const dot = el("i", "dot"); w.append(svg, dot);
    const area = $(".area", svg), line = $(".line", svg), marks = $(".marks", svg);
    w.set = (vals, max, small) => {
      svg.setAttribute("class", "spark" + (small ? " sm" : ""));
      const W = 180, H = 40, step = W / (HIST - 1), n = vals.length;
      const top = max || Math.max(1, ...vals.filter((v) => v != null));
      const x = (i) => W - (n - 1 - i) * step, y = (v) => H - 3 - (Math.min(v, top) / top) * (H - 8);
      let l = "", a = "", m = "", seg = [], last = null;
      const pt = (p) => p[0].toFixed(1) + " " + p[1].toFixed(1);
      const flush = () => { if (seg.length) { l += "M" + seg.map(pt).join("L"); a += `M${seg[0][0].toFixed(1)} ${H}L` + seg.map(pt).join("L") + `L${seg[seg.length - 1][0].toFixed(1)} ${H}Z`; } seg = []; };
      vals.forEach((v, i) => { if (v == null) { flush(); m += `<line x1="${x(i).toFixed(1)}" x2="${x(i).toFixed(1)}" y1="${H - 11}" y2="${H}"/>`; } else { seg.push([x(i), y(v)]); last = [x(i), y(v)]; } });
      flush();
      line.setAttribute("d", l); area.setAttribute("d", a); marks.innerHTML = m;
      if (last) { dot.style.left = (100 * last[0]) / W + "%"; dot.style.top = (100 * last[1]) / H + "%"; dot.hidden = false; } else dot.hidden = true;
    };
    return w;
  }
  const kvEl = (pairs) => { const d = el("div", "kv"); pairs.filter(Boolean).forEach(([k, v]) => d.append(el("span", "", k), el("span", "", v))); return d; };
  const listEl = (rows) => { const d = el("div", "list"); rows.forEach(([a, b]) => { const r = el("div", "li"); r.append(el("span", "", a), el("span", "", b)); d.append(r); }); return d; };
  const chip = (text, kind) => el("span", "chip" + (kind ? " " + kind : ""), text);
  const btn = (text, fn, cls, ico) => { const b = tpl(`<button class="btn${cls ? " " + cls : ""}">${ico ? icon(ico) : ""}<span></span></button>`); $("span", b).textContent = text; b.addEventListener("click", () => fn(b)); return b; };
  const liRow = (a, b) => { const r = el("div", "li"); r.append(el("span", "", a), el("span", "", b)); return r; };
  const card = (title, ico, a, b, right) => {
    const c = tpl(`<section class="card" style="--a:var(${a});--b:var(${b});--c:var(${a})"><div class="ch">${badge(ico, a, b)}<div class="ct"></div><div class="grow"></div><div class="cv" data-r="cv"></div></div></section>`);
    $(".ct", c).textContent = title; const r = refs(c); if (right != null) r.cv.textContent = right; c.cv = r.cv; return c;
  };
  const bar = (frac, a, b) => { const x = el("div", "bar"), i = el("i"); i.style.width = Math.min(100, Math.max(0, frac * 100)) + "%"; if (a) i.style.setProperty("--a", `var(${a})`); if (b) i.style.setProperty("--b", `var(${b})`); x.append(i); return x; };
  const stackEl = () => el("div", "stack");
  const legendEl = () => el("div", "legend");

  // ------------------------------------------------------------ simple view tiles (dashboard + settings)
  const lvl = (v, warn = 70, bad = 90) => (v >= bad ? "bad" : v >= warn ? "warn" : "");
  const hm = (m) => `${Math.floor(m / 60)}h ${m % 60}m`;
  // [id, label, (snapshot, dash) => [value, detail, "" | "warn" | "bad"] or null when there is no data]
  const TILES = [
    ["cpu", "CPU", (s) => [pct(s.cpu), `${pct(s.cpu_user)} user · ${pct(s.cpu_system)} system`, lvl(s.cpu)]],
    ["mem", "Memory", (s) => [pct((100 * s.mem_used) / Math.max(1, s.mem_total)), `${gbn(s.mem_used)} of ${gbn(s.mem_total)} GB`, s.mem_pressure >= 3 ? "bad" : s.mem_pressure === 2 ? "warn" : ""]],
    ["gpu", "GPU", (s) => (s.gpu == null ? null : [pct(s.gpu), s.gpu_temp != null ? tmp(s.gpu_temp) : s.gpu_name || "Graphics", lvl(s.gpu)])],
    ["disk", "Disk", (s) => { const p = (100 * s.disk_used) / Math.max(1, s.disk_total); return [pct(p), `${gbn(Math.max(0, s.disk_total - s.disk_used))} GB free`, lvl(p, 85, 95)]; }],
    ["batt", "Battery", (s) => { const b = s.battery; if (!b) return null; const low = !b.plugged && b.percent <= 10 ? "bad" : !b.plugged && b.percent <= 20 ? "warn" : ""; return [pct(b.percent), b.full ? "Charged" : b.charging ? (b.minutes != null ? hm(b.minutes) + " to full" : "Charging") : b.plugged ? "Plugged in" : b.minutes != null ? hm(b.minutes) + " left" : "On battery", low]; }],
    ["ping", "Ping", (s, d) => { const t = d.ping.targets[0]; if (!t) return null; return [ms(t.last), t.loss >= 1 ? `${t.loss.toFixed(0)}% loss` : t.host, t.last == null && t.samples ? "bad" : t.loss > 5 || t.last > 150 ? "warn" : ""]; }],
    ["down", "Download", (s) => [rate(s.net_down) + "/s", "Today " + size(s.today_down), ""]],
    ["up", "Upload", (s) => [rate(s.net_up) + "/s", "Today " + size(s.today_up), ""]],
    ["temp", "CPU temp", (s) => (s.cpu_temp == null ? null : [tmp(s.cpu_temp), "", lvl(s.cpu_temp, 85, 95)])],
    ["wifi", "Wi-Fi", (s) => { const w = s.wifi; return w && w.on && w.rssi ? [w.rssi + " dBm", w.ssid || (w.band ? w.band + " GHz" : ""), w.rssi < -75 ? "warn" : ""] : null; }],
    ["power", "Power", (s) => (s.sensors && s.sensors.system_w != null ? [s.sensors.system_w.toFixed(0) + " W", "Whole Mac", ""] : null)],
    ["fan", "Fans", (s) => { const f = s.sensors && s.sensors.fans; if (!f || !f.length) return null; const r = Math.max(...f.map((x) => x.rpm)); return [r > 0 ? r.toFixed(0) + " rpm" : "Off", f.length > 1 ? f.length + " fans" : "", ""]; }],
    ["load", "Load", (s) => [s.load[0].toFixed(2), "1-minute average", ""]],
    ["uptime", "Uptime", (s) => (s.uptime ? [uptime(s.uptime), "Since the last restart", ""] : null)],
  ];
  const TILE_DEFAULT = "cpu,mem,gpu,disk,batt,ping,down,up";
  // Cards of the detailed view, by menu bar module id (the first word of data-m).
  const CARDS = [["cpu", "CPU"], ["mem", "Memory"], ["net", "Network"], ["wifi", "Wi-Fi"], ["disk", "Disk"], ["batt", "Battery"], ["gpu", "GPU"], ["temp", "Sensors"], ["power", "Power & fans"], ["bt", "Bluetooth"], ["clock", "Clocks"]];

  // ------------------------------------------------------------ popover
  let tab = "ov", procTimer = null, netInit = false, lastDash = null, smart = null, sensorsOpen = false, procsMoreBuilt = false;
  const tools = {}, ov = {};
  const TABS = ["ov", "net", "proc", "tools"];
  const volEls = new Map();

  const brandLogo = `<picture class="brand-logo"><source media="(prefers-color-scheme: dark)" srcset="logo-dark.png"><img src="logo.png" alt=""></picture>`;

  function buildPopover() {
    document.body.classList.remove("solid");
    document.documentElement.dataset.m = window.__MATERIAL || ""; // native backdrop: glass | frosted | solid
    root.innerHTML = `<div class="app">
      <header class="hd">${brandLogo}<div class="ttl"><b>Top Frame</b><span id="sub">Starting…</span></div><div class="status off" id="status"><i></i><span id="status-txt">…</span></div></header>
      <nav class="seg" id="tabs" role="tablist"><i class="thumb"></i>
        <button role="tab" data-t="ov" class="on">${icon("gauge")}Overview</button>
        <button role="tab" data-t="net">${icon("globe")}Network</button>
        <button role="tab" data-t="proc">${icon("list")}Processes</button>
        <button role="tab" data-t="tools">${icon("sliders")}Tools</button></nav>
      <main><section class="pane on" id="p-ov"></section><section class="pane" id="p-net"></section><section class="pane" id="p-proc"></section><section class="pane" id="p-tools"></section></main>
      <footer class="ft"><button class="btn" id="b-set">${icon("gear")}Settings</button><button class="btn" id="b-pause"></button><span class="sp"></span><button class="btn" id="b-quit">${icon("power")}Quit</button></footer><div class="toast" id="toast"></div></div>`;
    $$("#tabs button").forEach((b) => b.addEventListener("click", () => selectTab(b.dataset.t)));
    $("#b-set").addEventListener("click", () => call("open_settings"));
    $("#b-quit").addEventListener("click", () => call("quit"));
    $("#b-pause").addEventListener("click", async () => { const s = await call("settings_get"); if (ok(s)) await call("settings_set", { settings: { ...s, paused: !s.paused } }); });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" || (e.metaKey && e.key.toLowerCase() === "w")) closeWindow();
      if (e.metaKey && e.key >= "1" && e.key <= "4") { e.preventDefault(); selectTab(TABS[+e.key - 1]); }
      if (e.metaKey && e.key === ",") { e.preventDefault(); call("open_settings"); }
      if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && document.activeElement && document.activeElement.closest("#tabs")) {
        const i = (TABS.indexOf(tab) + (e.key === "ArrowRight" ? 1 : TABS.length - 1)) % TABS.length;
        selectTab(TABS[i]); $(`#tabs button[data-t=${TABS[i]}]`).focus();
      }
    });
    buildOverview(); buildNetwork(); buildTools();
    selectTab(window.__TAB && TABS.includes(window.__TAB) ? window.__TAB : "ov", true);
  }

  function selectTab(t, instant) {
    tab = t;
    if (t === "tools" && tools.loadApps) tools.loadApps();
    const i = TABS.indexOf(t);
    $$("#tabs button").forEach((b) => { const on = b.dataset.t === t; b.classList.toggle("on", on); b.setAttribute("aria-selected", on); });
    const thumb = $("#tabs .thumb");
    if (instant) thumb.style.transition = "none";
    thumb.style.transform = `translateX(${i * 100}%)`;
    if (!instant) { thumb.classList.remove("go"); void thumb.offsetWidth; thumb.classList.add("go"); } // the lens stretches as it slides
    if (instant) requestAnimationFrame(() => (thumb.style.transition = ""));
    $$(".pane").forEach((p) => { p.classList.remove("enter"); p.classList.toggle("on", p.id === "p-" + t); });
    // Fade in on tab switches only: the very first show must never wait for an animation.
    if (!instant) { const p = $("#p-" + t); void p.offsetWidth; p.classList.add("enter"); }
    clearInterval(procTimer);
    if (t === "proc") { pollProcs(); procTimer = setInterval(pollProcs, 2000); } else call("procs_stop");
    if (t === "net" && !netInit) { netInit = true; loadDns(); }
    if (lastDash) render(lastDash);
  }

  // ---- Overview (built once, updated in place so rings and bars animate)
  function buildOverview() {
    const p = $("#p-ov");

    ov.cpu = tpl(`<section class="card" style="--a:var(--cpu-a);--b:var(--cpu-b);--c:var(--cpu-a)"><div class="ch">${badge("cpu", "--cpu-a", "--cpu-b")}<div class="ct">CPU</div><div class="grow"></div><div class="cv mut" data-r="cores">—</div></div>
      <div class="hero"><div data-r="ring"></div><div><div class="sub" data-r="split">—</div><div data-r="sw"></div>
        <div class="stats3"><div><small>Load</small><b data-r="load">—</b></div><div><small>Temp</small><b data-r="temp">—</b></div><div><small>Uptime</small><b data-r="up">—</b></div></div></div></div>
      <div class="coreswrap" data-r="coreswrap"></div></section>`);
    ov.cpu.r = refs(ov.cpu); ov.cpu.ring = ringEl("--cpu-a", "--cpu-b"); ov.cpu.r.ring.replaceWith(ov.cpu.ring);
    ov.cpu.spark = sparkEl("var(--cpu-a)"); ov.cpu.r.sw.replaceWith(ov.cpu.spark);

    ov.mem = tpl(`<section class="card" style="--a:var(--mem-a);--b:var(--mem-b);--c:var(--mem-a)"><div class="ch">${badge("mem", "--mem-a", "--mem-b")}<div class="ct">Memory</div><div class="grow"></div><div class="cv mut" data-r="tot">—</div></div>
      <div class="hero"><div data-r="ring"></div><div><div class="sub" data-r="line">—</div><div class="stack" data-r="stack"></div><div class="legend" data-r="legend"></div></div></div>
      <div class="row small" style="margin-top:9px"><span class="mut" data-r="swap">—</span><span data-r="chip"></span></div><div data-r="sw" style="margin-top:6px"></div></section>`);
    ov.mem.r = refs(ov.mem); ov.mem.ring = ringEl("--mem-a", "--mem-b"); ov.mem.r.ring.replaceWith(ov.mem.ring);
    ov.mem.spark = sparkEl("var(--mem-a)"); ov.mem.r.sw.replaceWith(ov.mem.spark);

    ov.net = tpl(`<section class="card" style="--a:var(--net-a);--b:var(--net-b);--c:var(--net-a)"><div class="ch">${badge("net", "--net-a", "--net-b")}<div class="ct">Network</div><div class="grow"></div><div class="cv mut small" data-r="if">—</div></div>
      <div class="pair"><div><div class="lbl">↓ Download</div><div class="big" data-r="down">—</div><div data-r="sd"></div></div><div style="--c:var(--up-a)"><div class="lbl">↑ Upload</div><div class="big" data-r="up">—</div><div data-r="su"></div></div></div>
      <div data-r="kv"></div></section>`);
    ov.net.r = refs(ov.net); ov.net.sd = sparkEl("var(--net-a)"); ov.net.su = sparkEl("var(--up-a)");
    ov.net.r.sd.replaceWith(ov.net.sd); ov.net.r.su.replaceWith(ov.net.su);

    ov.wifi = card("Wi-Fi", "wifi", "--wifi-a", "--wifi-b", ""); ov.wifi.hidden = true;
    {
      const w = ov.wifi, sw = el("input", "sw sm"); sw.type = "checkbox"; sw.title = "Turn Wi-Fi on or off"; sw.setAttribute("aria-label", "Wi-Fi");
      sw.addEventListener("change", async () => {
        const on = sw.checked; sw.disabled = true; const r = await call("wifi_power", { on }); sw.disabled = false;
        if (r != null && !ok(r)) { sw.checked = !on; toast(errText(r)); } else toast(on ? "Wi-Fi on" : "Wi-Fi off");
      });
      w.cv.replaceWith(sw); w.sw = sw;
      w.body = tpl(`<div><div class="wf"><span class="signal lg" data-r="sig"><i></i><i></i><i></i><i></i></span><div class="wfn"><b data-r="name"></b><small data-r="meta"></small></div><span data-r="q"></span></div><div data-r="kv"></div></div>`);
      w.r = refs(w.body); w.append(w.body);
    }
    ov.disk = card("Disk", "disk", "--disk-a", "--disk-b", ""); ov.disk.vols = el("div"); ov.disk.extra = el("div"); ov.disk.append(ov.disk.vols, ov.disk.extra);
    ov.batt = card("Battery", "batt", "--batt-a", "--batt-b", ""); ov.batt.hidden = true; ov.batt.body = el("div"); ov.batt.append(ov.batt.body);
    ov.gpu = card("GPU", "gpu", "--gpu-a", "--gpu-b", ""); ov.gpu.hidden = true; ov.gpu.spark = sparkEl("var(--gpu-a)"); ov.gpu.extra = el("div"); ov.gpu.append(ov.gpu.spark, ov.gpu.extra);
    ov.sens = card("Sensors", "temp", "--temp-a", "--temp-b", ""); ov.sens.hidden = true; ov.sens.body = el("div"); ov.sens.append(ov.sens.body);
    ov.pwr = card("Power & fans", "power", "--batt-a", "--temp-a", ""); ov.pwr.hidden = true; ov.pwr.body = el("div"); ov.pwr.append(ov.pwr.body);
    ov.bt = card("Bluetooth", "bt", "--net-b", "--cpu-b", ""); ov.bt.hidden = true; ov.bt.body = el("div"); ov.bt.append(ov.bt.body);
    ov.clk = card("Clocks", "clock", "--misc-a", "--misc-b", ""); ov.clk.hidden = true; ov.clk.body = el("div"); ov.clk.append(ov.clk.body);
    // Menu bar module ids, so a click on a menu bar item can open its card.
    Object.entries({ cpu: ov.cpu, mem: ov.mem, net: ov.net, wifi: ov.wifi, disk: ov.disk, batt: ov.batt, gpu: ov.gpu, temp: ov.sens, "power fan": ov.pwr, bt: ov.bt, clock: ov.clk }).forEach(([k, c]) => (c.dataset.m = k));
    // Simple (just the numbers) or Detailed (cards with graphs); Customize picks the tiles and cards.
    ov.view = el("div", "viewbar");
    const vbtn = (v, label) => { const b = el("button", "", label); b.dataset.v = v; b.addEventListener("click", () => { setPref("view", v); if (lastDash) render(lastDash); }); return b; };
    ov.vseg = wrapEl("vseg", vbtn("simple", "Simple"), vbtn("detailed", "Detailed"));
    const cust = el("button", "link", "Customize"); cust.addEventListener("click", () => call("open_settings", { section: "dashboard" }));
    // Copy the numbers as one line, e.g. for a chat or a bug report.
    const copy = el("button", "link", "Copy"); copy.title = "Copy these numbers as text";
    copy.addEventListener("click", async () => { if (!lastDash) return; toast((await copyText(tileText(lastDash))) ? "Copied" : "Could not copy"); });
    ov.view.append(ov.vseg, el("span", "grow"), copy, cust);
    ov.tiles = el("section", "tiles");
    p.append(ov.view, ov.tiles, ov.cpu, ov.mem, ov.net, ov.wifi, ov.disk, ov.batt, ov.gpu, ov.sens, ov.pwr, ov.bt, ov.clk);
  }

  /** Applies the view preference; true for the simple view. Read every tick: the settings window may change it. */
  function applyView() {
    const simple = pref("view", "detailed") === "simple", off = pref("cards", "");
    const p = $("#p-ov"), key = (simple ? "s" : "d") + off;
    if (p.dataset.view !== key) {
      p.dataset.view = key;
      p.classList.toggle("simple", simple);
      $$("button", ov.vseg).forEach((b) => { const on = (b.dataset.v === "simple") === simple; b.classList.toggle("on", on); b.setAttribute("aria-pressed", on); });
      const hidden = off.split(",");
      $$("#p-ov > .card").forEach((c) => c.classList.toggle("off", hidden.includes(c.dataset.m.split(" ")[0])));
    }
    return simple;
  }

  const tileRows = (d) => { const want = pref("tiles", TILE_DEFAULT).split(","); return TILES.filter(([id]) => want.includes(id)).map(([id, label, f]) => [id, label, f(d.snap, d)]).filter((r) => r[2]); };
  const tileText = (d) => tileRows(d).map(([, label, [big]]) => `${label} ${big}`).join(" · ");
  // A tile opens the card (or tab) with the details.
  const TILE_CARD = { down: "net", up: "net", load: "cpu", uptime: "cpu", fan: "power" };
  function openTile(id) {
    if (id === "ping") { selectTab("net"); return; }
    setPref("view", "detailed");
    if (lastDash) render(lastDash);
    focusModule(TILE_CARD[id] || id);
  }

  function updateTiles(d) {
    const rows = tileRows(d);
    ov.tiles.classList.toggle("compact", pref("tilesize", "") === "compact");
    swap(ov.tiles, rows.map((r) => r[0]).join() || "-", () => rows.length
      ? rows.map(([id, label]) => {
        const t = tpl(`<button class="tile"><small></small><b></b><span></span></button>`); t.dataset.id = id; t.firstChild.textContent = label;
        t.title = id === "ping" ? "Open the Network tab" : "Show the details"; t.addEventListener("click", () => openTile(id)); return t;
      })
      : [el("div", "sub", "No tiles picked. Use Customize to choose them.")]);
    rows.forEach(([, , [big, small, lv]], i) => {
      const t = ov.tiles.children[i]; set(t.children[1], big); set(t.children[2], small || "");
      const cls = "tile" + (lv ? " " + lv : ""); if (t.className !== cls) t.className = cls;
    });
  }

  /** Opened from a menu bar item: show that module's tab and card, with a short highlight. */
  function focusModule(m) {
    if (!/^[a-z]+$/.test(m)) return;
    if (m === "search") {
      selectTab("tools", true);
      setTimeout(() => { if (tools.hideFind) { tools.hideFind.scrollIntoView({ block: "center" }); tools.hideFind.focus(); tools.hideFind.select(); } }, 60);
      return;
    }
    const tab = { ping: "net", timer: "tools" }[m];
    if (tab) { selectTab(tab, true); return; }
    if (pref("view", "detailed") === "simple") {
      const t = $(`#p-ov .tile[data-id=${m === "net" ? "down" : m}]`);
      if (t) { t.classList.add("flash"); setTimeout(() => t.classList.remove("flash"), 1300); }
      return;
    }
    const c = $(`#p-ov [data-m~=${m}]`);
    if (!c || c.hidden) return;
    c.scrollIntoView({ block: "start" });
    c.classList.add("flash"); setTimeout(() => c.classList.remove("flash"), 1300);
  }

  const SENSOR_GROUPS = [
    ["CPU cores", (l) => l.includes("tdie") || l.includes("cpu"), "avg"],
    ["Power management", (l) => l.includes("tdev") || l.includes("tcal"), "max"],
    ["SSD", (l) => l.includes("nand"), "max"],
    ["Battery", (l) => l.includes("battery"), "max"],
    ["GPU", (l) => l.includes("gpu"), "avg"],
  ];
  function sensorRows(temps) {
    const used = new Set(), rows = [];
    SENSOR_GROUPS.forEach(([name, test, how]) => {
      const m = temps.filter((t) => test(t.label.toLowerCase()));
      m.forEach((t) => used.add(t));
      if (m.length) { const v = how === "avg" ? m.reduce((a, t) => a + t.c, 0) / m.length : Math.max(...m.map((t) => t.c)); rows.push([name, tmp(v)]); }
    });
    temps.filter((t) => !used.has(t)).forEach((t) => rows.push([t.label, tmp(t.c)]));
    return rows;
  }

  function updateOverview(d) {
    if (applyView()) { updateTiles(d); return; } // the simple view skips all the graphs
    const s = d.snap;
    // CPU
    const c = ov.cpu, cr = c.r;
    c.ring.set(s.cpu / 100, String(Math.round(s.cpu)), "%", "CPU");
    set(cr.split, `User ${pct(s.cpu_user)} · System ${pct(s.cpu_system)} · Idle ${pct(s.cpu_idle)}`);
    c.spark.set(s.cpu_hist, 100);
    set(cr.load, s.load[0].toFixed(2)); cr.load.parentElement.title = "Load average 1 / 5 / 15 min: " + s.load.map((v) => v.toFixed(2)).join(" / "); set(cr.temp, s.cpu_temp != null ? tmp(s.cpu_temp) : "—"); set(cr.up, s.uptime ? uptime(s.uptime) : "—");
    set(cr.cores, s.cores.length ? `${s.cores.length} cores` : "");
    if (s.cores.length) {
      const groups = s.ecores && s.pcores && s.ecores + s.pcores === s.cores.length ? [["Efficiency", s.cores.slice(0, s.ecores), "e"], ["Performance", s.cores.slice(s.ecores), "p"]] : [["Cores", s.cores, "e"]];
      if (cr.coreswrap.children.length !== groups.length || +cr.coreswrap.dataset.n !== s.cores.length) {
        cr.coreswrap.dataset.n = s.cores.length;
        cr.coreswrap.replaceChildren(...groups.map(([name, cs, k]) => { const g = el("div", "coregroup"); g.style.flex = cs.length + " 1 0"; g.append(el("small", "", `${name} · ${cs.length}`)); const cores = el("div", "cores " + k); cs.forEach(() => cores.append(el("i"))); g.append(cores); return g; }));
      }
      let idx = 0;
      $$(".cores i", cr.coreswrap).forEach((i) => { i.style.height = Math.max(3, (s.cores[idx++] / 100) * 26) + "px"; });
    }

    // Memory
    const m = ov.mem, mr = m.r, mp = (100 * s.mem_used) / Math.max(1, s.mem_total);
    m.ring.set(mp / 100, String(Math.round(mp)), "%", "Used");
    set(mr.tot, `${gbn(s.mem_used)} of ${gbn(s.mem_total)} GB`);
    set(mr.line, `${gb(s.mem_free + s.mem_cached)} available`);
    const parts = [["App", s.mem_app, "--s1"], ["Wired", s.mem_wired, "--s2"], ["Compressed", s.mem_compressed, "--s3"], ["Cached", s.mem_cached, "--s4"], ["Free", s.mem_free, "--track"]];
    if (!mr.stack.children.length) { parts.forEach(([, , col]) => { const i = el("i"); i.style.background = `var(${col})`; mr.stack.append(i); }); parts.slice(0, 4).forEach(([n, , col]) => { const sp = el("span"); const dot = el("i"); dot.style.background = `var(${col})`; sp.append(dot, el("b", "", ""), document.createTextNode("")); sp.lastChild.textContent = n; mr.legend.append(sp); }); }
    [...mr.stack.children].forEach((i, k) => (i.style.width = (100 * parts[k][1]) / Math.max(1, s.mem_total) + "%"));
    [...mr.legend.children].forEach((sp, k) => { sp.children[1].textContent = gb(parts[k][1]) + " "; sp.children[1].style.fontWeight = 600; sp.children[1].style.color = "var(--fg)"; });
    set(mr.swap, s.swap_total ? `Swap ${gb(s.swap_used)} of ${gb(s.swap_total)}` : "No swap in use");
    const pr = ["", "Pressure normal", "Pressure rising", "Pressure critical"][s.mem_pressure];
    mr.chip.replaceChildren(...(pr ? [chip(pr, s.mem_pressure === 2 ? "warn" : s.mem_pressure === 3 ? "bad" : "")] : []));
    m.spark.set(s.mem_hist, 100, true);

    // Network
    const n = ov.net, nr = n.r;
    set(nr["if"], s.ifaces.length ? `${s.ifaces[0].name} · ${s.ifaces[0].ips[0]}` : "offline");
    const unit = (b) => { const [, v, u] = rate(b).match(/^([\d.]+)(.*)$/); return [v, u + "/s"]; };
    for (const [k, b] of [["down", s.net_down], ["up", s.net_up]]) { const [v, u] = unit(b); nr[k].replaceChildren(document.createTextNode(v), el("i", "", u)); }
    n.sd.set(s.down_hist, 0, true); n.su.set(s.up_hist, 0, true);
    const usage = [["Today", `↓ ${size(s.today_down)}   ↑ ${size(s.today_up)}`], ["Since launch", `↓ ${size(s.session_down)}   ↑ ${size(s.session_up)}`]];
    swap(nr.kv, usage.join(), () => [kvEl(usage)]);

    // Wi-Fi
    ov.wifi.hidden = !s.wifi;
    if (s.wifi) updateWifi(s.wifi);

    // Disk
    const disk = ov.disk, vols = s.disks.length ? s.disks : [{ name: "Startup disk", used: s.disk_used, total: s.disk_total }];
    set(disk.cv, pct((100 * s.disk_used) / Math.max(1, s.disk_total)));
    const sig = vols.map((v) => v.name).join("|");
    if (disk.sig !== sig) { disk.sig = sig; volEls.clear(); disk.vols.replaceChildren(...vols.map((v) => { const w = el("div", "vol"), top = el("div", "top"), b = bar(0, "--disk-a", "--disk-b"); top.append(el("span", "", v.name), el("span", "mut small", "")); w.append(top, b); volEls.set(v.name, { top: top.lastChild, fill: $("i", b) }); return w; })); }
    vols.forEach((v) => { const r = volEls.get(v.name); if (r) { set(r.top, `${gb(v.used)} of ${gb(v.total)}`); r.fill.style.width = (100 * v.used) / Math.max(1, v.total) + "%"; } });
    const io = [["Read", rate(s.disk_read) + "/s"], ["Write", rate(s.disk_write) + "/s"], smart ? ["Health (SMART)", smart] : null];
    swap(disk.extra, io.join(), () => [kvEl(io)]);

    // Battery
    ov.batt.hidden = !s.battery;
    if (s.battery) {
      const b = s.battery, bt = s.temps.find((t) => t.label.toLowerCase().includes("battery"));
      set(ov.batt.cv, pct(b.percent));
      const rows = [
        ["Status", b.full ? "Fully charged" : b.charging ? "Charging" : b.plugged ? "Plugged in" : "On battery"],
        b.minutes != null ? [b.charging ? "Time to full" : "Time left", `${Math.floor(b.minutes / 60)}h ${b.minutes % 60}m`] : null,
        b.watts != null ? [b.charging ? "Charging power" : "Power draw", b.watts.toFixed(1) + " W"] : null,
        b.adapter_watts ? ["Charger", b.adapter_watts + " W"] : null,
        b.health != null ? ["Maximum capacity", b.health.toFixed(0) + "%"] : null,
        b.cycles != null ? ["Cycles", String(b.cycles)] : null,
        bt ? ["Temperature", tmp(bt.c)] : b.temp_c != null ? ["Temperature", tmp(b.temp_c, 1)] : null,
      ];
      swap(ov.batt.body, Math.round(b.percent) + rows.join(), () => [bar(b.percent / 100, "--batt-a", "--mem-b"), kvEl(rows)]);
    }

    // GPU
    ov.gpu.hidden = s.gpu == null;
    if (s.gpu != null) { ov.gpu.querySelector(".ct").textContent = s.gpu_name || "GPU"; set(ov.gpu.cv, pct(s.gpu)); ov.gpu.spark.set(s.gpu_hist, 100); swap(ov.gpu.extra, s.gpu_temp != null ? tmp(s.gpu_temp) : "", () => (s.gpu_temp != null ? [kvEl([["Temperature", tmp(s.gpu_temp)]])] : [])); }

    // Sensors, Bluetooth, Clocks
    ov.sens.hidden = !s.temps.length;
    if (s.temps.length) {
      const rows = sensorsOpen ? s.temps.map((x) => [x.label, tmp(x.c)]) : sensorRows(s.temps);
      swap(ov.sens.body, sensorsOpen + rows.join(), () => {
        const t = el("button", "link", sensorsOpen ? "Group sensors" : `Show all ${s.temps.length}`); t.addEventListener("click", () => { sensorsOpen = !sensorsOpen; updateOverview(lastDash); });
        return [listEl(rows), t];
      });
    }
    const x = s.sensors, has = x && (x.fans.length || x.power.length || x.cpu_mhz.length);
    ov.pwr.hidden = !has;
    if (has) {
      const w = (v) => (Math.abs(v) < 10 ? v.toFixed(2) : v.toFixed(1)) + " W", mhz = (v) => (v >= 1000 ? (v / 1000).toFixed(2) + " GHz" : v.toFixed(0) + " MHz");
      if (x.system_w != null) set(ov.pwr.cv, x.system_w.toFixed(0) + " W");
      const rows = [
        ...x.fans.map((f, i) => [`Fan ${x.fans.length > 1 ? i + 1 : ""}`.trim(), f.rpm > 0 ? `${f.rpm.toFixed(0)} rpm` : `off (${f.min.toFixed(0)}–${f.max.toFixed(0)} rpm)`]),
        ...x.cpu_mhz.map(([n, v]) => [n, mhz(v)]),
        x.gpu_mhz != null ? ["GPU clock", mhz(x.gpu_mhz)] : null,
        ...x.power.map(([n, v]) => [n, w(v)]),
        ...x.voltage.map(([n, v]) => [n + " voltage", v.toFixed(2) + " V"]),
        ...x.current.map(([n, v]) => [n + " current", v.toFixed(2) + " A"]),
      ];
      swap(ov.pwr.body, rows.join(), () => [kvEl(rows)]);
    }
    ov.bt.hidden = !s.bluetooth.length;
    if (s.bluetooth.length) { const rows = s.bluetooth.map((x) => [x.name, x.percent + "%"]); swap(ov.bt.body, rows.join(), () => [listEl(rows)]); }
    ov.clk.hidden = !(d.clocks && d.clocks.length);
    if (d.clocks && d.clocks.length) { const rows = d.clocks.map((z) => { try { return [z.split("/").pop().replace(/_/g, " "), new Date().toLocaleTimeString([], { timeZone: z, hour: "2-digit", minute: "2-digit" })]; } catch { return [z, "?"]; } }); swap(ov.clk.body, rows.join(), () => [listEl(rows)]); }
  }

  /** macOS shares the Wi-Fi name only with apps allowed to use Location Services. */
  const nameBtn = (access) => {
    const b = el("button", "link inline", access === "ask" ? "Show name" : "Allow in Settings");
    b.title = "macOS only shares the Wi-Fi name with apps allowed to use Location Services. Top Frame never reads your location.";
    b.addEventListener("click", async () => {
      const r = await call("wifi_name_access");
      toast(r === "asked" ? "Answer the macOS prompt" : r === "settings" ? "Switch on Top Frame under Location Services" : ok(r) ? "Allowed" : errText(r));
    });
    return b;
  };
  function updateWifi(w) {
    const r = ov.wifi.r, conn = w.on && w.rssi !== 0;
    if (!ov.wifi.sw.disabled) ov.wifi.sw.checked = w.on;
    const bars = !conn ? 0 : w.rssi >= -55 ? 4 : w.rssi >= -65 ? 3 : w.rssi >= -75 ? 2 : w.rssi >= -85 ? 1 : 0;
    [...r.sig.children].forEach((b, i) => b.classList.toggle("on", i < bars));
    r.sig.classList.toggle("off", !conn);
    const q = !conn ? null : bars >= 4 ? ["Excellent", ""] : bars === 3 ? ["Good", ""] : bars === 2 ? ["Fair", "warn"] : ["Weak", "bad"];
    const qk = q ? q[0] : "";
    if (r.q.dataset.k !== qk) { r.q.dataset.k = qk; r.q.replaceChildren(...(q ? [chip(q[0], q[1])] : [])); }
    const nk = !w.on ? "off" : !conn ? "idle" : w.ssid ? "n:" + w.ssid : "a:" + w.name_access;
    if (r.name.dataset.k !== nk) {
      r.name.dataset.k = nk;
      if (!w.on) r.name.replaceChildren("Wi-Fi is off");
      else if (!conn) r.name.replaceChildren("Not connected");
      else if (w.ssid) r.name.replaceChildren(w.ssid);
      else if (w.name_access === "allowed") r.name.replaceChildren("Connected");
      else r.name.replaceChildren(el("span", "mut", "Name hidden "), nameBtn(w.name_access));
    }
    set(r.meta, conn ? `${w.rssi} dBm · ${w.band ? w.band + " GHz · " : ""}channel ${w.channel}` : w.on ? "Pick a network in Control Center" : "Switch it on to connect");
    const kk = conn ? [w.tx_rate, w.rssi, w.noise].join() : "";
    if (r.kv.dataset.k !== kk) { r.kv.dataset.k = kk; r.kv.replaceChildren(...(conn ? [kvEl([["Link speed", w.tx_rate.toFixed(0) + " Mbit/s"], ["Signal-to-noise", `${w.rssi - w.noise} dB`], ["Noise", w.noise + " dBm"]])] : [])); }
  }

  // ---- Network tab
  function quality(t) {
    if (!t || !t.samples) return null;
    if (t.last == null && t.loss >= 100) return ["Offline", "bad"];
    const score = 100 - Math.min(60, t.avg / 5) - Math.min(25, t.jitter * 2) - Math.min(40, t.loss * 4);
    return score >= 85 ? ["Excellent", ""] : score >= 70 ? ["Good", ""] : score >= 50 ? ["Fair", "warn"] : ["Poor", "bad"];
  }
  function buildNetwork() {
    const p = $("#p-net");
    p.append(el("div", "", ""), tpl(`<section class="card" id="dns-card" style="--a:var(--net-a);--b:var(--net-b)"><div class="ch">${badge("globe", "--net-a", "--net-b")}<div class="ct">DNS</div><div class="grow"></div><div class="cv mut small" id="dns-svc"></div></div>
      <div class="sub" id="dns-cur">Using the system default</div>
      <div class="pill"><select id="dns-sel"></select><button class="btn primary" id="dns-go">Apply</button></div>
      <div class="pill"><input type="text" id="dns-custom" placeholder="Custom: 1.1.1.1, 9.9.9.9"><button class="btn" id="dns-go2">Use</button></div>
      <div class="msg" id="dns-msg">Changing DNS asks for your administrator password.</div></section>`));
    p.firstChild.style.display = "contents"; p.firstChild.id = "net-live";
    // Data usage: today live, earlier days from the saved daily totals.
    const du = card("Data usage", "activity", "--net-a", "--net-b", "");
    tools.usage = { cv: du.cv, bars: el("div", "ubars"), kv: el("div"), key: "", apps: el("div", "list"), akey: "" };
    const range = el("select"); [["1", "Today"], ["7", "7 days"], ["30", "30 days"]].forEach(([v, l]) => { const o = el("option", "", l); o.value = v; range.append(o); });
    range.value = pref("usage-range", "1"); range.addEventListener("change", () => { setPref("usage-range", range.value); tools.usage.akey = ""; if (lastDash) drawUsage(lastDash.snap); });
    const head = el("div", "pill"); range.style.flex = "none"; range.style.width = "auto"; head.append(el("div", "sub grow", "Apps"), range); tools.usage.range = range;
    du.append(tools.usage.bars, tools.usage.kv, head, tools.usage.apps); p.append(du);
    $("#dns-go").addEventListener("click", () => applyDns("dns_set", { preset: $("#dns-sel").value }));
    $("#dns-go2").addEventListener("click", () => applyDns("dns_set_custom", { servers: $("#dns-custom").value }));
  }
  let usageDays = [], appDays = [], usageAt = 0;
  /** Top apps for the chosen range, plus what no app was seen for (short connections). */
  function drawApps(s) {
    const u = tools.usage, n = Number(u.range.value), tot = new Map();
    const add = (list) => (list || []).forEach(([a, dn, up]) => { const t = tot.get(a) || [0, 0]; tot.set(a, [t[0] + dn, t[1] + up]); });
    if (n > 1) appDays.slice(-(n - 1)).forEach(([, list]) => add(list));
    add(s.apps_today);
    const rows = [...tot].sort((a, b) => b[1][0] + b[1][1] - a[1][0] - a[1][1]).slice(0, 8).map(([a, [dn, up]]) => [a, `↓ ${size(dn)} ↑ ${size(up)}`]);
    const [ad, au] = s.apps_total || [0, 0], other = s.today_down + s.today_up - ad - au;
    if (n === 1 && rows.length && other > (s.today_down + s.today_up) * 0.02) rows.push(["Other (short connections)", size(other)]);
    const key = n + JSON.stringify(rows); if (u.akey === key) return; u.akey = key;
    u.apps.replaceChildren(...(rows.length ? rows.map(([a, b]) => liRow(a, b)) : [liRow(lastDash && lastDash.snap && (s.apps_total || [0, 0])[0] === 0 ? "Counting… (Settings › Ping & DNS turns it on or off)" : "No traffic yet", "")]));
  }
  function drawUsage(s) {
    const u = tools.usage; if (!u) return;
    if (Date.now() - usageAt > 60000) { usageAt = Date.now(); call("usage_history").then((h) => { if (ok(h)) { usageDays = Array.isArray(h) ? h : h.days || []; appDays = h.app_days || []; u.key = ""; u.akey = ""; } }); }
    drawApps(s);
    const days = [...usageDays, ["today", s.today_down, s.today_up]];
    const week = days.slice(-7), sum = (list) => list.reduce((a, [, dn, up]) => a + dn + up, 0);
    const key = week.map((x) => x[1] + x[2]).join();
    set(u.cv, size(s.today_down + s.today_up) + " today");
    if (key === u.key) return; u.key = key;
    const max = Math.max(1, ...week.map(([, dn, up]) => dn + up));
    u.bars.replaceChildren(...week.map(([day, dn, up]) => {
      const col = el("div", "ub"), bar = el("i"), lbl = day === "today" ? "Today" : new Date(day + "T12:00").toLocaleDateString(undefined, { weekday: "short" });
      bar.style.height = Math.max(3, (100 * (dn + up)) / max) + "%"; col.title = `${lbl}: ↓ ${size(dn)} ↑ ${size(up)}`;
      col.append(bar, el("span", "", lbl)); return col;
    }));
    const rows = [["Today", `↓ ${size(s.today_down)} ↑ ${size(s.today_up)}`], [`Last ${week.length} days`, size(sum(week))]];
    if (days.length > week.length) rows.push([`Last ${days.length} days`, size(sum(days))]);
    u.kv.replaceChildren(kvEl(rows));
  }
  // Cards of the Network tab live across ticks: only what changed is touched, so nothing flickers.
  const netCards = new Map(), netParts = {};
  let netHosts = "";
  /** The node for `name`, rebuilt only when `key` changes. */
  const keyed = (name, key, build) => { const k = netParts[name]; if (k && k.key === key) return k.node; const node = build(); netParts[name] = { key, node }; return node; };
  function hostCard(t, i) {
    let c = netCards.get(i);
    if (!c) {
      c = card(t.host, "activity", i ? "--net-a" : "--ping-a", i ? "--net-b" : "--ping-b", "");
      c.q = el("span"); $(".ct", c).after(c.q);
      c.sp = sparkEl(i ? "var(--net-a)" : "var(--ping-a)"); c.kv = el("div"); c.append(c.sp, c.kv);
      netCards.set(i, c);
    }
    set(c.cv, t.last == null ? (t.samples ? "lost" : "…") : ms(t.last));
    const q = i === 0 ? quality(t) : null, qk = q ? q.join() : "";
    if (c.q.dataset.k !== qk) { c.q.dataset.k = qk; c.q.replaceChildren(...(q ? [chip(q[0], q[1])] : [])); }
    c.sp.set(t.hist);
    const kv = [["Average", ms(t.avg)], ["Min / Max", `${ms(t.min)} / ${ms(t.max)}`], ["Jitter", ms(t.jitter)], ["Packet loss", t.loss.toFixed(1) + "%"], t.via_tcp ? ["Measured by", "TCP 443 (ICMP blocked, e.g. by a VPN)"] : null];
    const kk = kv.filter(Boolean).map((x) => x[1]).join();
    if (c.kv.dataset.k !== kk) { c.kv.dataset.k = kk; c.kv.replaceChildren(kvEl(kv)); }
    return c;
  }
  function renderNet(d) {
    drawUsage(d.snap);
    const p = d.ping, out = [], st = p.captive.state;
    if (st === "portal") {
      out.push(keyed("banner", st + p.captive.url, () => {
        const b = el("div", "banner"); b.append(el("b", "", "Captive portal: sign in to use this network"));
        if (p.captive.url) { const url = p.captive.url; b.append(btn("Open login", () => call("open_url", { url }), "primary")); }
        return b;
      }));
    } else if (st === "offline") out.push(keyed("banner", st, () => { const b = el("div", "banner bad"); b.append(el("b", "", "No connection")); return b; }));
    const hosts = p.targets.map((t) => t.host).join();
    if (hosts !== netHosts) { netHosts = hosts; netCards.clear(); }
    p.targets.forEach((t, i) => out.push(hostCard(t, i)));
    if (!p.targets.length) out.push(keyed("empty", "", () => tpl('<div class="empty"><b>No ping data yet</b>Hosts are probed every few seconds.</div>')));
    if (p.dns.length) {
      out.push(keyed("dns", JSON.stringify(p.dns), () => { const c = card("DNS latency", "globe", "--net-a", "--net-b"); c.append(listEl(p.dns.map((r) => [r.server + (r.system ? "  (system)" : ""), r.ms == null ? "no reply" : ms(r.ms)]))); return c; }));
    }
    if (d.outages && d.outages.length) {
      out.push(keyed("out", JSON.stringify(d.outages), () => {
        const c = card("Outages", "bell", "--bad", "--disk-b");
        c.append(listEl(d.outages.map((o) => [new Date(o.start * 1000).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }), o.end ? (o.end === o.start ? "unknown length" : dur(o.end - o.start)) : "ongoing"])));
        return c;
      }));
    }
    const ifs = d.snap.ifaces;
    if (ifs.length || p.public_ip) {
      out.push(keyed("addr", JSON.stringify([ifs, p.public_ip]), () => {
        const c = card("Addresses", "net", "--misc-a", "--misc-b"), rows = ifs.map((i) => [i.name, i.ips.join(", ")]);
        if (p.public_ip) rows.unshift(["Public", p.public_ip]);
        const l = listEl(rows);
        $$(".li", l).forEach((r) => { r.classList.add("copy"); r.title = "Click to copy"; r.addEventListener("click", async () => toast((await copyText(r.lastChild.textContent)) ? "Copied" : "Could not copy")); });
        c.append(l); return c;
      }));
    }
    const live = $("#net-live"), kids = live.children;
    if (out.length !== kids.length || out.some((n, i) => kids[i] !== n)) live.replaceChildren(...out);
  }
  async function loadDns() {
    const info = await call("dns_info");
    if (!ok(info)) return;
    set($("#dns-svc"), info.service ? `${info.service} · ${info.interface}` : "no active service");
    set($("#dns-cur"), info.servers.length ? "Using " + info.servers.join(", ") : "Using the system default");
    $("#dns-sel").replaceChildren(...info.presets.map((x) => { const o = el("option", "", x === "default" ? "System default" : x); o.value = x; return o; }));
  }
  async function applyDns(cmd, args) {
    const msg = $("#dns-msg"), btns = $$("#dns-card .btn");
    btns.forEach((b) => (b.disabled = true)); msg.className = "msg"; msg.textContent = "Waiting for authorization…";
    const r = await call(cmd, args);
    btns.forEach((b) => (b.disabled = false));
    if (ok(r) && typeof r === "string") { msg.textContent = r; loadDns(); } else { msg.className = "msg err"; msg.textContent = errText(r); }
  }

  // ---- Processes tab
  // Activity Monitor style: Quit asks twice so a stray click never ends a process.
  let armed = null;
  const quitBtn = (r) => {
    const live = () => armed && armed.pid === r.pid && armed.until > Date.now();
    const b = btn("Quit", async () => {
      if (live()) { armed = null; const x = await call("proc_quit", { pid: r.pid }); toast(ok(x) ? `Asked ${clean(r.name)} to quit` : errText(x)); return; }
      armed = { pid: r.pid, until: Date.now() + 3500 }; $("span", b).textContent = "Sure?"; b.classList.add("armed");
    }, "mini danger qb");
    if (live()) { $("span", b).textContent = "Sure?"; b.classList.add("armed"); }
    return b;
  };

  async function pollProcs() {
    if (window.__hidden) return; // closed but kept ready: no process table reads nobody sees
    const p = await call("procs");
    if (!ok(p)) return;
    const mk = (title, ico, a, b, rows, f) => {
      const c = card(title, ico, a, b);
      if (!rows.length) { c.append(el("div", "sub", "Nothing to show")); return c; }
      const l = el("div", "list");
      rows.forEach((r) => { const li = liRow(clean(r.name), f(r)); li.title = "pid " + r.pid; li.insertBefore(quitBtn(r), li.lastChild); l.append(li); });
      c.append(l); return c;
    };
    const host = $("#p-proc"); let live = $("#proc-live");
    if (!live) { live = el("div"); live.id = "proc-live"; live.style.display = "contents"; host.prepend(live); }
    live.replaceChildren(
      mk("Top CPU", "cpu", "--cpu-a", "--cpu-b", p.cpu, (r) => r.cpu.toFixed(1) + "%"),
      mk("Top memory", "mem", "--mem-a", "--mem-b", p.mem, (r) => size(r.mem)),
      mk("Top disk activity", "disk", "--disk-a", "--disk-b", p.disk.filter((r) => r.io > 0), (r) => rate(r.io) + "/s"),
    );
    if (!procsMoreBuilt) {
      procsMoreBuilt = true;
      const c = card("Network and energy", "activity", "--net-a", "--cpu-b"); c.append(el("div", "sub", "These need a short measurement (about 2 seconds)."));
      const out = el("div", "list"), row = el("div", "pill");
      row.append(
        btn("Top network", async (b) => { b.disabled = true; const r = await call("top_net"); b.disabled = false; out.replaceChildren(...(ok(r) && r.length ? r.map((x) => liRow(clean(x.name), rate(x.bps) + "/s")) : [liRow("Nothing is using the network", "")])); }),
        btn("Top energy", async (b) => { b.disabled = true; const r = await call("top_energy"); b.disabled = false; out.replaceChildren(...(ok(r) && r.length ? r.map((x) => liRow(clean(x.name), x.power.toFixed(1))) : [liRow("No data", "")])); }),
      );
      c.append(row, out); host.append(c);
    }
  }

  // ---- Tools tab (built once)
  function buildTools() {
    const p = $("#p-tools");
    const speed = card("Speed test", "gauge", "--net-a", "--cpu-b"), sRow = el("div", "pill"), sRes = el("div");
    const sOut = el("div", "msg", "Measures download, then upload, with Apple's networkQuality and tells you what limits you: Wi-Fi, the line, or bufferbloat. About 30 s; fast lines use 1 GB or more.");
    const lat = (v) => (v == null ? "—" : ms(v));
    const showSpeed = (r) => {
      const g = r.grade;
      sRes.replaceChildren(...(g ? [chip("Bufferbloat " + g, /^[CDF]/.test(g) ? "bad" : g === "B" ? "warn" : "")] : []), kvEl([
        ["Download", `${r.down_mbps.toFixed(0)} Mbit/s`], ["Upload", `${r.up_mbps.toFixed(0)} Mbit/s`],
        ["Latency idle", lat(r.rtt_ms)], ["While downloading", lat(r.down_lat_ms)], ["While uploading", lat(r.up_lat_ms)],
        r.wifi_link ? ["Wi-Fi link", `${r.wifi_link.toFixed(0)} Mbit/s · ${r.wifi_rssi} dBm · ${r.wifi_band} GHz`] : null,
        ["Connection", `${r.kind || "unknown"}${r.iface ? " (" + r.iface + ")" : ""} · ${(r.data_mb || 0).toFixed(0)} MB used`]]));
    };
    sRow.append(btn("Run speed test", async (b) => {
      b.disabled = true; sOut.className = "msg"; sRes.replaceChildren(); const t0 = Date.now();
      const tk = setInterval(() => (sOut.textContent = `Measuring ${Date.now() - t0 < 14000 ? "download" : "upload"}… ${Math.round((Date.now() - t0) / 1000)} s`), 500);
      const r = await call("speed_test"); clearInterval(tk); b.disabled = false;
      if (ok(r)) { sOut.textContent = r.verdict || ""; showSpeed(r); saveSpeed(r); drawSpeed(); }
      else { sOut.className = "msg err"; sOut.textContent = errText(r); }
    }, "primary", "play"));
    const speedHist = el("div", "list");
    const histGet = () => { try { return JSON.parse(localStorage.getItem("bw-speed") || "[]"); } catch (_) { return []; } };
    const saveSpeed = (r) => { try { localStorage.setItem("bw-speed", JSON.stringify([{ t: Date.now(), d: r.down_mbps, u: r.up_mbps, g: r.grade }, ...histGet()].slice(0, 8))); } catch (_) { /* private mode */ } };
    const drawSpeed = () => {
      const h = histGet().slice(0, 5);
      speedHist.replaceChildren(...(h.length ? [el("div", "sub", "Recent results")] : []), ...h.map((x) => liRow(new Date(x.t).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }), `↓ ${x.d.toFixed(0)} · ↑ ${x.u.toFixed(0)} Mbit/s${x.g ? " · " + x.g : ""}`)));
    };
    drawSpeed();
    speed.append(sRow, sOut, sRes, speedHist);

    // Charge limit (AlDente): macOS's own limit, so it holds while the Mac sleeps or Top Frame is closed.
    const chg = card("Charge limit", "batt", "--batt-a", "--batt-b", ""), cRow = el("div", "pill"), cMsg = el("div", "msg");
    const chgNote = "Stops charging at the level you pick. macOS holds it even while the Mac sleeps or Top Frame is closed. 80% suits a Mac that stays plugged in.";
    const drawCharge = (r) => {
      cMsg.className = "msg";
      if (!ok(r)) { cMsg.className = "msg err"; cMsg.textContent = errText(r); return; }
      if (!r.supported) { cMsg.textContent = "This Mac has no charge limit (a Mac laptop with macOS 26.4 or later has one)."; cRow.replaceChildren(); set(chg.cv, ""); return; }
      set(chg.cv, r.limit >= 100 ? "Off" : r.limit + "%"); cMsg.textContent = chgNote;
      const pick = (l) => btn(l >= 100 ? "Off" : l + "%", async (x) => { x.disabled = true; const q = await call("charge_set", { limit: l }); drawCharge(ok(q) ? q : r); if (!ok(q)) { cMsg.className = "msg err"; cMsg.textContent = errText(q); } }, l === r.limit ? "primary" : "");
      cRow.replaceChildren(...r.limits.map(pick), ...(r.limit < 100 ? [btn("Charge to 100% once", async (x) => { x.disabled = true; const q = await call("charge_full"); x.disabled = false; if (ok(q)) toast("Charging to 100% this time"); else { cMsg.className = "msg err"; cMsg.textContent = errText(q); } })] : []));
    };
    cMsg.textContent = "Reading the charge limit…"; call("charge_get").then(drawCharge);
    chg.append(cRow, cMsg);

    const power = card("Power", "power", "--misc-a", "--misc-b"), pRow = el("div", "pill");
    pRow.append(btn("Sleep display", () => call("power_action", { action: "display" })), btn("Sleep Mac", () => call("power_action", { action: "sleep" })));
    power.append(pRow);

    const tr = card("Traceroute", "globe", "--ping-a", "--ping-b"), trIn = el("input"), trOut = el("div", "list"), trMsg = el("div", "msg"), trRow = el("div", "pill");
    trIn.type = "text"; trIn.placeholder = "example.com"; trIn.value = "1.1.1.1";
    trRow.append(trIn, btn("Trace", async (b) => {
      b.disabled = true; trMsg.className = "msg"; trMsg.textContent = "Tracing (up to 45 s)…"; trOut.replaceChildren();
      const r = await call("traceroute", { host: trIn.value }); b.disabled = false;
      if (ok(r)) { trMsg.textContent = ""; trOut.replaceChildren(...r.map((h) => liRow(`${h.n}  ${h.ip || "*"}`, h.ms == null ? "" : ms(h.ms)))); } else { trMsg.className = "msg err"; trMsg.textContent = errText(r); }
    }));
    tr.append(trRow, trMsg, trOut);

    const nRow = el("div", "pill"), nMsg = el("div", "msg");
    nRow.append(btn("Flush DNS cache", async (b) => { b.disabled = true; nMsg.className = "msg"; nMsg.textContent = "Waiting for authorization…"; const r = await call("dns_flush"); b.disabled = false; if (ok(r)) nMsg.textContent = r; else { nMsg.className = "msg err"; nMsg.textContent = errText(r); } }), el("span", "sub", "Fixes sites that still load from an old address"));
    $("#dns-card").append(nRow, nMsg);

    const awake = card("Keep awake", "power", "--disk-a", "--disk-b", ""), aRow = el("div", "pill");
    tools.awakeCv = awake.cv; tools.awakeInfo = el("div", "sub"); tools.awakeAgents = el("div", "list");
    [[30, "30 min"], [60, "1 h"], [120, "2 h"], [240, "4 h"], [0, "Until I stop it"]].forEach(([m, l]) => aRow.append(btn(l, async () => { const r = await call("awake_start", { minutes: m }); toast(ok(r) && r ? "Keeping your Mac awake" : ok(r) ? "Could not start" : errText(r)); })));
    tools.awakeStop = btn("Stop", () => call("awake_set", { on: false }), "danger");
    aRow.append(tools.awakeStop);
    const aMin = el("input"), aCustom = el("div", "pill");
    aMin.type = "text"; aMin.placeholder = "Minutes, or until 18:30"; aMin.style.flex = "1";
    const startCustom = async () => {
      const m = minutesFrom(aMin.value);
      if (m == null) { toast("Type minutes (45) or a time (18:30)"); return; }
      const r = await call("awake_start", { minutes: m }); toast(ok(r) && r ? `Awake for ${dur(m * 60)}` : errText(r));
    };
    aMin.addEventListener("keydown", (e) => { if (e.key === "Enter") startCustom(); });
    aCustom.append(aMin, btn("Start", startCustom));
    // With the lid closed: the first switch-on installs a small helper (one password dialog).
    const lidSw = el("input", "sw sm"); lidSw.type = "checkbox"; lidSw.setAttribute("aria-label", "Also with the lid closed");
    lidSw.addEventListener("change", async () => {
      const on = lidSw.checked; lidSw.disabled = true; if (on) toast("Asking for your password once…");
      const r = await call("awake_lid_set", { on }); lidSw.disabled = false;
      if (ok(r)) { lidSw.checked = r; toast(r ? "Stays awake with the lid closed" : "Sleeps when the lid closes"); } else { lidSw.checked = !on; toast(errText(r)); }
    });
    call("settings_get").then((s) => { if (ok(s)) lidSw.checked = !!s.awake.lid; });
    const aLid = el("div", "row small"); aLid.style.marginTop = "10px"; aLid.append(el("span", "mut", "Also with the lid closed"), lidSw);
    awake.append(tools.awakeInfo, tools.awakeAgents, aRow, aCustom, aLid);

    const lidC = card("Lid action", "laptop", "--bad", "--disk-b", "");
    tools.lidC = lidC; tools.lidCv = lidC.cv; tools.lidInfo = el("div", "sub"); tools.lidRow = el("div", "pill"); tools.lidMsg = el("div", "msg err");
    lidC.append(tools.lidInfo, tools.lidRow, tools.lidMsg); lidC.hidden = true;

    const timer = card("Timer", "clock", "--mem-a", "--mem-b"), tRow = el("div", "pill");
    tools.timerVal = timer.cv;
    [5, 10, 25, 45].forEach((m) => tRow.append(btn(m + " min", () => call("timer_start", { secs: m * 60 }))));
    tRow.append(btn("Stop", () => call("timer_stop"), "danger"));
    const tIn = el("input"), tCustom = el("div", "pill"); tIn.type = "text"; tIn.placeholder = "Minutes, or until 18:30"; tIn.style.flex = "1";
    const startTimer = async () => { const m = minutesFrom(tIn.value); if (m == null) { toast("Type minutes (45) or a time (18:30)"); return; } const r = await call("timer_start", { secs: m * 60 }); toast(ok(r) ? `Timer: ${dur(m * 60)}` : errText(r)); };
    tIn.addEventListener("keydown", (e) => { if (e.key === "Enter") startTimer(); });
    tCustom.append(tIn, btn("Start", startTimer));
    timer.append(tRow, tCustom, el("div", "sub", "Notifies you when it ends. Add the Timer module to the menu bar to watch it count down."));

    tools.hide = card("Menu bar icons", "eyeoff", "--gpu-a", "--gpu-b"); tools.hideInfo = el("div", "sub");
    const hRow = el("div", "pill");
    const hideMode = async (mode) => { const r = await call("hide_mode", { mode }); if (!ok(r)) toast(errText(r)); };
    hRow.append(btn("Hide", () => hideMode("hidden")), btn("Reveal", () => hideMode("revealed")), btn("Reveal all", () => hideMode("all")));
    // Find a menu bar app (⌥⌘K): type, then Return or a click reveals its icon and closes the dashboard.
    const hFind = el("input"), hList = el("div", "list applist");
    hFind.type = "search"; hFind.placeholder = "Find a menu bar app  ⌥⌘K"; hFind.className = "find";
    let appsCache = null, hideCfg = null;
    const drawApps = () => {
      if (!appsCache) return;
      const q = hFind.value.trim().toLowerCase();
      const rows = appsCache.filter((a) => !q || a.name.toLowerCase().includes(q)).slice(0, q ? 40 : 8);
      hList.replaceChildren(...rows.map((a) => {
        const sec = hideCfg ? SECTION_OF(hideCfg, a.id) : "hidden", r = el("button", "li approw");
        r.append(appIcon(a), el("span", "grow", a.name), el("span", "tag " + sec, SECTION_NAME[sec]));
        r.addEventListener("click", async () => { await call("hide_mode", { mode: sec === "always" ? "all" : "revealed" }); closeWindow(); });
        return r;
      }), ...(rows.length ? [] : [el("div", "sub", "No running app matches.")]));
    };
    hFind.addEventListener("input", drawApps);
    hFind.addEventListener("keydown", (e) => { if (e.key === "Enter") { const first = $(".approw", hList); if (first) first.click(); } });
    tools.hideFind = hFind;
    tools.loadApps = async () => {
      if (appsCache) return;
      const [a, s] = await Promise.all([call("running_apps"), call("settings_get")]);
      if (ok(a)) appsCache = a.filter((x) => x.id !== "com.apple.systemuiserver");
      if (ok(s)) hideCfg = s.hide;
      drawApps();
    };
    tools.hide.append(tools.hideInfo, hRow, hFind, hList);

    const more = card("Top Frame", "info", "--misc-a", "--misc-b"), mMsg = el("div", "msg"), mRow = el("div", "pill");
    mRow.append(
      btn("Copy diagnostics", async () => { const r = await call("diagnostics"); mMsg.textContent = ok(r) && (await copyText(r)) ? "Copied" : "Could not copy"; }),
      btn("Check for updates", async (b) => {
        b.disabled = true; mMsg.className = "msg"; mMsg.textContent = "Checking…"; const r = await call("update_check"); b.disabled = false;
        if (ok(r)) { mMsg.textContent = r.newer ? `New version ${r.latest} is available.` : `You are up to date (${r.latest}).`; if (r.newer) mMsg.append(" ", btn("Install now", async (b2) => { b2.disabled = true; mMsg.textContent = "Downloading and installing…"; const u = await call("update_install"); if (!ok(u)) { mMsg.className = "msg err"; mMsg.textContent = errText(u); } }, "primary")); } else { mMsg.className = "msg err"; mMsg.textContent = errText(r); }
      }),
    );
    more.append(mRow, mMsg);
    // Everyday controls here; the network tools sit with the rest of the network on its tab.
    p.append(awake, timer, tools.hide, chg, lidC, power, more);
    $("#p-net").append(speed, tr);
  }

  // ------------------------------------------------------------ menu bar apps (shared by the dashboard and settings)
  const SECTION_OF = (H, id) => (H.visible.includes(id) ? "visible" : H.always_hidden.includes(id) ? "always" : "hidden");
  const SECTION_NAME = { visible: "Visible", hidden: "Hidden", always: "Always hidden" };
  function moveApp(H, id, to) {
    H.visible = H.visible.filter((x) => x !== id); H.always_hidden = H.always_hidden.filter((x) => x !== id);
    if (to === "visible") H.visible.push(id); else if (to === "always") H.always_hidden.push(id);
  }
  const appIcon = (a) => { const i = el("img", "appico"); i.alt = ""; if (a.icon) i.src = a.icon; else i.classList.add("none"); return i; };

  // ------------------------------------------------------------ lid action (shared by the dashboard and settings)
  function lidText(v) {
    if (!v.supported) return "This Mac has no lid.";
    if (v.pending_left != null) return `Lid closed: ${v.action} in ${v.pending_left} s. Open the lid to cancel.`;
    if (!v.armed) return "Off. Closing the lid sleeps the Mac as usual." + (v.auto_arm ? " It arms itself again when Top Frame starts." : "");
    return `Armed${v.armed_left != null ? ` for ${dur(v.armed_left)} more` : ""}: closing the lid will ${v.action}.` + (v.skip_next ? " The next close is skipped." : "") + (v.auto_arm ? " Arms itself every time Top Frame starts." : "");
  }
  function lidButtons(v, act) {
    if (!v.supported) return [];
    const out = v.armed
      ? [btn("Disarm", () => act("lid_disarm"), "danger"), btn(v.skip_next ? "Don't skip" : "Skip next close", () => act("lid_skip", { on: !v.skip_next }))]
      : [btn("Arm", () => act("lid_arm", { minutes: 0 })), ...[[60, "1 h"], [240, "4 h"], [480, "8 h"]].map(([m, l]) => btn(l, () => act("lid_arm", { minutes: m })))];
    if (v.pending_left != null) out.unshift(btn("Cancel countdown", () => act("lid_cancel"), "danger"));
    return out;
  }
  const lidKey = (v) => [v.supported, v.armed, v.skip_next, v.pending_left != null].join();

  function render(d) {
    lastDash = d;
    const p = d.ping, first = p.targets.find((t) => t.last != null), state = p.captive.state, s = d.snap;
    let cls = "off", txt = "No data";
    if (d.paused) { cls = "off"; txt = "Paused"; }
    else if (state === "offline" || (p.targets.length && !first && p.targets[0].samples > 0)) { cls = "bad"; txt = "Offline"; }
    else if (state === "portal") { cls = "warn"; txt = "Sign-in needed"; }
    else if (first) { cls = first.loss > 5 ? "warn" : ""; txt = ms(first.last); }
    const st = $("#status"); st.className = "status " + cls; set($("#status-txt"), txt);
    set($("#sub"), d.paused ? "Monitoring paused" : `${s.host || "This Mac"}${s.uptime ? " · up " + uptime(s.uptime) : ""}`);
    const pb = $("#b-pause"); const want = d.paused ? "play" : "pause"; if (pb.dataset.s !== want) { pb.dataset.s = want; pb.innerHTML = icon(want) + (d.paused ? "Resume" : "Pause"); }
    tools.awake = d.awake;
    if (tools.awakeInfo) {
      const [n, total] = d.awake_stats || [0, 0];
      tools.awakeStop.hidden = !d.awake;
      set(tools.awakeCv, d.awake ? (d.awake_left != null ? dur(d.awake_left) + " left" : "On") : "Off");
      const ag = d.agents || [], agKey = JSON.stringify(ag);
      if (tools.awakeAgents.dataset.k !== agKey) { tools.awakeAgents.dataset.k = agKey; tools.awakeAgents.replaceChildren(...ag.map((x) => liRow(x.name, x.working ? "working" : "idle"))); }
      set(tools.awakeInfo, (d.awake ? (d.awake_trigger ? (d.awake_why ? d.awake_why + ": keeping the Mac awake. " : "Started by a trigger. ") : d.awake_left != null ? "Stays awake until the time is up. " : "Stays awake until you stop it. ") : "Keeps the Mac from sleeping. Pick how long. ") + (n ? `${n} session${n > 1 ? "s" : ""}, ${dur(total)} awake since launch.` : ""));
    }
    if (tools.lidInfo && d.lid) {
      const v = d.lid;
      tools.lidC.hidden = !v.supported;
      set(tools.lidCv, v.pending_left != null ? v.pending_left + " s" : v.armed ? (v.armed_left != null ? dur(v.armed_left) + " left" : "Armed") : "Off");
      set(tools.lidInfo, lidText(v));
      if (tools.lidRow.dataset.k !== lidKey(v)) {
        tools.lidRow.dataset.k = lidKey(v);
        tools.lidRow.replaceChildren(...lidButtons(v, async (cmd, args) => { const r = await call(cmd, args); tools.lidMsg.textContent = ok(r) ? "" : errText(r); }));
      }
    }
    if (tools.timerVal) set(tools.timerVal, d.timer ? mmss(d.timer[0]) : "");
    if (tools.hideInfo) set(tools.hideInfo, d.hide === "hidden" ? "Icons are hidden." : d.hide === "revealed" ? "Hidden icons are revealed." : "All icons are shown.");
    if (tab === "ov") updateOverview(d);
    if (tab === "net") renderNet(d);
  }

  // ------------------------------------------------------------ settings
  const MODS = [["cpu", "CPU"], ["mem", "Memory"], ["gpu", "GPU"], ["disk", "Disk"], ["net", "Network speed"], ["batt", "Battery"], ["ping", "Ping"], ["temp", "CPU temperature"], ["wifi", "Wi-Fi signal"], ["clock", "Clock"], ["timer", "Timer"], ["awake", "Keep awake (click toggles)"], ["power", "Power draw (W)"], ["fan", "Fan speed"]];
  const appNames = {};
  const EXTRA_NAMES = { airdrop: "AirDrop", lock: "Lock screen" };
  const isExtra = (id) => id in EXTRA_NAMES || /^(app|sc|sep):/.test(id);
  const modName = (id) => (MODS.find((m) => m[0] === id) || [])[1] || EXTRA_NAMES[id]
    || (id.startsWith("app:") ? "Open " + (appNames[id.slice(4)] || id.slice(4)) : id.startsWith("sc:") ? "Shortcut: " + id.slice(3) : id.startsWith("sep:") ? "Separator" : id);
  const STYLES = [["auto", "Default"], ["text", "Number only"], ["gauge", "Number + bar"], ["ring", "Number + ring"], ["bars", "History bars"], ["line", "History line"]];
  // What each module can draw; modules missing here have one fixed look.
  const STYLE_OPTS = { cpu: "all", mem: "all", gpu: "all", ping: "all", net: ["auto", "text", "bars", "line"], batt: ["auto", "text", "ring"], disk: ["auto", "text", "gauge", "ring"], temp: ["auto", "text", "gauge", "ring"], power: ["auto", "text", "gauge", "ring"], fan: ["auto", "text", "gauge", "ring"], timer: ["auto", "text", "gauge", "ring"] };
  const SYS = [[2, "Clock"], [8, "Control Center"], [6, "Wi-Fi"], [1, "Bluetooth"], [0, "Battery"], [5, "Sound"], [3, "Displays"], [4, "Keyboard"], [7, "Screen Mirroring"]];
  const SPEEDS = [[1, "1 s"], [2, "2 s"], [3, "3 s"], [5, "5 s"], [10, "10 s"], [30, "30 s"]];
  // [id, title, icon, tile colour, lead]
  const SECTIONS = [
    ["general", "General", "sliders", "#8e8e93", "Start-up, updates and units."],
    ["dashboard", "Dashboard", "gauge", "#30b0c7", "Simple numbers or detailed cards, and what each one shows."],
    ["menubar", "Menu bar", "menubar", "#0a84ff", "What shows in the menu bar and how it looks."],
    ["awake", "Keep awake", "power", "#ff9500", "Keep the Mac from sleeping, for a while or while something runs."],
    ["hide", "Hide icons", "eyeoff", "#af52de", "Tuck other apps' menu bar icons away until you need them."],
    ["alerts", "Alerts", "bell", "#ff3b30", "Notifications when something needs your attention. Off by default."],
    ["ping", "Network", "activity", "#34c759", "Ping hosts, packet loss, DNS and data usage."],
    ["lid", "Lid action", "laptop", "#5856d6", "Power off or restart when you close the lid. Off until you arm it."],
    ["about", "About", "info", "#636366", "Version, updates, backup and scripting."],
  ];
  /** Marks a group or row as advanced: shown only with "Show advanced settings". */
  const adv = (n) => { n.classList.add("adv"); return n; };
  let S = null, saveTimer = null, ctxData = {};

  function save() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      // The local copy stays: the controls hold references into it (S.awake, S.hide, ...), and
      // swapping S for the reply made every later change there go nowhere.
      const r = await call("settings_set", { settings: S });
      flash(ok(r) ? "Saved" : "Could not save: " + errText(r));
    }, 250);
  }
  function flash(t) { const f = $("#saved"); if (!f) return; f.textContent = t; f.classList.add("on"); clearTimeout(flash.t); flash.t = setTimeout(() => f.classList.remove("on"), 1600); }
  function row(title, sub, control) {
    const r = el("div", "set"), t = el("div", "t", title);
    if (sub) t.append(el("small", "", sub));
    r.append(t); if (control) r.append(control); return r;
  }
  function toggle(get, setv) { const i = el("input", "sw"); i.type = "checkbox"; i.checked = !!get(); i.addEventListener("change", () => { setv(i.checked); save(); }); return i; }
  function select(opts, get, setv) {
    const s = el("select"); opts.forEach(([v, l]) => { const o = el("option", "", l); o.value = v; s.append(o); });
    s.value = String(get()); s.addEventListener("change", () => { setv(typeof opts[0][0] === "number" ? Number(s.value) : s.value); save(); }); return s;
  }
  function number(get, setv, min, max, suffix) {
    const w = el("span", "numwrap"), i = el("input"); i.type = "number"; i.min = min; i.max = max; i.value = get();
    i.addEventListener("change", () => { setv(Number(i.value)); save(); }); w.append(i); if (suffix) w.append(el("span", "mut small", " " + suffix)); return w;
  }
  function text(get, setv, ph) { const i = el("input"); i.type = "text"; i.value = get(); i.placeholder = ph || ""; i.addEventListener("change", () => { setv(i.value); save(); }); return i; }
  const group = (title, ...rows) => { const c = el("section", "group"); if (title) c.append(el("h2", "", title)); c.append(...rows); return c; };
  const note = (t, err) => el("div", "msg" + (err ? " err" : ""), t);
  /** Checkbox chips for a comma list in web storage (shared with the dashboard). `hiddenList`: the list names what is unticked. */
  function prefChips(k, d, items, hiddenList) {
    const box = el("div", "mods"), cur = () => pref(k, d).split(",").filter(Boolean);
    items.forEach(([id, label]) => {
      const l = el("label"), i = el("input"); i.type = "checkbox"; i.checked = cur().includes(id) !== hiddenList;
      i.addEventListener("change", () => {
        const list = cur().filter((x) => x !== id);
        if (i.checked !== hiddenList) list.push(id);
        setPref(k, list.join(",") || ","); // "," keeps an empty list from falling back to the default
        flash("Saved");
      });
      l.append(i, document.createTextNode(label)); box.append(l);
    });
    return box;
  }

  function dashboardGroups() {
    const viewSel = select([["simple", "Simple: just the numbers"], ["detailed", "Detailed: cards with graphs"]], () => pref("view", "detailed"), (v) => setPref("view", v));
    const tiles = el("div", "set col"); tiles.append(el("div", "t", "Numbers in the simple view"), prefChips("tiles", TILE_DEFAULT, TILES, false));
    const cards = el("div", "set col"); cards.append(el("div", "t", "Cards in the detailed view"), prefChips("cards", "", CARDS, true));
    return [
      group("View",
        row("Dashboard style", "Simple shows only percentages and values, like a status board. Also on the Overview tab", viewSel),
        row("Tile size", "Compact fits three tiles per row", select([["", "Large"], ["compact", "Compact"]], () => pref("tilesize", ""), (v) => setPref("tilesize", v))),
        tiles, cards, note("Click a tile to see its details. Cards with no data on this Mac (no GPU, no battery…) stay hidden either way.")),
      group("Units",
        row("Temperature", null, select([["c", "Celsius"], ["f", "Fahrenheit"]], () => pref("temp", "c"), (v) => setPref("temp", v))),
        row("Network speeds", null, select([["bytes", "Bytes (MB/s)"], ["bits", "Bits (Mbit/s)"]], () => pref("units", "bytes"), (v) => setPref("units", v)))),
      adv(group("Memory",
        row("Keep the dashboard ready after closing", "Reopening within this time is instant; after it, all its memory is freed. Off is lightest", select([[0, "Off"], [5, "5 s"], [15, "15 s"], [30, "30 s"], [60, "1 min"]], () => S.ui_keep_s ?? 5, (v) => (S.ui_keep_s = v))))),
    ];
  }

  // Gap between menu bar icons (NSStatusItemSpacing). Picking one applies it at once: it writes
  // the setting and restarts the system's menu bar items, so the change shows straight away.
  const GAPS = [[4, "Tight"], [8, "Compact"], [12, "Roomy"], [null, "macOS default"]];
  function spacingRow() {
    const prev = tpl(`<div class="mbprev" aria-hidden="true">${["activity", "bt", "wifi", "batt"].map(icon).join("")}<b>9:41</b></div>`);
    const seg = el("div", "vseg"); seg.setAttribute("role", "radiogroup"); seg.setAttribute("aria-label", "Icon spacing");
    let cur = null;
    // macOS draws its default at about 16 pt; the preview shows that.
    const show = (v) => { cur = v; prev.style.setProperty("--g", v ?? 16); $$("button", seg).forEach((b) => { const on = b.value === String(v); b.classList.toggle("on", on); b.setAttribute("aria-checked", on); }); };
    const draw = () => {
      const opts = GAPS.some(([v]) => v === cur) ? GAPS : [...GAPS.slice(0, -1), [cur, cur + " px"], GAPS.at(-1)].sort((a, b) => (a[0] ?? 99) - (b[0] ?? 99));
      seg.replaceChildren(...opts.map(([v, label]) => {
        const b = el("button", "", label); b.value = String(v); b.setAttribute("role", "radio");
        b.addEventListener("click", async () => {
          if (v === cur || seg.classList.contains("busy")) return;
          const was = cur; show(v); seg.classList.add("busy");
          const r = await call("icon_spacing_set", { px: v });
          const r2 = ok(r) ? await call("menubar_restart") : r;
          seg.classList.remove("busy");
          if (ok(r2)) flash(v == null ? "Back to macOS's spacing" : `Icons ${v} px apart`); else { show(was); flash(errText(r2)); }
        });
        return b;
      }));
      show(cur);
    };
    draw();
    call("icon_spacing_get").then((v) => { if (ok(v)) { cur = v; draw(); } });
    const r = el("div", "set col");
    const t = el("div", "t", "Icon spacing"); t.append(el("small", "", "Room between all menu bar icons. The system's icons change at once; other apps' follow when they restart."));
    r.append(t, wrapEl("spc", seg, prev));
    return r;
  }

  function menuBarGroups() {
    const order = () => [...S.bar, ...MODS.map((m) => m[0]).filter((m) => !S.bar.includes(m))];
    const wrap = el("div", "mods2");
    const redraw = () => {
      wrap.replaceChildren(...order().map((id) => {
        const on = S.bar.includes(id), name = modName(id), r = el("div", "modrow" + (on ? "" : " off")), extra = isExtra(id);
        const cb = el("input"); cb.type = "checkbox"; cb.checked = on;
        cb.addEventListener("change", () => { S.bar = cb.checked ? [...S.bar, id] : S.bar.filter((m) => m !== id); save(); redraw(); });
        const opts = STYLE_OPTS[id], styles = STYLES.filter(([v]) => opts === "all" || (opts && opts.includes(v)));
        const sel = extra || !opts ? el("span") : select(styles, () => (styles.some(([v]) => v === S.widgets[id]) ? S.widgets[id] : "auto"), (v) => { if (v === "auto") delete S.widgets[id]; else S.widgets[id] = v; });
        if (S.bar_text_only && opts) sel.disabled = true;
        const up = btn("↑", () => { const i = S.bar.indexOf(id); if (i > 0) { [S.bar[i - 1], S.bar[i]] = [S.bar[i], S.bar[i - 1]]; save(); redraw(); } }, "mini");
        const dn = btn("↓", () => { const i = S.bar.indexOf(id); if (i >= 0 && i < S.bar.length - 1) { [S.bar[i + 1], S.bar[i]] = [S.bar[i], S.bar[i + 1]]; save(); redraw(); } }, "mini");
        r.append(cb, el("span", "grow", name), sel, up, dn); up.disabled = dn.disabled = !on; return r;
      }));
    };
    redraw();
    const sel = el("select"); [["items", "Separate items"], ["single", "One combined item"]].forEach(([v, l]) => { const o = el("option", "", l); o.value = v; sel.append(o); });
    sel.value = S.bar_mode || "items"; sel.addEventListener("change", () => { S.bar_mode = sel.value; save(); });
    const modsRow = el("div", "set col"); modsRow.append(el("div", "t", "Tick what to show, then set the order and the look"), wrap);
    const add = (id) => { if (!S.bar.includes(id)) { S.bar = [...S.bar, id]; save(); redraw(); } };
    const appSel = el("select"), scIn = el("input");
    scIn.type = "text"; scIn.placeholder = "Shortcut name";
    call("running_apps").then((a) => { if (!ok(a)) return; a.forEach((x) => (appNames[x.id] = x.name)); redraw(); appSel.replaceChildren(el("option", "", "Pick an app…"), ...a.filter((x) => x.id !== "com.apple.systemuiserver").map((x) => { const o = el("option", "", x.name); o.value = x.id; return o; })); });
    appSel.addEventListener("change", () => { if (appSel.value) add("app:" + appSel.value); appSel.selectedIndex = 0; });
    const extrasRows = [
      row("App launcher", "The app's icon in the menu bar: a click opens it. Also the fix for apps whose own icon cannot be hidden", appSel),
      row("Shortcut button", "Runs a Shortcut from the Shortcuts app", wrapEl("pill", scIn, btn("Add", () => { const n = scIn.value.trim(); if (n) { add("sc:" + n); scIn.value = ""; } }))),
      row("Separator", "A thin divider; ⌘-drag it anywhere", btn("Add", () => { let n = 1; while (S.bar.includes("sep:" + n)) n++; add("sep:" + n); })),
      row("AirDrop · Lock screen", null, wrapEl("pill", btn("Add AirDrop", () => add("airdrop")), btn("Add Lock", () => add("lock")))),
    ];
    return [
      group("Look",
        row("Numbers only", "Just the percentages and values: no graphs, bars or rings", toggle(() => S.bar_text_only, (v) => { S.bar_text_only = v; redraw(); })),
        row("Show labels", "A small CPU / MEM label above each value", toggle(() => S.bar_labels, (v) => (S.bar_labels = v))),
        row("Layout", "One item per module, or everything in one item", sel),
        spacingRow(),
        row("Update every", "Longer intervals use less energy", select(SPEEDS, () => S.bar_interval_s, (v) => (S.bar_interval_s = v))),
        adv(row("On battery, update every", "Saves battery while unplugged", select([[0, "Same as above"], [10, "10 s"], [30, "30 s"], [60, "1 min"]], () => S.battery_interval_s || 0, (v) => (S.battery_interval_s = v))))),
      group("Modules", modsRow),
      adv(group("Extras", ...extrasRows, note("App launchers, Shortcut buttons, separators, AirDrop and Lock. Each gets its own item; untick one above to remove it."))),
      group("Troubleshooting", row("Items not showing?", "macOS 26 and later ask you to allow each app under System Settings › Menu Bar. A full menu bar also hides items: show fewer modules.", btn("Open Menu Bar settings", () => call("open_menubar_settings")))),
    ];
  }

  function alertsGroups() {
    const A = S.alerts, rule = (title, sub, key, suffix, min, max) => row(title, sub, number(() => A[key], (v) => (A[key] = v), min, max, suffix));
    return [
      group("Notifications", row("Enable alerts", "Delivered through macOS notifications", toggle(() => A.enabled, (v) => (A.enabled = v))), rule("Quiet time between repeats", null, "cooldown_min", "min", 1, 1440)),
      group("System",
        rule("CPU above", "Sustained, not a spike. 0 = off", "cpu_pct", "%", 0, 100), rule("…for at least", null, "cpu_secs", "s", 5, 3600),
        row("Memory pressure critical", null, toggle(() => A.mem_critical, (v) => (A.mem_critical = v))),
        rule("Disk free below", "0 = off", "disk_free_pct", "%", 0, 90), rule("CPU temperature above", "0 = off", "temp_c", "°C", 0, 120)),
      group("Battery", rule("Battery below", "Only while on battery. 0 = off", "battery_low", "%", 0, 90), row("Battery full", "When it reaches 100% on the charger", toggle(() => A.battery_full, (v) => (A.battery_full = v)))),
      group("Network", rule("Average ping above", "0 = off", "ping_ms", "ms", 0, 5000), rule("Packet loss above", "0 = off", "loss_pct", "%", 0, 100),
        row("Network outage", "Every host stopped answering, and when it is back", toggle(() => A.outage, (v) => (A.outage = v))), row("Captive portal", null, toggle(() => A.captive, (v) => (A.captive = v)))),
    ];
  }

  function pingGroups() {
    return [
      group("Probing",
        row("Hosts", "Up to four, comma separated: a host (ping), tcp:host:443 for hosts that drop ping, or an https:// address (HTTP HEAD, time to first byte, every 5 s at most).", text(() => S.ping_hosts.join(", "), (v) => (S.ping_hosts = v.split(",")), "1.1.1.1, 8.8.8.8")),
        row("Ping every", null, select(SPEEDS, () => S.ping_interval_s, (v) => (S.ping_interval_s = v))),
        row("Warn above", "Marks the menu bar item as slow", number(() => S.ping_warn_ms, (v) => (S.ping_warn_ms = v), 10, 5000, "ms")),
        adv(row("Loss window", "Probes used for loss, average and jitter", number(() => S.loss_window, (v) => (S.loss_window = v), 10, 500)))),
      adv(group("Packet loss",
        row("Measurement", "Passive uses the regular probes. Active sends short bursts.", select([["passive", "Passive"], ["active", "Active bursts"]], () => S.loss_mode, (v) => (S.loss_mode = v))),
        row("Burst every", "Active mode only", number(() => S.active_interval_s, (v) => (S.active_interval_s = v), 5, 600, "s")),
        row("Burst size", "Active mode only", number(() => S.active_burst, (v) => (S.active_burst = v), 2, 20, "probes")))),
      group("DNS and portals",
        row("Probe DNS resolvers", "Latency of your resolvers and 1.1.1.1 / 8.8.8.8 / 9.9.9.9", toggle(() => S.dns_probe, (v) => (S.dns_probe = v))),
        row("Detect captive portals", "Asks captive.apple.com once a minute", toggle(() => S.captive_check, (v) => (S.captive_check = v))),
        adv(row("Revert DNS on captive portals", "Switch to the default DNS while a portal is up, restore afterwards. Asks for your password each time.", toggle(() => S.dns_auto_revert, (v) => (S.dns_auto_revert = v)))),
        row("Show public IP", "Asks api.ipify.org every 10 minutes (off by default)", toggle(() => S.public_ip, (v) => (S.public_ip = v))),
        row("Data usage per app", "A nettop reading every 5 s while traffic flows, once a minute when idle (about 20 ms of CPU each). Connections that open and close in between count as Other", toggle(() => S.net_apps, (v) => (S.net_apps = v)))),
    ];
  }

  function hideGroups() {
    const { hide, apps } = ctxData, H = S.hide;
    if (!ok(hide)) return [group(null, note("Could not read the hide status."))];
    if (!hide.supported) return [group("Not available", row("Needs macOS 27 or later", "macOS 27 hides menu bar items per app through a system mechanism that older versions do not have.", null))];
    const out = [group("Hiding",
      note(hide.note),
      row("Hide menu bar icons", "Hidden apps come back on reveal. Visible apps never hide.", toggle(() => H.enabled, (v) => (H.enabled = v))),
      row("Hide again after", "After a reveal", select([[0, "Never"], [3, "3 s"], [5, "5 s"], [10, "10 s"], [30, "30 s"], [60, "1 min"]], () => H.auto_rehide_s, (v) => (H.auto_rehide_s = v))),
      row("Hide again when I click elsewhere", "Clicks inside menus and other apps' menu bar windows don't count", toggle(() => H.click_away, (v) => (H.click_away = v))))];
    out.push(group("Reveal",
      row("Reveal on hover", "Rest the pointer in the right part of the menu bar", toggle(() => H.hover, (v) => (H.hover = v))),
      adv(row("Hover delay", null, number(() => H.hover_delay_ms, (v) => (H.hover_delay_ms = v), 100, 2000, "ms"))),
      row("Middle click in the menu bar", "Reveals or hides, wherever you click in the bar", toggle(() => H.middle_click, (v) => (H.middle_click = v))),
      row("Click empty menu bar space", "Reveals or hides. Clicks that open a menu or hit an icon are ignored", toggle(() => H.empty_click, (v) => (H.empty_click = v))),
      row("Chevron in the menu bar", "Click reveals or hides, double-click reveals everything", toggle(() => H.chevron, (v) => (H.chevron = v))),
      adv(row("Chevron style", null, select([["chevron", "Chevrons"], ["arrow", "Arrow"], ["dots", "Dots"], ["eye", "Eye"], ["line", "Line"], ["circle", "Circle"]], () => H.chevron_style, (v) => (H.chevron_style = v)))),
      note("Shortcuts: ⌥⌘, reveal or hide · ⌃⌥⌘, reveal everything · ⌥⌘K find a menu bar app · ⌥⌘. open the dashboard · ⌥⌘A keep awake on or off")));
    if (apps) {
      // Layout editor: drag app chips between the three sections (or use the arrow on a chip, or ← → on a focused chip).
      const LANES = [["visible", "Visible", "Always shown"], ["hidden", "Hidden", "Back on reveal"], ["always", "Always hidden", "Only on reveal all"]];
      const lanes = el("div", "lanes");
      const draw = () => lanes.replaceChildren(...LANES.map(([id, title, sub], li) => {
        const lane = el("div", "lane"); lane.append(el("div", "lane-h", title), el("small", "", sub));
        const move = (app, to) => { moveApp(H, app, to); save(); draw(); };
        apps.filter((a) => SECTION_OF(H, a.id) === id).forEach((a) => {
          const chip = el("div", "achip"); chip.draggable = true; chip.tabIndex = 0; chip.title = a.name;
          const next = btn("›", () => move(a.id, LANES[(li + 1) % 3][0]), "mini"); next.title = "Move to " + LANES[(li + 1) % 3][1];
          chip.append(appIcon(a), el("span", "grow", a.name), next);
          chip.addEventListener("dragstart", (e) => { e.dataTransfer.setData("text/plain", a.id); e.dataTransfer.effectAllowed = "move"; chip.classList.add("drag"); });
          chip.addEventListener("dragend", () => chip.classList.remove("drag"));
          chip.addEventListener("keydown", (e) => { if (e.key === "ArrowRight" || e.key === "ArrowLeft") { e.preventDefault(); move(a.id, LANES[(li + (e.key === "ArrowRight" ? 1 : 2)) % 3][0]); } });
          lane.append(chip);
        });
        lane.addEventListener("dragover", (e) => { e.preventDefault(); lane.classList.add("over"); });
        lane.addEventListener("dragleave", (e) => { if (!lane.contains(e.relatedTarget)) lane.classList.remove("over"); });
        lane.addEventListener("drop", (e) => { e.preventDefault(); lane.classList.remove("over"); const app = e.dataTransfer.getData("text/plain"); if (app && SECTION_OF(H, app) !== id) move(app, id); });
        return lane;
      }));
      draw();
      const r1 = el("div", "set col"); r1.append(el("div", "t", "Drag apps between the sections"), lanes);
      const sys = el("div", "mods");
      SYS.forEach(([id, label]) => {
        const l = el("label"), i = el("input"); i.type = "checkbox"; i.checked = H.system_items.includes(id);
        i.addEventListener("change", () => { H.system_items = H.system_items.filter((x) => x !== id); if (i.checked) H.system_items.push(id); save(); });
        l.append(i, document.createTextNode(label)); sys.append(l);
      });
      const r2 = adv(el("div", "set col")); r2.append(el("div", "t", "System items that stay visible"), sys);
      out.push(group("Layout", r1, r2));
    }
    const now = el("div", "pill");
    [["hidden", "Hide now"], ["revealed", "Reveal"], ["all", "Reveal all"]].forEach(([m, label]) => now.append(btn(label, async () => { const r = await call("hide_mode", { mode: m }); flash(ok(r) ? "Done" : errText(r)); })));
    out.push(group("Now", row("Right now", null, now)));
    return out;
  }

  function awakeGroups() {
    const A = S.awake, list = (get, setv, ph) => text(() => (get() || []).join(", "), (v) => setv(v.split(",")), ph);
    const num = (title, sub, key, max, suffix) => row(title, sub, number(() => A[key], (v) => (A[key] = v), 0, max, suffix));
    // Switching one on installs the power helper first (one password dialog, right then).
    const lidToggle = (agents) => {
      const i = el("input", "sw"); i.type = "checkbox"; i.checked = !!(agents ? A.agent_lid : A.lid);
      i.addEventListener("change", async () => {
        const on = i.checked; i.disabled = true; if (on) flash("Asking for your password once…");
        const r = await call("awake_lid_set", { on, agents }); i.disabled = false;
        if (ok(r)) { if (agents) A.agent_lid = r; else A.lid = r; i.checked = r; flash("Saved"); } else { i.checked = !on; flash(errText(r)); }
      });
      return i;
    };
    return [
      group("Sessions",
        row("Keep the display on", "Off lets the screen sleep while the Mac stays awake", toggle(() => A.display, (v) => (A.display = v))),
        row("Also with the lid closed", "For sessions you start. Switching it on asks for your password once (a small helper); normal sleep comes back when the session ends", lidToggle(false)),
        row("Default session length", "Used by the menu switch, barwatch awake and the launch option", select([[0, "Until stopped"], [30, "30 min"], [60, "1 h"], [120, "2 h"], [240, "4 h"], [480, "8 h"]], () => A.default_minutes || 0, (v) => (A.default_minutes = v))),
        row("When a timed session ends", null, select([["none", "Do nothing"], ["display", "Sleep the display"], ["sleep", "Sleep the Mac"]], () => A.end_action || "none", (v) => (A.end_action = v))),
        row("Start a session when Top Frame starts", null, toggle(() => A.start_at_launch, (v) => (A.start_at_launch = v))),
        row("Notify when a session starts or ends", null, toggle(() => A.notify, (v) => (A.notify = v))),
        num("End on low battery", "On battery at or below this level. 0 = never", "low_battery", 90, "%"),
        adv(num("End when the CPU is hotter than", "Protects a closed Mac in a bag. 0 = never, else 50-110", "max_temp_c", 110, "°C"))),
      group("Triggers",
        note("A session starts by itself while any trigger is true and ends when none is. Stopping it by hand pauses the triggers until they clear."),
        row("On the power adapter", null, toggle(() => A.on_power, (v) => (A.on_power = v))),
        row("While the timer runs", null, toggle(() => A.timer, (v) => (A.timer = v))),
        adv(num("Battery at or above", "0 = off", "battery_above", 100, "%")),
        adv(num("CPU at or above", "0 = off", "cpu_above", 100, "%")),
        row("While these apps run", "Process names, comma separated", list(() => A.apps, (v) => (A.apps = v), "Xcode, Zoom")),
        row("On these Wi-Fi networks", "Network names, comma separated. macOS asks once to let Top Frame read the name (Location Services); your location is never read", list(() => A.wifi, (v) => (A.wifi = v), "Home, Office")),
        row("While an external display is connected", null, toggle(() => A.external_display, (v) => (A.external_display = v))),
        adv(num("While the network moves faster than", "A download or upload; held a minute after it slows, and the screen may sleep. 0 = off", "net_kbps", 1000000, "KB/s"))),
      group("AI agents",
        note("Keeps the Mac awake while a coding agent in a terminal works (Claude Code, OpenCode, Kilo Code, Codex, Gemini CLI, Aider…) and lets it sleep once it is done. Working means terminal output (the spinner) or 2% CPU or more from the agent and what it started; the screen may sleep meanwhile."),
        row("While an AI agent works", null, toggle(() => A.agents, (v) => (A.agents = v))),
        row("Done after it is quiet for", null, select([[1, "1 min"], [2, "2 min"], [5, "5 min"], [10, "10 min"], [30, "30 min"]], () => A.agent_idle_min || 2, (v) => (A.agent_idle_min = v))),
        row("When the agents are done", "Only when nothing else keeps the Mac awake", select([["none", "Notify only"], ["display", "Sleep the display"], ["sleep", "Sleep the Mac"]], () => A.agent_end_action || "none", (v) => (A.agent_end_action = v))),
        row("Keep agents working with the lid closed", "Uses the same helper (password once); normal sleep returns when they are done", lidToggle(true)),
        adv(row("Agent commands", "Process names, exact case (the Claude app is not the claude command)", list(() => A.agent_names, (v) => (A.agent_names = v), "claude, opencode, kilo")))),
      adv(group("Shortcuts", note("⌥⌘A starts or stops a session · Menu bar: Keep awake for…, or add the Keep awake module (a cup you click) · Terminal: barwatch awake 30 · URL: barwatch://awake?minutes=30"))),
    ];
  }

  const LID_ACTIONS = [["poweroff", "Power off"], ["reboot", "Restart"], ["hard", "Hard shut down"], ["hard-restart", "Hard restart"], ["nuke", "Cut power (no disk flush, can lose data)"]];
  const LID_PRESETS = [
    ["Default", "Power off after 1 s, always. Also turns the hook and the lid page off", { action: "poweroff", delay_s: 1, when: "any", ignore_external: false, notify: false, dry_run: false, hook_enabled: false, page_enabled: false, cancel_on_open: true }],
    ["Safe", "Power off after 5 s, with a notification", { action: "poweroff", delay_s: 5, when: "any", ignore_external: false, notify: true }],
    ["Desk", "Power off after 3 s, ignored with an external display", { action: "poweroff", delay_s: 3, when: "any", ignore_external: true }],
    ["Guard", "Hard shut down at once, silently", { action: "hard", delay_s: 0, when: "any", ignore_external: false, notify: false }],
    ["Battery", "Power off after 3 s, only on battery", { action: "poweroff", delay_s: 3, when: "battery", ignore_external: false }],
  ];
  function lidGroups() {
    const L = S.lid, info = el("div", "msg"), ctl = el("div", "pill"), log = el("div", "list"), box = el("div"), helper = el("div", "pill"), hMsg = el("div", "sub");
    let key = "", hKey = null;
    const draw = (v) => {
      if (!ok(v)) { info.className = "msg err"; info.textContent = errText(v); return; }
      info.className = "msg"; info.textContent = lidText(v);
      if (hKey !== v.helper) {
        hKey = v.helper;
        hMsg.textContent = v.helper ? "Power helper installed: no more passwords. Once armed, the lid action arms itself every time Top Frame starts. Remove the helper to stop that." : "The first time you arm, macOS asks for your password once (a small helper). Never again after that.";
        helper.replaceChildren(v.helper ? btn("Remove helper", () => act("lid_helper_remove"), "danger") : btn("Install helper now", () => act("lid_helper_install")));
      }
      if (key !== lidKey(v)) { key = lidKey(v); ctl.replaceChildren(...lidButtons(v, act)); }
      log.replaceChildren(...v.log.map((l) => { const i = l.indexOf("  "); return liRow(l.slice(i + 2), l.slice(0, i)); }));
    };
    const act = async (cmd, args) => draw(await call(cmd, args));
    const poll = async () => { if (!info.isConnected) return clearInterval(timer); draw(await call("lid_status")); };
    const timer = setInterval(poll, 1000); call("lid_status").then(draw);
    const controls = () => [
      group("Action",
        row("When the lid closes", "Hard modes skip apps' save prompts: unsaved work is lost", select(LID_ACTIONS, () => L.action, (v) => (L.action = v))),
        row("Delay", "The lid must stay shut this long", number(() => L.delay_s, (v) => (L.delay_s = v), 0, 60, "s")),
        row("Opening the lid cancels", "Off: the countdown keeps running; cancel it from the menu or the lid page", toggle(() => L.cancel_on_open, (v) => (L.cancel_on_open = v))),
        row("Notify when the countdown starts", null, toggle(() => L.notify, (v) => (L.notify = v))),
        row("…with a sound", null, toggle(() => L.sound, (v) => (L.sound = v))),
        row("Dry run", "Log what would happen instead of doing it. Use it to test", toggle(() => L.dry_run, (v) => (L.dry_run = v)))),
      group("Only when",
        row("Power source", null, select([["any", "Always"], ["battery", "On battery only"], ["ac", "On the power adapter only"]], () => L.when, (v) => (L.when = v))),
        row("Ignore with an external display", "Closing the lid at a desk then keeps the Mac running", toggle(() => L.ignore_external, (v) => (L.ignore_external = v))),
        adv(row("Arm when Top Frame starts, even before the first arm", "Once you have armed it with the helper installed, it arms itself at every start anyway", toggle(() => L.arm_at_launch, (v) => (L.arm_at_launch = v))))),
      adv(group("Hook script",
        note("Runs a script of yours right before the action, for example to save work or send a message. It runs as you, never as administrator, with no arguments; it gets BARWATCH_LID_ACTION (and LIDKILL_MODE) and is stopped at the time limit. The action follows either way. It must belong to you and other users must not be able to change it. Not run in a dry run. Off unless you switch it on."),
        row("Run a script before the action", null, toggle(() => L.hook_enabled, (v) => (L.hook_enabled = v))),
        row("Script", "Full path to an executable file", text(() => L.hook || "", (v) => (L.hook = v.trim()), "/Users/you/bin/before-lid.sh")),
        row("Time limit", "1-30 s", number(() => L.hook_timeout_s, (v) => (L.hook_timeout_s = v), 1, 30, "s")),
        (() => {
          const m = el("div", "msg");
          return row("Try it", "Runs the script now with BARWATCH_LID_TEST=1. Nothing powers off", wrapEl("", btn("Run script now", async (b) => {
            b.disabled = true; m.className = "msg"; m.textContent = "Running…";
            const r = await call("lid_hook_test", { path: L.hook || "", timeout: L.hook_timeout_s }); b.disabled = false;
            m.className = ok(r) ? "msg" : "msg err"; m.textContent = ok(r) ? r : errText(r);
          }), m));
        })())),
      adv(group("Lid page",
        note("Like Lidkill's Lid Page: when the lid closes, a window shows this website with the countdown and a Cancel button (on an external display while the lid is shut). It stays on that site: no other sites, pop-ups or downloads. It runs in its own short-lived process."),
        row("Show a website on lid close", null, toggle(() => L.page_enabled, (v) => (L.page_enabled = v))),
        row("Website", "http:// or https://", text(() => L.page_url || "", (v) => (L.page_url = v.trim()), "https://example.com")),
        row("Countdown with the page", "5-120 s, instead of the delay", number(() => L.page_secs, (v) => (L.page_secs = v), 5, 120, "s")))),
      group("Try it",
        (() => {
          const m = el("div", "msg");
          const say = (r, t) => { m.className = ok(r) ? "msg" : "msg err"; m.textContent = ok(r) ? t : errText(r); };
          return wrapEl("", wrapEl("pill",
            btn("Preview countdown", async () => say(await call("lid_preview"), "Previewing: the menu (and the lid page) count down, then nothing happens.")),
            btn("Test the lid for 30 s", async () => say(await call("lid_test", { seconds: 30 }), "For 30 s, close and open the lid: each change is logged below. Nothing runs.")),
            btn("Copy diagnostic report", async () => { const r = await call("lid_report"); if (ok(r)) { try { await navigator.clipboard.writeText(r); } catch { } } say(r, "Report copied."); })), m);
        })()),
      adv(group("Presets", ...LID_PRESETS.map(([name, sub, p]) => row(name, sub, btn("Use", () => { Object.assign(L, p); save(); box.replaceChildren(...controls()); }))))),
    ];
    box.append(...controls());
    return [
      group("Status", info, ctl, hMsg, helper, note("While armed, sleep is off so the Mac stays on with the lid shut until the action runs. Disarming needs no password and restores normal sleep, as does quitting Top Frame.")),
      box,
      group("Activity", log, note("Shortcuts: menu bar › Lid Action · Terminal: barwatch lid on | lid 60 | lid off | lid skip | lid test 30 | lid preview | lid report")),
    ];
  }

  function backupGroups() {
    const ta = el("textarea"), msg = el("div", "msg"), bar2 = el("div", "pill"), wrap = el("div", "set col");
    ta.rows = 7; ta.placeholder = "Paste exported settings here to import them";
    bar2.append(
      btn("Export", async () => { const r = await call("settings_export"); if (ok(r)) { ta.value = r; msg.textContent = (await copyText(r)) ? "Copied to the clipboard" : "Select and copy the text"; } }),
      btn("Import", async () => { const r = await call("settings_import", { json: ta.value }); if (ok(r)) location.reload(); else { msg.className = "msg err"; msg.textContent = errText(r); } }),
      btn("Reset to defaults", async () => { if (!confirm("Reset every Top Frame setting?")) return; const r = await call("settings_reset"); if (ok(r)) location.reload(); else msg.textContent = errText(r); }, "danger"),
    );
    wrap.append(ta, bar2, msg);
    return [group("Backup", wrap)];
  }

  function aboutGroups() {
    const msg = el("div", "msg"), bar2 = el("div", "pill");
    bar2.append(
      btn("Check for updates", async (b) => {
        b.disabled = true; msg.className = "msg"; msg.textContent = "Checking…"; const r = await call("update_check"); b.disabled = false;
        if (ok(r)) { msg.textContent = r.newer ? `New version ${r.latest} is available.` : `You are up to date (${r.latest}).`; if (r.newer) msg.append(" ", btn("Install now", async (b2) => { b2.disabled = true; msg.textContent = "Downloading and installing…"; const u = await call("update_install"); if (!ok(u)) { msg.className = "msg err"; msg.textContent = errText(u); } }, "primary")); } else { msg.className = "msg err"; msg.textContent = errText(r); }
      }, "primary"),
      btn("Copy diagnostics", async () => { const r = await call("diagnostics"); msg.textContent = ok(r) && (await copyText(r)) ? "Copied" : "Could not copy"; }),
      btn("GitHub", () => call("open_url", { url: "https://github.com/OLLAMA123/barwatch" })),
    );
    const cli = el("pre", "cli", "barwatch toggle · reveal-all · hide · open · awake · timer 25 · status\nopen barwatch://toggle    open barwatch://timer?minutes=25");
    const about = group("Top Frame " + (ctxData.version || ""), row("One tiny menu bar app", "Hide icons, watch your network, monitor your Mac. GPL-3.0-or-later.", null), (() => { const w = el("div", "set col"); w.append(bar2, msg); return w; })());
    return [about, ...backupGroups(), adv(group("Scripting", row("Command line and URLs", "Bind them to Shortcuts, Raycast or BetterTouchTool.", null), (() => { const w = el("div", "set col"); w.append(cli); return w; })()))];
  }

  function generalGroups() {
    const login = el("input", "sw"); login.type = "checkbox"; login.checked = ctxData.auto === true;
    login.addEventListener("change", async () => { const r = await call("autostart_set", { on: login.checked }); if (r && r.__error) { login.checked = !login.checked; flash("Could not change login item"); } else flash("Saved"); });
    const out = [];
    if (window.__WELCOME) {
      const w = tpl(`<div class="hero-card"><div><h2>Welcome to Top Frame</h2><p>Your Mac, at a glance, in about 21 MB.</p><ol><li>CPU, memory and ping now live in your menu bar, top right.</li><li>Click any of them for the dashboard, right-click for the menu.</li><li>Nothing there? Allow Top Frame under <b>System Settings › Menu Bar</b>.</li></ol><div class="pill" data-r="act"></div></div></div>`);
      const act = $("[data-r=act]", w);
      act.append(btn("Open Menu Bar settings", () => call("open_menubar_settings")), btn("Got it", async () => { await call("settings_set", { settings: S }); closeWindow(); }, "primary"));
      out.push(w);
    }
    out.push(
      group("Start-up",
        row("Launch at login", null, login),
        adv(row("Show in the Dock", "Top Frame is a menu bar app and hides its Dock icon by default", toggle(() => S.dock_icon, (v) => (S.dock_icon = v)))),
        row("Install updates automatically", "Checks every 6 hours and installs a new version while Top Frame is idle, then restarts it. Downloads are checked against the release's SHA-256 and signature", toggle(() => S.update_check, (v) => (S.update_check = v)))),
      group("Monitoring",
        row("Pause monitoring", "Stops sampling entirely", toggle(() => S.paused, (v) => (S.paused = v))),
        adv(row("Clocks", "Extra time zones, e.g. Europe/Berlin, Asia/Tokyo. The first one feeds the Clock module.", text(() => S.clocks.join(", "), (v) => (S.clocks = v.split(",")), "America/New_York, Asia/Tokyo")))),
    );
    return out;
  }

  const BUILDERS = { general: generalGroups, dashboard: dashboardGroups, menubar: menuBarGroups, ping: pingGroups, alerts: alertsGroups, awake: awakeGroups, lid: lidGroups, hide: hideGroups, about: aboutGroups };

  async function buildSettings() {
    document.body.classList.add("solid", "settings-body");
    S = await call("settings_get");
    if (!ok(S)) { root.textContent = "Could not load settings: " + errText(S); return; }
    S.clocks = S.clocks || []; S.widgets = S.widgets || {};
    const [auto, hide, dash] = await Promise.all([call("autostart_get"), call("hide_status"), call("dash")]);
    const apps = ok(hide) && hide.supported ? await call("running_apps") : null;
    ctxData = { auto, hide, apps, version: ok(dash) ? dash.version : "" };

    const shell = tpl(`<div class="shell"><aside class="side"><div class="brand">${brandLogo}<div><b>Top Frame</b><span data-r="ver"></span></div></div><div data-r="nav" style="display:contents"></div></aside><div class="content" data-r="content"></div></div>`);
    const r = refs(shell); set(r.ver, ctxData.version ? "Version " + ctxData.version : "");
    const show = (id) => {
      const [, title, , , lead] = SECTIONS.find((s) => s[0] === id);
      $$(".nav", shell).forEach((n) => n.classList.toggle("on", n.dataset.id === id));
      r.content.replaceChildren(el("h1", "", title), el("p", "lead", lead), ...BUILDERS[id]());
      r.content.scrollTop = 0;
      try { sessionStorage.setItem("bw-section", id); } catch (_) { /* private mode */ }
    };
    SECTIONS.forEach(([id, title, ico, color]) => {
      const n = tpl(`<button class="nav" data-id="${id}"><div class="ib tile" style="--t:${color}">${icon(ico)}</div><span></span></button>`); $("span", n).textContent = title; n.addEventListener("click", () => show(id)); r.nav.append(n);
    });
    // Fewer choices by default: the rarely needed ones wait behind one switch.
    const advSw = el("input", "sw sm"); advSw.type = "checkbox"; advSw.checked = pref("adv", "") === "1";
    const applyAdv = () => r.content.classList.toggle("adv-on", advSw.checked);
    advSw.addEventListener("change", () => { setPref("adv", advSw.checked ? "1" : ""); applyAdv(); });
    const advRow = el("label", "advsw"); advRow.append(el("span", "", "Show advanced settings"), advSw); shell.querySelector(".side").append(advRow);
    applyAdv();
    root.replaceChildren(shell, Object.assign(el("div", "saved"), { id: "saved" }));
    let start = "general"; try { start = window.__WELCOME ? "general" : window.__FOCUS || sessionStorage.getItem("bw-section") || "general"; } catch (_) { /* ignore */ }
    show(SECTIONS.some((s) => s[0] === start) ? start : start === "backup" ? "about" : "general");
  }

  // ------------------------------------------------------------ boot
  let clocksCache = null;
  // The window stays hidden until the first frame exists (no white flash).
  const shown = () => { if (shown.done) return; shown.done = true; requestAnimationFrame(() => requestAnimationFrame(() => native("popover_ready"))); };
  async function tick() {
    if (window.__hidden || tick.busy) return; // kept ready after closing: no work until shown again
    tick.busy = true;
    try { await tickOnce(); } finally { tick.busy = false; }
  }
  async function tickOnce() {
    clocksCache ??= call("settings_get"); // in parallel with the first dash
    const d = await call("dash");
    if (!ok(d)) { if (!lastDash) { set($("#sub"), "Can't reach the menu bar app"); shown(); } return; }
    const s = await clocksCache;
    d.clocks = ok(s) ? s.clocks || [] : [];
    if (smart == null) { smart = ""; call("smart").then((r) => { if (ok(r) && r) smart = r; }); }
    render(d);
    if (window.__FOCUS && !focusModule.done) { focusModule.done = true; focusModule(window.__FOCUS); }
    shown();
  }
  // A dashboard kept ready after closing comes back: fresh data first, then the window shows.
  window.__reopen = async (f) => {
    window.__hidden = false; shown.done = false; clocksCache = null; // world clocks may have changed meanwhile
    if (f) { focusModule.done = true; focusModule(f); }
    await tickOnce(); // straight away, even if an older tick is still waiting for its answer
  };
  if (VIEW === "settings") buildSettings();
  else { buildPopover(); tick(); setInterval(tick, 1000); }
})();
