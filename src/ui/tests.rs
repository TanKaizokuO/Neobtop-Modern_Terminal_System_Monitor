use super::app::*;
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
    for keys in ["", "c", "m", "g", "n", "d", "o", "s", "a", "\x1b", "v", "v", "?", "?", "\n", "[", "x", "L"] {
        press(&mut a, keys);
        for (w, h) in [(20, 5), (50, 12), (51, 13), (64, 16), (80, 24), (99, 25), (120, 40), (250, 80)] {
            screen(&mut a, w, h);
        }
    }
    // Before the first reading there is nothing to show, which must not break anything.
    let (tx, _rx2) = channel();
    let mut empty = App::new(Config::default(), theme::pick("terminal"), None, tx);
    for keys in ["", "c", "m", "g", "n", "d", "o", "s", "a", "<", "[", "x", "\n", "~", "i"] {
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
    assert!(s.contains("GeForce RTX 4090") && s.contains("vllm") && !s.contains("postgres"), "{s}");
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
