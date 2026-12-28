//! Turns raw process details into names people recognise:
//! which app a process belongs to, and what tells it apart from its siblings.
use crate::util::{base_name, shorten};
use std::path::Path;

pub struct Raw<'a> {
    pub comm: &'a str,
    pub exe: Option<&'a Path>,
    pub args: &'a [String],
    pub cwd: Option<&'a Path>,
}

const HELPERS: &[&str] = &[
    "WebKitWebProcess", "WebKitNetworkProcess", "WebKitGPUProcess", "bwrap", "xdg-dbus-proxy", "Web Content",
    "Isolated Web Content", "Isolated Web Co", "WebExtensions", "Privileged Content", "Privileged Cont", "RDD Process",
    "Socket Process", "Utility Process", "plugin-container", "forkserver", "chrome_crashpad_handler", "crashpad_handler",
    "msedgewebview2", "crashhelper",
];
const SHELLS: &[&str] = &["bash", "zsh", "sh", "dash", "fish", "nu", "pwsh", "powershell", "cmd", "tmux", "tmux: server", "screen"];
const LAUNCHERS: &[&str] = &[
    "systemd", "init", "launchd", "cron", "crond", "atd", "dbus-daemon", "dbus-broker-launch", "flatpak-session-helper",
    // desktops and login screens
    "sway", "gnome-shell", "gnome-session-binary", "cinnamon", "kwin_wayland", "kwin_x11", "plasmashell", "Hyprland", "niri", "river", "labwc",
    "wayfire", "i3", "bspwm", "openbox", "xfce4-session", "xfce4-panel", "lightdm", "gdm", "gdm3", "gdm-session-worker", "sddm", "sddm-helper",
    "greetd", "login", "agetty", "loginwindow", "Finder", "Dock", "fuzzel", "wofi", "rofi",
    // remote logins and containers
    "sshd", "sshd-session", "containerd-shim", "containerd-shim-runc-v2", "conmon",
    // Windows
    "explorer", "services", "svchost", "wininit", "winlogon", "userinit", "sihost", "taskhostw",
];
/// Only run something else for the program that started them.
const WRAPPERS: &[&str] = &["sudo", "doas", "env", "setsid", "nohup", "nice", "timeout", "xdg-open", "bwrap", "xdg-dbus-proxy"];
const BROWSERS: &[&str] = &["firefox", "chrome", "google-chrome", "chromium", "brave", "msedge", "opera", "vivaldi", "zen", "librewolf"];
/// What well-known programs do, for those that say nothing useful about themselves.
const KNOWN: &[(&[&str], &str)] = &[
    (&["systemd", "init", "launchd"], "starts everything else"),
    (&["sway", "gnome-shell", "plasmashell", "kwin_wayland", "kwin_x11", "Hyprland", "cinnamon", "niri", "river", "labwc", "wayfire", "WindowServer", "dwm"], "desktop"),
    (&["explorer", "Finder", "nautilus", "dolphin", "thunar", "nemo"], "files"),
    (&["Xorg", "Xwayland"], "windows of older apps"),
    (&["waybar", "polybar", "xfce4-panel"], "status bar"),
    (&["mako", "dunst", "swaync"], "notifications"),
    (&["swaybg", "hyprpaper"], "wallpaper"),
    (&["swayidle", "swaylock", "hypridle", "hyprlock"], "screen lock"),
    (&["wl-paste", "cliphist"], "clipboard"),
    (&["wlsunset", "gammastep", "redshift"], "warmer screen at night"),
    (&["lightdm", "gdm", "gdm3", "sddm", "greetd", "agetty", "login", "loginwindow", "winlogon"], "login screen"),
    (&["kitty", "alacritty", "foot", "wezterm-gui", "ghostty", "gnome-terminal-server", "konsole", "WindowsTerminal", "Terminal", "iTerm2"], "terminal"),
    (&["tmux: server", "tmux", "screen"], "terminal sessions"),
    (&["pipewire", "pipewire-pulse", "wireplumber", "pulseaudio", "coreaudiod", "audiodg"], "sound"),
    (&["NetworkManager", "wpa_supplicant", "iwd", "connmand", "systemd-networkd"], "network connection"),
    (&["systemd-resolved", "dnsmasq", "mDNSResponder"], "finds network addresses"),
    (&["avahi-daemon"], "finds devices nearby"),
    (&["bluetoothd"], "Bluetooth"),
    (&["cupsd", "cups-browsed", "spoolsv"], "printing"),
    (&["cron", "crond", "atd"], "scheduled jobs"),
    (&["sshd", "sshd-session"], "remote logins"),
    (&["dbus-daemon", "dbus-broker", "dbus-broker-launch"], "messages between programs"),
    (&["polkitd"], "asks before admin actions"),
    (&["gnome-keyring-daemon", "ssh-agent", "gpg-agent"], "saved passwords and keys"),
    (&["systemd-journald", "rsyslogd", "syslogd"], "system log"),
    (&["systemd-udevd"], "plugged-in devices"),
    (&["udisksd"], "disks"),
    (&["smartd"], "disk health"),
    (&["upowerd", "power-profiles-daemon"], "battery and power"),
    (&["thermald"], "keeps the processor cool"),
    (&["fwupd"], "firmware updates"),
    (&["packagekitd", "unattended-upgrade-shutdown", "snapd"], "software updates"),
    (&["earlyoom", "systemd-oomd"], "guards against full memory"),
    (&["dockerd", "com.docker.backend"], "container engine"),
    (&["containerd", "containerd-shim-runc-v2", "conmon"], "runs containers"),
    (&["docker-proxy", "rootlessport"], "container ports"),
    (&["postgres", "mysqld", "mariadbd", "mongod", "redis-server", "valkey-server", "clickhouse-server"], "database"),
    (&["nginx", "caddy", "apache2", "httpd", "traefik"], "web server"),
    (&["ollama", "vllm", "llama-server"], "AI models"),
    (&["baobab", "ncdu"], "shows what fills the disk"),
    (&["mds", "mds_stores", "mdworker_shared", "SearchIndexer", "tracker-miner-fs-3", "localsearch-3", "baloo_file"], "file search"),
    (&["MsMpEng"], "virus protection"),
    (&["svchost", "services"], "Windows services"),
    (&["neobtop"], "this monitor"),
];
/// Script names too common to identify an app.
const GENERIC_SCRIPTS: &[&str] = &[
    "main", "app", "index", "server", "run", "start", "manage", "cli", "test", "worker", "launcher", "wrapper", "__main__",
];

