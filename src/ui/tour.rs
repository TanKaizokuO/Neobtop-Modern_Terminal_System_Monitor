//! The first-start tour: six short steps on the real screen. Each waits for one real key,
//! keeps the part it is about bright and fades the rest.
use super::app::{App, Focus, Hit, ListMode, Popup, Recording};
use super::draw::{bold, fg, put, right, row};
use super::theme::mix;
use crate::util::shorten;
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Clear, Widget};

/// Lines of a list that the card can lie over.
pub const CARD: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Welcome,
    Blocks,
    List,
    Memory,
    /// Inside an app, and back at all apps.
    Inside,
    Above,
    Time,
    /// At an earlier moment.
    Past,
    Menu,
    /// The menu is open, and one line says that this was all.
    Over,
}

/// Where the parts of the main screen are.
#[derive(Default)]
pub struct Parts {
    pub blocks: Rect,
    pub list: Rect,
    pub time: Rect,
}

struct Card {
    title: &'static str,
    number: u8,
    body: [String; 2],
    /// What to do: the words around the key.
    act: (&'static str, String),
}

impl App {
    pub fn start_tour(&mut self) {
        self.popup = None;
        self.typing = false;
        self.mode = ListMode::Apps;
        self.go_live();
        self.go(Focus::Overview);
        self.tour = Some(Step::Welcome);
    }

    fn leave_tour(&mut self) {
        self.tour = None;
        self.go_live();
        self.go(Focus::Overview);
    }

    /// True while the tour decides what keys do.
    pub fn touring(&self) -> bool {
        self.tour.is_some_and(|s| s != Step::Over)
    }

    /// An app in the memory view that has parts to look at.
    fn opens(&self, line: usize) -> bool {
        self.who.above(line).is_empty() && self.who.piece(line).is_some_and(|p| !p.system && !p.kids.is_empty())
    }

    /// Follows what changed by itself, such as an app that ended.
    pub fn settle_tour(&mut self) {
        match self.tour {
            Some(Step::Memory) if !self.opens(self.sel) => {
                // Of the large apps, the one with the most to see inside.
                let parts = |i: &usize| self.who.piece(*i).map_or(0, |p| p.at.len());
                let apps = (0..self.who.lines.len()).filter(|i| self.opens(*i)).take(5);
                if let Some(i) = apps.max_by_key(|i| (parts(i), std::cmp::Reverse(*i))) {
                    self.select(i);
                }
            }
            Some(Step::Inside) if self.who.path.is_empty() => self.tour = Some(Step::Above),
            Some(Step::Past) if self.view.is_none() => self.tour = Some(Step::Menu),
            Some(Step::Over) if !matches!(self.popup, Some(Popup::Search { .. })) => self.tour = None,
            _ => {}
        }
    }

    /// The key a step waits for, and its name.
    fn asked(&self, step: Step) -> (KeyCode, String) {
        let (code, name) = match step {
            Step::Memory if !self.opens(self.sel) => (KeyCode::Esc, "Esc"),
            Step::Welcome | Step::Memory => (KeyCode::Enter, "Enter"),
            Step::Blocks => {
                // The second block, or the first when the second is the big one already.
                let n = if self.order().get(1) == Some(&self.lead()) { '1' } else { '2' };
                return (KeyCode::Char(n), n.into());
            }
            Step::List => (KeyCode::Char('m'), "m"),
            Step::Time => (KeyCode::Left, "←"),
            Step::Past => (KeyCode::Char('L'), "L"),
            Step::Inside | Step::Above | Step::Menu | Step::Over => (KeyCode::Esc, "Esc"),
        };
        (code, name.into())
    }

    pub fn tour_key(&mut self, code: KeyCode) {
        self.settle_tour();
        let Some(step) = self.tour else { return };
        match code {
            KeyCode::Char('q') => self.leave_tour(),
            KeyCode::Esc if step == Step::Welcome => self.leave_tour(),
            // Moving on through time is what this step is for.
            KeyCode::Left | KeyCode::Right | KeyCode::Char('[' | ']') if step == Step::Past => self.travel(|a| a.on_key(code.into())),
            KeyCode::Char('l') if step == Step::Past => self.tour_next(),
            _ if code == self.asked(step).0 => self.tour_next(),
            _ => {}
        }
    }

