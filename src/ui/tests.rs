use super::app::*;
use super::tour::Step;
use super::*;
use crate::model::Gpu;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

const NOW: i64 = 1_767_000_000_000;

fn app() -> (App, Receiver<Msg>) {
    let (tx, rx) = channel();
    let mut cfg = Config::default();
    cfg.alerts.desktop = false;
    let mut a = App::new(cfg, theme::pick("dark"), None, tx);
    for i in (0..300).rev() {
        a.take(demo::snapshot(NOW - i * 1000));
    }
    (a, rx)
}

fn press(a: &mut App, keys: &str) {
    for c in keys.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            '\x1b' => KeyCode::Esc,
            '<' => KeyCode::Left,
            '~' => KeyCode::Down,
            c => KeyCode::Char(c),
        };
        a.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
}

fn screen(a: &mut App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| draw::draw(f, a)).unwrap();
    t.backend().to_string()
}

#[test]
fn every_view_draws_at_every_size() {
    let (mut a, _rx) = app();
    a.demo = true;
    let sizes = [(20, 5), (50, 12), (51, 13), (64, 16), (80, 24), (99, 25), (120, 40), (250, 80)];
    for keys in ["", "c", "m", "g", "n", "d", "o", "s", "a", "C", "G", "\x1b", "v", "v", "?", "?", "\n", "\x1b", "[", "x", "L"] {
        press(&mut a, keys);
        for (w, h) in sizes {
            screen(&mut a, w, h);
        }
    }
    a.go(Focus::Overview);
    for keys in ["w", "z", "z", "z", "m", "m", "~~\n", "\n", "\n", "~", "~", "\x1b", "<", "\n", "L", "w", "/fire", "\x1b", ":", "gpu", "\x1b\x1b", ",", "~~~~~~~~~~~", "\x1b", "x", "\n"] {
        press(&mut a, keys);
        for (w, h) in sizes {
            screen(&mut a, w, h);
        }
    }
    // Before the first reading there is nothing to show, which must not break anything.
    let (tx, _rx2) = channel();
    let mut empty = App::new(Config::default(), theme::pick("terminal"), None, tx);
    for keys in ["", "c", "m", "g", "n", "d", "o", "s", "a", "<", "[", "x", "\n", "~", "i", "C", "G", "m", "w", "z", "\n", "x", "i", "/a\n", "\x1b", ":", "\x1b", ","] {
        press(&mut empty, keys);
        screen(&mut empty, 100, 30);
    }
}

#[test]
fn apps_are_grouped_and_open() {
    let (mut a, _rx) = app();
    let s = screen(&mut a, 140, 40);
    assert!(s.contains("▸ claude") && s.contains("×5"), "{s}");
    let i = a.rows.iter().position(|r| matches!(r, Row::Group(g, _) if &*a.groups[*g].app == "claude")).unwrap();
    for _ in 0..i {
        press(&mut a, "~");
    }
    press(&mut a, "\n");
    let s = screen(&mut a, 140, 45);
    assert!(s.contains("▾ claude") && s.contains("website"), "{s}");
}

/// Puts another set of GPUs in every reading.
fn with_gpus(gpus: &[Gpu]) -> App {
    let (tx, _) = channel();
    let mut a = App::new(Config::default(), theme::pick("dark"), None, tx);
    for i in (0..30).rev() {
        let mut s = demo::snapshot(NOW - i * 1000);
        s.gpus = gpus.to_vec();
        a.take(s);
    }
    a
}

fn card(name: &str, percent: f32, own_memory: bool) -> Gpu {
    Gpu { name: name.into(), percent: Some(percent), mem_used: Some(3 << 30), mem_total: own_memory.then_some(16 << 30), ..Default::default() }
}

#[test]
fn number_keys_choose_the_big_block() {
    let (mut a, _rx) = app();
    assert_eq!((a.lead(), a.sort), (Lead::Gpu(0), Sort::Vram));
    for (key, lead, sort) in [("2", Lead::Cpu, Sort::Cpu), ("3", Lead::Gpu(1), Sort::Vram), ("4", Lead::Mem, Sort::Mem), ("5", Lead::Disk, Sort::Disk), ("1", Lead::Gpu(0), Sort::Vram)] {
        press(&mut a, key);
        assert_eq!((a.lead(), a.sort), (lead, sort), "key {key}");
    }
    // There is no ninth block, and a number leaves a detail view.
    press(&mut a, "9c4");
    assert_eq!((a.lead(), a.focus), (Lead::Mem, Focus::Overview));
}

#[test]
fn clicking_a_block_makes_it_big_and_again_opens_it() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let (mut a, _rx) = app();
    for (lead, focus) in [(Lead::Mem, Focus::Overview), (Lead::Mem, Focus::Memory)] {
        screen(&mut a, 148, 44);
        let r = a.hits.iter().find(|(_, h)| matches!(h, Hit::Block(l) if *l == lead)).unwrap().0;
        a.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 1, row: r.y + 1, modifiers: KeyModifiers::NONE });
        assert_eq!((a.lead(), a.focus), (lead, focus));
    }
}

