//! Everything that changes something: ending processes, priorities, containers, services.
use crate::model::{Container, Proc, Service};
use anyhow::{Context, Result, bail};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcAction {
    /// Asks the process to close.
    End,
    /// Stops it at once, without letting it save.
    Kill,
    Pause,
    Resume,
    Interrupt,
    Hangup,
    LowerPriority,
    RaisePriority,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitAction {
    Start,
    Stop,
    Restart,
}

impl ProcAction {
    pub const ALL: &'static [(ProcAction, &'static str)] = if cfg!(unix) {
        &[
            (ProcAction::End, "End (ask it to close)"),
            (ProcAction::Kill, "Force quit (unsaved work is lost)"),
            (ProcAction::Interrupt, "Interrupt (like Ctrl+C)"),
            (ProcAction::Hangup, "Hang up (many services reload)"),
            (ProcAction::Pause, "Pause"),
            (ProcAction::Resume, "Resume"),
            (ProcAction::LowerPriority, "Lower priority"),
            (ProcAction::RaisePriority, "Raise priority (needs admin rights)"),
        ]
    } else {
        &[
            (ProcAction::Kill, "Force quit (unsaved work is lost)"),
            (ProcAction::LowerPriority, "Lower priority"),
            (ProcAction::RaisePriority, "Raise priority"),
        ]
    };

    pub fn done(self) -> &'static str {
        match self {
            ProcAction::End => "Asked to close",
            ProcAction::Kill => "Force quit",
            ProcAction::Pause => "Paused",
            ProcAction::Resume => "Resumed",
            ProcAction::Interrupt => "Interrupted",
            ProcAction::Hangup => "Sent hang up to",
            ProcAction::LowerPriority => "Lowered priority of",
            ProcAction::RaisePriority => "Raised priority of",
        }
    }
}

impl UnitAction {
    pub const ALL: &'static [(UnitAction, &'static str)] = &[(UnitAction::Start, "Start"), (UnitAction::Stop, "Stop"), (UnitAction::Restart, "Restart")];

    fn verb(self) -> &'static str {
        match self {
            UnitAction::Start => "start",
            UnitAction::Stop => "stop",
            UnitAction::Restart => "restart",
        }
    }
}

/// Acts on one process, after making sure it is still the one the user saw.
pub fn process(p: &Proc, a: ProcAction) -> Result<()> {
    if p.pid <= 1 {
        bail!("the system needs this process");
    }
    if p.pid == std::process::id() {
        bail!("that is neobtop itself; press q to quit");
    }
    // The system reuses process numbers, so a number alone could name a newcomer.
    let mut sys = sysinfo::System::new()?;
    let pid = sysinfo::Pid::from_u32(p.pid);
    sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::Some(&[pid]), true, sysinfo::ProcessRefreshKind::nothing().without_tasks());
    match sys.process(pid) {
        Some(now) if now.start_time() == p.start => {}
        _ => bail!("{} (pid {}) has already ended", p.name, p.pid),
    }
    imp::process(p.pid, a).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => anyhow::anyhow!("{} (pid {}) needs admin rights; run neobtop with sudo to do this", p.name, p.pid),
        _ => anyhow::anyhow!("{} (pid {}): {e}", p.name, p.pid),
    })
}

#[cfg(unix)]
mod imp {
    use super::ProcAction;
    use std::io::Error;

    pub fn process(pid: u32, a: ProcAction) -> std::io::Result<()> {
        let sig = match a {
            ProcAction::End => libc::SIGTERM,
            ProcAction::Kill => libc::SIGKILL,
            ProcAction::Pause => libc::SIGSTOP,
            ProcAction::Resume => libc::SIGCONT,
            ProcAction::Interrupt => libc::SIGINT,
            ProcAction::Hangup => libc::SIGHUP,
            ProcAction::LowerPriority => return nice(pid, 5),
            ProcAction::RaisePriority => return nice(pid, -5),
        };
        if unsafe { libc::kill(pid as libc::pid_t, sig) } == 0 { Ok(()) } else { Err(Error::last_os_error()) }
    }