    /// Does what the key of this step really does, and goes to the next step.
    fn tour_next(&mut self) {
        self.settle_tour();
        let Some(step) = self.tour else { return };
        let (key, _) = self.asked(step);
        if step == Step::Time {
            return self.travel(|a| a.on_key(key.into()));
        }
        self.tour = None;
        if step != Step::Welcome {
            self.on_key(key.into());
        }
        let main = self.focus == Focus::Overview;
        self.tour = Some(match step {
            Step::Welcome => Step::Blocks,
            Step::Blocks => Step::List,
            Step::List => Step::Memory,
            Step::Memory | Step::Inside | Step::Above if main => Step::Time,
            Step::Memory => Step::Inside,
            Step::Inside | Step::Above => Step::Above,
            Step::Time | Step::Past => Step::Menu,
            Step::Menu | Step::Over => Step::Over,
        });
    }

    fn travel(&mut self, go: impl Fn(&mut App)) {
        self.tour = None;
        go(self);
        // There can be a pause in the recordings just before neobtop was opened.
        if self.view.is_some() && self.shown.is_blank() {
            self.msg = None;
            if let Some(t) = self.ring.front().map(|s| s.ts) {
                self.seek(t);
            }
        }
        self.tour = Some(if self.view.is_some() { Step::Past } else { Step::Menu });
    }

    /// Clicking what a step is about does the same as its key.
    pub fn tour_mouse(&mut self, m: MouseEvent) {
        self.settle_tour();
        if m.kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let at = (m.column, m.row).into();
        let hit = self.hits.iter().rev().find(|(r, _)| r.contains(at)).map(|h| h.1);
        let lit = self.hits.iter().any(|(r, h)| *h == Hit::Tour(true) && r.contains(at));
        match (self.tour, hit) {
            (_, Some(Hit::Tour(false))) => self.leave_tour(),
            (Some(Step::Time | Step::Past), Some(Hit::Timeline { .. })) => self.travel(|a| a.on_mouse(m)),
            _ if !lit => {}
            (Some(Step::Blocks), Some(Hit::Block(l))) if l != self.lead() => {
                self.set_lead(l);
                self.tour = Some(Step::List);
            }
            (Some(Step::Memory), Some(Hit::Row(i))) if self.opens(i) => {
                self.select(i);
                self.tour_next();
            }
            _ => self.tour_next(),
        }
    }