pub fn is_helper(name: &str) -> bool {
    HELPERS.contains(&name)
}

/// True for programs that start others without owning them.
pub fn is_launcher(name: &str) -> bool {
    SHELLS.contains(&name) || LAUNCHERS.contains(&name)
}

/// How a process relates to the programs it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// They work for it.
    Owner,
    /// They work for whoever started it, such as a script an app runs.
    Between,
    /// They stand on their own, such as what someone types in a terminal.
    Starter,
}

pub fn role(name: &str, cmd: &str) -> Role {
    if LAUNCHERS.contains(&name) {
        return Role::Starter;
    }
    let mut words = cmd.split(' ').filter(|w| !w.is_empty());
    let first = strip_exe(base_name(words.next().unwrap_or(""))).trim_start_matches('-');
    if WRAPPERS.contains(&name) || WRAPPERS.contains(&first) {
        return Role::Between;
    }
    if !SHELLS.contains(&name) && !SHELLS.contains(&first) {
        return Role::Owner;
    }
    while let Some(w) = words.next() {
        match w.to_ascii_lowercase().as_str() {
            "-noexit" | "/k" => return Role::Starter,
            // How editors start their built-in terminals.
            "--rcfile" | "--init-file" => {
                words.next();
            }
            "-c" | "-lc" | "-ic" | "-command" | "-file" | "/c" => return Role::Between,
            w if !w.starts_with(['-', '/']) => return Role::Between,
            w if w.len() > 3 && w.starts_with('/') => return Role::Between,
            _ => {}
        }
    }
    Role::Starter
}

/// A browser opened by a link in another app isn't part of that app. One that a program
/// drives by itself is.
pub fn stands_alone(name: &str, cmd: &str) -> bool {
    BROWSERS.contains(&name) && !["--type=", "-contentproc", "--headless", "--remote-debugging"].iter().any(|f| cmd.contains(f))
}

/// What a well-known program does, in plain words.
pub fn known(name: &str) -> Option<&'static str> {
    KNOWN.iter().find(|(names, _)| names.contains(&name)).map(|(_, what)| *what)
}

fn interpreter(name: &str) -> Option<&'static str> {
    let n = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    ["python", "node", "ruby", "perl", "java", "deno", "bun", "php", "bash", "sh", "zsh"].into_iter().find(|i| *i == n)
}

fn strip_exe(s: &str) -> &str {
    s.strip_suffix(".exe").or_else(|| s.strip_suffix(".EXE")).unwrap_or(s)
}

