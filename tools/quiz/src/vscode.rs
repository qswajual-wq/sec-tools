//! Which folder a VS Code window has open.
//!
//! The title only has the name of the folder. VS Code keeps the full path of
//! every folder it has ever opened, one `workspace.json` for each.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const TITLE_END: &str = " - Visual Studio Code";

pub fn is(app: &str) -> bool {
    let app = app.to_lowercase();
    app == "code" || app.contains("vscode")
}

/// The folders the window with this title may have open.
pub fn folders(title: &str) -> Vec<PathBuf> {
    let Some(config) = dirs::config_dir() else { return Vec::new() };
    let mut found = known(&config.join("Code/User/workspaceStorage"));
    // Folders that were moved or deleted cannot be the open one.
    found.retain(|folder| names(title, folder) && folder.is_dir());
    found
}

fn known(storage: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(storage).into_iter().flatten().flatten();
    let mut list: Vec<PathBuf> = entries
        .filter_map(|e| {
            let saved: Value = serde_json::from_slice(&fs::read(e.path().join("workspace.json")).ok()?).ok()?;
            Some(to_path(&decode(saved["folder"].as_str()?.strip_prefix("file://")?)?))
        })
        .collect();
    list.sort();
    list.dedup();
    list
}

/// `main.rs - sec-tools - Visual Studio Code`, or without the file.
fn names(title: &str, folder: &Path) -> bool {
    let (Some(title), Some(name)) = (title.strip_suffix(TITLE_END), folder.file_name().and_then(|n| n.to_str())) else {
        return false;
    };
    title.strip_suffix(name).is_some_and(|before| before.is_empty() || before.ends_with(" - "))
}

/// The path of a `file://` URI: `/c:/Users/x` is `c:/Users/x` on Windows.
fn to_path(path: &str) -> PathBuf {
    let bytes = path.as_bytes();
    let drive = cfg!(windows) && bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':';
    PathBuf::from(if drive { &path[1..] } else { path })
}

/// Undo the `%20` of a URI.
fn decode(text: &str) -> Option<String> {
    let mut parts = text.split('%');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        bytes.push(u8::from_str_radix(part.get(..2)?, 16).ok()?);
        bytes.extend_from_slice(&part.as_bytes()[2..]);
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_names_the_folder() {
        let is = |title: &str, folder: &str| names(title, Path::new(folder));
        assert!(is("run.rs - sec-tools - Visual Studio Code", "/w/Learn/sec-tools"));
        assert!(is("sec-tools - Visual Studio Code", "/w/Learn/sec-tools"));
        assert!(is("a - my - app - Visual Studio Code", "/w/my - app"));
        assert!(!is("run.rs - my-sec-tools - Visual Studio Code", "/w/Learn/sec-tools"));
        assert!(!is("sec-tools - other - Visual Studio Code", "/w/Learn/sec-tools"));
        assert!(!is("x - sec-tools [SSH: host] - Visual Studio Code", "/w/Learn/sec-tools"));
    }

    #[test]
    fn reads_the_folders_vs_code_has_saved() {
        let dir = std::env::temp_dir().join(format!("quiz-vscode-{}", std::process::id()));
        for (name, text) in [
            ("a", r#"{"folder":"file:///w/m%E1%BA%A1ng%20%281%29"}"#),
            ("b", r#"{"workspace":"file:///w/x.code-workspace"}"#),
            ("c", r#"{"folder":"vscode-remote://ssh/w/far"}"#),
            ("d", "broken"),
        ] {
            fs::create_dir_all(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("workspace.json"), text).unwrap();
        }
        let found = known(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [PathBuf::from("/w/mạng (1)")]);
        assert_eq!((decode("%"), decode("%zz")), (None, None));
    }
}
