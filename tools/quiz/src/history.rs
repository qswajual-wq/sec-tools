//! Which site a browser window shows. The title of the window is all X tells,
//! and many sites do not put their name in it (`Portal`, `D2-2269 Merge
//! users`), so the title is looked up in the browser's own history, which keeps
//! the address of every page with its title. Read on this machine only.
//!
//! A page shows up in the history some seconds after it opens: until then the
//! site is not known.

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a title that was not found is not looked up again.
const RETRY: Duration = Duration::from_secs(15);
/// Titles kept before the cache starts over.
const KEEP: usize = 2000;
/// Microseconds from 1601, where Chromium counts from, to 1970.
const CHROMIUM_EPOCH: i64 = 11_644_473_600_000_000;

/// Folders that hold one folder per profile, relative to home.
#[cfg(target_os = "linux")]
const CHROMIUM_HOMES: &[&str] = &[
    ".config/google-chrome",
    ".config/google-chrome-beta",
    ".config/chromium",
    ".config/BraveSoftware/Brave-Browser",
    ".config/microsoft-edge",
    ".config/vivaldi",
    ".config/opera",
    "snap/chromium/common/chromium",
    "snap/brave/current/.config/BraveSoftware/Brave-Browser",
];
#[cfg(target_os = "linux")]
const FIREFOX_HOMES: &[&str] = &[".mozilla/firefox", "snap/firefox/common/.mozilla/firefox"];

/// Where the browsers keep their profiles: Chromium ones, then Firefox.
#[cfg(target_os = "linux")]
fn homes() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let home = dirs::home_dir().unwrap_or_default();
    (CHROMIUM_HOMES.iter().map(|h| home.join(h)).collect(), FIREFOX_HOMES.iter().map(|h| home.join(h)).collect())
}

/// On Windows in `%LOCALAPPDATA%`, Firefox in `%APPDATA%`.
#[cfg(windows)]
fn homes() -> (Vec<PathBuf>, Vec<PathBuf>) {
    const CHROMIUM: &[&str] = &[
        r"Google\Chrome\User Data",
        r"Google\Chrome Beta\User Data",
        r"Chromium\User Data",
        r"BraveSoftware\Brave-Browser\User Data",
        r"Microsoft\Edge\User Data",
        r"Vivaldi\User Data",
    ];
    let local = dirs::data_local_dir().unwrap_or_default();
    let roaming = dirs::data_dir().unwrap_or_default();
    let mut chromium: Vec<PathBuf> = CHROMIUM.iter().map(|h| local.join(h)).collect();
    // Opera keeps its one profile in Roaming, with no folder per profile.
    chromium.push(roaming.join(r"Opera Software"));
    (chromium, vec![roaming.join(r"Mozilla\Firefox\Profiles")])
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Chromium,
    Firefox,
}

pub struct History {
    files: Vec<(PathBuf, Kind)>,
    cache: HashMap<String, (Option<String>, Instant)>,
}

impl History {
    /// The history of every browser profile of this user.
    pub fn find() -> History {
        let (chromium, firefox) = homes();
        let mut files = Vec::new();
        for (homes, kind, name) in [(chromium, Kind::Chromium, "History"), (firefox, Kind::Firefox, "places.sqlite")] {
            for dir in homes {
                let profiles = fs::read_dir(&dir).into_iter().flatten().flatten();
                files.extend(profiles.map(|p| p.path().join(name)).filter(|f| f.is_file()).map(|f| (f, kind)));
            }
        }
        History { files, cache: HashMap::new() }
    }

    /// The host of the page a browser window with this title shows, if it is
    /// in the history.
    pub fn host(&mut self, window_title: &str) -> Option<String> {
        if let Some((host, at)) = self.cache.get(window_title) {
            if host.is_some() || at.elapsed() < RETRY {
                return host.clone();
            }
        }
        let found = titles(window_title).find_map(|title| self.newest_url(title)).and_then(|url| host_of(&url));
        if self.cache.len() >= KEEP {
            self.cache.clear();
        }
        self.cache.insert(window_title.to_string(), (found.clone(), Instant::now()));
        found
    }

    /// The address last visited with this title, in any profile.
    fn newest_url(&self, title: &str) -> Option<String> {
        let mut best: Option<(i64, String)> = None;
        for (file, kind) in &self.files {
            if let Some((time, url)) = newest_in(file, *kind, title) {
                if best.as_ref().is_none_or(|(t, _)| time > *t) {
                    best = Some((time, url));
                }
            }
        }
        best.map(|(_, url)| url)
    }
}

