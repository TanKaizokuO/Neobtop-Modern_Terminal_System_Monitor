//! Hides likely secrets in command lines before they are saved or exported.
//! This is best effort: it catches common shapes, not every possible secret.
use regex::{Regex, RegexSet};
use std::borrow::Cow;
use std::sync::LazyLock;

const MASK: &str = "***";

/// Each pattern keeps group 1 and hides the rest of the match.
static RULES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // --password=x, --api-key x, -token:x, /password:x
        r#"(?i)((?:^|\s)(?:--?|/)[a-z0-9_.-]*(?:password|passwd|passphrase|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credentials?|auth)[a-z0-9_.-]*(?:\s*[=:]\s*|\s+))(?:"[^"]*"|'[^']*'|[^\s-]\S*)"#,
        // DB_PASSWORD=x, "apiKey": "x", password=x inside a connection string
        r#"(?i)((?:^|[\s;,{&?'"])[a-z0-9_.-]*(?:password|passwd|passphrase|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credentials?)[a-z0-9_-]*["']?\s*[=:]\s*)(?:"[^"]*"|'[^']*'|[^\s;,&}"']+)"#,
        // scheme://user:pass@host
        r"(?i)([a-z][a-z0-9+.-]*://[^\s:/@]*:)[^\s@]+@",
        // Authorization: Bearer x / Basic x
        r"(?i)(\b(?:bearer|basic)\s+)[a-z0-9._~+/=-]{8,}",
        // mysql -pSECRET, curl -u user:pass, sshpass -p pass
        r"((?:^|[\s/])(?:mysql|mysqldump|mysqladmin|mariadb)\b.*?\s-p)\S+",
        r"((?:^|[\s/])curl\b.*?\s(?:-u|--user)[\s=]?[^\s:]+:)\S+",
        r"((?:^|[\s/])sshpass\b.*?\s-p\s*)\S+",
        r"((?:^|[\s/])redis-cli\b.*?\s-a\s+)\S+",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("valid mask rule"))
    .collect()
});

/// Well-known token formats, plus long random-looking hex.
static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:sk-[A-Za-z0-9_-]{8,}|sk_(?:live|test)_[A-Za-z0-9]{10,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}",
        r"|glpat-[A-Za-z0-9_-]{16,}|xox[abeoprs]-[A-Za-z0-9-]{10,}|(?:AKIA|ASIA)[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{30,}",
        r"|hf_[A-Za-z0-9]{20,}|npm_[A-Za-z0-9]{30,}|nvapi-[A-Za-z0-9_-]{20,}|eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)?",
        r"|[A-Fa-f0-9]{40,})"
    ))
    .expect("valid token rule")
});

/// Skips the slower rules for the great majority of commands, which hold no secret.
static MAYBE: LazyLock<RegexSet> = LazyLock::new(|| {
    RegexSet::new([
        r"(?i)passw|passphrase|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credential|auth|bearer|basic",
        r"://[^\s/:@]*:[^\s@]+@",
        r"\b(?:mysql|mysqldump|mysqladmin|mariadb|curl|sshpass|redis-cli)\b",
    ])
    .expect("valid hint")
});

pub fn mask(cmd: &str) -> Cow<'_, str> {
    let mut out = Cow::Borrowed(cmd);
    if MAYBE.is_match(cmd) {
        for (i, rule) in RULES.iter().enumerate() {
            let with = if i == 2 { format!("${{1}}{MASK}@") } else { format!("${{1}}{MASK}") };
            if let Cow::Owned(s) = rule.replace_all(&out, with.as_str()) {
                out = Cow::Owned(s);
            }
        }
    }
    if let Cow::Owned(s) = TOKENS.replace_all(&out, MASK) {
        out = Cow::Owned(s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_secrets() {
        let hex = "a1".repeat(24);
        for (cmd, secret) in [
            ("srv --password hunter2 --port 80", "hunter2"),
            ("srv --password=hunter2", "hunter2"),
            ("srv --db-password \"two words\" x", "two words"),
            ("srv --api-key=abc123 x", "abc123"),
            ("srv --hf-token abc123", "abc123"),
            ("env DB_PASSWORD=s3cret node a.js", "s3cret"),
            ("psql postgres://bob:pa55@db/x", "pa55"),
            ("psql postgres://bob:p/a55@db/x", "p/a55"),
            ("curl -H Authorization: Bearer abcdefgh1234 x", "abcdefgh1234"),
            ("curl -u bob:pa55 http://x", "pa55"),
            ("mysql -u root -phunter2 db", "hunter2"),
            ("sshpass -p hunter2 ssh h", "hunter2"),
            ("redis-cli -h x -a hunter2", "hunter2"),
            ("Server=x;Password=hunter2;Db=y", "hunter2"),
            ("x {\"apiKey\": \"hunter2\"}", "hunter2"),
            ("x sk-ant-REDACTED", "sk-ant"),
            ("x ghp_abcdefghijklmnopqrstuvwxyz0123", "ghp_"),
            ("x AKIAIOSFODNN7EXAMPLE", "AKIA"),
            (hex.as_str(), "a1a1"),
        ] {
            let m = mask(cmd);
            assert!(!m.contains(secret), "{cmd:?} -> {m:?}");
            assert!(m.contains(MASK), "{cmd:?} -> {m:?}");
        }
    }

    #[test]
    fn keeps_ordinary_commands() {
        for cmd in [
            "/usr/bin/python3 -m http.server --port 8000",
            "claude --settings /home/x/claude.json --resume 35f398c1-1111-4222-8333-123456789abc",
            "brave --type=renderer --extension-process",
            "cargo test --release -- --nocapture",
            "ssh -p 2222 host",
            "docker run -p 80:80 nginx",
            "git clone https://github.com/aristocratos/btop",
        ] {
            assert_eq!(mask(cmd), cmd);
        }
    }

    #[test]
    fn keeps_the_rest_readable() {
        assert_eq!(mask("srv --password hunter2 --port 80"), "srv --password *** --port 80");
        assert_eq!(mask("psql postgres://bob:pa55@db/x"), "psql postgres://bob:***@db/x");
        // A flag that takes no value must not swallow the next flag.
        assert_eq!(mask("srv --no-auth --port 80"), "srv --no-auth --port 80");
    }
}
