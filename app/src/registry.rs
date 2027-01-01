//! The list of tools shown in the terminal UI.
//!
//! To add a tool: write its crate under `tools/`, then add a `Tool` entry
//! here with one `Action` per thing it can do. The UI builds the menus and
//! the input form from these descriptions.

use anyhow::{bail, Context, Result};
use std::cell::RefCell;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub struct Tool {
    pub name: &'static str,
    pub desc: &'static str,
    pub actions: &'static [Action],
}

pub struct Action {
    pub name: &'static str,
    pub desc: &'static str,
    /// May be empty: the action then runs as soon as it is selected.
    pub fields: &'static [Field],
    pub run: Run,
}

/// How an action runs. Both kinds receive one value per field, in order
/// ("true"/"false" for toggles).
#[derive(Clone, Copy)]
pub enum Run {
    /// Runs to the end, then its whole output is shown.
    Once(fn(&[String]) -> Outcome),
    /// Keeps running: writes lines as things happen, until the flag is set.
    Live(fn(&[String], &mut dyn Write, &AtomicBool) -> Result<()>),
}

pub struct Field {
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub default: &'static str,
    /// A value kept from an earlier run; it goes before `default`.
    pub saved: Option<fn() -> Option<String>>,
}

impl Field {
    /// What the field holds when its form opens.
    pub fn start(&self) -> String {
        self.saved.and_then(|saved| saved()).unwrap_or_else(|| self.default.to_string())
    }
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Kind {
    Text,
    /// Text that is not shown while it is typed or pasted.
    Secret,
    Toggle,
    /// A folder: typed in, or picked in the folder browser (Ctrl-O).
    Folder,
    /// A folder or a .zip file: typed in, or picked in the folder browser (Ctrl-O).
    FolderOrZip,
}

impl Kind {
    /// The value is a path, which the folder browser can fill in.
    pub fn is_path(self) -> bool {
        matches!(self, Kind::Folder | Kind::FolderOrZip)
    }
}

pub struct Outcome {
    pub text: String,
    pub ok: bool,
}

pub fn tools() -> &'static [Tool] {
    TOOLS
}

static TOOLS: &[Tool] = &[MANGA, QUIZ, AUTH];

const MANGA: Tool = Tool {
    name: "manga",
    desc: "Manga zips: count images, pack into batches, split by pages, rezip, watch Downloads",
    actions: &[COUNT, PACK, SPLIT, REZIP, WATCH],
};

const QUIZ: Tool = Tool {
    name: "quiz",
    desc: "Study by force: lock the screen with a question, Claude checks the answer",
    actions: &[
        Action {
            name: "start",
            desc: "Ask questions from time to time; stops when you leave",
            fields: &[
                QUESTIONS,
                Field {
                    label: "Min (min)",
                    help: "Shortest time between two questions, in minutes",
                    kind: Kind::Text,
                    default: "5",
                    saved: None,
                },
                Field {
                    label: "Max (min)",
                    help: "Longest time between two questions, in minutes",
                    kind: Kind::Text,
                    default: "10",
                    saved: None,
                },
                Field {
                    label: "Ask now",
                    help: "On: the first question comes right away",
                    kind: Kind::Toggle,
                    default: "false",
                    saved: None,
                },
                Field {
                    label: "While working",
                    help: "Off: a question waits until you take a break. On: it comes even while you work",
                    kind: Kind::Toggle,
                    default: "false",
                    saved: None,
                },
            ],
            run: Run::Live(|v, out, stop| {
                let minutes = |raw: &str, label: &str| -> Result<Duration> {
                    let n: u64 = raw.trim().parse().with_context(|| format!("{label} must be a whole number of minutes"))?;
                    Ok(Duration::from_secs(n.saturating_mul(60)))
                };
                let opts = quiz::QuizOpts {
                    file: optional_path(&v[0]),
                    min: minutes(&v[1], "Min")?,
                    max: minutes(&v[2], "Max")?,
                    now: v[3] == "true",
                    always: v[4] == "true",
                    model: quiz::DEFAULT_MODEL.to_string(),
                };
                quiz::run_start(&opts, out, stop)
            }),
        },
        Action {
            name: "check",
            desc: "Show the questions found in a file, without locking anything",
            fields: &[QUESTIONS],
            run: Run::Live(|v, out, stop| quiz::run_check(optional_path(&v[0]).as_deref(), quiz::DEFAULT_MODEL, out, stop)),
        },
        Action {
            name: "activity",
            desc: "Show live whether the window in front counts as work or free time",
            fields: &[],
            run: Run::Live(|_, out, stop| quiz::run_activity(out, stop)),
        },
    ],
};

const QUESTIONS: Field = Field {
    label: "Questions",
    help: "Leave empty: random questions that come with the tool. Or the path of your own .md, .txt or .pdf file",
    kind: Kind::Text,
    default: "",
    saved: None,
};

const COOKIE: Field = Field {
    label: "Refresh token",
    help: "refresh_token_cookie of your ichigo.moe login. Paste replaces it, Backspace clears it. Kept until it expires",
    kind: Kind::Secret,
    default: "",
    saved: Some(ichigo::saved_cookie),
};