/// The program's full name. Linux cuts names to 15 characters, and Node and Python
/// often report "MainThread", so the command line is used to repair both.
pub fn program(raw: &Raw) -> String {
    let argv0 = raw.args.first().map(|a| strip_exe(base_name(a.split(" --").next().unwrap_or(a)).trim_start_matches('-')));
    let exe = raw.exe.and_then(|e| e.file_name()).map(|n| n.to_string_lossy().into_owned());
    let exe = exe.as_deref().map(|e| strip_exe(e.trim_end_matches(" (deleted)")));
    let comm = strip_exe(raw.comm);
    if comm == "MainThread" || comm.is_empty() {
        return argv0.or(exe).filter(|s| !s.is_empty()).unwrap_or(comm).to_string();
    }
    if raw.comm.len() == 15
        && let Some(full) = [argv0, exe].into_iter().flatten().find(|c| c.starts_with(comm)) {
            return full.to_string();
        }
    comm.to_string()
}

/// The script an interpreter is running, as `(name, is_generic)`.
fn script(raw: &Raw) -> Option<(String, bool)> {
    let mut it = raw.args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-m" => return it.next().map(|m| (m.clone(), false)),
            "-jar" => return it.next().map(|j| (base_name(j).trim_end_matches(".jar").to_string(), false)),
            "-c" | "-e" | "-lc" | "-ic" | "-p" | "--eval" => return None,
            "-r" | "--require" | "--import" | "-cp" | "-classpath" | "-W" | "-X" => {
                it.next();
            }
            _ if a.starts_with('-') => {}
            _ => {
                let b = base_name(a);
                let stem = b.rsplit_once('.').map_or(b, |(s, _)| s);
                return (!b.is_empty()).then(|| (b.to_string(), GENERIC_SCRIPTS.contains(&stem)));
            }
        }
    }
    None
}

/// The app a process belongs to, before looking at its parents.
pub fn app(name: &str, raw: &Raw) -> String {
    // On macOS every helper lives inside its app's bundle.
    if let Some(exe) = raw.exe.and_then(|e| e.to_str())
        && let Some(bundle) = exe.split('/').find_map(|c| c.strip_suffix(".app")) {
            return bundle.to_string();
        }
    if interpreter(name).is_some()
        && let Some((s, false)) = script(raw) {
            return s;
        }
    // Some programs are files named after their version: "~/.local/share/claude/versions/2.1.0".
    if name.contains('.') && name.chars().all(|c| c.is_ascii_digit() || c == '.')
        && let Some(folder) = raw.exe.and_then(|e| e.ancestors().skip(1).filter_map(|a| a.file_name()?.to_str()).find(|f| !["versions", "bin"].contains(f))) {
            return folder.to_string();
        }
    name.to_string()
}

/// What tells this process apart from others in the same app.
pub fn label(name: &str, app: &str, raw: &Raw, home: Option<&Path>) -> String {
    let flag = |f: &str| raw.args.iter().flat_map(|a| a.split(' ')).find_map(|a| a.strip_prefix(f));
    if let Some(kind) = flag("--type=") {
        return match kind {
            "renderer" if raw.args.iter().any(|a| a.contains("--extension-process")) => "extension".into(),
            "renderer" => "web page".into(),
            "gpu-process" => "graphics".into(),
            "utility" => flag("--utility-sub-type=")
                .map(|s| s.rsplit('.').next().unwrap_or(s).trim_end_matches("Service").to_lowercase())
                .filter(|s| !s.is_empty())
                .map_or("helper".into(), |s| format!("{s} helper")),
            other => other.replace('-', " "),
        };
    }
    match name {
        "WebKitWebProcess" => return "web page".into(),
        "WebKitNetworkProcess" => return "network helper".into(),
        "bwrap" | "xdg-dbus-proxy" => return "sandbox".into(),
        _ => {}
    }
    let mut parts = Vec::new();
    if interpreter(name).is_some()
        && let Some((s, _)) = script(raw).filter(|(s, _)| s != app) {
            parts.push(s);
        }
    if let Some(cwd) = raw.cwd.filter(|c| c.parent().is_some())
        && Some(cwd) != home
            && let Some(n) = cwd.file_name() {
                parts.push(n.to_string_lossy().into_owned());
            }
    if parts.is_empty() {
        parts.extend(known(name).map(String::from).or_else(|| said(name, raw)));
    }
    parts.join(" · ")
}

