//! Services: systemd on Linux, launchd on macOS, Windows services on Windows.
use crate::model::Service;
use std::process::{Command, Stdio};

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    (!out.stdout.is_empty()).then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn list() -> Vec<Service> {
    let mut v = if cfg!(target_os = "linux") {
        let args = ["list-units", "--type=service", "--all", "--output=json", "--no-pager"];
        let mut v = run("systemctl", &args).map(|s| parse_systemd(&s, false)).unwrap_or_default();
        v.extend(run("systemctl", &[&["--user"], &args[..]].concat()).map(|s| parse_systemd(&s, true)).unwrap_or_default());
        v
    } else if cfg!(target_os = "macos") {
        run("launchctl", &["list"]).map(|s| parse_launchd(&s)).unwrap_or_default()
    } else if cfg!(windows) {
        let script = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Service | Select-Object Name,DisplayName,@{n='State';e={$_.Status.ToString()}} | ConvertTo-Json -Compress";
        run("powershell", &["-NoProfile", "-NonInteractive", "-Command", script]).map(|s| parse_windows(&s)).unwrap_or_default()
    } else {
        Vec::new()
    };
    v.sort_by(|a, b| (!a.failed, !a.running, &a.name).cmp(&(!b.failed, !b.running, &b.name)));
    v
}

pub fn parse_systemd(json: &str, user: bool) -> Vec<Service> {
    let Ok(serde_json::Value::Array(units)) = serde_json::from_str(json) else { return Vec::new() };
    units
        .iter()
        .filter(|u| u["load"] != "not-found")
        .map(|u| {
            let s = |k: &str| u[k].as_str().unwrap_or("");
            Service {
                name: s("unit").into(),
                description: s("description").into(),
                state: s("sub").into(),
                running: s("sub") == "running",
                failed: s("active") == "failed",
                user,
                ..Default::default()
            }
        })
        .collect()
}

/// `launchctl list` prints PID, last exit status and label, separated by tabs.
pub fn parse_launchd(out: &str) -> Vec<Service> {
    out.lines()
        .skip(1)
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (pid, status, label) = (f.next()?, f.next()?, f.next()?);
            let running = pid != "-";
            // A negative status means launchd stopped it with a signal, which is routine.
            let failed = !running && status.parse::<i32>().is_ok_and(|s| s > 0);
            let state = if running { "running" } else if failed { "failed" } else { "stopped" };
            Some(Service { name: label.into(), state: state.into(), running, failed, user: true, ..Default::default() })
        })
        .collect()
}

pub fn parse_windows(json: &str) -> Vec<Service> {
    let Ok(serde_json::Value::Array(all)) = serde_json::from_str(json.trim_start_matches('\u{feff}')) else { return Vec::new() };
    all.iter()
        .map(|s| {
            let state = s["State"].as_str().unwrap_or("");
            Service {
                name: s["Name"].as_str().unwrap_or("").into(),
                description: s["DisplayName"].as_str().unwrap_or("").into(),
                state: state.to_lowercase().into(),
                running: state == "Running",
                ..Default::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_each_system() {
        let s = parse_systemd(r#"[{"unit":"a.service","load":"loaded","active":"failed","sub":"failed","description":"A"},{"unit":"b.service","load":"not-found","active":"inactive","sub":"dead","description":""}]"#, false);
        assert_eq!((s.len(), s[0].failed, s[0].running), (1, true, false));
        let l = parse_launchd("PID\tStatus\tLabel\n312\t0\tcom.apple.a\n-\t78\tcom.x.b\n-\t-9\tcom.x.c\n");
        assert_eq!(l.iter().map(|s| (s.running, s.failed)).collect::<Vec<_>>(), [(true, false), (false, true), (false, false)]);
        let w = parse_windows(r#"[{"Name":"Spooler","DisplayName":"Print Spooler","State":"Running"}]"#);
        assert!(w[0].running && &*w[0].description == "Print Spooler");
    }
}
