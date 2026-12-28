use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::PathBuf;

/// Shown by `neobtop config --example`. Every value here is the default.
pub const EXAMPLE: &str = r##"# neobtop settings. Every line is optional.

refresh_ms = 1000
theme = "auto"              # auto, dark, light, or terminal (your terminal's own 16 colours)
read_only = false           # true hides every action that changes something

[history]
enabled = true
days = 7
max_mb = 300
every_secs = 5              # how often a full snapshot is saved
save_commands = true        # full command lines, with likely secrets masked

[alerts]
desktop = true
# webhook = "https://ntfy.sh/your-topic"

[[alerts.rules]]
name = "GPU memory nearly full"
metric = "gpu.memory"       # see `neobtop config --metrics`
above = 95
for_secs = 30

[[alerts.rules]]
name = "Memory nearly full"
metric = "memory"
above = 95
for_secs = 30

[[alerts.rules]]
name = "Disk nearly full"
metric = "disk"
above = 95
for_secs = 60

[prometheus]
enabled = false             # served by the background recorder when true
listen = "127.0.0.1:9877"   # only this machine can connect unless you change this
"##;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub refresh_ms: u64,
    pub theme: String,
    pub read_only: bool,
    pub history: History,
    pub alerts: Alerts,
    pub prometheus: Prometheus,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct History {
    pub enabled: bool,
    pub days: u32,
    pub max_mb: u64,
    pub every_secs: u64,
    pub save_commands: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Alerts {
    pub desktop: bool,
    pub webhook: Option<String>,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    pub metric: String,
    pub above: f32,
    #[serde(default)]
    pub for_secs: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Prometheus {
    pub enabled: bool,
    pub listen: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            refresh_ms: 1000,
            theme: "auto".into(),
            read_only: false,
            history: History::default(),
            alerts: Alerts::default(),
            prometheus: Prometheus::default(),
        }
    }
}
impl Default for History {
    fn default() -> Self {
        Self { enabled: true, days: 7, max_mb: 300, every_secs: 5, save_commands: true }
    }
}
impl Default for Prometheus {
    fn default() -> Self {
        Self { enabled: false, listen: "127.0.0.1:9877".into() }
    }
}
impl Default for Alerts {
    fn default() -> Self {
        let rule = |name: &str, metric: &str, above, for_secs| Rule { name: name.into(), metric: metric.into(), above, for_secs };
        Self {
            desktop: true,
            webhook: None,
            rules: vec![
                rule("GPU memory nearly full", "gpu.memory", 95.0, 30),
                rule("Memory nearly full", "memory", 95.0, 30),
                rule("Disk nearly full", "disk", 95.0, 60),
            ],
        }
    }
}

pub fn path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("neobtop").join("config.toml"))
}

pub fn history_dir() -> Option<PathBuf> {
    dirs::state_dir().or_else(dirs::data_local_dir).map(|d| d.join("neobtop").join("history"))
}

impl Config {
    pub fn load(explicit: Option<PathBuf>) -> Result<Config> {
        let must_exist = explicit.is_some();
        let Some(p) = explicit.or_else(path) else { return Ok(Config::default()) };
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !must_exist => return Ok(Config::default()),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", p.display())),
        };
        Self::parse(&text).with_context(|| format!("problem in {}", p.display()))
    }

    pub fn parse(text: &str) -> Result<Config> {
        let mut c: Config = toml::from_str(text)?;
        c.refresh_ms = c.refresh_ms.clamp(100, 60_000);
        c.history.every_secs = c.history.every_secs.clamp(1, 3600);
        anyhow::ensure!(
            ["auto", "dark", "light", "terminal"].contains(&c.theme.as_str()),
            "theme must be auto, dark, light or terminal, not {:?}",
            c.theme
        );
        for r in &c.alerts.rules {
            crate::alerts::check_metric(&r.metric).with_context(|| format!("alert {:?}", r.name))?;
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_matches_the_defaults() {
        let e = Config::parse(EXAMPLE).unwrap();
        assert_eq!(format!("{e:?}"), format!("{:?}", Config::default()));
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(Config::parse("refresh = 5").is_err());
        assert!(Config::parse("theme = \"pink\"").is_err());
        assert!(Config::parse("[[alerts.rules]]\nname='x'\nmetric='nope'\nabove=1").is_err());
    }
}
