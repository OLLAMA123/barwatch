"use strict";
(() => {
  const VIEW = window.__VIEW === "settings" ? "settings" : "popover";
  const HIST = 90;
  const NS = "http://www.w3.org/2000/svg";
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
  const call = async (cmd, args) => {
    try { return await window.__TAURI__.core.invoke("rpc", { cmd, args: args || null }); } catch (e) { return { __error: String(e) }; }
  };
  const ok = (v) => v != null && !v.__error;
  const errText = (v) => (v && v.__error) || "Failed";
  const rate = (b) => { let v = Math.max(0, b || 0), i = 0; while (v >= 1024 && i < 3) { v /= 1024; i++; } return (i === 0 || v >= 10 ? v.toFixed(0) : v.toFixed(1)) + ["B", "K", "M", "G"][i]; };
  const size = (b) => { let v = Math.max(0, b || 0), i = 0; while (v >= 1024 && i < 4) { v /= 1024; i++; } return v.toFixed(i > 2 ? 1 : v >= 100 || i === 0 ? 0 : 1) + " " + ["B", "KB", "MB", "GB", "TB"][i]; };
  const gb = (b) => (b / 1073741824).toFixed(1) + " GB";
  const ms = (v) => (v == null || !isFinite(v) ? "—" : (v < 10 ? v.toFixed(1) : v.toFixed(0)) + " ms");
  const pct = (v) => Math.round(v || 0) + "%";
  const uptime = (s) => { const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60); return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : `${m}m`; };
  const mmss = (s) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  const dur = (s) => (s >= 3600 ? `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m` : s >= 60 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${s}s`);
  const clean = (n) => String(n).replace(/\.app$/i, "");

  async function copyText(t) {
    try { await navigator.clipboard.writeText(t); return true; } catch (_) { /* fall through */ }
    const ta = el("textarea"); ta.value = t; ta.style.cssText = "position:fixed;opacity:0"; document.body.append(ta); ta.select();
    let done = false; try { done = document.execCommand("copy"); } catch (_) { /* ignore */ }
    ta.remove(); return done;
  }

  function svgNode(cls) {
    const s = document.createElementNS(NS, "svg");
    s.setAttribute("class", cls || "spark"); s.setAttribute("viewBox", "0 0 180 36"); s.setAttribute("preserveAspectRatio", "none");
    s.innerHTML = '<path class="area"/><path class="line"/><g class="marks"></g>';
    return s;
  }
  function spark(vals, max, cls) {
    const svg = svgNode(cls);
    const W = 180, H = 36, step = W / (HIST - 1), n = vals.length;
    const top = max || Math.max(1, ...vals.filter((v) => v != null));
    const x = (i) => W - (n - 1 - i) * step;
    const y = (v) => H - 2 - (Math.min(v, top) / top) * (H - 4);
    let line = "", area = "", marks = "", seg = [];
    const pt = (p) => p[0].toFixed(1) + " " + p[1].toFixed(1);
    const flush = () => {
      if (seg.length) {
        line += "M" + seg.map(pt).join("L");
        area += `M${seg[0][0].toFixed(1)} ${H}L` + seg.map(pt).join("L") + `L${seg[seg.length - 1][0].toFixed(1)} ${H}Z`;
      }
      seg = [];
    };
    vals.forEach((v, i) => {
      if (v == null) { flush(); marks += `<line x1="${x(i).toFixed(1)}" x2="${x(i).toFixed(1)}" y1="${H - 9}" y2="${H}"/>`; }
      else seg.push([x(i), y(v)]);
    });
    flush();
    $(".line", svg).setAttribute("d", line); $(".area", svg).setAttribute("d", area); $(".marks", svg).innerHTML = marks;
    return svg;
  }
  const kv = (pairs) => { const d = el("div", "kv"); pairs.filter(Boolean).forEach(([k, v]) => d.append(el("span", "", k), el("span", "", v))); return d; };
  const list = (rows) => { const d = el("div", "list"); rows.forEach(([a, b]) => { const r = el("div", "li"); r.append(el("span", "", a), el("span", "", b)); d.append(r); }); return d; };
  function card(title, color, right) {
    const c = el("section", "card");
    if (color) c.style.setProperty("--c", color);
    const r = el("div", "row"); r.append(el("h3", "", title));
    if (right != null) r.append(el("b", "val", right));
    c.append(r); return c;
  }
  const bar = (frac, color) => { const b = el("div", "bar"); const i = el("i"); i.style.width = Math.min(100, Math.max(0, frac * 100)) + "%"; if (color) i.style.background = color; b.append(i); return b; };
  function stack(parts, total) {
    const b = el("div", "stack");
    parts.forEach((p) => { const i = el("i"); i.style.width = Math.max(0, (100 * p.v) / Math.max(1, total)) + "%"; i.style.background = p.color; b.append(i); });
    return b;
  }
  function legend(parts) {
    const d = el("div", "legend");
    parts.forEach((p) => { const s = el("span"); const dot = el("i"); dot.style.background = p.color; s.append(dot, document.createTextNode(`${p.label} ${p.text}`)); d.append(s); });
    return d;
  }
  const chip = (text, kind) => el("span", "chip" + (kind ? " " + kind : ""), text);
  const btn = (text, fn, cls) => { const b = el("button", "btn" + (cls ? " " + cls : ""), text); b.addEventListener("click", () => fn(b)); return b; };
  const liRow = (a, b) => { const r = el("div", "li"); r.append(el("span", "", a), el("span", "", b)); return r; };
  const setText = (id, t) => { const e = document.getElementById(id); if (e && e.textContent !== t) e.textContent = t; };

  // ------------------------------------------------------------ popover
  let tab = "ov", procTimer = null, netInit = false, lastDash = null, smart = null, sensorsOpen = false;
  const tools = {};

  function buildPopover() {
    root.innerHTML = `
    <div class="top"><span class="dot" id="dot"></span><h1>Barwatch</h1><span class="sub" id="sub"></span></div>
    <div class="tabs" id="tabs"><button data-t="ov" class="on">Overview</button><button data-t="net">Network</button><button data-t="proc">Processes</button><button data-t="tools">Tools</button></div>
    <div class="pane on" id="p-ov"></div>
    <div class="pane" id="p-net"><div id="net-live" style="display:contents"></div>
      <section class="card" id="dns-card"><div class="row"><h3>DNS</h3><span class="small mut" id="dns-svc"></span></div>
        <div class="small mut" id="dns-cur" style="margin-top:4px"></div>
        <div class="pill"><select id="dns-sel"></select><button class="btn primary" id="dns-go">Apply</button></div>
        <div class="pill"><input type="text" id="dns-custom" placeholder="Custom: 1.1.1.1, 9.9.9.9"><button class="btn" id="dns-go2">Use</button></div>
        <div class="msg" id="dns-msg">Changing DNS asks for your administrator password.</div></section></div>
    <div class="pane" id="p-proc"><div id="proc-live" style="display:contents"></div><div id="proc-more" style="display:contents"></div></div>
    <div class="pane" id="p-tools"></div>
    <div class="foot"><button id="b-set">Settings…</button><button id="b-pause">Pause</button><span class="sp"></span><button id="b-quit">Quit</button></div>`;
    $$("#tabs button").forEach((b) => b.addEventListener("click", () => selectTab(b.dataset.t)));
    $("#b-set").addEventListener("click", () => call("open_settings"));
    $("#b-quit").addEventListener("click", () => call("quit"));
    $("#b-pause").addEventListener("click", async () => {
      const s = await call("settings_get");
      if (ok(s)) await call("settings_set", { settings: { ...s, paused: !s.paused } });
    });
    $("#dns-go").addEventListener("click", () => applyDns("dns_set", { preset: $("#dns-sel").value }));
    $("#dns-go2").addEventListener("click", () => applyDns("dns_set_custom", { servers: $("#dns-custom").value }));
    buildTools();
  }

  function selectTab(t) {
    tab = t;
    $$("#tabs button").forEach((b) => b.classList.toggle("on", b.dataset.t === t));
    $$(".pane").forEach((p) => p.classList.toggle("on", p.id === "p-" + t));
    clearInterval(procTimer);
    if (t === "proc") { pollProcs(); procTimer = setInterval(pollProcs, 2000); } else call("procs_stop");
    if (t === "net" && !netInit) { netInit = true; loadDns(); }
    if (lastDash) render(lastDash);
  }

  async function pollProcs() {
    const p = await call("procs");
    if (!ok(p)) return;
    const mk = (title, rows, f) => { const c = card(title); c.append(list(rows.map((r) => [clean(r.name), f(r)]))); return c; };
    $("#proc-live").replaceChildren(
      mk("Top CPU", p.cpu, (r) => r.cpu.toFixed(1) + "%"),
      mk("Top memory", p.mem, (r) => size(r.mem)),
      mk("Top disk activity", p.disk.filter((r) => r.io > 0), (r) => rate(r.io) + "/s"),
    );
    if (!$("#proc-more").children.length) {
      const c = card("More"); c.append(el("div", "small mut", "Network and energy need a short measurement (about 2 s)."));
      const out = el("div", "list"), row = el("div", "pill");
      row.append(
        btn("Top network", async (b) => { b.disabled = true; const r = await call("top_net"); b.disabled = false; out.replaceChildren(...(ok(r) && r.length ? r.map((x) => liRow(clean(x.name), rate(x.bps) + "/s")) : [liRow("Nothing is using the network", "")])); }),
        btn("Top energy", async (b) => { b.disabled = true; const r = await call("top_energy"); b.disabled = false; out.replaceChildren(...(ok(r) && r.length ? r.map((x) => liRow(clean(x.name), x.power.toFixed(1))) : [liRow("No data", "")])); }),
      );
      c.append(row, out); $("#proc-more").append(c);
    }
  }

  async function loadDns() {
    const info = await call("dns_info");
    if (!ok(info)) return;
    setText("dns-svc", info.service ? `${info.service} · ${info.interface}` : "no active service");
    setText("dns-cur", info.servers.length ? "Using " + info.servers.join(", ") : "Using system default");
    $("#dns-sel").replaceChildren(...info.presets.map((p) => { const o = el("option", "", p === "default" ? "System default" : p); o.value = p; return o; }));
  }

  async function applyDns(cmd, args) {
    const msg = $("#dns-msg"), btns = $$("#dns-card .btn");
    btns.forEach((b) => (b.disabled = true)); msg.className = "msg"; msg.textContent = "Waiting for authorization…";
    const r = await call(cmd, args);
    btns.forEach((b) => (b.disabled = false));
    if (ok(r) && typeof r === "string") { msg.textContent = r; loadDns(); } else { msg.className = "msg err"; msg.textContent = errText(r); }
  }

  // ---- Tools tab (built once, state refreshed from each dash)
  function buildTools() {
    const p = $("#p-tools");
    const speed = card("Speed test"), sOut = el("div", "msg", "Uses Apple's networkQuality. Takes about 20 seconds and some data."), sRow = el("div", "pill");
    sRow.append(btn("Run speed test", async (b) => {
      b.disabled = true; sOut.className = "msg"; sOut.textContent = "Measuring…";
      const r = await call("speed_test"); b.disabled = false;
      if (ok(r)) sOut.textContent = `↓ ${r.down_mbps.toFixed(0)} Mbit/s · ↑ ${r.up_mbps.toFixed(0)} Mbit/s${r.rpm ? " · " + r.rpm + " RPM" : ""}${r.rtt_ms ? " · " + r.rtt_ms.toFixed(0) + " ms idle latency" : ""}`;
      else { sOut.className = "msg err"; sOut.textContent = errText(r); }
    }, "primary"));
    speed.append(sRow, sOut);

    const tr = card("Traceroute"), trIn = el("input"), trOut = el("div", "list"), trMsg = el("div", "msg"), trRow = el("div", "pill");
    trIn.type = "text"; trIn.placeholder = "example.com"; trIn.value = "1.1.1.1";
    trRow.append(trIn, btn("Trace", async (b) => {
      b.disabled = true; trMsg.className = "msg"; trMsg.textContent = "Tracing (up to 45 s)…"; trOut.replaceChildren();
      const r = await call("traceroute", { host: trIn.value }); b.disabled = false;
      if (ok(r)) { trMsg.textContent = ""; trOut.replaceChildren(...r.map((h) => liRow(`${h.n}  ${h.ip || "*"}`, h.ms == null ? "" : ms(h.ms)))); } else { trMsg.className = "msg err"; trMsg.textContent = errText(r); }
    }));
    tr.append(trRow, trMsg, trOut);

    const net = card("Network"), nRow = el("div", "pill"), nMsg = el("div", "msg");
    nRow.append(
      btn("Wi-Fi off", async () => { const r = await call("wifi_power", { on: false }); nMsg.textContent = ok(r) || r == null ? "Wi-Fi switched off" : errText(r); }),
      btn("Wi-Fi on", async () => { const r = await call("wifi_power", { on: true }); nMsg.textContent = ok(r) || r == null ? "Wi-Fi switched on" : errText(r); }),
      btn("Flush DNS", async (b) => { b.disabled = true; nMsg.textContent = "Waiting for authorization…"; const r = await call("dns_flush"); b.disabled = false; nMsg.textContent = ok(r) ? r : errText(r); }),
    );
    net.append(nRow, nMsg);

    const awake = card("Keep awake"), aRow = el("div", "pill");
    tools.awakeBtn = btn("Keep Mac awake", () => call("awake_set", { on: !tools.awake }));
    aRow.append(tools.awakeBtn);
    awake.append(el("div", "small mut", "Stops the Mac and display from sleeping until you turn it off or quit."), aRow);

    const timer = card("Timer"), tRow = el("div", "pill");
    tools.timerVal = el("b", "val", ""); $(".row", timer).append(tools.timerVal);
    [5, 10, 25, 45].forEach((m) => tRow.append(btn(m + " min", () => call("timer_start", { secs: m * 60 }))));
    tRow.append(btn("Stop", () => call("timer_stop")));
    timer.append(tRow, el("div", "small mut", "Notifies you when it ends. Add the Timer module to the menu bar to watch it count down."));

    tools.hide = card("Menu bar icons"); tools.hideInfo = el("div", "small mut");
    const hRow = el("div", "pill");
    hRow.append(btn("Hide", () => call("hide_mode", { mode: "hidden" })), btn("Reveal", () => call("hide_mode", { mode: "revealed" })), btn("Reveal all", () => call("hide_mode", { mode: "all" })));
    tools.hide.append(tools.hideInfo, hRow);

    const more = card("Barwatch"), mMsg = el("div", "msg"), mRow = el("div", "pill");
    mRow.append(
      btn("Copy diagnostics", async () => { const r = await call("diagnostics"); mMsg.textContent = ok(r) && (await copyText(r)) ? "Copied" : "Could not copy"; }),
      btn("Check for updates", async (b) => {
        b.disabled = true; mMsg.className = "msg"; mMsg.textContent = "Checking…"; const r = await call("update_check"); b.disabled = false;
        if (ok(r)) { mMsg.textContent = r.newer ? `New version ${r.latest} is available.` : `You are up to date (${r.latest}).`; if (r.newer && r.url) mMsg.append(" ", btn("Open", () => call("open_url", { url: r.url }))); } else { mMsg.className = "msg err"; mMsg.textContent = errText(r); }
      }),
    );
    more.append(mRow, mMsg);
    p.append(speed, tr, net, awake, timer, tools.hide, more);
  }

  // ---- Overview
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
      if (m.length) { const v = how === "avg" ? m.reduce((a, t) => a + t.c, 0) / m.length : Math.max(...m.map((t) => t.c)); rows.push([name, v.toFixed(0) + " °C"]); }
    });
    temps.filter((t) => !used.has(t)).forEach((t) => rows.push([t.label, t.c.toFixed(0) + " °C"]));
    return rows;
  }

  function overview(d) {
    const s = d.snap, out = [];

    const cpu = card("CPU", "var(--cpu)", pct(s.cpu)); cpu.append(spark(s.cpu_hist, 100));
    if (s.cpu_idle || s.cpu_user) {
      cpu.append(stack([{ v: s.cpu_user, color: "var(--cpu)" }, { v: s.cpu_system, color: "var(--up)" }, { v: s.cpu_idle, color: "var(--track)" }], 100),
        legend([{ label: "User", text: pct(s.cpu_user), color: "var(--cpu)" }, { label: "System", text: pct(s.cpu_system), color: "var(--up)" }, { label: "Idle", text: pct(s.cpu_idle), color: "var(--track)" }]));
    }
    if (s.cores.length) {
      const groups = s.ecores && s.pcores && s.ecores + s.pcores === s.cores.length ? [["Efficiency", s.cores.slice(0, s.ecores)], ["Performance", s.cores.slice(s.ecores)]] : [["Cores", s.cores]];
      groups.forEach(([name, cs]) => {
        const g = el("div", "coregroup"); g.append(el("span", "small mut", `${name} · ${cs.length}`));
        const cores = el("div", "cores"); cs.forEach((v) => { const i = el("i"); i.style.height = Math.max(2, (v / 100) * 22) + "px"; cores.append(i); });
        g.append(cores); cpu.append(g);
      });
    }
    cpu.append(kv([["Load", s.load.map((v) => v.toFixed(2)).join("  ")], s.uptime ? ["Uptime", uptime(s.uptime)] : null, s.cpu_temp != null ? ["Temperature", s.cpu_temp.toFixed(0) + " °C"] : null]));
    out.push(cpu);

    const mem = card("Memory", "var(--mem)", `${gb(s.mem_used)} of ${gb(s.mem_total)}`);
    mem.append(stack([{ v: s.mem_app, color: "var(--mem)" }, { v: s.mem_wired, color: "var(--disk)" }, { v: s.mem_compressed, color: "var(--gpu)" }, { v: s.mem_cached, color: "var(--down)" }, { v: s.mem_free, color: "var(--track)" }], s.mem_total));
    mem.append(legend([{ label: "App", text: gb(s.mem_app), color: "var(--mem)" }, { label: "Wired", text: gb(s.mem_wired), color: "var(--disk)" }, { label: "Compressed", text: gb(s.mem_compressed), color: "var(--gpu)" }, { label: "Cached", text: gb(s.mem_cached), color: "var(--down)" }]));
    const pr = ["", "Normal", "Warning", "Critical"][s.mem_pressure], mrow = el("div", "row small");
    mrow.style.marginTop = "6px"; mrow.append(el("span", "mut", s.swap_total ? `Swap ${gb(s.swap_used)} of ${gb(s.swap_total)}` : "No swap in use"));
    if (pr) mrow.append(chip(pr, s.mem_pressure === 2 ? "warn" : s.mem_pressure === 3 ? "bad" : ""));
    mem.append(mrow, spark(s.mem_hist, 100)); out.push(mem);

    const net = card("Network", null, s.ifaces.length ? s.ifaces[0].name + " · " + s.ifaces[0].ips[0] : ""); $(".val", net).className = "small mut";
    const pair = el("div", "pair"), dn = el("div"), upc = el("div");
    dn.style.setProperty("--c", "var(--down)"); dn.append(el("div", "small mut", "↓ Download"), el("b", "val", rate(s.net_down) + "/s"), spark(s.down_hist, 0, "spark sm"));
    upc.style.setProperty("--c", "var(--up)"); upc.append(el("div", "small mut", "↑ Upload"), el("b", "val", rate(s.net_up) + "/s"), spark(s.up_hist, 0, "spark sm"));
    pair.append(dn, upc); net.append(pair, kv([["Today", `↓ ${size(s.today_down)}  ↑ ${size(s.today_up)}`], ["Since launch", `↓ ${size(s.session_down)}  ↑ ${size(s.session_up)}`]])); out.push(net);

    if (s.wifi) {
      const w = s.wifi, bars = w.rssi >= -55 ? 4 : w.rssi >= -65 ? 3 : w.rssi >= -75 ? 2 : w.rssi >= -85 ? 1 : 0;
      const wf = card("Wi-Fi", "var(--down)", "▂▄▆█".slice(0, bars) + "▁▁▁▁".slice(bars) + `  ${w.rssi} dBm`);
      wf.append(kv([["Network", w.ssid || "hidden (needs Location Services)"], ["Link speed", w.tx_rate.toFixed(0) + " Mbit/s"], ["Channel", String(w.channel)], ["Signal-to-noise", `${w.rssi - w.noise} dB`]])); out.push(wf);
    }

    const disk = card("Disk", "var(--disk)", pct((100 * s.disk_used) / Math.max(1, s.disk_total)));
    (s.disks.length ? s.disks : [{ name: "Startup disk", used: s.disk_used, total: s.disk_total }]).forEach((v) => {
      const r = el("div", "voltop"); r.append(el("span", "", v.name), el("span", "mut small", `${gb(v.used)} of ${gb(v.total)}`)); disk.append(r, bar(v.used / Math.max(1, v.total), "var(--disk)"));
    });
    disk.append(kv([["Read", rate(s.disk_read) + "/s"], ["Write", rate(s.disk_write) + "/s"], smart ? ["Health (SMART)", smart] : null])); out.push(disk);

    if (s.battery) {
      const b = s.battery, c = card("Battery", "var(--ok)", pct(b.percent)); c.append(bar(b.percent / 100, "var(--ok)"));
      const bt = s.temps.find((t) => t.label.toLowerCase().includes("battery"));
      c.append(kv([
        ["Status", b.full ? "Fully charged" : b.charging ? "Charging" : b.plugged ? "Plugged in" : "On battery"],
        b.minutes != null ? [b.charging ? "Time to full" : "Time left", `${Math.floor(b.minutes / 60)}h ${b.minutes % 60}m`] : null,
        b.watts != null ? [b.charging ? "Charging power" : "Power draw", b.watts.toFixed(1) + " W"] : null,
        b.adapter_watts ? ["Charger", b.adapter_watts + " W"] : null,
        b.health != null ? ["Maximum capacity", b.health.toFixed(0) + "%"] : null,
        b.cycles != null ? ["Cycles", String(b.cycles)] : null,
        bt ? ["Temperature", bt.c.toFixed(0) + " °C"] : b.temp_c != null ? ["Temperature", b.temp_c.toFixed(1) + " °C"] : null,
      ])); out.push(c);
    }
    if (s.gpu != null) { const g = card(s.gpu_name || "GPU", "var(--gpu)", pct(s.gpu)); g.append(spark(s.gpu_hist, 100)); if (s.gpu_temp != null) g.append(kv([["Temperature", s.gpu_temp.toFixed(0) + " °C"]])); out.push(g); }
    if (s.temps.length) {
      const c = card("Sensors"), rows = sensorRows(s.temps);
      c.append(list(sensorsOpen ? s.temps.map((t) => [t.label, t.c.toFixed(0) + " °C"]) : rows));
      const t = el("button", "link", sensorsOpen ? "Group sensors" : `Show all ${s.temps.length}`); t.addEventListener("click", () => { sensorsOpen = !sensorsOpen; render(lastDash); }); c.append(t); out.push(c);
    }
    if (s.bluetooth.length) { const c = card("Bluetooth"); c.append(list(s.bluetooth.map((t) => [t.name, t.percent + "%"]))); out.push(c); }
    if (d.clocks && d.clocks.length) {
      const c = card("Clocks");
      c.append(list(d.clocks.map((z) => { try { return [z.split("/").pop().replace(/_/g, " "), new Date().toLocaleTimeString([], { timeZone: z, hour: "2-digit", minute: "2-digit" })]; } catch { return [z, "?"]; } })));
      out.push(c);
    }
    return out;
  }

  function quality(t) {
    if (!t || !t.samples) return null;
    if (t.last == null && t.loss >= 100) return ["Offline", "bad"];
    const score = 100 - Math.min(60, t.avg / 5) - Math.min(25, t.jitter * 2) - Math.min(40, t.loss * 4);
    return score >= 85 ? ["Excellent", ""] : score >= 70 ? ["Good", ""] : score >= 50 ? ["Fair", "warn"] : ["Poor", "bad"];
  }

  function renderNet(d) {
    const p = d.ping, out = [], st = p.captive.state;
    if (st === "portal") {
      const b = el("div", "banner"); b.append(el("b", "", "Captive portal: sign in to use this network"));
      if (p.captive.url) b.append(btn("Open login", () => call("open_url", { url: p.captive.url }), "primary"));
      out.push(b);
    } else if (st === "offline") { const b = el("div", "banner bad"); b.append(el("b", "", "No connection")); out.push(b); }
    p.targets.forEach((t, i) => {
      const c = card(t.host, i ? "var(--down)" : "var(--ping)", t.last == null ? (t.samples ? "lost" : "…") : ms(t.last));
      const q = i === 0 ? quality(t) : null; if (q) c.firstChild.insertBefore(chip(q[0], q[1]), c.firstChild.lastChild);
      c.append(spark(t.hist), kv([["Average", ms(t.avg)], ["Min / Max", `${ms(t.min)} / ${ms(t.max)}`], ["Jitter", ms(t.jitter)], ["Packet loss", t.loss.toFixed(1) + "%"]]));
      out.push(c);
    });
    if (p.dns.length) { const c = card("DNS latency"); c.append(list(p.dns.map((r) => [r.server + (r.system ? "  (system)" : ""), r.ms == null ? "no reply" : ms(r.ms)]))); out.push(c); }
    if (d.outages && d.outages.length) {
      const c = card("Outages");
      c.append(list(d.outages.map((o) => [new Date(o.start * 1000).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }), o.end ? (o.end === o.start ? "unknown length" : dur(o.end - o.start)) : "ongoing"]))); out.push(c);
    }
    const ifs = d.snap.ifaces;
    if (ifs.length || p.public_ip) {
      const c = card("Addresses"), rows = ifs.map((i) => [i.name, i.ips.join(", ")]);
      if (p.public_ip) rows.unshift(["Public", p.public_ip]);
      c.append(list(rows)); out.push(c);
    }
    $("#net-live").replaceChildren(...out);
  }

  function render(d) {
    lastDash = d;
    const s = d.snap, p = d.ping;
    const first = p.targets.find((t) => t.last != null), state = p.captive.state;
    const bad = d.paused ? "" : state === "offline" || (p.targets.length && !first && p.targets[0].samples > 0) ? "bad" : state === "portal" || (first && first.loss > 5) ? "warn" : "";
    $("#dot").className = "dot " + bad;
    setText("sub", d.paused ? "Paused" : `${s.host || ""}${s.uptime ? " · up " + uptime(s.uptime) : ""}`);
    $("#b-pause").textContent = d.paused ? "Resume" : "Pause";
    tools.awake = d.awake;
    if (tools.awakeBtn) tools.awakeBtn.textContent = d.awake ? "Allow sleep again" : "Keep Mac awake";
    if (tools.timerVal) tools.timerVal.textContent = d.timer ? mmss(d.timer[0]) : "";
    if (tools.hideInfo) tools.hideInfo.textContent = d.hide === "hidden" ? "Icons are hidden." : d.hide === "revealed" ? "Hidden icons are revealed." : "All icons are shown.";
    if (tab === "ov") $("#p-ov").replaceChildren(...overview(d));
    if (tab === "net") renderNet(d);
  }

  // ------------------------------------------------------------ settings
  const MODS = [["cpu", "CPU"], ["mem", "Memory"], ["gpu", "GPU"], ["disk", "Disk"], ["net", "Network speed"], ["batt", "Battery"], ["ping", "Ping"], ["temp", "CPU temperature"], ["wifi", "Wi-Fi signal"], ["clock", "Clock"], ["timer", "Timer"]];
  const STYLES = [["auto", "Auto"], ["bars", "Bar graph"], ["line", "Line graph"], ["gauge", "Gauge"], ["ring", "Ring"], ["text", "Text only"]];
  const SYS = [[2, "Clock"], [8, "Control Center"], [6, "Wi-Fi"], [1, "Bluetooth"], [0, "Battery"], [5, "Sound"], [3, "Displays"], [4, "Keyboard"], [7, "Screen Mirroring"]];
  const SPEEDS = [[1, "1 s"], [2, "2 s"], [3, "3 s"], [5, "5 s"], [10, "10 s"], [30, "30 s"]];
  let S = null, saveTimer = null;

  function save() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      const r = await call("settings_set", { settings: S });
      if (ok(r)) { S = r; flash("Saved"); } else flash("Could not save: " + errText(r));
    }, 250);
  }
  function flash(t) { const f = $("#saved"); f.textContent = t; f.classList.add("on"); clearTimeout(flash.t); flash.t = setTimeout(() => f.classList.remove("on"), 1600); }
  function row(title, sub, control) {
    const r = el("div", "set"), t = el("div", "t", title);
    if (sub) t.append(el("small", "", sub));
    r.append(t); if (control) r.append(control); return r;
  }
  function toggle(get, set) { const i = el("input", "sw"); i.type = "checkbox"; i.checked = !!get(); i.addEventListener("change", () => { set(i.checked); save(); }); return i; }
  function select(opts, get, set) {
    const s = el("select"); opts.forEach(([v, l]) => { const o = el("option", "", l); o.value = v; s.append(o); });
    s.value = String(get()); s.addEventListener("change", () => { set(typeof opts[0][0] === "number" ? Number(s.value) : s.value); save(); }); return s;
  }
  function number(get, set, min, max, suffix) {
    const w = el("span", "numwrap"), i = el("input"); i.type = "number"; i.min = min; i.max = max; i.value = get();
    i.addEventListener("change", () => { set(Number(i.value)); save(); }); w.append(i); if (suffix) w.append(el("span", "mut small", " " + suffix)); return w;
  }
  function text(get, set, ph) { const i = el("input"); i.type = "text"; i.value = get(); i.placeholder = ph || ""; i.addEventListener("change", () => { set(i.value); save(); }); return i; }
  const group = (title, ...rows) => { const c = el("section", "card"); if (title) c.append(el("h2", "gh", title)); c.append(...rows); return c; };
  const note = (t) => el("div", "msg", t);

  function menuBarGroup() {
    const order = () => [...S.bar, ...MODS.map((m) => m[0]).filter((m) => !S.bar.includes(m))];
    const wrap = el("div", "mods2");
    const redraw = () => {
      wrap.replaceChildren(...order().map((id) => {
        const on = S.bar.includes(id), name = MODS.find((m) => m[0] === id)[1], r = el("div", "modrow" + (on ? "" : " off"));
        const cb = el("input"); cb.type = "checkbox"; cb.checked = on;
        cb.addEventListener("change", () => { S.bar = cb.checked ? [...S.bar, id] : S.bar.filter((m) => m !== id); save(); redraw(); });
        const sel = select(STYLES, () => S.widgets[id] || "auto", (v) => { if (v === "auto") delete S.widgets[id]; else S.widgets[id] = v; });
        const up = btn("↑", () => { const i = S.bar.indexOf(id); if (i > 0) { [S.bar[i - 1], S.bar[i]] = [S.bar[i], S.bar[i - 1]]; save(); redraw(); } }, "mini");
        const dn = btn("↓", () => { const i = S.bar.indexOf(id); if (i >= 0 && i < S.bar.length - 1) { [S.bar[i + 1], S.bar[i]] = [S.bar[i], S.bar[i + 1]]; save(); redraw(); } }, "mini");
        r.append(cb, el("span", "grow", name), sel, up, dn); up.disabled = dn.disabled = !on; return r;
      }));
    };
    redraw();
    const sel = el("select"); [["items", "Separate items"], ["single", "Single item"]].forEach(([v, l]) => { const o = el("option", "", l); o.value = v; sel.append(o); });
    sel.value = S.bar_mode || "items"; sel.addEventListener("change", () => { S.bar_mode = sel.value; save(); });
    const modsRow = el("div", "set col"); modsRow.append(el("div", "t", "Modules, order and widget style"), wrap);
    return group("Menu bar",
      row("Style", "One item per module like Stats, or one combined item", sel),
      row("Show labels", "CPU 12% instead of 12%", toggle(() => S.bar_labels, (v) => (S.bar_labels = v))),
      row("Update every", "Longer intervals use less energy", select(SPEEDS, () => S.bar_interval_s, (v) => (S.bar_interval_s = v))),
      modsRow,
      row("Items not showing?", "macOS 26 and later ask you to allow each app under System Settings › Menu Bar. A full menu bar also hides items: show fewer modules.", btn("Open Menu Bar settings", () => call("open_menubar_settings"))));
  }

  function alertsGroup() {
    const A = S.alerts;
    const rule = (title, sub, key, suffix, min, max) => row(title, sub, number(() => A[key], (v) => (A[key] = v), min, max, suffix));
    return group("Alerts",
      row("Notifications", "Off by default. Delivered through macOS notifications.", toggle(() => A.enabled, (v) => (A.enabled = v))),
      rule("CPU above", "Sustained, not a spike. 0 = off", "cpu_pct", "%", 0, 100),
      rule("…for at least", null, "cpu_secs", "s", 5, 3600),
      row("Memory pressure critical", null, toggle(() => A.mem_critical, (v) => (A.mem_critical = v))),
      rule("Disk free below", "0 = off", "disk_free_pct", "%", 0, 90),
      rule("Battery below", "Only while on battery. 0 = off", "battery_low", "%", 0, 90),
      row("Battery full", "When it reaches 100% on the charger", toggle(() => A.battery_full, (v) => (A.battery_full = v))),
      rule("CPU temperature above", "0 = off", "temp_c", "°C", 0, 120),
      rule("Average ping above", "0 = off", "ping_ms", "ms", 0, 5000),
      rule("Packet loss above", "0 = off", "loss_pct", "%", 0, 100),
      row("Network outage", "Every host stopped answering, and when it is back", toggle(() => A.outage, (v) => (A.outage = v))),
      row("Captive portal", null, toggle(() => A.captive, (v) => (A.captive = v))),
      rule("Quiet time between repeats", null, "cooldown_min", "min", 1, 1440));
  }

  function pingGroup() {
    return group("Ping & DNS",
      row("Hosts", "Up to four, comma separated. Use tcp:host:443 for hosts that drop ping.", text(() => S.ping_hosts.join(", "), (v) => (S.ping_hosts = v.split(",")), "1.1.1.1, 8.8.8.8")),
      row("Ping every", null, select(SPEEDS, () => S.ping_interval_s, (v) => (S.ping_interval_s = v))),
      row("Warn above", "Shows ⚠ in the menu bar", number(() => S.ping_warn_ms, (v) => (S.ping_warn_ms = v), 10, 5000, "ms")),
      row("Loss window", "Probes used for loss, average and jitter", number(() => S.loss_window, (v) => (S.loss_window = v), 10, 500)),
      row("Packet loss measurement", "Passive uses the regular probes. Active sends short bursts.", select([["passive", "Passive"], ["active", "Active bursts"]], () => S.loss_mode, (v) => (S.loss_mode = v))),
      row("Burst every", "Active mode only", number(() => S.active_interval_s, (v) => (S.active_interval_s = v), 5, 600, "s")),
      row("Burst size", "Active mode only", number(() => S.active_burst, (v) => (S.active_burst = v), 2, 20, "probes")),
      row("Probe DNS resolvers", "Latency of your resolvers and 1.1.1.1 / 8.8.8.8 / 9.9.9.9", toggle(() => S.dns_probe, (v) => (S.dns_probe = v))),
      row("Detect captive portals", "Asks captive.apple.com once a minute", toggle(() => S.captive_check, (v) => (S.captive_check = v))),
      row("Revert DNS on captive portals", "Switch to the default DNS while a portal is up, restore afterwards. Asks for your password each time.", toggle(() => S.dns_auto_revert, (v) => (S.dns_auto_revert = v))),
      row("Show public IP", "Asks api.ipify.org every 10 minutes (off by default)", toggle(() => S.public_ip, (v) => (S.public_ip = v))));
  }

  function hideGroup(hide, apps) {
    const H = S.hide;
    if (!ok(hide)) return null;
    const rows = [note(hide.note)];
    rows.push(row("Hide menu bar icons", "Hidden apps come back on reveal. Visible apps never hide.", toggle(() => H.enabled, (v) => (H.enabled = v))));
    rows.push(row("Hide again after", "After a reveal", select([[0, "Never"], [3, "3 s"], [5, "5 s"], [10, "10 s"], [30, "30 s"], [60, "1 min"]], () => H.auto_rehide_s, (v) => (H.auto_rehide_s = v))));
    rows.push(row("Hide again when I click elsewhere", null, toggle(() => H.click_away, (v) => (H.click_away = v))));
    rows.push(row("Reveal on hover", "Rest the pointer in the right part of the menu bar", toggle(() => H.hover, (v) => (H.hover = v))));
    rows.push(row("Hover delay", null, number(() => H.hover_delay_ms, (v) => (H.hover_delay_ms = v), 100, 2000, "ms")));
    rows.push(row("Chevron in the menu bar", "Click reveals or hides, double-click reveals everything", toggle(() => H.chevron, (v) => (H.chevron = v))));
    rows.push(row("Chevron style", null, select([["chevron", "Chevrons"], ["arrow", "Arrow"], ["dots", "Dots"], ["eye", "Eye"]], () => H.chevron_style, (v) => (H.chevron_style = v))));
    rows.push(note("Shortcuts: ⌥⌘, reveal or hide · ⌃⌥⌘, reveal everything · ⌥⌘. open the dashboard"));
    if (apps) {
      const sect = (id) => (H.visible.includes(id) ? "visible" : H.always_hidden.includes(id) ? "always" : "hidden");
      const box = el("div", "apps");
      apps.forEach((a) => {
        const r = el("div", "approw"); r.append(el("span", "grow", a.name));
        r.append(select([["visible", "Visible"], ["hidden", "Hidden"], ["always", "Always hidden"]], () => sect(a.id), (v) => {
          H.visible = H.visible.filter((x) => x !== a.id); H.always_hidden = H.always_hidden.filter((x) => x !== a.id);
          if (v === "visible") H.visible.push(a.id); else if (v === "always") H.always_hidden.push(a.id);
        })); box.append(r);
      });
      const r1 = el("div", "set col"); r1.append(el("div", "t", "Layout: which section is each app in?"), box); rows.push(r1);
      const sys = el("div", "mods");
      SYS.forEach(([id, label]) => {
        const l = el("label"), i = el("input"); i.type = "checkbox"; i.checked = H.system_items.includes(id);
        i.addEventListener("change", () => { H.system_items = H.system_items.filter((x) => x !== id); if (i.checked) H.system_items.push(id); save(); });
        l.append(i, document.createTextNode(label)); sys.append(l);
      });
      const r2 = el("div", "set col"); r2.append(el("div", "t", "System items that stay visible"), sys); rows.push(r2);
    }
    const now = el("div", "pill");
    [["hidden", "Hide now"], ["revealed", "Reveal"], ["all", "Reveal all"]].forEach(([m, label]) => now.append(btn(label, async () => { const r = await call("hide_mode", { mode: m }); flash(ok(r) ? "Done" : errText(r)); })));
    rows.push(row("Right now", null, now));
    const spacing = el("input"); spacing.type = "range"; spacing.min = 1; spacing.max = 16; spacing.value = 6;
    const sp = el("div", "pill");
    sp.append(spacing, btn("Apply", async () => { const r = await call("icon_spacing_set", { px: Number(spacing.value) }); flash(ok(r) ? "Saved" : errText(r)); }), btn("Reset", async () => { const r = await call("icon_spacing_set", { px: null }); flash(ok(r) ? "Reset" : errText(r)); }));
    rows.push(row("Tighter menu bar icons (experimental)", "Gap between all menu bar icons. Takes effect after you log out and in.", sp));
    return group("Hide menu bar icons", ...rows);
  }

  function backupGroup() {
    const ta = el("textarea"), msg = el("div", "msg"), bar2 = el("div", "pill"), wrap = el("div", "set col");
    ta.rows = 6; ta.placeholder = "Paste exported settings here to import them";
    bar2.append(
      btn("Export", async () => { const r = await call("settings_export"); if (ok(r)) { ta.value = r; msg.textContent = (await copyText(r)) ? "Copied to the clipboard" : "Select and copy the text"; } }),
      btn("Import", async () => { const r = await call("settings_import", { json: ta.value }); if (ok(r)) { msg.className = "msg"; msg.textContent = "Imported. Reopen settings to see everything."; S = r; } else { msg.className = "msg err"; msg.textContent = errText(r); } }),
      btn("Reset to defaults", async () => { if (!confirm("Reset every Barwatch setting?")) return; const r = await call("settings_reset"); msg.textContent = ok(r) ? "Reset. Reopen settings to see the defaults." : errText(r); }),
    );
    wrap.append(ta, bar2, msg);
    return group("Backup", wrap);
  }

  function aboutGroup(version) {
    const msg = el("div", "msg"), bar2 = el("div", "pill");
    bar2.append(
      btn("Check for updates", async (b) => {
        b.disabled = true; msg.className = "msg"; msg.textContent = "Checking…"; const r = await call("update_check"); b.disabled = false;
        if (ok(r)) { msg.textContent = r.newer ? `New version ${r.latest} is available.` : `You are up to date (${r.latest}).`; if (r.newer && r.url) msg.append(" ", btn("Open", () => call("open_url", { url: r.url }))); } else { msg.className = "msg err"; msg.textContent = errText(r); }
      }),
      btn("Copy diagnostics", async () => { const r = await call("diagnostics"); msg.textContent = ok(r) && (await copyText(r)) ? "Copied" : "Could not copy"; }),
      btn("GitHub", () => call("open_url", { url: "https://github.com/OLLAMA123/barwatch" })),
    );
    const cli = el("pre", "cli", "barwatch toggle · reveal-all · hide · open · awake · timer 25 · status\nbarwatch://toggle   barwatch://timer?minutes=25");
    return group("About", row("Barwatch " + (version || ""), "One tiny menu bar app: hide icons, ping, system stats. GPL-3.0-or-later.", null), bar2, msg, row("Command line and URLs", "Bind them to Shortcuts, Raycast or BetterTouchTool.", null), cli);
  }

  async function buildSettings() {
    root.className = "settings";
    S = await call("settings_get");
    if (!ok(S)) { root.textContent = "Could not load settings: " + errText(S); return; }
    S.clocks = S.clocks || []; S.widgets = S.widgets || {};
    const [auto, hide, dash] = await Promise.all([call("autostart_get"), call("hide_status"), call("dash")]);
    const apps = ok(hide) && hide.supported ? await call("running_apps") : null;
    const login = el("input", "sw"); login.type = "checkbox"; login.checked = auto === true;
    login.addEventListener("change", async () => { const r = await call("autostart_set", { on: login.checked }); if (r && r.__error) { login.checked = !login.checked; flash("Could not change login item"); } else flash("Saved"); });

    const general = group("General",
      row("Pause monitoring", "Stops sampling entirely", toggle(() => S.paused, (v) => (S.paused = v))),
      row("Launch at login", null, login),
      row("Show in the Dock", "Barwatch is a menu bar app and hides its Dock icon by default", toggle(() => S.dock_icon, (v) => (S.dock_icon = v))),
      row("Clocks", "Extra time zones, e.g. Europe/Berlin, Asia/Tokyo. The first one feeds the Clock module.", text(() => S.clocks.join(", "), (v) => (S.clocks = v.split(",")), "America/New_York, Asia/Tokyo")));
    const sections = [el("h1", "", "Barwatch"), menuBarGroup(), general, pingGroup(), alertsGroup()];
    const hg = hideGroup(hide, apps); if (hg) sections.push(hg);
    sections.push(backupGroup(), aboutGroup(ok(dash) ? dash.version : ""));
    const saved = el("div", "saved"); saved.id = "saved";
    root.append(...sections, saved);
  }

  // ------------------------------------------------------------ boot
  let clocksCache = null;
  async function tick() {
    const d = await call("dash");
    if (!ok(d)) return;
    clocksCache ??= call("settings_get");
    const s = await clocksCache;
    d.clocks = ok(s) ? s.clocks || [] : [];
    if (smart == null) { smart = ""; call("smart").then((r) => { if (ok(r) && r) smart = r; }); }
    render(d);
  }
  if (VIEW === "settings") buildSettings();
  else { buildPopover(); tick(); setInterval(tick, 1000); }
})();