#[test]
fn blocks_suit_any_number_of_gpus() {
    let shared = card("Intel Graphics (Arrow Lake-P)", 14.0, false);
    // A built-in GPU comes after the processor and has no memory of its own to fill.
    let mut a = with_gpus(std::slice::from_ref(&shared));
    assert_eq!(a.order(), [Lead::Cpu, Lead::Gpu(0), Lead::Mem, Lead::Disk]);
    let s = screen(&mut a, 148, 44);
    assert!(s.contains("Intel Graphics") && !s.contains("Arrow Lake"), "{s}");

    // A real card goes first even when the built-in one is listed before it.
    let a = with_gpus(&[shared, card("GeForce RTX 5070", 50.0, true)]);
    assert_eq!(a.order(), [Lead::Gpu(1), Lead::Cpu, Lead::Gpu(0), Lead::Mem, Lead::Disk]);

    let mut a = with_gpus(&[]);
    assert_eq!((a.order(), a.sort), (vec![Lead::Cpu, Lead::Mem, Lead::Disk], Sort::Cpu));
    assert!(!screen(&mut a, 148, 44).contains("GPU"));

    // With too many to show, memory, the disk and the big block still stay.
    let mut a = with_gpus(&vec![card("H100", 100.0, true); 16]);
    press(&mut a, "9");
    for (w, h) in [(50, 12), (64, 16), (80, 24), (100, 34), (148, 44), (250, 80)] {
        screen(&mut a, w, h);
        for l in [a.lead(), Lead::Mem, Lead::Disk] {
            assert!(a.hits.iter().any(|(_, h)| matches!(h, Hit::Block(b) if *b == l)), "{l:?} at {w}×{h}");
        }
    }
}

#[test]
fn filter_and_views() {
    let (mut a, _rx) = app();
    press(&mut a, "/lora\n");
    assert_eq!(a.rows.len(), 1);
    press(&mut a, "\x1b");
    assert!(a.rows.len() > 5);
    press(&mut a, "v");
    assert_eq!(a.rows.len(), a.shown.procs.len());
}

#[test]
fn gpu_view_lists_only_gpu_users() {
    let (mut a, _rx) = app();
    press(&mut a, "g");
    let s = screen(&mut a, 140, 45);
    assert!(s.contains("RTX 4090") && s.contains("vllm") && !s.contains("postgres"), "{s}");
    press(&mut a, "G");
    let s = screen(&mut a, 140, 45);
    assert!(s.contains("GeForce RTX 4090") && s.contains("power") && !s.contains("postgres"), "{s}");
}

#[test]
fn looking_back_finds_the_spike() {
    let (mut a, _rx) = app();
    press(&mut a, "<");
    assert!(a.view.is_some_and(|v| v < NOW));
    // Every size says which moment is shown, with or without a timeline.
    for (w, h) in [(148, 44), (120, 40), (80, 24), (60, 13)] {
        assert!(screen(&mut a, w, h).contains(&crate::util::clock(a.shown.ts, "%H:%M")), "{w}×{h}");
    }
    assert!(screen(&mut a, 120, 40).contains(" ago "));
    // New readings arrive without moving the view.
    let before = a.shown.ts;
    a.take(demo::snapshot(NOW + 1000));
    assert_eq!(a.shown.ts, before);
    // Changes are refused while looking at the past.
    press(&mut a, "x");
    assert!(a.popup.is_none());
    press(&mut a, "L");
    assert!(a.view.is_none() && a.shown.ts == NOW + 1000);
}

#[test]
fn going_back_further_than_memory_needs_history() {
    let (mut a, _rx) = app();
    a.minutes.insert(0, crate::history::Minute { ts: NOW - 3_600_000, ..Default::default() });
    a.seek(NOW - 1_800_000);
    assert!(a.view.is_none() && a.msg.as_ref().is_some_and(|m| m.0.contains("history")));
    // The demo makes up its past instead.
    a.demo = true;
    a.seek(NOW - 1_800_000);
    assert!(a.view.is_some() && a.shown.ts == NOW - 1_800_000 && !a.rows.is_empty());
}

#[test]
fn a_time_without_a_recording_shows_no_figures() {
    let d = tempfile::tempdir().unwrap();
    let (tx, _rx) = channel();
    let mut a = App::new(Config::default(), theme::pick("dark"), Some(Reader::new(d.path())), tx);
    a.take(demo::snapshot(NOW));
    a.minutes.insert(0, crate::history::Minute { ts: NOW - 3_600_000, ..Default::default() });
    let before = a.order();
    a.seek(NOW - 1_800_000);
    a.msg = None;
    assert_eq!(a.order(), before);
    let s = screen(&mut a, 148, 44);
    assert!(s.contains("RTX 4090") && !s.contains("0 B"), "{s}");
}

#[test]
fn spikes_are_found_once_each() {
    let m = |i: i64, cpu_max| crate::history::Minute { ts: i * 60_000, cpu_max, ..Default::default() };
    let v: Vec<_> = (0..60).map(|i| m(i, match i { 20 => 80.0, 21 => 95.0, 22 => 85.0, 40 => 90.0, _ => 10.0 })).collect();
    assert_eq!(App::spikes(&v), [21 * 60_000, 40 * 60_000]);
    let calm: Vec<_> = (0..60).map(|i| m(i, 5.0 + (i % 3) as f32)).collect();
    assert!(App::spikes(&calm).is_empty());
}

