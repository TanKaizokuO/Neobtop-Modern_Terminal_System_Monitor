//! Drawing. Reads the app state and paints it; also records what the mouse can hit.
use super::app::*;
use super::{blocks, graph, theme};
use crate::alerts;
use crate::model::*;
use crate::util::{bytes, clock, duration, rate, shorten};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Widget, Wrap};

const HOT: f32 = 90.0;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    app.hits.clear();
    if app.theme.ground != Color::Reset {
        f.buffer_mut().set_style(area, Style::new().bg(app.theme.ground).fg(app.theme.text));
    }
    if area.width < 50 || area.height < 12 {
        let s = format!("neobtop needs at least 50×12.\nThis window is {}×{}.", area.width, area.height);
        return f.render_widget(Paragraph::new(s).centered(), area);
    }
    let buf = f.buffer_mut();
    let (w, h) = (area.width, area.height);
    // Tall windows get a two-row timeline with times below it, and more air.
    let tall = h >= 32;
    let edge = if w >= 100 { 2 } else { 1 };
    let list_end = area.bottom() - if tall { 5 } else if h >= 16 { 3 } else { 1 };

    if app.focus == Focus::Overview {
        let (y, bh) = match (w, h) {
            (140.., 36..) => (1, 21),
            (72.., 32..) => (1, 14),
            (72.., 22..) => (0, 12),
            (_, 16..) => (0, 4),
            _ => (0, 3),
        };
        let a = Rect { x: area.x + edge, y: area.y + y, width: w - edge * 2, height: bh };
        match bh {
            21 => blocks::draw(buf, a, app, a.width / 2),
            12.. => blocks::draw(buf, a, app, (a.width + 4) / 2),
            _ => blocks::strip(buf, a, app),
        }
        let top = a.bottom() + if bh == 21 { 2 } else { u16::from(h >= 16) };
        let rows = list_end - top;
        let side_w = if w >= 118 && rows >= 12 { 33 } else { 0 };
        let right = if side_w > 0 { side_w + 4 } else { 0 };
        list(buf, Rect { x: area.x + edge.max(2) - 1 + u16::from(edge == 2 && w >= 140), y: top, width: w - right - 2 - u16::from(w >= 140) * 2, height: rows }, app);
        if side_w > 0 {
            side_panel(buf, Rect { x: area.right() - side_w - 3, y: top, width: side_w, height: rows }, app);
        }
    } else {
        let top = area.y + u16::from(tall);
        let a = Rect { x: area.x + edge - 1, width: w - (edge - 1) * 2, y: top, height: list_end - top };
        let y = focus(buf, a, app);
        if y < list_end && !matches!(app.focus, Focus::Alerts | Focus::Network) {
            list(buf, Rect { y, height: list_end - y, ..a }, app);
        }
    }
    let text = if w >= 140 { 4 } else { 2 };
    let line = Rect { x: area.x + text, width: w - text - if w >= 140 { 3 } else { 2 }, ..area };
    if h >= 16 {
        let (y, height) = if tall { (area.bottom() - 4, 3) } else { (area.bottom() - 2, 1) };
        timeline(buf, Rect { y, height, ..line }, app);
    }
    footer(buf, row(line, area.bottom() - 1), app, h < 16);
    popup(buf, area, app);
}

fn row(a: Rect, y: u16) -> Rect {
    Rect { y, height: 1, ..a }
}

fn put(buf: &mut Buffer, x: u16, y: u16, w: u16, s: &str, st: Style) {
    if w > 0 {
        buf.set_stringn(x, y, s, w as usize, st);
    }
}

fn right(buf: &mut Buffer, x: u16, y: u16, w: u16, s: &str, st: Style) {
    let n = (Span::raw(s).width() as u16).min(w);
    put(buf, x + w - n, y, n, s, st);
}

fn fg(c: Color) -> Style {
    Style::new().fg(c)
}

fn bold(c: Color) -> Style {
    fg(c).add_modifier(Modifier::BOLD)
}

fn level(app: &App, v: f32, normal: Color) -> Color {
    if v >= HOT { app.theme.bad } else { normal }
}

fn parts<'a>(app: &App, items: Vec<Option<(String, Color)>>) -> Line<'a> {
    let mut v = Vec::new();
    for (s, c) in items.into_iter().flatten() {
        if !v.is_empty() {
            v.push(Span::styled("  ", fg(app.theme.faint)));
        }
        v.push(Span::styled(s, fg(c)));
    }
    Line::from(v)
}

fn temp(app: &App, c: Option<f32>, limit: f32) -> Option<(String, Color)> {
    c.map(|c| (format!("{c:.0}°C"), if c >= limit { app.theme.bad } else { app.theme.text }))
}

/// Scales a rate graph to its own highest point, with a floor so idle noise stays flat.
fn scaled(v: Vec<Option<f32>>) -> (Vec<Option<f32>>, f32) {
    let peak = v.iter().flatten().fold(100.0 * 1024.0, |a: f32, b| a.max(*b));
    (v, peak)
}

// ---- one resource in detail ----

fn title(buf: &mut Buffer, r: Rect, app: &App, name: &str, color: Color, rest: Line) {
    buf.set_string(r.x + 1, r.y, name, bold(color));
    let x = r.x + 2 + Span::raw(name).width() as u16 + 1;
    buf.set_line(x, r.y, &rest, r.right().saturating_sub(x));
    let _ = app;
}