    fn card(&self, step: Step) -> Card {
        let two = |a: &str, b: &str| [a.to_string(), b.to_string()];
        let key = self.asked(step).1;
        match step {
            Step::Welcome => Card { title: "Welcome to neobtop", number: 0, body: two("This is your computer right now. Learn the main keys in six", "short steps. Nothing on your computer is changed."), act: ("", "start".into()) },
            Step::Blocks => Card { title: "The blocks", number: 1, body: two("Each block fills up as that part gets busier. Memory and", "disks turn red when they are nearly full."), act: ("Press", format!("to make block {key} the big one")) },
            Step::List => Card { title: "The list", number: 2, body: two("One line for each app, with all its processes added together.", "▸ marks an app you can open."), act: ("Press", "to see who holds the memory".into()) },
            Step::Memory => {
                let more = if self.live.gpus.is_empty() { "c shows the same for the processor." } else { "c and g show the same for the processor and the GPU." };
                let name = self.who.piece(self.sel).filter(|_| self.opens(self.sel)).map(|p| shorten(&p.name, 18));
                Card { title: "Who holds the memory", number: 3, body: two("The larger the block, the more memory it holds.", more), act: ("Press", name.map_or("to go back to the main screen".into(), |n| format!("to look inside {n}"))) }
            }
            Step::Inside => {
                let name = self.who.path.first().and_then(|k| self.who.tree.iter().find(|p| p.key == *k)).map_or("the app".into(), |p| shorten(&p.name, 30));
                Card { title: "The way back", number: 4, body: two(&format!("These are the parts of {name}."), "Esc always goes one step back."), act: ("Press", "twice, to the main screen".into()) }
            }
            Step::Above => Card { title: "The way back", number: 4, body: two("You are one step back, at all apps.", "Esc always goes one step back."), act: ("And", "once more".into()) },
            Step::Time => {
                let saved = self.demo || matches!(self.recording, Recording::Here | Recording::Elsewhere);
                let days = match self.cfg.history.days {
                    1 => "a day".into(),
                    n => format!("{n} days"),
                };
                let first = if saved { format!("neobtop saves what it sees, for up to {days}. The whole") } else { "neobtop remembers the last minutes while it's open. The whole".into() };
                Card { title: "Looking back", number: 5, body: [first, "screen can show an earlier moment, with the apps of then.".into()], act: ("Press", "to go back".into()) }
            }
            Step::Past => {
                let ago = past(self.live.ts - self.view.unwrap_or(self.live.ts));
                Card { title: "Looking back", number: 5, body: two(&format!("This is how your computer looked {ago} ago."), "← goes further back, [ to the last busy moment."), act: ("Press", "to come back to now".into()) }
            }
            Step::Menu | Step::Over => Card { title: "Everything else", number: 6, body: two("The menu has every screen, the settings and this tour.", "Esc is the only key you need to remember."), act: ("Press", "to open it".into()) },
        }
    }
}

fn past(ms: i64) -> String {
    let s = ms / 1000;
    let (n, unit) = match s {
        ..1 => return "a moment".into(),
        1..60 => (s, "second"),
        60..3600 => (s / 60, "minute"),
        3600..86_400 => (s / 3600, "hour"),
        _ => (s / 86_400, "day"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn wide(s: &str) -> usize {
    Span::raw(s).width()
}

/// The text as it is, or broken into shorter lines when there is less room.
fn fit(body: &[String], w: usize) -> Vec<String> {
    if body.iter().all(|l| wide(l) <= w) {
        return body.to_vec();
    }
    let mut out = vec![String::new()];
    for word in body.join(" ").split(' ') {
        let last = out.last_mut().expect("never empty");
        if !last.is_empty() && wide(last) + 1 + wide(word) > w {
            out.push(word.into());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    out
}

/// Where the footer names the key for the menu.
fn menu_key(buf: &Buffer, foot: Rect) -> Option<Rect> {
    let cells: Vec<&str> = (foot.x..foot.right()).map(|x| buf[(x, foot.y)].symbol()).collect();
    let i = cells.windows(8).position(|w| w.concat() == "Esc menu")?;
    Some(Rect { x: (foot.x + i as u16).saturating_sub(1), width: 10, ..foot }.intersection(foot))
}

pub fn draw(buf: &mut Buffer, area: Rect, app: &mut App, parts: &Parts) {
    let Some(step) = app.tour else { return };
    let t = app.theme;
    let plain = t.ground == Color::Reset;
    let foot = row(area, area.bottom() - 1);
    if step == Step::Over {
        let edge = if area.width >= 140 { 4 } else { 2 };
        let text = if area.width >= 66 { "That was the tour. It stays in this menu if you want it again." } else { "That was the tour. It stays in this menu." };
        Clear.render(foot, buf);
        buf.set_style(foot, Style::new().bg(t.ground));
        return put(buf, foot.x + edge, foot.y, foot.width.saturating_sub(edge), text, bold(t.mem));
    }

    let card = app.card(step);
    let key = format!(" {} ", app.asked(step).1);
    let w = 68.min(area.width - 2);
    let inner = w - 6;
    let body = fit(&card.body, inner as usize);
    let leave = if step == Step::Welcome { "q skip" } else { "q leave the tour" };
    let act_w = card.act.0.len() + 1 + wide(&key) + 1 + wide(&card.act.1);
    // In a narrow window the way out gets a line of its own.
    let split = act_w + 2 + leave.len() > inner as usize;
    let h = (body.len() as u16 + 5 + split as u16).min(area.height - 1);

    let lowest = foot.y - h;
    // Over what the step is about when there is room, otherwise as low as possible.
    let over = |r: Rect| match r.y.checked_sub(h + 1) {
        Some(y) if y >= area.y => (y, true),
        _ => (lowest, false),
    };
    let time = if parts.time.height > 0 { parts.time } else { foot };
    let (lit, (y, up)) = match step {
        Step::Welcome => (Rect::default(), (area.y + (area.height - h) / 2, false)),
        Step::Blocks => (parts.blocks, (parts.list.y.min(lowest), false)),
        Step::List => (parts.list, over(parts.list)),
        Step::Memory | Step::Inside | Step::Above => {
            let y = time.y.saturating_sub(h).max(area.y);
            (Rect { height: y - area.y, ..area }, (y, false))
        }
        Step::Time => (time, over(time)),
        Step::Past => (area, over(time)),
        Step::Menu | Step::Over => (menu_key(buf, foot).unwrap_or(foot), over(foot)),
    };
    let x = match step {
        Step::Welcome => (area.width - w) / 2,
        Step::Menu => lit.x.saturating_sub(29).clamp(1, area.width - w - 1),
        Step::Blocks | Step::List if area.width >= 140 => 5,
        _ if area.width >= 140 => 3,
        _ => (area.width - w) / 2,
    };

    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if lit.contains((x, y).into()) {
                continue;
            }
            let c = &mut buf[(x, y)];
            if plain {
                // The terminal's own colours can't be mixed, so the rest turns grey.
                let filled = !matches!(c.bg, Color::Reset | Color::Black);
                let drawn = matches!(c.symbol().chars().next(), Some('▀'..='▟'));
                if filled {
                    c.bg = Color::DarkGray;
                }
                if c.fg != Color::Black {
                    c.fg = if filled && !drawn { Color::Black } else { Color::DarkGray };
                }
            } else {
                (c.fg, c.bg) = (mix(c.fg, t.ground, 0.62), mix(c.bg, t.ground, 0.62));
            }
        }
    }

    let r = Rect { x: area.x + x, y, width: w, height: h };
    Clear.render(r, buf);
    buf.set_style(r, Style::new().bg(t.panel).fg(t.text));
    let line = "▀".repeat(w as usize);
    let blue = mix(t.mem, t.panel, 0.25);
    if plain {
        Block::bordered().border_type(BorderType::Rounded).border_style(fg(t.dim)).render(r, buf);
    } else if up {
        // The blue edge is on the side of what the card is about.
        put(buf, r.x, r.bottom() - 1, w, &line, fg(t.panel).bg(blue));
    } else {
        put(buf, r.x, r.y, w, &line, fg(blue));
    }
    let (x, mut y) = (r.x + 3, r.y + 1);
    put(buf, x, y, inner, card.title, bold(t.text));
    if card.number > 0 {
        right(buf, x, y, inner, &format!("{} of 6", card.number), fg(t.dim));
    }
    for l in &body {
        y += 1;
        put(buf, x, y, inner, l, fg(t.dim));
    }
    y += 2;
    let mut at = x;
    let mut word = |buf: &mut Buffer, s: &str, st: Style| {
        put(buf, at, y, r.right().saturating_sub(at + 1), s, st);
        at += wide(s) as u16;
    };
    if !card.act.0.is_empty() {
        word(buf, card.act.0, fg(t.text));
        word(buf, " ", fg(t.text));
    }
    let chip = if plain { bold(Color::White).bg(t.select) } else { bold(t.text).bg(mix(t.mem, t.panel, if matches!(t.ground, Color::Rgb(r, ..) if r > 128) { 0.78 } else { 0.66 })) };
    word(buf, &key, chip);
    word(buf, " ", fg(t.text));
    word(buf, &card.act.1, fg(t.text));
    let out = row(Rect { x: r.right() - 3 - leave.len() as u16, width: leave.len() as u16, ..r }, y + split as u16);
    right(buf, out.x, out.y, out.width, leave, fg(t.dim));

    if step != Step::Past {
        app.hits.push((lit, Hit::Tour(true)));
        // What is in the lit part can still be told apart.
        app.hits.rotate_right(1);
    }
    app.hits.extend([(r, Hit::Tour(true)), (out, Hit::Tour(false))]);
}