/// The part of a command people would say: "run view 52", but no options, folders or addresses.
fn said(name: &str, raw: &Raw) -> Option<String> {
    // Some programs write what they are doing here: "postgres: checkpointer".
    let first = raw.args.first()?;
    if let Some((_, what)) = first.split_once(": ").filter(|(n, _)| base_name(n) == name) {
        return Some(what.trim().to_string()).filter(|w| !w.is_empty());
    }
    let rest = crate::mask::mask(&raw.args.get(1..)?.join(" ")).into_owned();
    let words: Vec<&str> = rest
        .split(' ')
        .take_while(|w| !w.starts_with('-'))
        .map(|w| base_name(w.split(['?', '#']).next().unwrap_or(w)))
        .filter(|w| w.chars().any(char::is_alphabetic) || w.len() > 3)
        .collect();
    (interpreter(name).is_none() && words.iter().any(|w| w.chars().any(char::is_alphabetic))).then(|| shorten(&words.join(" "), 40))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    fn check(comm: &str, cmd: &str, cwd: &str) -> (String, String, String) {
        let a = args(cmd);
        let raw = Raw { comm, exe: None, args: &a, cwd: Some(Path::new(cwd)) };
        let name = program(&raw);
        let ap = app(&name, &raw);
        let l = label(&name, &ap, &raw, Some(Path::new("/home/x")));
        (name, ap, l)
    }

    #[test]
    fn repairs_cut_names() {
        let (n, _, l) = check("WebKitWebProces", "/usr/lib/webkit2gtk-4.1/WebKitWebProcess 7 12", "/home/x");
        assert_eq!((n.as_str(), l.as_str()), ("WebKitWebProcess", "web page"));
        assert_eq!(check("MainThread", "/usr/bin/node /srv/api/index.js", "/srv/api").0, "node");
    }

    #[test]
    fn labels_by_project_folder() {
        let (n, a, l) = check("claude", "claude --settings /x/y.json", "/home/x/Code/Sales_Agent");
        assert_eq!((n.as_str(), a.as_str(), l.as_str()), ("claude", "claude", "Sales_Agent"));
    }

    #[test]
    fn names_scripts() {
        let (_, a, l) = check("python3", "python3 train_llama.py --lr 1", "/home/x/llm");
        assert_eq!((a.as_str(), l.as_str()), ("train_llama.py", "llm"));
        // A generic script name says little, so the interpreter stays the app.
        let (_, a, l) = check("python3.12", "python3.12 main.py", "/home/x/llm");
        assert_eq!((a.as_str(), l.as_str()), ("python3.12", "main.py · llm"));
        assert_eq!(check("python3", "python3 -m vllm.entrypoints.openai.api_server", "/").1, "vllm.entrypoints.openai.api_server");
    }

    #[test]
    fn labels_browser_processes() {
        assert_eq!(check("brave", "/opt/brave --type=renderer --x", "/home/x").2, "web page");
        assert_eq!(check("brave", "/opt/brave --type=gpu-process", "/home/x").2, "graphics");
        assert_eq!(
            check("brave", "/opt/brave --type=utility --utility-sub-type=network.mojom.NetworkService", "/home/x").2,
            "network helper"
        );
    }

    #[test]
    fn a_version_is_not_a_name() {
        let raw = Raw { comm: "2.1.358", exe: Some(Path::new("/home/x/.local/share/claude/versions/2.1.358")), args: &[], cwd: None };
        assert_eq!(app(&program(&raw), &raw), "claude");
    }

    #[test]
    fn labels_are_words_not_options() {
        assert_eq!(check("dockerd", "/usr/bin/dockerd -H fd:// --containerd=/run/c.sock", "/").2, "container engine");
        assert_eq!(check("touchegg", "touchegg --daemon", "/").2, "");
        assert_eq!(check("gh", "/usr/bin/gh run view 5228220 --json x", "/home/x").2, "run view 5228220");
        assert_eq!(check("uv", "uv tool uvx git+https://example.com/tools/colab-mcp", "/home/x").2, "tool uvx colab-mcp");
        assert_eq!(check("sh", "sh -c waybar", "/home/x").2, "");
        let a = [String::from("nginxd: worker process ")];
        let raw = Raw { comm: "nginxd", exe: None, args: &a, cwd: None };
        assert_eq!(label("nginxd", "nginxd", &raw, None), "worker process");
        assert!(!check("srv", "srv https://me:hunter2@example.com", "/").2.contains("hunter2"));
    }

    #[test]
    fn knows_a_terminal_from_a_script() {
        for typing in ["/bin/zsh", "-zsh", "bash -l", "bash --init-file /x/shellIntegration-bash.sh", "pwsh -NoExit -Command x", "cmd /K x"] {
            let name = strip_exe(base_name(typing.split(' ').next().unwrap())).trim_start_matches('-');
            assert_eq!(role(name, typing), Role::Starter, "{typing}");
        }
        assert_eq!(role("zsh", "/bin/zsh -c source /x; eval y"), Role::Between);
        assert_eq!(role("brave-browser", "/bin/bash /usr/bin/brave-browser"), Role::Between);
        assert_eq!(role("claude", "claude --settings x"), Role::Owner);
    }

    #[test]
    fn labels_never_show_secrets() {
        assert!(!check("srv", "srv --token abc123", "/").2.contains("abc123"));
    }
}