#[test]
fn ending_a_process_needs_a_clear_yes() {
    let (mut a, rx) = app();
    press(&mut a, "x\n");
    assert!(matches!(a.popup, Some(Popup::Confirm { .. })));
    let s = screen(&mut a, 120, 40);
    assert!(s.contains("yes") && s.contains("no"));
    // Enter alone must not confirm.
    press(&mut a, "\n\n");
    assert!(matches!(a.popup, Some(Popup::Confirm { .. })));
    press(&mut a, "n");
    assert!(a.popup.is_none() && rx.try_recv().is_err());
}

#[test]
fn read_only_blocks_actions() {
    let (mut a, _rx) = app();
    a.cfg.read_only = true;
    press(&mut a, "x");
    assert!(a.popup.is_none());
    assert!(!screen(&mut a, 160, 40).contains("x act"));
}

#[test]
fn group_summaries_count_what_does_not_fit() {
    let l = [("sandbox", 0), ("web page", 900 << 20), ("sandbox", 0), ("sandbox", 0), ("extension", 80 << 20), ("web page", 400 << 20), ("audio helper", 40 << 20)];
    assert_eq!(draw::summary(l.into_iter(), 80), "web page ×2, extension, audio helper, sandbox ×3");
    assert_eq!(draw::summary(l.into_iter(), 30), "web page ×2, extension, +2");
}

#[test]
fn starts_with_recent_recordings_but_not_across_a_gap() {
    let d = tempfile::tempdir().unwrap();
    let cfg = Config::default();
    let mut w = Writer::open(d.path(), &cfg.history).unwrap().unwrap();
    for ago in [300, 299, 298, 20, 15, 10, 5] {
        w.add(&demo::snapshot(NOW - ago * 1000)).unwrap();
    }
    drop(w);
    let (tx, _rx) = channel();
    let mut a = App::new(cfg, theme::pick("dark"), Some(Reader::new(d.path())), tx);
    a.preload(NOW);
    assert_eq!(a.ring.iter().map(|s| (NOW - s.ts) / 1000).collect::<Vec<_>>(), [20, 15, 10, 5]);
}

fn names(a: &App) -> Vec<String> {
    (0..a.who.lines.len()).filter_map(|i| Some(a.who.piece(i)?.name.to_string())).collect()
}

fn choose(a: &mut App, name: &str) {
    let i = names(a).iter().position(|n| n == name).unwrap_or_else(|| panic!("no {name} in {:?}", names(a)));
    a.select(i);
}

#[test]
fn the_memory_view_says_who_holds_it() {
    let (mut a, _rx) = app();
    press(&mut a, "m");
    assert_eq!(names(&a)[..2], ["train_lora.py", "vllm"]);
    // Apps and the system together make up all that is in use.
    let sum: u64 = a.who.tree.iter().map(|p| p.mem).sum();
    assert!(sum.abs_diff(a.shown.mem.used) < 1 << 20, "{sum} {}", a.shown.mem.used);
    let s = screen(&mut a, 148, 44);
    assert!(s.contains("What holds it") && s.contains("5 sessions") && s.contains("web pages hold") && s.contains("biggest piece is rust-analyzer"), "{s}");
    // Down to one program, and back up with the same lines still chosen.
    choose(&mut a, "claude");
    press(&mut a, "\n");
    assert!(screen(&mut a, 148, 44).contains("Memory › claude"));
    choose(&mut a, "website");
    press(&mut a, "\n");
    assert_eq!(a.who.path.len(), 2);
    choose(&mut a, "node");
    press(&mut a, "\n");
    assert!(matches!(a.popup, Some(Popup::Details(_))));
    press(&mut a, "\x1b\x1b");
    assert_eq!(&*a.who.piece(a.sel).unwrap().name, "website");
    press(&mut a, "\x1b");
    assert_eq!(&*a.who.piece(a.sel).unwrap().name, "claude");
    press(&mut a, "\x1b");
    assert_eq!(a.focus, Focus::Overview);
}

#[test]
fn an_opened_app_that_ends_is_closed() {
    let (mut a, _rx) = app();
    press(&mut a, "m");
    choose(&mut a, "claude");
    press(&mut a, "\n");
    let mut s = demo::snapshot(NOW + 1000);
    s.procs.retain(|p| !["claude", "uv", "chrome", "node"].contains(&&*p.app));
    a.take(s);
    assert!(a.who.path.is_empty() && !a.rows.is_empty());
    screen(&mut a, 148, 44);
}

#[test]
fn what_grew_puts_the_largest_change_first() {
    let (mut a, _rx) = app();
    a.demo = true;
    press(&mut a, "w");
    assert_eq!((a.focus, a.who.grew, &*names(&a)[0]), (Focus::Memory, true, "train_lora.py"));
    let s = screen(&mut a, 148, 44);
    assert!(s.contains("compared with an hour ago") && s.contains("was 22.5 GB, now 24.6 GB") && s.contains("new, started at"), "{s}");
    // One of the tools that a session started is new as well.
    choose(&mut a, "claude");
    press(&mut a, "\n");
    choose(&mut a, "website");
    press(&mut a, "\n");
    assert_eq!(names(&a)[0], "chrome");
    press(&mut a, "\x1b\x1b");
    press(&mut a, "z");
    assert!(screen(&mut a, 148, 44).contains("compared with 6 hours ago"));
    // The same key goes back to the largest.
    press(&mut a, "w");
    assert!(!a.who.grew && a.focus == Focus::Memory);
    // Slack gave some back, so it comes last.
    press(&mut a, "w");
    assert_eq!(names(&a).last().unwrap(), "web page");
    assert_eq!(&*a.who.above(a.who.lines.len() - 1)[0].name, "slack");
}