fn focus(buf: &mut Buffer, a: Rect, app: &mut App) -> u16 {
    let t = app.theme;
    let s = app.shown.clone();
    let a = Rect { width: a.width - 1, ..a };
    let gh = (a.height / 3).clamp(3, 10);
    let n = a.width as usize * 2;
    let graph_at = Rect { x: a.x + 1, y: a.y + 1, width: a.width - 2, height: gh };
    match app.focus {
        Focus::Cpu => {
            let info = parts(app, vec![Some((format!("{:.0}%", s.cpu.percent), t.text)), temp(app, s.cpu.temp_c, 95.0), Some((format!("{:.1} GHz", s.cpu.freq_mhz as f32 / 1000.0), t.text)), s.cpu.power_w.map(|w| (format!("{w:.0} W"), t.text)), Some((format!("load {:.2} {:.2} {:.2}", s.cpu.load[0], s.cpu.load[1], s.cpu.load[2]), t.dim)), (s.cpu.uptime_s > 0).then(|| (format!("up {}", duration(s.cpu.uptime_s)), t.dim)), Some((s.cpu.name.to_string(), t.dim))]);
            title(buf, a, app, "Processor", t.cpu, info);
            graph::area(buf, graph_at, &app.series(n, |s| Some(s.cpu.percent)), 100.0, t.cpu, Some((HOT, t.bad)));
            // Every core with its own short graph.
            let cell = 22;
            let per = ((a.width - 1) / cell).max(1) as usize;
            let y0 = a.y + gh + 2;
            let max_rows = (a.height.saturating_sub(gh + 8)).max(1) as usize;
            let fit = per * max_rows;
            for (i, c) in s.cpu.cores.iter().enumerate().take(fit) {
                let (x, y) = (a.x + 1 + (i % per) as u16 * cell, y0 + (i / per) as u16);
                put(buf, x, y, 3, &i.to_string(), fg(t.dim));
                let v = app.series(20, |s| s.cpu.cores.get(i).copied());
                graph::area(buf, Rect { x: x + 3, y, width: 10, height: 1 }, &v, 100.0, t.cpu, Some((HOT, t.bad)));
                right(buf, x + 14, y, 5, &format!("{c:.0}%"), fg(level(app, *c, t.text)));
            }
            y0 + s.cpu.cores.len().min(fit).div_ceil(per) as u16 + 1
        }
        Focus::Memory => {
            let m = &s.mem;
            let info = parts(app, vec![Some((format!("{:.0}%", m.percent()), level(app, m.percent(), t.text))), Some((format!("{} of {}", bytes(m.used), bytes(m.total)), t.text)), Some((format!("{} available to use", bytes(m.available)), t.dim))]);
            title(buf, a, app, "Memory", t.mem, info);
            graph::area(buf, graph_at, &app.series(n, |s| (s.mem.total > 0).then(|| s.mem.percent())), 100.0, t.mem, Some((HOT, t.bad)));
            let mut y = a.y + gh + 2;
            for (name, used, total) in [("memory", m.used, m.total), ("swap", m.swap_used, m.swap_total)] {
                if total > 0 {
                    put(buf, a.x + 1, y, 8, name, fg(t.dim));
                    let w = (a.width - 40).min(60);
                    let p = pct(used, total);
                    graph::meter(buf, a.x + 9, y, w, p, level(app, p, t.mem), t.faint);
                    put(buf, a.x + 11 + w, y, 28, &format!("{} of {}", bytes(used), bytes(total)), fg(t.text));
                    y += 1;
                }
            }
            y + 1
        }
        Focus::Gpu => gpus(buf, a, app, &s),
        Focus::Network => {
            title(buf, a, app, "Network", t.net, parts(app, vec![Some((format!("↓ {}", rate(s.net_rx())), t.text)), Some((format!("↑ {}", rate(s.net_tx())), t.text))]));
            let mut y = a.y + 2;
            for (i, net) in s.nets.iter().enumerate() {
                if y + 5 > a.bottom() {
                    break;
                }
                let h = if s.nets.len() == 1 { ((a.height - 5) / 2).min(8) } else { 2 };
                let info = parts(app, vec![net.ip.as_ref().map(|i| (i.to_string(), t.text)), Some((format!("received {} and sent {} since the machine started", bytes(net.rx_total), bytes(net.tx_total)), t.dim))]);
                title(buf, Rect { y, ..a }, app, &net.name, t.text, info);
                y += 1;
                for (label, now, get) in [("↓", net.rx_bps, (|n: &Net| n.rx_bps) as fn(&Net) -> u64), ("↑", net.tx_bps, |n: &Net| n.tx_bps)] {
                    if y + h > a.bottom() {
                        break;
                    }
                    let (v, peak) = scaled(app.series(n, |s| s.nets.get(i).map(|n| get(n) as f32)));
                    put(buf, a.x + 1, y, 14, &format!("{label} {}", rate(now)), fg(t.text));
                    if h > 1 {
                        put(buf, a.x + 1, y + 1, 14, &format!("peak {}", bytes(peak as u64)), fg(t.dim));
                    }
                    graph::area(buf, Rect { x: a.x + 16, y, width: a.width - 17, height: h }, &v, peak, t.net, None);
                    y += h;
                }
                y += 1;
            }
            y
        }
        Focus::Disk => {
            let (r_, w_) = s.disks.iter().fold((0, 0), |a, d| (a.0 + d.read_bps, a.1 + d.write_bps));
            title(buf, a, app, "Disks", t.disk, parts(app, vec![Some((format!("read {}", rate(r_)), t.text)), Some((format!("write {}", rate(w_)), t.text))]));
            let h = gh.min(5);
            let (v, peak) = scaled(app.series(n, |s| (!s.disks.is_empty()).then(|| s.disk_io() as f32)));
            graph::area(buf, Rect { height: h, ..graph_at }, &v, peak, t.disk, None);
            let mut y = a.y + h + 2;
            let max = (a.height / 4).max(2) as usize;
            for d in s.disks.iter().take(max) {
                put(buf, a.x + 1, y, 22, &shorten(&d.mount, 21), fg(t.text));
                let w = (a.width.saturating_sub(84)).clamp(8, 40);
                graph::meter(buf, a.x + 24, y, w, d.percent(), level(app, d.percent(), t.disk), t.faint);
                let l = parts(app, vec![Some((format!("{} free of {}", bytes(d.total - d.used), bytes(d.total)), level(app, d.percent(), t.text))), Some((format!("read {} write {}", rate(d.read_bps), rate(d.write_bps)), t.dim)), Some((d.fs.to_string(), t.faint))]);
                buf.set_line(a.x + 26 + w, y, &l, a.right().saturating_sub(a.x + 26 + w));
                y += 1;
            }
            y + 1
        }
        Focus::Containers => {
            let up = s.containers.iter().filter(|c| c.running).count();
            title(buf, a, app, "Containers", t.net, parts(app, vec![Some((format!("{up} running, {} stopped", s.containers.len() - up), t.text))]));
            a.y + 2
        }
        Focus::Services => {
            let (up, bad) = (s.services.iter().filter(|c| c.running).count(), s.services.iter().filter(|c| c.failed).count());
            title(buf, a, app, "Services", t.disk, parts(app, vec![Some((format!("{up} running"), t.text)), (bad > 0).then(|| (format!("{bad} failed"), t.bad)), Some((format!("{} in total", s.services.len()), t.dim))]));
            a.y + 2
        }
        Focus::Alerts => alerts(buf, a, app),
        Focus::Overview => a.y,
    }
}