/// The browser keeps its history locked while it runs: read it as it is on
/// disk, without a lock. A page being written at that moment may fail to
/// read, and is found at the next look.
fn newest_in(file: &Path, kind: Kind, title: &str) -> Option<(i64, String)> {
    let uri = format!("file:{}?immutable=1", escape(&file.to_string_lossy()));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(uri, flags).ok()?;
    let sql = match kind {
        Kind::Chromium => "SELECT last_visit_time - ?2, url FROM urls WHERE title = ?1 ORDER BY last_visit_time DESC LIMIT 1",
        Kind::Firefox => "SELECT last_visit_date - ?2, url FROM moz_places WHERE title = ?1 ORDER BY last_visit_date DESC LIMIT 1",
    };
    let shift = if kind == Kind::Chromium { CHROMIUM_EPOCH } else { 0 };
    db.query_row(sql, rusqlite::params![title, shift], |row| Ok((row.get::<_, Option<i64>>(0)?.unwrap_or(0), row.get(1)?)))
        .optional()
        .ok()
        .flatten()
}

/// What may be the page title inside the window title: the browser adds its
/// own name, and sometimes the profile, at the end (`Portal - Chromium`,
/// `Inbox — Mozilla Firefox`, `Docs - Google Chrome - Work`).
fn titles(window_title: &str) -> impl Iterator<Item = &str> {
    let mut cuts: Vec<usize> = Vec::new();
    for sep in [" - ", " — ", " – "] {
        cuts.extend(window_title.match_indices(sep).map(|(i, _)| i));
    }
    cuts.sort_unstable();
    let last = cuts.len();
    // The last three cuts, the one nearest the end first; then the whole title.
    cuts.into_iter().skip(last.saturating_sub(3)).rev().map(move |i| &window_title[..i]).chain(std::iter::once(window_title))
}

/// `https://user@a.b.c:8080/x` gives `a.b.c`.
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// A path as SQLite reads it in a `file:` URI.
fn escape(path: &str) -> String {
    path.chars()
        .map(|c| match c {
            '%' => "%25".into(),
            '?' => "%3f".into(),
            '#' => "%23".into(),
            ' ' => "%20".into(),
            c => c.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_title_is_found_inside_the_window_title() {
        let all: Vec<_> = titles("Staff | Portal - Chromium").collect();
        assert_eq!(all, ["Staff | Portal", "Staff | Portal - Chromium"]);
        let all: Vec<_> = titles("Explore - dev-loki - Grafana - Google Chrome - Work").collect();
        assert_eq!(all[..3], ["Explore - dev-loki - Grafana - Google Chrome", "Explore - dev-loki - Grafana", "Explore - dev-loki"]);
        assert_eq!(titles("Inbox — Mozilla Firefox").next(), Some("Inbox"));
        assert_eq!(titles("New Tab").collect::<Vec<_>>(), ["New Tab"]);
    }

    #[test]
    fn hosts_come_out_of_addresses() {
        assert_eq!(host_of("https://Linear.app/team/issue/D2-1").as_deref(), Some("linear.app"));
        assert_eq!(host_of("http://u:p@hasura.dev-fastboy.dev:8080/console?x").as_deref(), Some("hasura.dev-fastboy.dev"));
        assert_eq!(host_of("about:blank"), None);
        assert_eq!(escape("/a b/Profile 1/History?"), "/a%20b/Profile%201/History%3f");
    }

    #[test]
    fn the_newest_visit_with_the_title_wins() {
        let dir = std::env::temp_dir().join(format!("quiz-history-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("History");
        let db = Connection::open(&file).unwrap();
        db.execute_batch(
            "CREATE TABLE urls (url TEXT, title TEXT, last_visit_time INTEGER);
             INSERT INTO urls VALUES ('https://old.example/', 'Portal', 1), ('https://v2.fastboypay.com/x', 'Portal', 5),
                                     ('https://youtube.com/w', 'Lofi', 3);",
        )
        .unwrap();
        drop(db);
        let mut history = History { files: vec![(file, Kind::Chromium)], cache: HashMap::new() };
        assert_eq!(history.host("Portal - Chromium").as_deref(), Some("v2.fastboypay.com"));
        assert_eq!(history.host("Lofi - Chromium").as_deref(), Some("youtube.com"));
        assert_eq!(history.host("Nowhere - Chromium"), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