#[test]
fn without_older_readings_growth_says_so() {
    let (tx, _rx) = channel();
    let mut a = App::new(Config::default(), theme::pick("dark"), None, tx);
    a.take(demo::snapshot(NOW));
    press(&mut a, "w");
    let s = screen(&mut a, 148, 44);
    assert!(a.rows.is_empty() && s.contains("nothing to compare with yet"), "{s}");
    // A little later it compares with the oldest there is, and says from when.
    a.take(demo::snapshot(NOW + 120_000));
    let s = screen(&mut a, 148, 44);
    assert!(s.contains(&format!("compared with {}", crate::util::clock(NOW, "%H:%M"))), "{s}");
}

#[test]
fn growth_is_measured_from_saved_history() {
    let d = tempfile::tempdir().unwrap();
    let cfg = Config::default();
    let mut w = Writer::open(d.path(), &cfg.history).unwrap().unwrap();
    for i in 0..30 {
        w.add(&demo::snapshot(NOW - 3_660_000 + i * 5000)).unwrap();
    }
    drop(w);
    let (tx, _rx) = channel();
    let mut a = App::new(cfg, theme::pick("dark"), Some(Reader::new(d.path())), tx);
    a.take(demo::snapshot(NOW));
    press(&mut a, "w");
    let then = a.who.then.as_ref().unwrap();
    assert!(then.exact && (NOW - then.snap.ts - 3_600_000).abs() < 10_000);
    assert_eq!(names(&a)[0], "train_lora.py");
}

#[test]
fn the_menu_finds_screens_and_programs() {
    let (mut a, _rx) = app();
    press(&mut a, "\x1b");
    let s = screen(&mut a, 148, 44);
    assert!(s.contains("What do you want to see or do?") && s.contains("who holds it"), "{s}");
    press(&mut a, "grew\n");
    assert!(a.popup.is_none() && a.who.grew);
    press(&mut a, ":firefox\n");
    assert_eq!((a.focus, a.who.grew, &a.who.path[..]), (Focus::Memory, false, &["firefox".to_string()][..]));
    press(&mut a, ":every pro\n");
    assert_eq!((a.focus, a.mode, a.rows.len()), (Focus::Overview, ListMode::Flat, a.shown.procs.len()));
    press(&mut a, ":zzz");
    assert!(screen(&mut a, 80, 24).contains("Nothing matches"));
    // Esc clears first and closes after that.
    press(&mut a, "\x1b");
    assert!(matches!(&a.popup, Some(Popup::Search { text, .. }) if text.is_empty()));
    press(&mut a, "\x1b");
    assert!(a.popup.is_none() && !a.quit);
    // Every entry leads somewhere, and the key it names does the same.
    for (i, e) in a.entries("").into_iter().enumerate().filter(|(_, e)| !matches!(e.name.as_str(), "Quit" | "Last spike" | "Every process" | "Tour")) {
        let (mut by_menu, _r1) = app();
        let (mut by_key, _r2) = app();
        press(&mut by_menu, ":");
        press(&mut by_menu, &"~".repeat(i));
        press(&mut by_menu, "\n");
        press(&mut by_key, e.key);
        let state = |a: &App| (a.focus, a.who.grew, a.typing, a.popup.as_ref().map(std::mem::discriminant));
        assert_eq!(state(&by_menu), state(&by_key), "{}", e.name);
        assert_ne!(state(&by_menu), state(&app().0), "{}", e.name);
    }
}

#[test]
fn settings_work_at_once_and_are_saved() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("config.toml");
    std::fs::write(&file, "# mine\ntheme = \"dark\" # at night\n").unwrap();
    let (mut a, _rx) = app();
    a.cfg.file = Some(file.clone());
    a.cfg.theme = "dark".into();
    let right = |a: &mut App, key: &str| a.change(windows::OPTS.iter().position(|o| o.key == key).unwrap(), 1);
    right(&mut a, "theme");
    right(&mut a, "temperature");
    right(&mut a, "refresh_ms");
    right(&mut a, "history.days");
    assert_eq!(a.theme.ground, theme::pick("light").ground);
    assert_eq!(a.refresh_ms.load(Ordering::Relaxed), 2000);
    let s = screen(&mut a, 148, 44);
    assert!(s.contains("°F") && !s.contains("°C"), "{s}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("# mine") && text.contains("# at night"), "{text}");
    let c = Config::parse(&text).unwrap();
    assert_eq!((&*c.theme, &*c.temperature, c.refresh_ms, c.history.days), ("light", "f", 2000, 30));
    // Every choice is one the settings file accepts, and every explanation fits a small window.
    assert!(windows::OPTS.iter().all(|o| o.why.chars().count() <= 68));
    for (i, o) in windows::OPTS.iter().enumerate() {
        for _ in 0..6 {
            a.change(i, 1);
            assert!(a.msg.is_none(), "{}: {:?}", o.key, a.msg);
        }
        a.change(i, -1);
    }
    Config::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
    // A number of the user's own is shown as it is, and steps to the nearest choice.
    a.cfg.history.days = 10;
    press(&mut a, ",~~~~~~~");
    assert!(screen(&mut a, 148, 44).contains("10 days"));
    right(&mut a, "history.days");
    assert_eq!(a.cfg.history.days, 30);
}