fn gpus(buf: &mut Buffer, a: Rect, app: &App, s: &Snapshot) -> u16 {
    let t = app.theme;
    if s.gpus.is_empty() {
        title(buf, a, app, "Graphics", t.gpu, Line::from(Span::styled("No GPU found, or its driver isn't installed.", fg(t.dim))));
        return a.y + 2;
    }
    let mut y = a.y;
    let room = (a.height * 3 / 5).max(6);
    let each = (room / s.gpus.len() as u16).clamp(5, 11);
    for (i, g) in s.gpus.iter().enumerate() {
        if y + each > a.bottom() {
            put(buf, a.x + 1, y, a.width, &format!("and {} more", s.gpus.len() - i), fg(t.dim));
            y += 1;
            break;
        }
        let info = parts(app, vec![temp(app, g.temp_c, 85.0), g.fan_percent.map(|f| (format!("fan {f:.0}%"), t.dim)), g.throttle.as_ref().map(|r| (format!("slowed: {r}"), t.warn)), g.own_processes_only.then(|| ("use by your own processes only; sudo shows all".into(), t.dim))]);
        title(buf, Rect { y, ..a }, app, &format!("GPU {i}  {}", g.name), t.card(i), info);
        let h = each - 4;
        let half = (a.width - 5) / 2;
        let n = half as usize * 2;
        let (x1, x2) = (a.x + 1, a.x + 3 + half);
        put(buf, x1, y + 1, half, &g.percent.map_or("use not reported".into(), |p| format!("use {p:.0}%")), fg(t.text));
        graph::area(buf, Rect { x: x1, y: y + 2, width: half, height: h }, &app.series(n, |s| s.gpus.get(i)?.percent), 100.0, t.card(i), Some((HOT, t.bad)));
        match (g.mem_used, g.mem_total) {
            (Some(u), Some(total)) => {
                put(buf, x2, y + 1, half, &format!("memory {} of {} ({:.0}%)", bytes(u), bytes(total), pct(u, total)), fg(level(app, pct(u, total), t.text)));
                graph::area(buf, Rect { x: x2, y: y + 2, width: half, height: h }, &app.series(n, |s| s.gpus.get(i)?.mem_percent()), 100.0, t.mem, None);
            }
            (Some(u), None) => {
                // Shared memory has no limit of its own, so compare with all memory.
                let total = s.mem.total.max(1);
                put(buf, x2, y + 1, half, &format!("memory {} (shared with the system)", bytes(u)), fg(t.text));
                graph::area(buf, Rect { x: x2, y: y + 2, width: half, height: h }, &app.series(n, |s| Some(pct(s.gpus.get(i)?.mem_used?, total))), 100.0, t.mem, None);
            }
            _ => put(buf, x2, y + 1, half, "memory not reported", fg(t.dim)),
        }
        let of = |v: Option<String>, m: Option<String>| v.map(|v| m.map_or(v.clone(), |m| format!("{v} of {m}")));
        let l = parts(app, vec![
            of(g.power_w.map(|w| format!("{w:.0}")), g.power_limit_w.map(|l| format!("{l:.0}"))).map(|s| (format!("power {s} W"), t.text)),
            of(g.clock_mhz.map(|c| c.to_string()), g.clock_max_mhz.map(|c| c.to_string())).map(|s| (format!("clock {s} MHz"), t.text)),
            g.mem_clock_mhz.map(|c| (format!("memory clock {c} MHz"), t.dim)),
            g.encode_percent.map(|p| (format!("encode {p:.0}%"), t.dim)),
            g.decode_percent.map(|p| (format!("{} {p:.0}%", if g.vendor == Vendor::Intel { "video" } else { "decode" }), t.dim)),
            g.pcie_rx_bps.map(|b| (format!("PCIe ↓ {}", rate(b)), t.dim)),
            g.pcie_tx_bps.map(|b| (format!("↑ {}", rate(b)), t.dim)),
        ]);
        buf.set_line(x1, y + 2 + h, &l, a.width - 2);
        y += each;
    }
    y
}

fn alerts(buf: &mut Buffer, a: Rect, app: &App) -> u16 {
    let t = app.theme;
    title(buf, a, app, "Alerts", t.warn, Line::from(Span::styled("limits are set in the settings file; see `neobtop config`", fg(t.dim))));
    let mut y = a.y + 2;
    for (r, v, firing) in app.engine.status() {
        if y >= a.bottom() {
            return y;
        }
        let (word, c) = if firing { ("passed", t.bad) } else { ("ok", t.gpu) };
        put(buf, a.x + 1, y, 8, word, bold(c));
        put(buf, a.x + 9, y, 30, &shorten(&r.name, 29), fg(t.text));
        let now = v.map_or("not available on this machine".into(), |v| format!("now {}", alerts::amount(&r.metric, v.round())));
        put(buf, a.x + 40, y, a.width.saturating_sub(41), &format!("{} above {} for {} s   {now}", r.metric, alerts::amount(&r.metric, r.above), r.for_secs), fg(t.dim));
        y += 1;
    }
    y += 1;
    if y < a.bottom() {
        put(buf, a.x + 1, y, a.width - 2, if app.events.is_empty() { "Nothing has passed a limit since neobtop was opened." } else { "Since neobtop was opened" }, fg(t.dim));
    }
    for e in &app.events {
        y += 1;
        if y >= a.bottom() {
            break;
        }
        put(buf, a.x + 1, y, 9, &clock(e.ts, "%H:%M:%S"), fg(t.dim));
        put(buf, a.x + 11, y, a.width.saturating_sub(12), &format!("{}: {}", if e.firing { &e.rule } else { "resolved" }, e.text), fg(if e.firing { t.text } else { t.dim }));
    }
    a.bottom()
}

// ---- the list ----

