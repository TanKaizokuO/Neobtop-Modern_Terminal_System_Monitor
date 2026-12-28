//! The screen.
pub mod app;
mod demo;
mod draw;
mod files;
mod graph;
pub mod theme;
mod tour;
mod blocks;
mod who;
mod windows;

use crate::collect::Collector;
use crate::config::{self, Config};
use crate::history::{Reader, Writer};
use anyhow::Result;
use app::{App, Msg, Recording};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

pub fn run(mut cfg: Config, demo: bool, tour: bool) -> Result<()> {
    use std::io::IsTerminal;
    // Made-up containers could share a name with real ones, so never act on them.
    cfg.read_only |= demo;
    cfg.alerts.desktop &= !demo;
    if demo {
        cfg.alerts.webhook = None;
        // Trying things out in the demo changes nothing.
        cfg.file = None;
        cfg.locked = true;
    }
    anyhow::ensure!(std::io::stdout().is_terminal(), "the screen needs a terminal; for scripts, use `neotop json`");
    let (tx, rx) = channel();
    let dir = config::history_dir().filter(|_| cfg.history.enabled && !demo);
    let mut app = App::new(cfg.clone(), theme::pick(&cfg.theme), dir.as_deref().map(Reader::new), tx.clone());

    let (stop, stopped) = channel::<()>();
    let pace = app.refresh_ms.clone();
    app.preload(crate::util::now_ms());
    let collector = if demo {
        app.host = "demo".into();
        app.demo = true;
        demo::opened(crate::util::now_ms());
        for i in (1..=3600).rev() {
            app.take(demo::snapshot(crate::util::now_ms() - i * 1000));
        }
        demo_loop(tx.clone(), stopped, pace)
    } else {
        collect_loop(cfg, dir, tx.clone(), stopped, pace)?
    };

    let first = !demo && config::first_start();
    if tour || first {
        app.start_tour();
    } else {
        app.begin();
    }

    let mut term = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture).ok();
    std::thread::spawn(move || {
        while let Ok(e) = crossterm::event::read() {
            if tx.send(Msg::Input(e)).is_err() {
                return;
            }
        }
    });
    let result = (|| -> Result<()> {
        while !app.quit {
            term.draw(|f| draw::draw(f, &mut app))?;
            // Wait for something to happen, then take everything that is waiting.
            let first = match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            app.handle(first);
            while let Ok(m) = rx.try_recv() {
                app.handle(m);
            }
        }
        Ok(())
    })();
    execute!(std::io::stdout(), DisableMouseCapture).ok();
    ratatui::restore();
    // Let the collector save its last readings.
    drop(stop);
    collector.join().ok();
    result
}

fn collect_loop(cfg: Config, dir: Option<std::path::PathBuf>, tx: Sender<Msg>, stop: Receiver<()>, pace: Arc<AtomicU64>) -> Result<std::thread::JoinHandle<()>> {
    // Windows GPU counters must stay on the thread that opened them, so open them there.
    // Wait for that before switching screens, so a failure is readable.
    let (ready, opened) = channel();
    let thread = std::thread::spawn(move || {
        let mut c = match Collector::new() {
            Ok(c) => c,
            Err(e) => return drop(ready.send(Err(e))),
        };
        ready.send(Ok(())).ok();
        let mut writer: Option<Writer> = None;
        let mut tried: Option<Instant> = None;
        let mut state = Recording::Off;
        let mut wait = Duration::from_millis(300);
        while let Err(RecvTimeoutError::Timeout) = stop.recv_timeout(wait) {
            let started = Instant::now();
            let snap = c.sample();
            if let Some(d) = &dir {
                // The background recorder may already be writing; check again now and then.
                if writer.is_none() && tried.is_none_or(|t| t.elapsed() > Duration::from_secs(15)) {
                    tried = Some(Instant::now());
                    (writer, state) = match Writer::open(d, &cfg.history) {
                        Ok(Some(w)) => (Some(w), Recording::Here),
                        Ok(None) => (None, Recording::Elsewhere),
                        Err(_) => (None, Recording::Failed),
                    };
                }
                if writer.as_mut().is_some_and(|w| w.add(&snap).is_err()) {
                    (writer, state) = (None, Recording::Failed);
                }
            }
            if tx.send(Msg::Snapshot(Box::new(snap), state)).is_err() {
                return;
            }
            wait = Duration::from_millis(pace.load(Ordering::Relaxed)).saturating_sub(started.elapsed()).max(Duration::from_millis(20));
        }
    });
    opened.recv()??;
    Ok(thread)
}

fn demo_loop(tx: Sender<Msg>, stop: Receiver<()>, pace: Arc<AtomicU64>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while let Err(RecvTimeoutError::Timeout) = stop.recv_timeout(Duration::from_millis(pace.load(Ordering::Relaxed))) {
            if tx.send(Msg::Snapshot(Box::new(demo::snapshot(crate::util::now_ms())), Recording::Off)).is_err() {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests;