#[test]
fn read_only_from_the_start_stays_on() {
    let (mut a, _rx) = app();
    (a.cfg.read_only, a.cfg.locked) = (true, true);
    a.change(windows::OPTS.iter().position(|o| o.key == "read_only").unwrap(), 1);
    assert!(a.cfg.read_only && a.msg.is_some());
}

#[test]
fn helpers_can_be_counted_on_their_own() {
    let (mut a, _rx) = app();
    press(&mut a, "m");
    assert!(!a.who.tree.iter().any(|p| &*p.name == "uv"));
    let total: u64 = a.who.tree.iter().map(|p| p.mem).sum();
    a.cfg.memory.helpers = "alone".into();
    a.rebuild();
    assert!(a.who.tree.iter().any(|p| &*p.name == "uv"));
    assert!(total.abs_diff(a.who.tree.iter().map(|p| p.mem).sum()) < 1 << 20);
}

#[test]
fn it_opens_on_the_chosen_screen() {
    for (start, focus, grew) in [("main", Focus::Overview, false), ("memory", Focus::Memory, false), ("grew", Focus::Memory, true), ("processor", Focus::Cpu, false), ("gpu", Focus::Gpu, false)] {
        let (tx, _rx) = channel();
        let mut a = App::new(Config { start: start.into(), big_block: "memory".into(), ..Default::default() }, theme::pick("dark"), None, tx);
        a.begin();
        screen(&mut a, 100, 30);
        a.take(demo::snapshot(NOW));
        assert_eq!((a.focus, a.who.grew, a.lead()), (focus, grew, Lead::Mem));
        a.go(Focus::Overview);
        assert_eq!(a.sort, Sort::Mem);
    }
}

#[test]
fn details_fill_in_and_move_along_the_list() {
    let (mut a, _rx) = app();
    a.demo = true;
    press(&mut a, "m");
    choose(&mut a, "claude");
    press(&mut a, "\n");
    choose(&mut a, "node");
    press(&mut a, "\n");
    let s = screen(&mut a, 148, 44);
    for part in ["node", "dev server, for claude in website", "gnome-shell › kitty › zsh › claude", "~/work/website", "3000, this machine only", "next dev --port 3000", "Memory, last hour", "+111 MB"] {
        assert!(s.contains(part), "no {part:?} in {s}");
    }
    let Some(Popup::Details(d)) = &a.popup else { panic!() };
    let before = d.ids.clone();
    press(&mut a, "~");
    assert!(matches!(&a.popup, Some(Popup::Details(d)) if d.ids != before));
    // An answer about another program is ignored.
    a.handle(Msg::Facts(before[0], Default::default()));
    assert!(matches!(&a.popup, Some(Popup::Details(d)) if d.facts != Some(Default::default())));
    press(&mut a, "x");
    assert!(matches!(a.popup, Some(Popup::Menu { .. })));
}

#[test]
fn windows_can_be_used_with_the_mouse() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let click = |a: &mut App, x: u16, y: u16| a.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE });
    let (mut a, _rx) = app();
    // A block of the map: once to choose it, once more to open it.
    press(&mut a, "m");
    choose(&mut a, "vllm");
    screen(&mut a, 148, 44);
    let i = names(&a).iter().position(|n| n == "claude").unwrap();
    let r = a.hits.iter().find(|(r, h)| *h == Hit::Row(i) && r.height > 1).unwrap().0;
    click(&mut a, r.x, r.y);
    assert!(a.who.path.is_empty() && a.sel == i);
    screen(&mut a, 148, 44);
    click(&mut a, r.x, r.y);
    assert_eq!(a.who.path, ["claude"]);
    // The menu's second entry.
    press(&mut a, ":");
    screen(&mut a, 148, 44);
    let r = a.hits.iter().find(|(_, h)| *h == Hit::Pick(1)).unwrap().0;
    click(&mut a, r.x, r.y);
    assert_eq!((a.focus, a.popup.is_none()), (Focus::Cpu, true));
    // Inside stays open, outside closes.
    press(&mut a, "?");
    screen(&mut a, 148, 44);
    click(&mut a, 74, 20);
    assert!(a.popup.is_some());
    click(&mut a, 0, 0);
    assert!(a.popup.is_none());
}