struct Columns {
    x: Vec<(Sort, u16, u16, &'static str)>,
    name: u16,
    /// Where the number of processes goes, when apps are grouped.
    count: Option<u16>,
    what: u16,
    what_w: u16,
}

fn columns(a: Rect, has_gpu: bool, mode: ListMode, sort: Sort) -> Columns {
    let wide = a.width >= 95;
    let mut want = Vec::new();
    if has_gpu {
        want.push(if wide { (Sort::Vram, 12, "GPU memory") } else { (Sort::Vram, 9, "GPU mem") });
        want.push((Sort::Gpu, 6, "GPU"));
    }
    want.push(if wide { (Sort::Cpu, 12, "Processor") } else { (Sort::Cpu, 7, "CPU") });
    want.push((Sort::Mem, 9, "Memory"));
    if sort == Sort::Disk || a.width >= 125 {
        want.push((Sort::Disk, 10, "Disk"));
    }
    if mode != ListMode::Apps || sort == Sort::Pid {
        want.push((Sort::Pid, 9, if mode == ListMode::Apps { "Processes" } else { "PID" }));
    }
    // Names matter more than columns, so narrow windows drop some, but never the sorted one.
    let room = |v: &[(Sort, u16, &str)]| a.width.saturating_sub(2 + v.iter().map(|c| c.1 + 1).sum::<u16>());
    for s in [Sort::Pid, Sort::Mem, Sort::Gpu, Sort::Vram, Sort::Cpu] {
        let enough = if s == Sort::Mem && sort != Sort::Disk { 0 } else { 36 };
        if room(&want) < enough && s != sort {
            want.retain(|c| c.0 != s);
        }
    }
    let mut right = a.right() - 1;
    let mut x = Vec::new();
    for (s, w, n) in want.into_iter().rev() {
        right -= w;
        x.push((s, right, w, n));
        right -= 1;
    }
    let left = a.x + 1;
    let room = right.saturating_sub(left);
    let name = if mode == ListMode::Tree { room * 3 / 5 } else { (room / 3).clamp(16, 24) }.min(room);
    let count = (mode == ListMode::Apps && room >= 50).then_some(left + name + 1);
    let what = left + name + 1 + if count.is_some() { 5 } else { 0 };
    Columns { x, name, count, what, what_w: right.saturating_sub(what) }
}

fn list(buf: &mut Buffer, a: Rect, app: &mut App) {
    match app.focus {
        Focus::Containers | Focus::Services => return units(buf, a, app),
        _ => {}
    }
    let t = app.theme;
    let s = app.shown.clone();
    let c = columns(a, !s.gpus.is_empty(), app.mode, app.sort);
    app.page = a.height.saturating_sub(1) as usize;
    app.keep_visible();

    let head = |app: &App, k: Sort| if app.sort == k { bold(t.text) } else { fg(t.dim) };
    let mark = |app: &App, k: Sort| if app.sort != k { "" } else if app.reverse != matches!(k, Sort::Name | Sort::Pid) { "▲" } else { "▼" };
    let first = match app.mode {
        ListMode::Apps => "App",
        ListMode::Flat => "Process",
        ListMode::Tree => "Process tree",
    };
    put(buf, a.x + 3, a.y, c.name - 2, &format!("{first} {}", mark(app, Sort::Name)), head(app, Sort::Name));
    app.hits.push((Rect { x: a.x + 1, width: c.name, ..row(a, a.y) }, Hit::Sort(Sort::Name)));
    let what = if app.typing || !app.filter.is_empty() { format!("filter: {}{}", app.filter, if app.typing { "▏" } else { "" }) } else { "What it is".into() };
    put(buf, c.what, a.y, c.what_w, &what, if app.typing || !app.filter.is_empty() { bold(t.warn) } else { fg(t.dim) });
    for (k, x, w, n) in &c.x {
        right(buf, *x, a.y, *w, &format!("{} {n}", mark(app, *k)), head(app, *k));
        app.hits.push((Rect { x: *x, width: *w, ..row(a, a.y) }, Hit::Sort(*k)));
    }
    if app.rows.is_empty() && !s.procs.is_empty() {
        let why = if !app.filter.is_empty() { "Nothing matches. Press Esc to clear the filter." } else { "Nothing is using the GPU." };
        put(buf, a.x + 1, a.y + 1, a.width - 2, why, fg(t.dim));
    }

    let scale = if app.per_core { s.cpu.cores.len().max(1) as f32 } else { 1.0 };
    for i in 0..app.page {
        let at = app.offset + i;
        let Some(r) = app.rows.get(at) else { break };
        let y = a.y + 1 + i as u16;
        let line = Rect { x: a.x, y, width: a.width, height: 1 };
        app.hits.push((line, Hit::Row(at)));
        let chosen = at == app.sel;
        if chosen {
            buf.set_style(line, Style::new().bg(t.select));
        }
        // cpu, mem, gpu, vram, io, and the last column
        let (name, name_style, what, v, last, card) = match r {
            Row::Group(gi, open) => {
                let g = &app.groups[*gi];
                let n = g.members.len();
                let (icon, what, last) = if n == 1 {
                    let p = &s.procs[g.members[0]];
                    (" ", p.label.to_string(), if p.pid == 0 { String::new() } else { p.pid.to_string() })
                } else {
                    (if *open { "▾" } else { "▸" }, summary(g.members.iter().map(|m| (&*s.procs[*m].label, s.procs[*m].mem)), c.what_w as usize), n.to_string())
                };
                if let (Some(x), true) = (c.count, n > 1) {
                    right(buf, x, y, 4, &format!("×{n}"), fg(t.dim));
                }
                // Without a column of its own, the number stays beside the name.
                let name = if c.count.is_none() && n > 1 { format!("{icon} {} ×{n}", g.app) } else { format!("{icon} {}", g.app) };
                (name, bold(t.text), what, (g.cpu, g.mem, g.gpu, g.vram, g.io), last, g.card)
            }
            Row::Proc { at, depth, folded } => {
                let p = &s.procs[*at];
                let mut name = "  ".repeat(*depth);
                name += if *folded { "▸ " } else if app.mode == ListMode::Tree { "· " } else { "  " };
                // Inside a group the app's name is known, so the label leads.
                let (n, what) = if app.mode == ListMode::Apps && !p.label.is_empty() {
                    // The full command is one Enter away.
                    let mut what = if p.start > 0 { format!("since {}", since(p.start as i64 * 1000, s.ts)) } else { String::new() };
                    if p.name != p.app {
                        what = format!("{}{}{what}", p.name, if what.is_empty() { "" } else { ", " });
                    }
                    (p.label.to_string(), what)
                } else {
                    (p.name.to_string(), if p.label.is_empty() { shorten(&p.cmd, c.what_w as usize) } else { p.label.to_string() })
                };
                (name + &n, fg(if p.state == 'Z' { t.bad } else if *depth > 0 && app.mode == ListMode::Apps { t.dim } else { t.text }), what, (p.cpu, p.mem, p.gpu, p.vram, p.read_bps + p.write_bps), p.pid.to_string(), p.card)
            }
            _ => continue,
        };
        put(buf, a.x + 1, y, c.name, &shorten(&name, c.name as usize), name_style);
        put(buf, c.what, y, c.what_w, &shorten(&what, c.what_w as usize), fg(t.dim));
        // GPU figures take the colour of the card the app runs on.
        let on_card = t.card(card.unwrap_or(0) as usize);
        for (k, x, w, _) in &c.x {
            let (text, on, color) = match k {
                Sort::Cpu => (format!("{:.1}%", v.0 * scale), v.0 >= 0.05, t.cpu),
                Sort::Mem => (bytes(v.1), v.1 > 0, t.mem),
                Sort::Gpu => (format!("{:.0}%", v.2), v.2 >= 0.5, on_card),
                Sort::Vram => (bytes(v.3), v.3 > 0, on_card),
                Sort::Disk => (rate(v.4), v.4 >= 1024, t.disk),
                _ => (last.clone(), !last.is_empty(), t.dim),
            };
            // Idle figures shrink to a dot so the busy ones stand out.
            right(buf, *x, y, *w, if on { &text } else { "·" }, fg(if on { color } else { t.faint }));
        }
    }
    plain_select(buf, a, app);
    scrollbar(buf, a, app);
}

/// The parts of a group, the one using most memory first: "web page ×6, extension ×2".
/// Parts that don't fit are counted at the end instead of being cut.
pub fn summary<'a>(parts: impl Iterator<Item = (&'a str, u64)>, width: usize) -> String {
    let mut v: Vec<(&str, usize, u64)> = Vec::new();
    for (l, mem) in parts.filter(|p| !p.0.is_empty()) {
        match v.iter_mut().find(|e| e.0 == l) {
            Some(e) => (e.1, e.2) = (e.1 + 1, e.2 + mem),
            None => v.push((l, 1, mem)),
        }
    }
    // Rounded, so parts of about the same size don't keep swapping places.
    v.sort_by_key(|e| std::cmp::Reverse((e.2 >> 24, e.1)));
    let all: Vec<String> = v.iter().map(|(l, n, _)| if *n > 1 { format!("{l} ×{n}") } else { l.to_string() }).collect();
    let mut out = String::new();
    for (i, l) in all.iter().enumerate() {
        let left = all.len() - i;
        let rest = if left > 1 { format!(", +{}", left - 1).len() } else { 0 };
        let sep = if i > 0 { 2 } else { 0 };
        if i > 0 && out.chars().count() + sep + l.chars().count() + rest > width {
            return out + &format!(", +{left}");
        }
        out += if i > 0 { ", " } else { "" };
        out += l;
    }
    out
}

