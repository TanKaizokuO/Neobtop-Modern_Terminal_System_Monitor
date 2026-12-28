use anyhow::{Context, Result};
use serde::Deserialize;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Shown by `neobtop config --example`. Every value here is the default.
pub const EXAMPLE: &str = r##"# neobtop settings. Every line is optional.

refresh_ms = 1000
theme = "auto"              # auto, dark, light, or terminal (your terminal's own 16 colours)
read_only = false           # true hides every action that changes something
start = "main"              # first screen: main, memory, grew, processor or gpu
big_block = "auto"          # large block at the start: auto, processor, memory or disk
temperature = "c"           # c or f

[memory]
helpers = "with_app"        # count what an app started as part of it, or "alone"
compare_minutes = 60        # how far back "What grew" looks at first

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
    pub start: String,
    pub big_block: String,
    pub temperature: String,
    pub memory: Memory,
    pub history: History,
    pub alerts: Alerts,
    pub prometheus: Prometheus,
    /// Where changes made on the screen are saved.
    #[serde(skip)]
    pub file: Option<PathBuf>,
    /// Read-only was asked for when starting, so it can't be switched off on the screen.
    #[serde(skip)]
    pub locked: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Memory {
    pub helpers: String,
    pub compare_minutes: u32,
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
            start: "main".into(),
            big_block: "auto".into(),
            temperature: "c".into(),
            memory: Memory::default(),
            history: History::default(),
            alerts: Alerts::default(),
            prometheus: Prometheus::default(),
            file: None,
            locked: false,
        }
    }
}
impl Default for Memory {
    fn default() -> Self {
        Self { helpers: "with_app".into(), compare_minutes: 60 }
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

/// True once per user: the first time neobtop is opened.
pub fn first_start() -> bool {
    history_dir().and_then(|d| Some(d.parent()?.join("tour-seen"))).is_some_and(|f| claim(&f))
}

/// Creates the file, or says it was there. When it can't be saved, the tour would come back
/// at every start, so that counts as seen.
fn claim(f: &Path) -> bool {
    f.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::OpenOptions::new().write(true).create_new(true).open(f).is_ok()
}

impl Config {
    pub fn load(explicit: Option<PathBuf>) -> Result<Config> {
        let must_exist = explicit.is_some();
        let Some(p) = explicit.or_else(path) else { return Ok(Config::default()) };
        let mut c = match std::fs::read_to_string(&p) {
            Ok(text) => Self::parse(&text).with_context(|| format!("problem in {}", p.display()))?,
            Err(e) if e.kind() == ErrorKind::NotFound && !must_exist => Config::default(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", p.display())),
        };
        c.file = Some(p);
        Ok(c)
    }

    pub fn parse(text: &str) -> Result<Config> {
        let mut c: Config = toml::from_str(text)?;
        c.refresh_ms = c.refresh_ms.clamp(100, 60_000);
        c.history.every_secs = c.history.every_secs.clamp(1, 3600);
        c.memory.compare_minutes = c.memory.compare_minutes.clamp(1, 7 * 24 * 60);
        for (name, value, allowed) in [
            ("theme", &c.theme, &["auto", "dark", "light", "terminal"][..]),
            ("start", &c.start, &["main", "memory", "grew", "processor", "gpu"]),
            ("big_block", &c.big_block, &["auto", "processor", "memory", "disk"]),
            ("temperature", &c.temperature, &["c", "f"]),
            ("memory.helpers", &c.memory.helpers, &["with_app", "alone"]),
        ] {
            anyhow::ensure!(allowed.contains(&value.as_str()), "{name} must be {}, not {value:?}", allowed.join(", "));
        }
        for r in &c.alerts.rules {
            crate::alerts::check_metric(&r.metric).with_context(|| format!("alert {:?}", r.name))?;
        }
        Ok(c)
    }
}

/// Changes one setting, such as `history.days`, and leaves the rest of the file as it is,
/// comments included.
pub fn save(file: &Path, key: &str, value: toml_edit::Value) -> Result<()> {
    // Settings are often a link into a folder of dotfiles, which has to stay a link.
    let file = file.canonicalize().unwrap_or_else(|_| file.into());
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("could not read {}", file.display())),
    };
    let new = changed(&text, key, value)?;
    // Never leave a file behind that the next start would refuse.
    Config::parse(&new)?;
    let dir = file.parent().context("no folder for the settings")?;
    std::fs::create_dir_all(dir)?;
    let part = dir.join(format!(".config.toml.{}", std::process::id()));
    let written = std::fs::write(&part, new).and_then(|_| {
        if let Ok(m) = std::fs::metadata(&file) {
            std::fs::set_permissions(&part, m.permissions())?;
        }
        std::fs::rename(&part, &file)
    });
    if written.is_err() {
        std::fs::remove_file(&part).ok();
    }
    written.with_context(|| format!("could not save {}", file.display()))
}

fn changed(text: &str, key: &str, mut value: toml_edit::Value) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse()?;
    let (table, name) = key.split_once('.').map_or((None, key), |(t, n)| (Some(t), n));
    let at: &mut dyn toml_edit::TableLike = match table {
        None => doc.as_table_mut(),
        Some(t) => {
            let item = doc.entry(t).or_insert_with(toml_edit::table);
            if let Some(t) = item.as_table_mut() {
                // Without this a table that only holds lists gets no heading.
                t.set_implicit(false);
            }
            item.as_table_like_mut().with_context(|| format!("{t} is not a section"))?
        }
    };
    match at.get_mut(name).and_then(|i| i.as_value_mut()) {
        Some(old) => {
            // Keep the comment behind it.
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => {
            at.insert(name, toml_edit::Item::Value(value));
        }
    }
    Ok(doc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tour_starts_by_itself_only_once() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("neobtop/tour-seen");
        assert!(claim(&f) && !claim(&f) && !claim(&f));
        // A folder that can't be made must not bring the tour back every time.
        assert!(!claim(&f.join("below-a-file")));
    }

    #[test]
    fn saving_changes_one_line() {
        let days = |n: i64| toml_edit::Value::from(n);
        let new = changed(EXAMPLE, "history.days", days(30)).unwrap();
        let diff: Vec<_> = EXAMPLE.lines().zip(new.lines()).filter(|(a, b)| a != b).collect();
        assert_eq!(diff, [("days = 7", "days = 30")]);
        let new = changed(EXAMPLE, "theme", "light".into()).unwrap();
        assert!(new.contains("theme = \"light\"              # auto, dark"), "{new}");
        assert_eq!(Config::parse(&changed("", "history.days", days(1)).unwrap()).unwrap().history.days, 1);
        // Limits without the rest of their section.
        let rule = "# mine\n[[alerts.rules]]\nname = 'x'\nmetric = 'cpu'\nabove = 1\n";
        let new = changed(rule, "alerts.desktop", false.into()).unwrap();
        let c = Config::parse(&new).unwrap();
        assert!(!c.alerts.desktop && c.alerts.rules.len() == 1 && new.contains("# mine"), "{new}");
    }

    #[test]
    fn saves_to_a_new_file_and_through_a_link() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("new").join("config.toml");
        save(&file, "memory.compare_minutes", 15.into()).unwrap();
        assert_eq!(Config::load(Some(file.clone())).unwrap().memory.compare_minutes, 15);
        #[cfg(unix)]
        {
            let link = d.path().join("link.toml");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            save(&link, "refresh_ms", 500.into()).unwrap();
            assert!(link.is_symlink());
            let c = Config::load(Some(file.clone())).unwrap();
            assert_eq!((c.refresh_ms, c.memory.compare_minutes), (500, 15));
        }
        // A broken file is reported, not replaced.
        std::fs::write(&file, "theme = [").unwrap();
        assert!(save(&file, "theme", "dark".into()).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "theme = [");
        assert_eq!(std::fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn example_matches_the_defaults() {
        let e = Config::parse(EXAMPLE).unwrap();
        assert_eq!(format!("{e:?}"), format!("{:?}", Config::default()));
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(Config::parse("refresh = 5").is_err());
        assert!(Config::parse("theme = \"pink\"").is_err());
        assert!(Config::parse("[memory]\nhelpers = \"some\"").is_err());
        assert!(Config::parse("[[alerts.rules]]\nname='x'\nmetric='nope'\nabove=1").is_err());
    }
}
