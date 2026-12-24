//! The list of tools shown in the terminal UI.
//!
//! To add a tool: write its crate under `tools/`, then add a `Tool` entry
//! here with one `Action` per thing it can do. The UI builds the menus and
//! the input form from these descriptions.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::PathBuf;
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
    /// Receives one value per field, in order ("true"/"false" for toggles).
    pub run: fn(&[String]) -> Outcome,
}

pub struct Field {
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub default: &'static str,
}

#[derive(PartialEq, Clone, Copy)]
pub enum Kind {
    Text,
    Toggle,
}

pub struct Outcome {
    pub text: String,
    pub ok: bool,
}

pub fn tools() -> &'static [Tool] {
    TOOLS
}

static TOOLS: &[Tool] = &[ZIPSORT, AUTH];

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
                },
                Field {
                    label: "Timeout",
                    help: "Seconds to wait for the browser login; this screen is frozen meanwhile",
                    kind: Kind::Text,
                    default: "120",
                },
            ],
            run: |v| {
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
            },
        },
        Action {
            name: "status",
            desc: "Show who is logged in and whether the token still works",
            fields: &[],
            run: |_| capture(auth::run_status),
        },
        Action {
            name: "logout",
            desc: "Revoke the token on the server and remove it from this machine",
            fields: &[],
            run: |_| capture(auth::run_logout),
        },
    ],
};

const ZIPSORT: Tool = Tool {
    name: "zipsort",
    desc: "Count images in zip files, pack zips into capped folders",
    actions: &[
        Action {
            name: "count",
            desc: "Print the number of images inside each zip file",
            fields: &[INPUT],
            run: |v| {
                capture(|out, err| zipsort::run_count(&[path(&v[0], "Input")?], out, err))
            },
        },
        Action {
            name: "pack",
            desc: "Move zips into batch folders with an image cap per folder",
            fields: &[
                INPUT,
                Field {
                    label: "Output",
                    help: "Destination directory; batch folders are created inside it",
                    kind: Kind::Text,
                    default: "./sorted",
                },
                Field {
                    label: "Max images",
                    help: "Maximum total images allowed per folder",
                    kind: Kind::Text,
                    default: "300",
                },
                Field {
                    label: "Prefix",
                    help: "Folder names become <prefix>_001, <prefix>_002, ...",
                    kind: Kind::Text,
                    default: "batch",
                },
                Field {
                    label: "Dry run",
                    help: "Off: really MOVE the zip files. On: only show the plan",
                    kind: Kind::Toggle,
                    default: "false",
                },
            ],
            run: |v| {
                capture(|out, err| {
                    let opts = zipsort::PackOpts {
                        inputs: vec![path(&v[0], "Input")?],
                        out: path(&v[1], "Output")?,
                        max: v[2].trim().parse().context("Max images must be a whole number")?,
                        prefix: v[3].trim().to_string(),
                        dry_run: v[4] == "true",
                    };
                    zipsort::run_pack(&opts, out, err)
                })
            },
        },
    ],
};

const INPUT: Field = Field {
    label: "Input",
    help: "A zip file, or a directory containing zip files",
    kind: Kind::Text,
    default: ".",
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

/// Turn typed text into a path, expanding a leading `~`.
fn path(raw: &str, label: &str) -> Result<PathBuf> {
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
