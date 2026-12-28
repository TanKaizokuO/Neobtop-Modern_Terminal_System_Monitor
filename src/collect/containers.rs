//! Docker and Podman, through their own command line tools. That keeps remote
//! contexts, rootless setups and Docker Desktop working without extra settings.
use crate::model::{Container, Engine};
use serde_json::Value;
use std::collections::HashMap;
use std::process::{Command, Stdio};

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn list() -> Vec<Container> {
    let mut all = Vec::new();
    for engine in [Engine::Docker, Engine::Podman] {
        let Some(ps) = run(engine.command(), &["ps", "-a", "--no-trunc", "--format", "{{json .}}"]) else { continue };
        let mut found = parse_ps(engine, &ps);
        // `docker` is sometimes Podman in disguise; don't list everything twice.
        found.retain(|c| !all.iter().any(|a: &Container| a.id == c.id));
        // On Linux, use comes from the processes themselves, which is faster and matches the process list.
        if !cfg!(target_os = "linux") && found.iter().any(|c| c.running)
            && let Some(s) = run(engine.command(), &["stats", "--no-stream", "--no-trunc", "--format", "{{json .}}"]) {
                let stats = parse_stats(&s);
                for c in &mut found {
                    if let Some(&(cpu, mem)) = stats.get(&*c.id) {
                        (c.cpu, c.mem) = (cpu, mem);
                    }
                }
            }
        all.append(&mut found);
    }
    all.sort_by(|a, b| (!a.running, &a.project, &a.name).cmp(&(!b.running, &b.project, &b.name)));
    all
}

fn text<'a>(v: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter().find_map(|k| v[*k].as_str()).unwrap_or("")
}

pub fn parse_ps(engine: Engine, out: &str) -> Vec<Container> {
    out.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| {
            let project = match &v["Labels"] {
                Value::String(s) => s.split(',').find_map(|l| l.strip_prefix("com.docker.compose.project=")).map(String::from),
                l => l["com.docker.compose.project"].as_str().map(String::from),
            };
            let name = match &v["Names"] {
                Value::Array(a) => a.first().and_then(|n| n.as_str()).unwrap_or(""),
                n => n.as_str().unwrap_or(""),
            };
            Container {
                engine,
                id: text(&v, &["ID", "Id"]).into(),
                name: name.into(),
                image: short_image(text(&v, &["Image"])).into(),
                project: project.map(Into::into),
                status: text(&v, &["Status", "State"]).into(),
                running: text(&v, &["State"]) == "running",
                ..Default::default()
            }
        })
        .filter(|c| !c.id.is_empty())
        .collect()
}

/// An image without a name shows up as a 64-character fingerprint; keep the usual 12.
fn short_image(s: &str) -> &str {
    if s.starts_with("sha256:") { s.get(..19).unwrap_or(s) } else { s }
}

fn parse_stats(out: &str) -> HashMap<String, (f32, u64)> {
    out.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| {
            let cpu = text(&v, &["CPUPerc", "CPU"]).trim_end_matches('%').parse().unwrap_or(0.0);
            let mem = text(&v, &["MemUsage"]).split('/').next().map_or(0, parse_size);
            (text(&v, &["ID", "ContainerID"]).to_string(), (cpu, mem))
        })
        .collect()
}

/// Reads sizes such as `12.5MiB` or `1.2GB`.
fn parse_size(s: &str) -> u64 {
    let s = s.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let mult = match s[split..].to_lowercase().as_str() {
        "kib" => 1024.0,
        "mib" => 1048576.0,
        "gib" => 1073741824.0,
        "tib" => 1099511627776.0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        _ => 1.0,
    };
    (s[..split].trim().parse::<f64>().unwrap_or(0.0) * mult) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_docker_and_podman() {
        let d = parse_ps(Engine::Docker, r#"{"ID":"abc","Names":"db-1","Image":"postgres:16","State":"running","Status":"Up 2 hours (healthy)","Labels":"a=b,com.docker.compose.project=shop"}"#);
        assert_eq!((&*d[0].name, d[0].running, d[0].project.as_deref()), ("db-1", true, Some("shop")));
        let p = parse_ps(Engine::Podman, r#"{"Id":"def","Names":["web"],"Image":"nginx","State":"exited","Status":"Exited (0)","Labels":{"com.docker.compose.project":"site"}}"#);
        assert_eq!((&*p[0].id, &*p[0].name, p[0].running, p[0].project.as_deref()), ("def", "web", false, Some("site")));
        assert!(parse_ps(Engine::Docker, "not json\n").is_empty());
    }

    #[test]
    fn reads_stats() {
        let s = parse_stats(r#"{"ID":"abc","CPUPerc":"12.5%","MemUsage":"1.5GiB / 8GiB"}"#);
        assert_eq!(s["abc"], (12.5, 1610612736));
    }
}