const WAIT: Field = Field {
    label: "Wait (min)",
    help: "Minutes to pause after the zips of one batch folder before uploading the next batch. 0: no pause",
    kind: Kind::Text,
    default: "65",
    saved: None,
};

/// Check what was typed for an upload, and keep the cookie for next time.
fn upload_opts(cookie: &str, lang: &str, wait: &str, out: &mut dyn Write) -> Result<ichigo::UploadOpts> {
    let minutes: u64 = wait.trim().parse().context("Wait must be a whole number of minutes")?;
    let opts = ichigo::UploadOpts::new(cookie, lang, Duration::from_secs(minutes.saturating_mul(60)))?;
    if let Err(e) = opts.save() {
        writeln!(out, "Warning: the access cookie could not be saved for next time ({e:#})")?;
    }
    Ok(opts)
}

const LANG: Field = Field {
    label: "Language",
    help: "Language the site translates into, as a code: vi, en, ...",
    kind: Kind::Text,
    default: ichigo::DEFAULT_LANG,
    saved: None,
};

const SPLIT: Action = Action {
    name: "split",
    desc: "book.zip -> book_1.zip, book_2.zip, ... each holding book/<images>",
    fields: &[
        Field {
            label: "Input",
            help: "A zip of images, or a folder: each zip directly inside it is split. The originals stay",
            kind: Kind::FolderOrZip,
            default: ".",
            saved: None,
        },
        Field {
            label: "Output",
            help: "Folder the parts go into: <name>_1.zip, <name>_2.zip, ...",
            kind: Kind::Folder,
            default: "./split",
            saved: None,
        },
        Field {
            label: "Per zip",
            help: "Most images in one part; the last part holds what is left",
            kind: Kind::Text,
            default: "300",
            saved: None,
        },
        Field {
            label: "Dry run",
            help: "Off: write the parts. On: only show which images go into which part",
            kind: Kind::Toggle,
            default: "false",
            saved: None,
        },
    ],
    run: Run::Live(|v, out, stop| {
        let opts = zipsplit::SplitOpts {
            inputs: vec![path(&v[0], "Input")?],
            out: path(&v[1], "Output")?,
            per_zip: v[2].trim().parse().context("Per zip must be a whole number")?,
            dry_run: v[3] == "true",
        };
        zipsplit::run_split(&opts, out, stop).map(drop)
    }),
};

const REZIP: Action = Action {
    name: "rezip",
    desc: "Every zip and folder -> <name>.zip holding <name>/<images>",
    fields: &[
        Field {
            label: "Input",
            help: "A folder: each zip and each folder directly inside it is converted. Or one zip. The originals stay",
            kind: Kind::FolderOrZip,
            default: ".",
            saved: None,
        },
        Field {
            label: "Output",
            help: "Folder the new zips go into; a zip that is already there is kept",
            kind: Kind::Folder,
            default: "./__rezip",
            saved: None,
        },
        Field {
            label: "Dry run",
            help: "Off: write the zips. On: only show what would be made",
            kind: Kind::Toggle,
            default: "false",
            saved: None,
        },
    ],
    run: Run::Live(|v, out, stop| {
        let opts = rezip::RezipOpts {
            inputs: vec![path(&v[0], "Input")?],
            out: path(&v[1], "Output")?,
            dry_run: v[2] == "true",
        };
        rezip::run_rezip(&opts, out, stop).map(drop)
    }),
};

const WATCH: Action = Action {
    name: "watch",
    desc: "Watch Downloads, move new zip/rar files into a folder; stops when you leave",
    fields: &[
        Field {
            label: "Watch",
            help: "Folder to watch; leave empty for the Downloads folder of this system",
            kind: Kind::Folder,
            default: "",
            saved: None,
        },
        Field {
            label: "Move to",
            help: "Where new zip/rar files go; leave empty for the current folder (Dir, top left)",
            kind: Kind::Folder,
            default: "",
            saved: None,
        },
        Field {
            label: "Interval",
            help: "Seconds between two looks at the folder",
            kind: Kind::Text,
            default: "2",
            saved: None,
        },
    ],
    run: Run::Live(|v, out, stop| {
        let secs: u64 = v[2].trim().parse().context("Interval must be a whole number of seconds")?;
        let opts = dlwatch::WatchOpts {
            dir: optional_path(&v[0]),
            dest: optional_path(&v[1]),
            interval: Duration::from_secs(secs.max(1)),
        };
        dlwatch::run_watch(&opts, out, stop)
    }),
};