    fn nice(pid: u32, by: i32) -> std::io::Result<()> {
        unsafe {
            let now = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
            if libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, (now + by).clamp(-20, 19)) == 0 { Ok(()) } else { Err(Error::last_os_error()) }
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::ProcAction;
    use std::io::{Error, ErrorKind};
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::*;

    pub fn process(pid: u32, a: ProcAction) -> std::io::Result<()> {
        let access = if a == ProcAction::Kill { PROCESS_TERMINATE } else { PROCESS_SET_INFORMATION };
        unsafe {
            let h = OpenProcess(access, 0, pid);
            if h.is_null() {
                return Err(Error::last_os_error());
            }
            let ok = match a {
                ProcAction::Kill => TerminateProcess(h, 1),
                ProcAction::LowerPriority => SetPriorityClass(h, BELOW_NORMAL_PRIORITY_CLASS),
                ProcAction::RaisePriority => SetPriorityClass(h, ABOVE_NORMAL_PRIORITY_CLASS),
                _ => {
                    CloseHandle(h);
                    return Err(Error::new(ErrorKind::Unsupported, "Windows has no equivalent"));
                }
            };
            let result = if ok != 0 { Ok(()) } else { Err(Error::last_os_error()) };
            CloseHandle(h);
            result
        }
    }
}

fn run(cmd: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).output().with_context(|| format!("could not run {cmd}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    bail!("{}", err.lines().find(|l| !l.trim().is_empty()).unwrap_or("it failed without saying why").trim())
}

pub fn container(c: &Container, a: UnitAction) -> Result<()> {
    run(c.engine.command(), &[a.verb(), &c.id])
}

pub fn service(s: &Service, a: UnitAction) -> Result<()> {
    if cfg!(target_os = "linux") {
        // Without this, systemd would draw a password prompt over the screen.
        let mut args = vec!["--no-ask-password", a.verb(), "--", &*s.name];
        if s.user {
            args.insert(0, "--user");
        }
        run("systemctl", &args)
    } else if cfg!(target_os = "macos") {
        let target = format!("gui/{}/{}", uid(), s.name);
        match a {
            UnitAction::Start => run("launchctl", &["kickstart", &target]),
            UnitAction::Restart => run("launchctl", &["kickstart", "-k", &target]),
            UnitAction::Stop => run("launchctl", &["kill", "SIGTERM", &target]),
        }
    } else {
        // `net` waits for the result, which `sc` does not.
        match a {
            UnitAction::Restart => {
                run("net", &["stop", &s.name, "/y"])?;
                run("net", &["start", &s.name])
            }
            _ => run("net", &[a.verb(), &s.name]),
        }
    }
}

pub fn uid() -> u32 {
    #[cfg(unix)]
    return unsafe { libc::getuid() };
    #[cfg(not(unix))]
    0
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    fn child() -> (std::process::Child, Proc) {
        let c = Command::new("sleep").arg("60").spawn().unwrap();
        let mut sys = sysinfo::System::new().unwrap();
        let pid = sysinfo::Pid::from_u32(c.id());
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        let p = Proc { pid: c.id(), start: sys.process(pid).unwrap().start_time(), name: "sleep".into(), ..Default::default() };
        (c, p)
    }

    #[test]
    fn ends_the_right_process() {
        let (mut c, p) = child();
        // Same number, different start time: a stranger, so leave it alone.
        let stranger = Proc { start: p.start - 100, ..p.clone() };
        assert!(process(&stranger, ProcAction::Kill).unwrap_err().to_string().contains("already ended"));
        assert!(c.try_wait().unwrap().is_none());
        process(&p, ProcAction::End).unwrap();
        assert_eq!(c.wait().unwrap().signal(), Some(libc::SIGTERM));
    }

    #[test]
    fn protects_the_system_and_itself() {
        for pid in [0, 1, std::process::id()] {
            assert!(process(&Proc { pid, ..Default::default() }, ProcAction::Kill).is_err());
        }
    }
}
