//! Is Claude Code busy in the window in front?
//!
//! Every running Claude Code keeps a small file with its folder and status in
//! `~/.claude/sessions`. The format is its own business and may change: what
//! cannot be read is skipped, and the user then simply counts as working.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq)]
struct Session {
    cwd: PathBuf,
    /// Started in a terminal, not by an editor.
    terminal: bool,
    status: String,
    /// How long it has had this status.
    lasting: Duration,
}

/// Claude has been working for at least `long` in the window in front, and no
/// Claude there needs the user. `folders` is what VS Code has open in it.
pub fn busy(app: &str, folders: &[PathBuf], long: Duration) -> bool {
    let base = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let Some(base) = base.or_else(|| Some(dirs::home_dir()?.join(".claude"))) else { return false };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    judge(&running(&base.join("sessions"), now), app, folders, long)
}

fn judge(sessions: &[Session], app: &str, folders: &[PathBuf], long: Duration) -> bool {
    let terminal = ["term", "konsole", "kitty", "tilix"].iter().any(|name| app.to_lowercase().contains(name));
    let here: Vec<_> = sessions
        .iter()
        .filter(|s| match folders {
            // Which tab of a terminal is in front is not known: any Claude in one counts.
            [] => terminal && s.terminal,
            // Several folders of the same name: it has to be true for each.
            all => all.iter().all(|folder| s.cwd.starts_with(folder)),
        })
        .collect();
    here.iter().any(|s| s.status == "busy" && s.lasting >= long) && !here.iter().any(|s| s.status == "waiting")
}

fn running(dir: &Path, now: Duration) -> Vec<Session> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    entries
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .filter_map(|path| {
            let saved: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
            // A Claude that was killed leaves its file behind.
            #[cfg(target_os = "linux")]
            if started(saved["pid"].as_u64()?)? != saved["procStart"].as_str()? {
                return None;
            }
            Some(Session {
                cwd: PathBuf::from(saved["cwd"].as_str()?),
                terminal: saved["entrypoint"] == "cli",
                status: saved["status"].as_str()?.to_string(),
                lasting: now.saturating_sub(Duration::from_millis(saved["statusUpdatedAt"].as_u64()?)),
            })
        })
        .collect()
}

/// When a process started, as the kernel counts it: tells a process from a
/// later one with the same number. Windows: not checked, a file left behind
/// by a killed Claude counts until Claude Code cleans it up.
#[cfg(target_os = "linux")]
fn started(pid: u64) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name of the program comes in brackets and may hold anything.
    stat.rsplit_once(')')?.1.split_whitespace().nth(19).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn session(cwd: &str, status: &str, secs: u64) -> Session {
        Session { cwd: cwd.into(), terminal: false, status: status.into(), lasting: Duration::from_secs(secs) }
    }

    #[test]
    fn claude_counts_only_in_the_window_in_front() {
        let portal = [PathBuf::from("/w/portal")];
        let go = |sessions: &[Session]| judge(sessions, "Code", &portal, MINUTE);
        assert!(go(&[session("/w/portal", "busy", 60)]));
        assert!(go(&[session("/w/portal/src", "busy", 90), session("/w/portal", "idle", 5)]));
        assert!(!go(&[session("/w/portal", "busy", 59)]), "only just started");
        assert!(!go(&[session("/w/portal", "idle", 90)]));
        assert!(!go(&[session("/w/other", "busy", 90)]), "busy in another repo");
        assert!(!go(&[session("/w/portal", "busy", 90), session("/w/portal", "waiting", 5)]), "one needs the user");
        assert!(!go(&[]));
    }

    #[test]
    fn a_terminal_counts_for_claude_started_in_one() {
        let cli = [Session { terminal: true, ..session("/w/x", "busy", 90) }];
        assert!(judge(&cli, "Gnome-terminal", &[], MINUTE));
        assert!(!judge(&cli, "Chromium", &[], MINUTE));
        assert!(!judge(&[session("/w/x", "busy", 90)], "Gnome-terminal", &[], MINUTE), "runs in an editor");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn files_of_dead_sessions_are_skipped() {
        let dir = std::env::temp_dir().join(format!("quiz-sessions-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let pid = std::process::id();
        let start = started(pid.into()).unwrap();
        let file = |start: &str| {
            format!(r#"{{"pid":{pid},"procStart":"{start}","cwd":"/w","entrypoint":"cli","status":"busy","statusUpdatedAt":1000}}"#)
        };
        fs::write(dir.join("1.json"), file(&start)).unwrap();
        fs::write(dir.join("2.json"), file("0")).unwrap();
        fs::write(dir.join("3.json"), "broken").unwrap();
        fs::write(dir.join("4.key"), file(&start)).unwrap();
        let found = running(&dir, Duration::from_secs(91));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [Session { terminal: true, ..session("/w", "busy", 90) }]);
    }
}
