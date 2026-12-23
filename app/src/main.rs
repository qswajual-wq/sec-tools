mod registry;
mod tui;
mod update;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::time::Duration;

/// A collection of small CLI tools. Run without arguments to open the
/// terminal UI and pick a tool, or call a tool directly.
#[derive(Parser)]
#[command(name = "sec-tools", version, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Count images in zip files and pack the zips into capped folders
    Zipsort {
        #[command(subcommand)]
        cmd: ZipsortCmd,
    },
    /// Log in to api-services with a PIN in the browser and keep the token
    Auth {
        #[command(subcommand)]
        cmd: AuthCmd,
    },
}

#[derive(Subcommand)]
enum AuthCmd {
    /// Open the web login page, wait for the token and save it
    Login {
        /// Web login page (default: $SEC_TOOLS_LOGIN_URL, then https://adz-tool.vercel.app/login)
        #[arg(long)]
        url: Option<String>,
        /// Only print the link, do not start a browser
        #[arg(long)]
        no_browser: bool,
        /// Seconds to wait for the login to finish
        #[arg(long, default_value_t = 300)]
        timeout: u64,
        /// Read a token copied from the login page instead of waiting for the browser
        #[arg(long, conflicts_with_all = ["url", "no_browser"])]
        paste: bool,
    },
    /// Show who is logged in and whether the token still works
    Status,
    /// Revoke the token on the server and remove it from this machine
    Logout,
}

#[derive(Subcommand)]
enum ZipsortCmd {
    /// Print the number of images inside each zip file
    Count {
        /// Zip files or directories containing zip files
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
    },
    /// Move zip files into batch folders, each holding at most --max images
    Pack {
        /// Zip files or directories containing zip files
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Destination directory; batch folders are created inside it
        #[arg(short, long)]
        out: PathBuf,
        /// Maximum total images allowed per folder
        #[arg(short, long, default_value_t = 300)]
        max: usize,
        /// Prefix for generated folder names (batch_001, batch_002, ...)
        #[arg(long, default_value = "batch")]
        prefix: String,
        /// Only print the plan, do not move anything
        #[arg(long)]
        dry_run: bool,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let (mut out, mut err) = (io::stdout(), io::stderr());
    match cli.cmd {
        None if out.is_terminal() => tui::run(),
        None => {
            use clap::CommandFactory;
            Cli::command().print_help()?;
            Ok(())
        }
        Some(Cmd::Zipsort { cmd }) => match cmd {
            ZipsortCmd::Count { inputs } => zipsort::run_count(&inputs, &mut out, &mut err),
            ZipsortCmd::Pack { inputs, out: dest, max, prefix, dry_run } => zipsort::run_pack(
                &zipsort::PackOpts { inputs, out: dest, max, prefix, dry_run },
                &mut out,
                &mut err,
            ),
        },
        Some(Cmd::Auth { cmd }) => match cmd {
            AuthCmd::Login { paste: true, .. } => {
                use io::Write;
                write!(err, "Token: ")?;
                err.flush()?;
                let mut token = String::new();
                io::stdin().read_line(&mut token)?;
                auth::run_paste(&token, &mut out, &mut err)
            }
            AuthCmd::Login { url, no_browser, timeout, paste: false } => auth::run_login(
                &auth::LoginOpts {
                    login_url: url,
                    timeout: Duration::from_secs(timeout),
                    open_browser: !no_browser,
                    require_browser: false,
                },
                &mut out,
                &mut err,
            ),
            AuthCmd::Status => auth::run_status(&mut out, &mut err),
            AuthCmd::Logout => auth::run_logout(&mut out, &mut err),
        },
    }
}