/// "14:02" for today, "Tue 14:02" this week, and the date before that.
fn since(start: i64, now: i64) -> String {
    let day = |t: i64| clock(t, "%F");
    clock(start, if day(start) == day(now) { "%H:%M" } else if now - start < 6 * 86_400_000 { "%a %H:%M" } else { "%d %b %Y" })
}

/// With only 16 colours, coloured text can vanish on the marked row, so make it black on grey.
fn plain_select(buf: &mut Buffer, a: Rect, app: &App) {
    let i = app.sel.wrapping_sub(app.offset);
    if app.theme.ground == Color::Reset && i < app.page && app.sel < app.rows.len() {
        buf.set_style(row(a, a.y + 1 + i as u16), Style::new().fg(Color::Black).bg(Color::Gray));
    }
}

fn scrollbar(buf: &mut Buffer, a: Rect, app: &App) {
    let (n, page) = (app.rows.len(), app.page);
    if n <= page || page < 2 {
        return;
    }
    let size = (page * page / n).max(1);
    let at = app.offset * (page - size) / (n - page);
    for i in 0..page {
        let on = i >= at && i < at + size;
        put(buf, a.right() - 1, a.y + 1 + i as u16, 1, if on { "┃" } else { "│" }, fg(if on { app.theme.dim } else { app.theme.faint }));
    }
}

fn units(buf: &mut Buffer, a: Rect, app: &mut App) {
    let t = app.theme;
    let s = app.shown.clone();
    app.page = a.height.saturating_sub(1) as usize;
    app.keep_visible();
    let boxes = app.focus == Focus::Containers;
    let name_w = (a.width / 3).clamp(18, 40);
    let state_w = if !boxes { 14 } else if a.width >= 100 { 28 } else { 20 };
    let nums: &[(&str, u16)] = if boxes && !s.gpus.is_empty() { &[("CPU", 7), ("Memory", 9), ("GPU mem", 9)] } else { &[("CPU", 7), ("Memory", 9)] };
    let nums_w: u16 = nums.iter().map(|n| n.1 + 1).sum();
    let x_state = a.x + 1 + name_w + 1;
    let x_nums = a.right() - 1 - nums_w;
    let x_desc = x_state + state_w + 1;
    let desc_w = x_nums.saturating_sub(x_desc + 1);
    let shown = if app.typing || !app.filter.is_empty() { format!("filter: {}{}", app.filter, if app.typing { "▏" } else { "" }) } else { "Name".into() };
    put(buf, a.x + 1, a.y, name_w, &shown, fg(if shown == "Name" { t.dim } else { t.warn }));
    put(buf, x_state, a.y, state_w, "State", fg(t.dim));
    put(buf, x_desc, a.y, desc_w, if boxes { "Image" } else { "What it is" }, fg(t.dim));
    let mut x = x_nums;
    for (n, w) in nums {
        right(buf, x, a.y, *w, n, fg(t.dim));
        x += w + 1;
    }
    if app.rows.is_empty() {
        let why = match (boxes, app.filter.is_empty()) {
            (_, false) => "Nothing matches. Press Esc to clear the filter.",
            (true, _) => "No containers found. Docker or Podman must be installed and usable by you.",
            _ => "No services found.",
        };
        put(buf, a.x + 1, a.y + 1, a.width - 2, why, fg(t.dim));
    }
    for i in 0..app.page {
        let at = app.offset + i;
        let Some(r) = app.rows.get(at) else { break };
        let y = a.y + 1 + i as u16;
        let line = Rect { x: a.x, y, width: a.width, height: 1 };
        app.hits.push((line, Hit::Row(at)));
        if at == app.sel {
            buf.set_style(line, Style::new().bg(t.select));
        }
        let (name, state, desc, running, failed, cpu, mem, vram) = match r {
            Row::Container(i) => {
                let c = &s.containers[*i];
                let desc = c.project.as_ref().map_or(c.image.to_string(), |p| format!("{}  ({p})", c.image));
                (c.name.to_string(), c.status.to_string(), desc, c.running, false, c.cpu, c.mem, c.vram)
            }
            Row::Service(i) => {
                let v = &s.services[*i];
                (v.name.trim_end_matches(".service").to_string(), v.state.to_string(), if v.user { format!("{} (yours)", v.description) } else { v.description.to_string() }, v.running, v.failed, v.cpu, v.mem, 0)
            }
            _ => continue,
        };
        put(buf, a.x + 1, y, name_w, &shorten(&name, name_w as usize), fg(if running { t.text } else { t.dim }));
        put(buf, x_state, y, state_w, &state, fg(if failed { t.bad } else if running { t.gpu } else { t.dim }));
        put(buf, x_desc, y, desc_w, &shorten(&desc, desc_w as usize), fg(t.dim));
        let vals = [(format!("{cpu:.1}%"), cpu >= 0.05), (bytes(mem), mem > 0), (bytes(vram), vram > 0)];
        let mut x = x_nums;
        for ((text, on), (_, w)) in vals.iter().zip(nums) {
            right(buf, x, y, *w, if *on { text } else { "·" }, fg(if *on { t.text } else { t.faint }));
            x += w + 1;
        }
    }
    plain_select(buf, a, app);
    scrollbar(buf, a, app);
}

