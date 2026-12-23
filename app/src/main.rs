mod registry;
mod tui;
mod update;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::io::{self, IsTerminal};
use std::path::PathBuf;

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
    }
}
