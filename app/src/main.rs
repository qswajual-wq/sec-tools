mod console;
mod pack;
mod places;
mod registry;
mod tone;
mod tui;
mod update;

use anyhow::Result;
use clap::{Parser, Subcommand};
use console::Console;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::time::Duration;

/// A collection of small CLI tools. Run without arguments to open the
/// terminal UI and pick a tool, or call a tool directly.
#[derive(Parser)]
#[command(name = "sec-tools", version, about, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    /// Dev check of the self-update: download release VERSION (default: the
    /// latest), check it and put it in place of this binary, but never run the
    /// new binary; print its path and SHA-256 instead. The old one is kept as
    /// <name>.old
    #[arg(long, hide = true, value_name = "VERSION", num_args = 0..=1)]
    dry_run_update: Option<Option<String>>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Manga zips: count images, pack into batches, split by pages, rezip, watch Downloads
    Manga {
        #[command(subcommand)]
        cmd: MangaCmd,
    },
    /// Log in to api-services with a PIN in the browser and keep the token
    Auth {
        #[command(subcommand)]
        cmd: AuthCmd,
    },
    /// Study by force: lock the screen with a question from time to time
    Quiz {
        #[command(subcommand)]
        cmd: QuizCmd,
    },
}

#[derive(Subcommand)]
enum QuizCmd {
    /// Ask questions from time to time until stopped with Ctrl-C
    Start {
        /// Markdown, text or PDF file with the questions, or notes to make them
        /// from (default: the questions that come with the tool)
        file: Option<PathBuf>,
        /// Shortest time between two questions, in minutes
        #[arg(long, default_value_t = 5)]
        min: u64,
        /// Longest time between two questions, in minutes
        #[arg(long, default_value_t = 10)]
        max: u64,
        /// Ask the first question right away
        #[arg(long)]
        now: bool,
        /// Ask also while you are working, instead of waiting for a break
        #[arg(long)]
        always: bool,
        /// Claude model that checks the answers
        #[arg(long, default_value = quiz::DEFAULT_MODEL)]
        model: String,
    },
    /// Show live whether the window in front counts as work or as free time
    Activity,
    /// Show the questions found in a file, without locking anything
    Check {
        /// Markdown, text or PDF file (default: the questions that come with the tool)
        file: Option<PathBuf>,
        /// Claude model that makes questions when the file has none
        #[arg(long, default_value = quiz::DEFAULT_MODEL)]
        model: String,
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
enum MangaCmd {
    /// Print the number of images inside each zip file
    Count {
        /// Zip files or directories containing zip files
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
    },
    /// Bring zips and folders of images into one shape like `rezip`, splitting
    /// those with more than --max images like `split`, and sort the new zips
    /// into batch folders of at most --max images. The originals stay
    Pack {
        /// Zip files, or folders whose zips and image folders are all packed
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Destination directory; batch folders are created inside it
        #[arg(short, long, default_value = "__sort")]
        out: PathBuf,
        /// Most images per batch folder, and so per zip
        #[arg(short, long, default_value_t = 300)]
        max: usize,
        /// Prefix for generated folder names (batch_001, batch_002, ...)
        #[arg(long, default_value = "batch")]
        prefix: String,
        /// Only print the plan, write nothing
        #[arg(long)]
        dry_run: bool,
        /// Upload the new zips to ichigo.moe afterwards and download the
        /// translations into <out>/translated. The refresh token is read from $ICHIGO_ACCESS_COOKIE, then the one saved by an earlier
        /// run, or asked for
        #[arg(long)]
        upload: bool,
        /// Language to translate into, with --upload
        #[arg(long, default_value = ichigo::DEFAULT_LANG)]
        lang: String,
        /// With --upload: minutes from the start of one batch to the start of the next
        #[arg(long, default_value_t = ichigo::DEFAULT_WAIT_MINUTES)]
        wait: u64,
        /// With --upload: existing folder each translated zip is moved to once
        /// downloaded [default: the usual folder if this machine has it, else
        /// they stay in <out>/translated]
        #[arg(long)]
        move_to: Option<PathBuf>,
    },
    /// Check whether two images show the same picture, also when they were
    /// saved in another size, format or quality
    Compare { a: PathBuf, b: PathBuf },
    /// Find zips and folders whose first images show the same picture, in a
    /// folder and all its subfolders. Nothing is changed
    Dupes {
        /// [default: the usual folder of translated books if this machine has it, else this folder]
        dir: Option<PathBuf>,
    },
    /// Split zips of images into zips of at most --per-zip images each, in
    /// page order: book.zip -> book_1.zip, book_2.zip, ... each holding book/<images>
    Split {
        /// Zip files, or folders whose zip files are all split
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Folder the parts go into
        #[arg(short, long, default_value = "split")]
        out: PathBuf,
        /// Most images in one part
        #[arg(short = 'n', long, default_value_t = zipsplit::DEFAULT_PER_ZIP)]
        per_zip: usize,
        /// Only print which images go into which part, write nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Turn every zip and folder into <name>.zip holding <name>/<images>
    Rezip {
        /// Zip files, or folders whose zips and subfolders are all converted.
        /// A folder that holds only images is converted itself
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Folder the new zips go into
        #[arg(short, long, default_value = "__rezip")]
        out: PathBuf,
        /// Only print what would be made, write nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Watch the Downloads folder and move new .zip/.rar files into a folder.
    /// Runs until stopped with Ctrl-C
    Watch {
        /// Folder to watch (default: the Downloads folder of this system)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Folder the new archives are moved into (default: the current folder)
        #[arg(long)]
        to: Option<PathBuf>,
        /// Seconds between two looks at the folder
        #[arg(long, default_value_t = 2)]
        interval: u64,
    },
}

/// The login for ichigo.moe: from the environment, else the one an
/// earlier run saved (while it is valid), else typed in. It is kept for next time.
fn ask_cookie(lang: &str, wait_minutes: u64, err: &mut dyn io::Write) -> Result<ichigo::UploadOpts> {
    let cookie = match std::env::var(ichigo::COOKIE_ENV).ok().filter(|v| !v.trim().is_empty()).or_else(ichigo::saved_cookie) {
        Some(value) => value,
        None => {
            write!(err, "Refresh token (refresh_token_cookie of your ichigo.moe login): ")?;
            err.flush()?;
            let mut line = String::new();
            io::stdin().read_line(&mut line)?;
            line
        }
    };
    let opts = ichigo::UploadOpts::new(&cookie, lang, Duration::from_secs(wait_minutes.saturating_mul(60)))?;
    if let Err(e) = opts.save() {
        writeln!(err, "Warning: the access cookie could not be saved for next time ({e:#})")?;
    }
    Ok(opts)
}

/// Stop flag that is never set: on the command line, Ctrl-C ends a tool.
static NEVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn main() -> std::process::ExitCode {
    let Err(e) = run() else { return std::process::ExitCode::SUCCESS };
    use io::Write;
    let mut err = io::stderr();
    let is_terminal = err.is_terminal();
    let _ = writeln!(Console::new(&mut err, is_terminal), "Error: {e:#}");
    std::process::ExitCode::FAILURE
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let (mut stdout, mut stderr) = (io::stdout(), io::stderr());
    let (out_is_terminal, err_is_terminal) = (stdout.is_terminal(), stderr.is_terminal());
    let (mut out, mut err) = (Console::new(&mut stdout, out_is_terminal), Console::new(&mut stderr, err_is_terminal));
    if let Some(version) = cli.dry_run_update {
        return update::dry_run_update(version, &mut out);
    }
    match cli.cmd {
        None if out_is_terminal => tui::run(),
        None => {
            use clap::CommandFactory;
            Cli::command().print_help()?;
            Ok(())
        }
        Some(Cmd::Manga { cmd }) => match cmd {
            MangaCmd::Count { inputs } => zipsort::run_count(&inputs, &mut out, &mut err),
            MangaCmd::Pack { inputs, out: dest, max, prefix, dry_run, upload, lang, wait, move_to } => {
                // Asked before anything is written.
                let upload = if upload {
                    let dest = move_to.or_else(|| pack::done_dir().map(PathBuf::from));
                    Some(ask_cookie(&lang, wait, &mut err)?.move_to(dest)?)
                } else {
                    None
                };
                pack::run(
                    inputs,
                    &zipsort::PackOpts { out: dest, max, prefix, dry_run },
                    upload.as_ref(),
                    &mut out,
                    &NEVER,
                )
            }
            MangaCmd::Compare { a, b } => imgdiff::run_compare(&a, &b, &mut out).map(drop),
            MangaCmd::Dupes { dir } => {
                let dir = dir.or_else(|| pack::done_root().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."));
                dupes::run_dupes(&dir, &mut out, &NEVER).map(drop)
            }
            MangaCmd::Split { inputs, out: dest, per_zip, dry_run } => {
                zipsplit::run_split(&zipsplit::SplitOpts { inputs, out: dest, per_zip, dry_run }, &mut out, &NEVER).map(drop)
            }
            MangaCmd::Rezip { inputs, out: dest, dry_run } => {
                rezip::run_rezip(&rezip::RezipOpts { inputs, out: dest, dry_run }, &mut out, &NEVER).map(drop)
            }
            MangaCmd::Watch { dir, to, interval } => dlwatch::run_watch(
                &dlwatch::WatchOpts { dir, dest: to, interval: Duration::from_secs(interval.max(1)) },
                &mut out,
                &NEVER,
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
        Some(Cmd::Quiz { cmd }) => match cmd {
            QuizCmd::Start { file, min, max, now, always, model } => {
                let minutes = |m: u64| Duration::from_secs(m.saturating_mul(60));
                let opts = quiz::QuizOpts { file, min: minutes(min), max: minutes(max), now, always, model };
                quiz::run_start(&opts, &mut out, &NEVER)
            }
            QuizCmd::Activity => quiz::run_activity(&mut out, &NEVER),
            QuizCmd::Check { file, model } => quiz::run_check(file.as_deref(), &model, &mut out, &NEVER),
        },
    }
}
