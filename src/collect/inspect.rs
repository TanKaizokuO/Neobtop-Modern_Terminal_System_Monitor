//! Details about one program that are only read when someone asks for them.
use std::net::IpAddr;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    Machine,
    Network,
    /// Only its container knows whether the port can be reached from outside.
    Container,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub folder: Option<String>,
    /// Ports it waits for connections on. `None` when this user may not see them.
    pub ports: Option<Vec<(u16, Reach)>>,
}

pub fn facts(pids: &[u32]) -> Facts {
    let mut ports = imp::ports(pids);
    if let Some(v) = &mut ports {
        // A port open on several addresses is as open as the widest of them.
        v.sort_by_key(|(n, r)| (*n, std::cmp::Reverse(*r)));
        v.dedup_by_key(|p| p.0);
    }
    Facts { folder: pids.first().and_then(|p| folder(*p)), ports }
}

fn folder(pid: u32) -> Option<String> {
    let pid = Pid::from_u32(pid);
    let mut s = System::new().ok()?;
    s.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), false, ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always));
    let dir = s.process(pid)?.cwd()?;
    Some(match dirs::home_dir().and_then(|h| dir.strip_prefix(h).ok().map(|d| d.display().to_string())) {
        Some(d) if d.is_empty() => "~".into(),
        Some(d) => format!("~{}{d}", std::path::MAIN_SEPARATOR),
        None => dir.display().to_string(),
    })
}

fn reach(ip: &str) -> Reach {
    let ip = ip.trim_matches(['[', ']']).split('%').next().unwrap_or_default();
    match ip.parse::<IpAddr>().map(|i| i.to_canonical()) {
        Ok(i) if i.is_loopback() => Reach::Machine,
        _ => Reach::Network,
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use std::net::Ipv6Addr;

    pub fn ports(pids: &[u32]) -> Option<Vec<(u16, Reach)>> {
        let mut readable = false;
        let mut sockets = HashSet::new();
        for pid in pids {
            let Ok(dir) = fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
            readable = true;
            sockets.extend(dir.flatten().filter_map(|f| {
                let to = fs::read_link(f.path()).ok()?;
                to.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse::<u64>().ok()
            }));
        }
        let pid = pids.first().filter(|_| readable)?;
        let space = |p: &str| fs::read_link(format!("/proc/{p}/ns/net")).ok();
        let inside = matches!((space(&pid.to_string()), space("self")), (Some(a), Some(b)) if a != b);
        let mut v = Vec::new();
        for f in ["tcp", "tcp6"] {
            let text = fs::read_to_string(format!("/proc/{pid}/net/{f}")).unwrap_or_default();
            v.extend(listening(&text).into_iter().filter(|l| sockets.contains(&l.2)).map(|(n, r, _)| (n, if inside { Reach::Container } else { r })));
        }
        Some(v)
    }

    /// Port, who can reach it, and the number of its socket.
    pub fn listening(text: &str) -> Vec<(u16, Reach, u64)> {
        let row = |l: &str| {
            let c: Vec<&str> = l.split_whitespace().collect();
            let (ip, port) = c.get(1)?.split_once(':')?;
            if *c.get(3)? != "0A" {
                return None;
            }
            // Each group of eight digits is a number in the machine's own byte order.
            let bytes: Vec<u8> = (0..ip.len() / 8).filter_map(|i| u32::from_str_radix(ip.get(i * 8..i * 8 + 8)?, 16).ok()).flat_map(u32::to_ne_bytes).collect();
            let ip: IpAddr = match bytes.len() {
                4 => <[u8; 4]>::try_from(bytes).ok()?.into(),
                _ => Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?).into(),
            };
            Some((u16::from_str_radix(port, 16).ok()?, reach(&ip.to_string()), c.get(9)?.parse().ok()?))
        };
        text.lines().skip(1).filter_map(row).collect()
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    use std::process::{Command, Stdio};

    pub fn ports(pids: &[u32]) -> Option<Vec<(u16, Reach)>> {
        let list = pids.iter().map(u32::to_string).collect::<Vec<_>>();
        let run = |cmd: &str, args: &[&str]| Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        if cfg!(windows) {
            run("netstat", &["-ano"]).map(|t| from_netstat(&t, pids))
        } else {
            run("lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-a", "-p", &list.join(","), "-Fn"]).map(|t| from_lsof(&t))
        }
    }
}

#[cfg(any(test, not(target_os = "linux")))]
fn address(s: &str) -> Option<(u16, Reach)> {
    let (ip, port) = s.rsplit_once(':')?;
    Some((port.parse().ok()?, reach(ip)))
}

#[cfg(any(test, not(target_os = "linux")))]
fn from_lsof(text: &str) -> Vec<(u16, Reach)> {
    text.lines().filter_map(|l| address(l.strip_prefix('n')?)).collect()
}

/// The word for "listening" depends on the language, so go by the missing other end.
#[cfg(any(test, not(target_os = "linux")))]
fn from_netstat(text: &str, pids: &[u32]) -> Vec<(u16, Reach)> {
    let row = |l: &str| {
        let c: Vec<&str> = l.split_whitespace().collect();
        let ours = c.len() == 5 && c[0] == "TCP" && c[2].ends_with(":0") && pids.contains(&c[4].parse().ok()?);
        ours.then(|| address(c[1])).flatten()
    };
    text.lines().filter_map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_listening_ports() {
        assert_eq!(from_lsof("p12\nf5\nn*:8000\nf6\nn127.0.0.1:3000\nn[::1]:3001\n"), [(8000, Reach::Network), (3000, Reach::Machine), (3001, Reach::Machine)]);
        let t = "  TCP    0.0.0.0:135     0.0.0.0:0     ABHÖREN      7\r\n  TCP    [::1]:80   [::]:0   ABHÖREN   7\r\n  TCP    10.0.0.2:55   1.1.1.1:443   HERGESTELLT  7\r\n  TCP  0.0.0.0:1  0.0.0.0:0  ABHÖREN  8\r\n";
        assert_eq!(from_netstat(t, &[7]), [(135, Reach::Network), (80, Reach::Machine)]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_its_own_port() {
        let (local, open) = (std::net::TcpListener::bind("127.0.0.1:0").unwrap(), std::net::TcpListener::bind("0.0.0.0:0").unwrap());
        let f = facts(&[std::process::id()]);
        let ports = f.ports.unwrap();
        assert!(ports.contains(&(local.local_addr().unwrap().port(), Reach::Machine)), "{ports:?}");
        assert!(ports.contains(&(open.local_addr().unwrap().port(), Reach::Network)), "{ports:?}");
        assert!(f.folder.is_some());
        assert_eq!(facts(&[u32::MAX - 1]), Facts::default());
    }
}