#[test]
fn details_act_on_the_program_they_show() {
    let (mut a, _rx) = app();
    // Opened on the first line, without choosing one.
    press(&mut a, "i");
    let Some(Popup::Details(d)) = &a.popup else { panic!() };
    let (name, ids) = (d.name.clone(), d.ids.clone());
    // Then another program takes the first place.
    let mut s = demo::snapshot(NOW + 1000);
    for p in s.procs.iter_mut().filter(|p| *p.app != *name) {
        (p.vram, p.gpu) = (90 << 30, 99.0);
    }
    a.take(s);
    press(&mut a, "x");
    let Some(Popup::Menu { target: Target::Procs(n, v), .. }) = &a.popup else { panic!() };
    assert_eq!(*n, name);
    assert!(!v.is_empty() && v.iter().all(|p| ids.contains(&(p.pid, p.start))));
    // Once it has ended there is nothing to act on.
    press(&mut a, "\x1bi");
    let mut s = demo::snapshot(NOW + 2000);
    s.procs.retain(|p| !ids.contains(&(p.pid, p.start)));
    a.take(s);
    press(&mut a, "x");
    assert!(a.popup.is_none() && a.msg.is_some());
}

#[test]
fn the_systems_memory_is_explained_and_stays_in_sight() {
    let (mut a, _rx) = app();
    let mut s = demo::snapshot(NOW + 1000);
    s.mem.used += 3 << 30;
    (s.mem.swap_held, s.mem.kernel) = (1 << 30, 700 << 20);
    a.take(s);
    press(&mut a, "m");
    let s = screen(&mut a, 148, 44);
    assert!(s.contains("graphics and shared, 1.0 GB compressed swap, 700 MB kernel"), "{s}");
    // A list that doesn't fit still names it.
    let s = screen(&mut a, 148, 24);
    assert!(s.contains(" more, system 5.6 GB: 3.9 GB graphics and shared, "), "{s}");
    let s = screen(&mut a, 80, 24);
    assert!(s.contains(" more, system 5.6 GB"), "{s}");
}

#[test]
fn a_new_start_shows_its_first_reading_in_the_graph() {
    let (tx, _rx) = channel();
    let mut a = App::new(Config::default(), theme::pick("dark"), None, tx);
    a.take(demo::snapshot(NOW));
    press(&mut a, "i");
    for (w, h) in [(148, 44), (80, 24)] {
        let s = screen(&mut a, w, h);
        assert!(s.contains('█') && !s.contains("steady"), "{s}");
    }
}

fn click(a: &mut App, x: u16, y: u16) {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    a.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE });
}

/// Where some text is on the screen.
fn find(s: &str, text: &str) -> (u16, u16) {
    let (y, l) = s.lines().enumerate().find(|(_, l)| l.contains(text)).unwrap_or_else(|| panic!("no {text} in {s}"));
    // Every line starts with a quote.
    (l[..l.find(text).unwrap()].chars().count() as u16 - 1, y as u16)
}

const TOUR: [(Step, &str, &str); 10] = [
    (Step::Welcome, "Welcome to neotop", "\n"),
    (Step::Blocks, "1 of 6", "2"),
    (Step::List, "2 of 6", "m"),
    (Step::Memory, "3 of 6", "\n"),
    (Step::Inside, "These are the parts of claude.", "\x1b"),
    (Step::Above, "You are one step back", "\x1b"),
    (Step::Time, "5 of 6", "<"),
    (Step::Past, "This is how your computer looked 36 seconds ago.", "L"),
    (Step::Menu, "6 of 6", "\x1b"),
    (Step::Over, "That was the tour.", "\x1b"),
];

#[test]
fn the_tour_takes_real_keys_and_ends_at_the_menu() {
    for (w, h) in [(148, 44), (120, 40), (80, 24), (70, 18), (50, 12)] {
        let (mut a, _rx) = app();
        a.start_tour();
        for (step, text, key) in TOUR {
            let s = screen(&mut a, w, h);
            assert_eq!(a.tour, Some(step), "{w}×{h}");
            assert!(w < 80 || s.contains(text), "{step:?} {s}");
            if step != Step::Over {
                assert!(s.contains(if step == Step::Welcome { "q skip" } else { "q leave the tour" }), "{step:?} {s}");
                // No other key does anything.
                let before = (a.focus, a.lead(), a.sel, a.view);
                press(&mut a, "xw9~?i,/vz+");
                assert_eq!((a.tour, a.popup.is_none(), a.quit, before), (Some(step), true, false, (a.focus, a.lead(), a.sel, a.view)));
            }
            press(&mut a, key);
        }
        screen(&mut a, w, h);
        assert!(a.tour.is_none() && a.popup.is_none() && a.view.is_none() && a.focus == Focus::Overview && !a.quit);
        assert_eq!(a.lead(), Lead::Cpu);
    }
}

#[test]
fn the_tour_shows_what_it_talks_about() {
    let (mut a, _rx) = app();
    a.start_tour();
    for (step, _, key) in TOUR {
        for (w, h) in [(148, 44), (80, 24)] {
            let s = screen(&mut a, w, h);
            // The app it asks to open is above the card, with its line marked.
            if step == Step::Memory {
                let row = a.hits.iter().rev().find(|(r, x)| *x == Hit::Row(a.sel) && r.width > 60).unwrap().0;
                assert!(s.contains("to look inside claude") && row.y < find(&s, "Who holds the memory").1 - 1, "{s}");
            }
            if step == Step::Menu {
                assert!(s.contains("Esc menu"), "{s}");
            }
        }
        press(&mut a, key);
    }
}