const AUTH: Tool = Tool {
    name: "auth",
    desc: "Log in to api-services with a PIN in the browser, keep the token",
    actions: &[
        Action {
            name: "login",
            desc: "Open the web login page and wait for the token",
            fields: &[
                Field {
                    label: "Login URL",
                    help: "Web login page; leave empty for the default (adz-tool.vercel.app/login)",
                    kind: Kind::Text,
                    default: "",
                    saved: None,
                },
                Field {
                    label: "Timeout",
                    help: "Seconds to wait for the browser login; this screen is frozen meanwhile",
                    kind: Kind::Text,
                    default: "120",
                    saved: None,
                },
            ],
            run: Run::Once(|v| {
                capture(|out, err| {
                    let secs: u64 = v[1].trim().parse().context("Timeout must be a whole number of seconds")?;
                    let opts = auth::LoginOpts {
                        login_url: Some(v[0].clone()),
                        timeout: Duration::from_secs(secs),
                        open_browser: true,
                        // The link cannot be shown while this screen waits.
                        require_browser: true,
                    };
                    auth::run_login(&opts, out, err)
                })
            }),
        },
        Action {
            name: "status",
            desc: "Show who is logged in and whether the token still works",
            fields: &[],
            run: Run::Once(|_| capture(auth::run_status)),
        },
        Action {
            name: "logout",
            desc: "Revoke the token on the server and remove it from this machine",
            fields: &[],
            run: Run::Once(|_| capture(auth::run_logout)),
        },
    ],
};

const COUNT: Action = Action {
    name: "count",
    desc: "Print the number of images inside each zip file",
    fields: &[INPUT],
    run: Run::Once(|v| {
        capture(|out, err| zipsort::run_count(&[path(&v[0], "Input")?], out, err))
    }),
};

const PACK: Action = Action {
    name: "pack",
    desc: "Rezip (splitting big ones), sort into batch folders, translate on ichigo.moe",
    fields: &[
        Field {
            help: "refresh_token_cookie of your ichigo.moe login, to translate and download. Empty: pack only. Paste replaces it",
            ..COOKIE
        },
        Field {
            help: "A zip, or a folder: every zip and every folder of images directly inside it is packed. The originals stay",
            ..INPUT
        },
        Field {
            label: "Output",
            help: "Destination directory; batch folders are created inside it",
            kind: Kind::Folder,
            default: "./sorted",
            saved: None,
        },
        Field {
            label: "Max images",
            help: "Most images per batch folder; a zip or folder with more is split into <name>_1.zip, <name>_2.zip, ...",
            kind: Kind::Text,
            default: "300",
            saved: None,
        },
        Field {
            label: "Prefix",
            help: "Folder names become <prefix>_001, <prefix>_002, ...",
            kind: Kind::Text,
            default: "batch",
            saved: None,
        },
        Field {
            label: "Dry run",
            help: "Off: make the new zips (originals stay). On: only show the plan",
            kind: Kind::Toggle,
            default: "false",
            saved: None,
        },
        LANG,
        WAIT,
        Field {
            label: "Move to",
            help: "Existing folder each translated zip is moved to once downloaded. Empty: it stays in <Output>/translated",
            kind: Kind::Folder,
            default: "",
            saved: Some(crate::pack::done_dir),
        },
    ],
    run: Run::Live(|v, out, stop| {
        let input = path(&v[1], "Input")?;
        let opts = zipsort::PackOpts {
            out: path(&v[2], "Output")?,
            max: v[3].trim().parse().context("Max images must be a whole number")?,
            prefix: v[4].trim().to_string(),
            dry_run: v[5] == "true",
        };
        // Checked before anything is written.
        let upload = match v[0].trim() {
            "" => None,
            cookie => Some(upload_opts(cookie, &v[6], &v[7], out)?.move_to(optional_path(&v[8]))?),
        };
        let shared = RefCell::new(out);
        crate::pack::run(vec![input], &opts, upload.as_ref(), &mut Shared(&shared), stop)?;
        if upload.is_none() {
            writeln!(shared.borrow_mut(), "\nNo refresh token given: nothing uploaded.")?;
        }
        Ok(())
    }),
};

const INPUT: Field = Field {
    label: "Input",
    help: "A zip file, or a directory containing zip files",
    kind: Kind::FolderOrZip,
    default: ".",
    saved: None,
};

/// Run a tool, collecting what it would print: warnings first, then results.
fn capture(f: impl FnOnce(&mut dyn Write, &mut dyn Write) -> Result<()>) -> Outcome {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let res = f(&mut out, &mut err);
    let mut text = String::from_utf8_lossy(&err).into_owned();
    text.push_str(&String::from_utf8_lossy(&out));
    if let Err(e) = &res {
        text.push_str(&format!("Error: {e:#}\n"));
    }
    Outcome { text, ok: res.is_ok() }
}

/// Sends warnings and results to the same place, in the order they happen.
struct Shared<'a, 'b>(&'a RefCell<&'b mut dyn Write>);

impl Write for Shared<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

/// Like `path`, but empty text means "use the default".
fn optional_path(raw: &str) -> Option<PathBuf> {
    path(raw, "").ok()
}

/// Turn typed text into a path, expanding a leading `~`.
pub(crate) fn path(raw: &str, label: &str) -> Result<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        bail!("{label} must not be empty");
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    Ok(match (raw.strip_prefix('~'), home) {
        (Some(""), Some(h)) => PathBuf::from(h),
        (Some(rest), Some(h)) if rest.starts_with(['/', '\\']) => PathBuf::from(h).join(&rest[1..]),
        _ => PathBuf::from(raw),
    })
}
