//! The optional background recorder: history, alerts and Prometheus with no screen.
use crate::{alerts, collect::Collector, config::Config, export, history};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
fn stop_on_signal() {
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe { libc::signal(s, stop as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
}
#[cfg(not(unix))]
fn stop_on_signal() {}

pub fn run(cfg: &Config) -> Result<()> {
    stop_on_signal();
    let dir = crate::config::history_dir().context("no home folder to store history in")?;
    let mut collector = Collector::new()?;
    let latest = Arc::new(Mutex::new(None));
    if cfg.prometheus.enabled {
        let addr = export::serve(&cfg.prometheus.listen, latest.clone())?;
        println!("serving http://{addr}/metrics");
    }
    let mut engine = alerts::Engine::new(&cfg.alerts.rules);
    let notifier = alerts::Notifier::new(&cfg.alerts);
    let mut writer = None;
    println!("recording to {}", dir.display());
    while !STOP.load(Ordering::Relaxed) {
        let started = Instant::now();
        let snap = Arc::new(collector.sample());
        if cfg.history.enabled {
            // A neobtop window may hold the pen; take over once it closes.
            if writer.is_none() {
                writer = history::Writer::open(&dir, &cfg.history)?;
            }
            if let Some(w) = &mut writer {
                w.add(&snap)?;
            }
        }
        for e in engine.check(&snap) {
            println!("{}: {}", e.rule, e.text);
            notifier.send(e);
        }
        *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
        // Half the display's pace, to stay light. Short steps keep shutdown quick.
        let every = Duration::from_millis(cfg.refresh_ms.max(2000));
        while started.elapsed() < every && !STOP.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

const LABEL: &str = "io.github.neobtop.recorder";

fn unit_path() -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        Ok(dirs::home_dir().context("no home folder")?.join("Library/LaunchAgents").join(format!("{LABEL}.plist")))
    } else {
        Ok(dirs::config_dir().context("no settings folder")?.join("systemd/user/neobtop-recorder.service"))
    }
}

/// systemd treats `%`, `"` and `\` specially inside a quoted path.
pub fn systemd_unit(exe: &str) -> String {
    let exe = exe.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    format!(
        "[Unit]\nDescription=neobtop background recorder\n\n[Service]\nExecStart=\"{exe}\" recorder run\nRestart=on-failure\nRestartSec=10\nNice=10\n\n[Install]\nWantedBy=default.target\n"
    )
}

pub fn launchd_plist(exe: &str) -> String {
    let exe = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{exe}</string><string>recorder</string><string>run</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Background</string>
</dict></plist>
"#
    )
}

fn call(cmd: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(cmd).args(args).output().with_context(|| format!("could not run {cmd}"))?;
    if !out.status.success() {
        bail!("{cmd} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub fn enable() -> Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.to_str().context("neobtop's own path has unusual characters")?;
    if cfg!(windows) {
        let task = format!("\"{exe}\" recorder run");
        call("schtasks", &["/Create", "/F", "/SC", "ONLOGON", "/RL", "LIMITED", "/TN", "neobtop recorder", "/TR", &task])?;
        call("schtasks", &["/Run", "/TN", "neobtop recorder"])?;
        println!("The recorder is running, and will start each time you log in.");
        return Ok(());
    }
    let p = unit_path()?;
    std::fs::create_dir_all(p.parent().expect("has a folder"))?;
    if cfg!(target_os = "macos") {
        std::fs::write(&p, launchd_plist(exe))?;
        let domain = format!("gui/{}", crate::actions::uid());
        call("launchctl", &["bootout", &format!("{domain}/{LABEL}")]).ok();
        call("launchctl", &["bootstrap", &domain, p.to_str().context("unusual path")?])?;
    } else {
        std::fs::write(&p, systemd_unit(exe))?;
        call("systemctl", &["--user", "daemon-reload"])?;
        call("systemctl", &["--user", "enable", "neobtop-recorder.service"])?;
        call("systemctl", &["--user", "restart", "neobtop-recorder.service"])?;
    }
    println!("The recorder is running, and will start each time you log in.\nSet up by {}\nTurn it off with: neobtop recorder disable", p.display());
    Ok(())
}

pub fn disable() -> Result<()> {
    if cfg!(windows) {
        call("schtasks", &["/End", "/TN", "neobtop recorder"]).ok();
        call("schtasks", &["/Delete", "/F", "/TN", "neobtop recorder"])?;
    } else {
        let p = unit_path()?;
        if !p.exists() {
            println!("The recorder is already off.");
            return Ok(());
        }
        if cfg!(target_os = "macos") {
            call("launchctl", &["bootout", &format!("gui/{}/{LABEL}", crate::actions::uid())]).ok();
        } else {
            call("systemctl", &["--user", "disable", "--now", "neobtop-recorder.service"])?;
        }
        std::fs::remove_file(&p)?;
    }
    println!("The recorder is off. Saved history was kept; `neobtop history clear` removes it.");
    Ok(())
}

pub fn is_enabled() -> bool {
    if cfg!(windows) {
        return call("schtasks", &["/Query", "/TN", "neobtop recorder"]).is_ok();
    }
    unit_path().is_ok_and(|p| p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_paths_are_escaped() {
        assert!(systemd_unit("/a b/50%/n").contains("ExecStart=\"/a b/50%%/n\" recorder run"));
        assert!(launchd_plist("/a&b/n").contains("<string>/a&amp;b/n</string>"));
    }
}