#[test]
fn only_what_a_step_is_about_keeps_its_colours() {
    for name in ["dark", "light", "terminal"] {
        let (mut a, _rx) = app();
        a.theme = theme::pick(name);
        a.start_tour();
        press(&mut a, "\n");
        let mut t = Terminal::new(TestBackend::new(148, 44)).unwrap();
        // Reds are only used for what is nearly full: a block, and the line about it.
        let mut red = |a: &mut App| {
            t.draw(|f| draw::draw(f, a)).unwrap();
            let b = t.backend().buffer();
            let has = |rows: std::ops::Range<u16>| rows.flat_map(|y| (0..148).map(move |x| (x, y))).any(|p| [b[p].fg, b[p].bg].iter().any(|c| [a.theme.bad, a.theme.fill.bad].contains(c)));
            (has(0..22), has(24..43))
        };
        assert_eq!(red(&mut a), (true, false), "{name}");
        press(&mut a, "q");
        assert_eq!(red(&mut a), (true, true), "{name}");
    }
}

#[test]
fn the_tour_can_be_left_at_any_step() {
    for n in 0..9 {
        let (mut a, _rx) = app();
        a.start_tour();
        for (_, _, key) in &TOUR[..n] {
            press(&mut a, key);
        }
        press(&mut a, "q");
        assert!(a.tour.is_none() && a.popup.is_none() && a.view.is_none() && a.focus == Focus::Overview && !a.quit, "step {n}");
        press(&mut a, "q");
        assert!(a.quit);
    }
}

#[test]
fn the_tour_works_with_the_mouse() {
    let (mut a, _rx) = app();
    a.start_tour();
    let mut on = |text: &str, step: Step| {
        let s = screen(&mut a, 148, 44);
        let (x, y) = find(&s, text);
        // Outside the card and the bright part nothing happens.
        let before = a.tour;
        if step != Step::Menu && step != Step::Over && before != Some(Step::Memory) && before != Some(Step::Inside) && before != Some(Step::Above) {
            click(&mut a, 146, 24);
            assert_eq!(a.tour, before);
        }
        click(&mut a, x, y);
        screen(&mut a, 148, 44);
        assert_eq!(a.tour, Some(step), "{text}");
    };
    on("start", Step::Blocks);
    // Any block that isn't big yet will do.
    on("Memory", Step::List);
    on("train_lora.py", Step::Memory);
    on("8 web pages hold", Step::Inside);
    on("twice, to the main screen", Step::Above);
    on("once more", Step::Time);
    on("to go back", Step::Past);
    on("to come back to now", Step::Menu);
    on("Esc menu", Step::Over);
    assert_eq!((a.lead(), a.who.path.len()), (Lead::Mem, 0));
    a.start_tour();
    let s = screen(&mut a, 148, 44);
    let (x, y) = find(&s, "q skip");
    click(&mut a, x, y);
    assert!(a.tour.is_none() && !a.quit);
}

#[test]
fn the_tour_works_right_after_the_first_start() {
    // With no reading at all, and with only a few seconds of them.
    for n in [0, 1, 4] {
        let (tx, _rx) = channel();
        let mut a = App::new(Config::default(), theme::pick("terminal"), None, tx);
        a.start_tour();
        for i in (0..n).rev() {
            let mut s = demo::snapshot(NOW - i * 1000);
            s.gpus.clear();
            a.take(s);
        }
        for _ in 0..12 {
            let s = screen(&mut a, 80, 24);
            let Some(step) = a.tour else { break };
            if step == Step::Memory {
                assert!(s.contains("c shows the same for the processor."), "{s}");
            }
            if step == Step::Past {
                assert!(s.contains(if n == 1 { "looked a moment ago" } else { "looked 3 seconds ago" }), "{s}");
            }
            let key = TOUR.iter().find(|t| t.0 == step).unwrap().2;
            press(&mut a, if n == 0 && step == Step::Memory { "\x1b" } else if s.contains("make block 1") { "1" } else { key });
        }
        screen(&mut a, 80, 24);
        assert_eq!((a.tour, a.focus, a.view), (None, Focus::Overview, None), "{n} readings");
    }
}

#[test]
fn the_tour_is_in_the_menu() {
    let (mut a, _rx) = app();
    press(&mut a, "3v/fire\n<:tour\n");
    screen(&mut a, 80, 24);
    assert_eq!((a.tour, a.mode, a.filter.as_str(), a.view), (Some(Step::Welcome), ListMode::Apps, "", None));
    // Further back in time, and to now again by moving there.
    press(&mut a, "\n2m\n\x1b\x1b<<");
    let s = screen(&mut a, 148, 44);
    assert!(s.contains("looked 1 minute ago"), "{s}");
    a.on_key(KeyCode::Right.into());
    a.on_key(KeyCode::Right.into());
    assert_eq!(a.tour, Some(Step::Menu));
}

/// Opens the disk screen of the demo and starts the scan of the button that is chosen.
fn scanned(keys: &str) -> App {
    let (mut a, rx) = app();
    a.demo = true;
    // An alert would take the place of the keys at the bottom.
    a.msg = None;
    press(&mut a, keys);
    press(&mut a, "\n");
    let s = screen(&mut a, 120, 40);
    assert!(s.contains("scanning") && s.contains("Esc stop the scan"), "{s}");
    a.handle(rx.try_recv().unwrap());
    a
}