// ---- beside the list ----

fn side_panel(buf: &mut Buffer, a: Rect, app: &mut App) {
    let t = app.theme;
    let s = app.shown.clone();
    let n = a.width as usize * 2;
    let mut y = a.y;
    let bold_name = |buf: &mut Buffer, y: u16, name: &str| put(buf, a.x, y, a.width, name, bold(t.text));

    // Alerts and the battery sit at the bottom; containers take what is left.
    let mut last: Vec<(Line, Focus)> = Vec::new();
    if app.recording == Recording::Failed {
        last.push((Line::from(Span::styled("▲ history can't be saved", fg(t.bad))), Focus::Alerts));
    }
    for (r, v, firing) in app.engine.status() {
        if firing && last.len() < 3 {
            let v = v.map(|v| alerts::amount(&r.metric, v.round())).unwrap_or_default();
            let name = shorten(&r.name, (a.width as usize).saturating_sub(3 + v.len()));
            let gap = " ".repeat((a.width as usize).saturating_sub(2 + name.chars().count() + v.chars().count()));
            last.push((Line::from(vec![Span::styled("▲ ", fg(t.bad)), Span::styled(name, fg(t.text)), Span::raw(gap), Span::styled(v, fg(t.bad))]), Focus::Alerts));
        }
    }
    if let Some(b) = &s.battery {
        let c = if b.percent < 15.0 && !b.charging { t.bad } else { t.dim };
        let v = format!("{:.0}%{}", b.percent, if b.charging { ", charging" } else { "" });
        let gap = " ".repeat((a.width as usize).saturating_sub(7 + v.len()));
        last.push((Line::from(vec![Span::styled("Battery", bold(t.text)), Span::raw(gap), Span::styled(v, fg(c))]), Focus::Overview));
    }
    let bottom = a.bottom() - last.len() as u16;

    let rates = [
        (Focus::Network, "Network", format!("↓ {}  ↑ {}", rate(s.net_rx()), rate(s.net_tx())), t.net, app.series(n, |s| (!s.nets.is_empty()).then(|| (s.net_rx() + s.net_tx()) as f32))),
        (Focus::Disk, "Disk", rate(s.disk_io()), t.disk, app.series(n, |s| (!s.disks.is_empty()).then(|| s.disk_io() as f32))),
    ];
    for (f, name, mut now, color, v) in rates {
        if y + 3 > bottom {
            break;
        }
        app.hits.push((Rect { y, height: 3, ..a }, Hit::Focus(f)));
        if s.is_blank() {
            now = "–".into();
        }
        bold_name(buf, y, name);
        right(buf, a.x, y, a.width, &now, fg(t.text));
        let (v, peak) = scaled(v);
        graph::area(buf, Rect { y: y + 1, height: 2, ..a }, &v, peak, color, None);
        y += 4;
    }
    let up: Vec<&Container> = s.containers.iter().filter(|c| c.running).collect();
    if y + 2 < bottom && !s.containers.is_empty() {
        app.hits.push((Rect { y, height: bottom - y, ..a }, Hit::Focus(Focus::Containers)));
        bold_name(buf, y, "Containers");
        right(buf, a.x, y, a.width, &format!("{} running", up.len()), fg(t.dim));
        let room = (bottom - y - 2) as usize;
        for (i, c) in up.iter().take(room).enumerate() {
            let y = y + 1 + i as u16;
            let more = up.len() - i;
            if i + 1 == room && more > 1 && room == 1 {
                break;
            }
            if i + 1 == room && more > 1 {
                put(buf, a.x + 2, y, a.width - 2, &format!("and {more} more"), fg(t.dim));
                break;
            }
            // "Up 3 days (healthy)" needs only "up 3 days" here.
            let state = c.status.split(" (").next().unwrap_or_default().to_lowercase();
            let sw = state.chars().count().min(16) as u16;
            put(buf, a.x, y, 1, "●", fg(if c.status.contains("unhealthy") { t.bad } else { t.gpu }));
            put(buf, a.x + 2, y, a.width - sw - 3, &shorten(&c.name, (a.width - sw - 3) as usize), fg(t.text));
            right(buf, a.x, y, a.width, &state, fg(t.dim));
        }
    }
    for (i, (l, f)) in last.iter().enumerate() {
        let y = bottom + i as u16;
        buf.set_line(a.x, y, l, a.width);
        if *f != Focus::Overview {
            app.hits.push((row(a, y), Hit::Focus(*f)));
        }
    }
}

// ---- timeline ----

/// `40 s`, `7 min`, `3h 20m`, `2d 4h`.
fn ago(ms: i64) -> String {
    let s = (ms / 1000).max(0) as u64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => duration(s),
    }
}

fn moment(app: &App, short: bool) -> Option<String> {
    let v = app.view?;
    let back = app.live.ts - v;
    let time = clock(v, if back > 20 * 3_600_000 { "%a %H:%M" } else { "%H:%M:%S" });
    Some(if short { format!(" {time} ") } else { format!(" {time}, {} ago ", ago(back)) })
}