#[test]
fn the_disk_screen_offers_a_scan() {
    let (mut a, _rx) = app();
    a.demo = true;
    // An alert would take the place of the keys at the bottom.
    a.msg = None;
    press(&mut a, "d");
    for (w, h) in [(50, 12), (80, 24), (120, 40), (250, 80)] {
        let s = screen(&mut a, w, h);
        assert!(s.contains("Scan demo") && s.contains("Enter start the scan"), "{w}×{h}\n{s}");
    }
    assert!(screen(&mut a, 120, 40).contains("Start a scan to find out"));
    // The list is below the buttons, and nothing in it is chosen before that.
    press(&mut a, "x");
    assert!(a.popup.is_none());
    press(&mut a, "~~~");
    assert_eq!((a.files.button, a.sel), (None, 0));
    press(&mut a, "x");
    assert!(a.popup.is_some());
    press(&mut a, "\x1bk");
    assert_eq!(a.files.button, Some(2));
}

#[test]
fn a_scan_opens_folder_by_folder_with_the_largest_first() {
    let mut a = scanned("d");
    // First only the folder that was scanned.
    assert_eq!(a.rows.len(), 1);
    let s = screen(&mut a, 120, 40);
    assert!(s.contains("▸ demo") && s.contains("100.0%"), "{s}");
    press(&mut a, "\n");
    let order = |s: &str, names: &[&str]| {
        let at: Vec<usize> = names.iter().map(|n| s.find(&format!("▸ {n}")).unwrap_or_else(|| panic!("no {n}\n{s}"))).collect();
        assert!(at.is_sorted(), "{names:?}\n{s}");
    };
    order(&screen(&mut a, 120, 40), &["models", "Videos", "Code", ".cache", "Pictures", "Desktop"]);
    press(&mut a, "~~\n");
    let s = screen(&mut a, 120, 40);
    order(&s, &["website", "agents", "api", "infra", "notes"]);
    assert!(s.contains("Storage › demo › Code"), "{s}");
    // New readings don't move anything.
    press(&mut a, "~");
    a.take(demo::snapshot(NOW + 1000));
    assert_eq!((a.rows.len(), a.sel), (5, 1));
    // Back up, with the folder that was open still chosen.
    press(&mut a, "\x1b");
    assert_eq!(a.sel, 2);
    press(&mut a, "/pic");
    assert_eq!(a.rows.len(), 1);
    press(&mut a, "\x1b\x1b\x1b");
    assert_eq!((a.focus, a.files.button), (Focus::Disk, Some(0)));
    // The result stays, and is opened instead of scanned again.
    let s = screen(&mut a, 120, 40);
    assert!(s.contains("Open demo") && s.contains("scanned at") && s.contains("Scan /models"), "{s}");
    press(&mut a, "\n");
    assert_eq!((a.focus, a.rows.len()), (Focus::Files, 1));
}

#[test]
fn a_scan_can_be_left_stopped_and_repeated() {
    let (mut a, rx) = app();
    a.demo = true;
    press(&mut a, "d\n");
    let first = rx.try_recv().unwrap();
    press(&mut a, "\x1b");
    assert_eq!(a.focus, Focus::Disk);
    // What the stopped one still says is ignored.
    a.handle(first);
    assert!(screen(&mut a, 120, 40).contains("Scan demo"));
    // Left running, it says when it is ready.
    press(&mut a, "\nd~\n");
    assert!(a.msg.as_ref().unwrap().0.contains("One scan runs at a time"));
    a.handle(rx.try_recv().unwrap());
    assert!(a.msg.as_ref().unwrap().0.contains("has been scanned"));
    press(&mut a, "d");
    press(&mut a, "d\n\nr");
    assert!(screen(&mut a, 120, 40).contains("scanning demo"));
    // Stopping a second scan leaves the first result.
    press(&mut a, "\x1b");
    assert!(screen(&mut a, 120, 40).contains("▸ models"));
}

#[test]
fn scans_draw_at_every_size_and_work_with_the_mouse() {
    let mut a = scanned("d~");
    for keys in ["", "\n", "\n", "~~~", "/x", "\x1b", "xivpzZL[] \t", "\x1b", "\n\n\n\n"] {
        press(&mut a, keys);
        for (w, h) in [(20, 5), (50, 12), (51, 13), (64, 16), (80, 24), (99, 25), (120, 40), (250, 80)] {
            screen(&mut a, w, h);
        }
    }
    let (mut a, rx) = app();
    a.demo = true;
    press(&mut a, "d");
    let (x, y) = find(&screen(&mut a, 120, 40), "Scan demo");
    click(&mut a, x, y);
    a.handle(rx.try_recv().unwrap());
    press(&mut a, "\n");
    let s = screen(&mut a, 120, 40);
    // The first click chooses a folder and the second opens it.
    let (x, y) = find(&s, "▸ Code");
    click(&mut a, x, y);
    assert_eq!(a.sel, 2);
    click(&mut a, x, y);
    assert!(screen(&mut a, 120, 40).contains("▸ website"));
}