/// What the big block did over the chosen time. One or two rows, and times below when there is room.
fn timeline(buf: &mut Buffer, a: Rect, app: &mut App) {
    let t = app.theme;
    let lead = match app.focus {
        Focus::Cpu => Lead::Cpu,
        Focus::Memory => Lead::Mem,
        Focus::Disk => Lead::Disk,
        Focus::Gpu if !matches!(app.lead(), Lead::Gpu(_)) => app.order().into_iter().find(|l| matches!(l, Lead::Gpu(_))).unwrap_or(Lead::Cpu),
        _ => app.lead(),
    };
    let color = blocks::fill_of(app, lead);
    let (from, to) = app.window();
    let (label, end) = (8, if a.width >= 74 { 27 } else { 11 });
    let rows = if a.height >= 3 { 2 } else { 1 };
    let g = Rect { x: a.x + label, width: a.width - label - end, height: rows, ..a };
    let w = g.width as i64;
    let column = |ts: i64| ((ts - from) * w / (to - from).max(1)).clamp(0, w - 1) as usize;
    let mut cols = vec![None::<f32>; w as usize];
    let mut add = |ts: i64, v: Option<f32>| {
        if ts >= from && ts <= to {
            let c = &mut cols[column(ts)];
            *c = (*c).into_iter().chain(v).reduce(f32::max);
        }
    };
    let ring_from = app.ring.front().map_or(i64::MAX, |s| s.ts);
    // Short ranges have fewer minutes than columns, so stretch each minute across its own.
    let per_col = (to - from) / w.max(1);
    for m in app.minutes.iter().filter(|m| m.ts + 60_000 >= from && m.ts <= to) {
        let mut ts = m.ts / 60_000 * 60_000;
        let end = ts + 60_000;
        while ts < end {
            if ts < ring_from || per_col >= 60_000 {
                add(ts, lead.minute(m));
            }
            ts += per_col.max(1000);
        }
    }
    if per_col < 60_000 {
        for s in &app.ring {
            add(s.ts, lead.reading(s));
        }
        // Fill gaps between readings when each column is shorter than the refresh time.
        for c in 1..cols.len() {
            if cols[c].is_none() && cols[c - 1].is_some() && cols.get(c + 1).is_some_and(|n| n.is_some()) {
                cols[c] = cols[c - 1];
            }
        }
    }
    let foot = g.bottom() - 1;
    let back = app.view.is_some();
    let quiet = theme::mix(color, t.ground, if back { 0.62 } else { 0.42 });
    for (x, v) in cols.iter().enumerate() {
        let Some(v) = v else { continue };
        let eighths = ((v / 100.0 * (rows * 8) as f32).round() as u16).max(1);
        for up in 0..rows {
            let e = eighths.saturating_sub(up * 8).min(8);
            if e > 0 {
                buf.set_string(g.x + x as u16, foot - up, graph::BARS[e as usize], fg(quiet));
            }
        }
    }
    put(buf, a.x, foot, label - 1, RANGES[app.range].1, fg(t.dim));
    if let Some(v) = app.view {
        let x = g.x + column(v) as u16;
        for y in g.y..g.bottom() {
            put(buf, x, y, 1, if y == g.y { "▼" } else { " " }, Style::new().fg(t.ink).bg(t.warn).add_modifier(Modifier::BOLD));
        }
        let s = moment(app, end < 27).unwrap_or_default();
        right(buf, a.x, foot, a.width, &s, Style::new().fg(t.ink).bg(t.warn).add_modifier(Modifier::BOLD));
    } else {
        let now = clock(app.shown.ts, "%H:%M:%S");
        right(buf, a.x, foot, a.width, &if end < 27 { now } else { format!("now {now}") }, fg(t.text));
    }
    app.hits.push((g, Hit::Timeline { from, to, x: g.x, w: g.width }));
    if a.height >= 3 {
        let fmt = if to - from > 24 * 3_600_000 { "%a %H:%M" } else if to - from <= 600_000 { "%H:%M:%S" } else { "%H:%M" };
        let marks = (g.width / 18).max(1) as i64;
        for i in 0..marks {
            put(buf, g.x + (i * w / marks) as u16, foot + 1, 14, &clock(from + (to - from) * i / marks, fmt), fg(t.faint));
        }
    }
}

/// `alone` is set when there is no timeline above to say which moment is shown.
fn footer(buf: &mut Buffer, r: Rect, app: &App, alone: bool) {
    let t = app.theme;
    // On the right: what needs attention first, then what is only good to know.
    let mut notes: Vec<Span> = Vec::new();
    if alone && let Some(m) = moment(app, r.width < 80) {
        notes.push(Span::styled(m, Style::new().fg(t.ink).bg(t.warn).add_modifier(Modifier::BOLD)));
    }
    // The panel beside the list already names them.
    let named = app.hits.iter().any(|(_, h)| matches!(h, Hit::Focus(Focus::Alerts)));
    match app.engine.firing() {
        _ if named => {}
        0 => {}
        1 => notes.push(Span::styled("▲ 1 alert", fg(t.bad))),
        n => notes.push(Span::styled(format!("▲ {n} alerts"), fg(t.bad))),
    }
    let must = notes.len();
    match app.recording {
        Recording::Off => {}
        Recording::Here => notes.push(Span::styled("● recording", fg(t.dim))),
        Recording::Elsewhere => notes.push(Span::styled("● recording in background", fg(t.dim))),
        Recording::Failed => notes.push(Span::styled("history can't be saved", fg(t.bad))),
    }
    notes.push(Span::styled(app.host.clone(), fg(t.dim)));

    if let Some((m, bad, _)) = app.msg.as_ref().filter(|m| m.2.elapsed().as_secs() < 6) {
        // A message takes the place of the keys, but not of the time being looked at.
        notes.truncate((alone && app.view.is_some()) as usize);
        let used: usize = notes.iter().map(|n| n.width() + 1).sum();
        put(buf, r.x, r.y, r.width.saturating_sub(used as u16), &shorten(m, (r.width as usize).saturating_sub(used)), bold(if *bad { t.bad } else { t.text }));
        for n in &notes {
            buf.set_span(r.right().saturating_sub(n.width() as u16), r.y, n, n.width() as u16);
        }
        return;
    }
    let units = matches!(app.focus, Focus::Containers | Focus::Services);
    let listed = !matches!(app.focus, Focus::Network | Focus::Alerts);
    let numbers = format!("1–{}", app.order().len().min(9));
    // The number says how early a hint gives way when there isn't room for all; 0 never does.
    let mut keys: Vec<(&str, &str, u8)> = if app.typing {
        vec![("type", "to filter", 0), ("Enter", "keep", 0), ("Esc", "clear", 0)]
    } else if app.view.is_some() {
        vec![("← →", "move", 0), ("[ ]", "spikes", 1), (&numbers, "big block", 3), ("z", "range", 2), ("L", "back to now", 0)]
    } else {
        let mut v = vec![if app.focus == Focus::Overview { (&*numbers, "big block", 1) } else { ("Esc", "main screen", 0) }];
        if listed {
            v.extend([("Enter", "open", 2), ("/", "filter", 1)]);
        }
        if listed && !units {
            v.push(("Tab", "sort", 3));
        }
        if listed && !app.cfg.read_only {
            v.push(("x", "act", 1));
        }
        v.extend([("←", "look back", 4), ("[", "last spike", 5), ("?", "help", 0)]);
        v
    };
    let long = |keys: &[(&str, &str, u8)]| keys.iter().map(|(k, l, _)| k.chars().count() + l.len() + 4).sum::<usize>().saturating_sub(3);
    let wide = |notes: &[Span]| notes.iter().map(|n| n.width() + 3).sum::<usize>();
    while notes.len() > must && long(&keys) + wide(&notes) > r.width as usize {
        notes.pop();
    }
    while long(&keys) + wide(&notes) > r.width as usize {
        let Some(i) = (0..keys.len()).filter(|i| keys[*i].2 > 0).max_by_key(|i| keys[*i].2) else { break };
        keys.remove(i);
    }
    let mut x = r.x;
    for (k, l, _) in keys {
        let n = k.chars().count() as u16;
        put(buf, x, r.y, n.min(r.right().saturating_sub(x)), k, bold(t.text));
        x += n + 1;
        put(buf, x, r.y, (l.len() as u16).min(r.right().saturating_sub(x)), l, fg(t.dim));
        x += l.len() as u16 + 3;
    }
    let mut at = r.right();
    for n in notes.iter().rev() {
        let w = n.width() as u16;
        at = at.saturating_sub(w);
        if at > x.saturating_sub(3) {
            buf.set_span(at, r.y, n, w);
        }
        at = at.saturating_sub(3);
    }
}

// ---- popups ----

fn window(buf: &mut Buffer, area: Rect, app: &App, title: &str, lines: Vec<Line>, width: u16) {
    let w = width.min(area.width - 2);
    let inner = w.saturating_sub(4).max(1);
    let h: u16 = lines.iter().map(|l| (l.width() as u16).div_ceil(inner).max(1)).sum::<u16>() + 2;
    let h = h.min(area.height - 2);
    let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h };
    Clear.render(r, buf);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(app.theme.dim))
        .title(Span::styled(format!(" {title} "), bold(app.theme.text)))
        .style(Style::new().bg(app.theme.panel).fg(app.theme.text));
    let body = block.inner(r);
    block.render(r, buf);
    Paragraph::new(lines).wrap(Wrap { trim: false }).render(Rect { x: body.x + 1, width: body.width - 2, ..body }, buf);
}

fn popup(buf: &mut Buffer, area: Rect, app: &App) {
    let t = app.theme;
    let pair = |k: &str, v: String| Line::from(vec![Span::styled(format!("{k:<13}"), fg(t.dim)), Span::raw(v)]);
    match &app.popup {
        None => {}
        Some(Popup::Help) => {
            let head = |s: &'static str| Line::from(Span::styled(s, bold(t.warn)));
            let key = |k: &str, d: &'static str| Line::from(vec![Span::styled(format!("{k:<14}"), bold(t.text)), Span::styled(d, fg(t.dim))]);
            let lines = vec![
                head("Main screen"),
                key("1 to 9", "choose the big block; click it to open it"),
                head("Open a resource (press again to go back)"),
                key("c m g n d", "cpu, memory, gpu, network, disk"),
                key("o s a", "containers, services, alerts"),
                head("Process list"),
                key("↑ ↓  Enter", "choose; open a group or show details"),
                key("v", "switch between apps, all processes and tree"),
                key("Tab  r", "change what it is sorted by; reverse it"),
                key("/", "filter by name, project, command, user or pid"),
                key("p", "CPU as a share of one core, or of the machine"),
                key("x", "end, pause, change priority, start, stop…"),
                head("Look back in time"),
                key("← →  (Shift)", "move along the timeline; Shift moves further"),
                key("[  ]", "jump to the previous or next spike"),
                key("z", "timeline length, from 5 minutes to 7 days"),
                key("L  Esc", "return to now"),
                head("Other"),
                key("+ -", "refresh less or more often"),
                key("mouse", "click rows, headings, graphs and the timeline"),
                key("q", "quit"),
            ];
            window(buf, area, app, "Keys", lines, 66);
        }
        Some(Popup::Info(p)) => {
            let mut lines = vec![
                pair("app", p.app.to_string()),
                pair("what it is", if p.label.is_empty() { "–".into() } else { p.label.to_string() }),
                pair("process", format!("{}, started by {}", p.pid, app.shown.procs.iter().find(|q| q.pid == p.ppid).map_or(p.ppid.to_string(), |q| format!("{} ({})", q.name, q.pid)))),
                pair("user", p.user.to_string()),
                pair("started", clock(p.start as i64 * 1000, "%a %d %b, %H:%M:%S")),
                pair("CPU", format!("{:.1}% of the machine", p.cpu)),
                pair("memory", format!("{}, of which {} can be shared with others", bytes(p.mem), bytes(p.mem_shared))),
            ];
            if !app.shown.gpus.is_empty() {
                lines.push(pair("GPU", format!("{:.0}%, {} of memory", p.gpu, bytes(p.vram))));
            }
            lines.push(pair("disk", format!("read {}, write {}", rate(p.read_bps), rate(p.write_bps))));
            if let Some(c) = &p.container {
                lines.push(pair("container", c.to_string()));
            }
            if let Some(s) = &p.service {
                lines.push(pair("service", s.to_string()));
            }
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(p.cmd.to_string(), fg(t.dim))));
            window(buf, area, app, &p.name, lines, 90);
        }
        Some(Popup::Menu { target, items, at }) => {
            let mut lines: Vec<Line> = items.iter().enumerate().map(|(i, (_, n))| Line::from(Span::styled(format!(" {n:<44}"), if i == *at { Style::new().bg(t.select).fg(t.text).add_modifier(Modifier::BOLD) } else { fg(t.text) }))).collect();
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled("↑ ↓ choose   Enter continue   Esc cancel", fg(t.dim))));
            window(buf, area, app, &name_of(target), lines, 52);
        }
        Some(Popup::Confirm { target, name, .. }) => {
            let mut lines = vec![Line::from(Span::styled(format!("{name}?"), bold(t.text)))];
            if let Target::Procs(_, v) = target {
                lines.push(Line::raw(""));
                for p in v.iter().take(8) {
                    lines.push(Line::from(vec![Span::styled(format!("{:>8}  ", p.pid), fg(t.dim)), Span::raw(shorten(&if p.label.is_empty() { p.name.to_string() } else { format!("{}  {}", p.name, p.label) }, 44))]));
                }
                if v.len() > 8 {
                    lines.push(Line::from(Span::styled(format!("          and {} more", v.len() - 8), fg(t.dim))));
                }
            }
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![Span::styled("y", bold(t.bad)), Span::styled(" yes    ", fg(t.dim)), Span::styled("n", bold(t.text)), Span::styled(" no", fg(t.dim))]));
            window(buf, area, app, &name_of(target), lines, 62);
        }
    }
}

fn name_of(t: &Target) -> String {
    match t {
        Target::Procs(n, v) if v.len() > 1 => format!("{n}, {} processes", v.len()),
        Target::Procs(n, v) => format!("{n} ({})", v.first().map_or(0, |p| p.pid)),
        Target::Container(c) => format!("container {}", c.name),
        Target::Service(s) => format!("service {}", s.name),
    }
}
