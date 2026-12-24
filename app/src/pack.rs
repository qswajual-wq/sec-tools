//! `zipsort pack`, optionally followed by uploading the copies to ichigo.moe.

use anyhow::Result;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

/// Copy the zips into batch folders, then upload the copies batch by batch
/// when `upload` is given. A dry run uploads nothing.
pub fn run(
    opts: &zipsort::PackOpts,
    upload: Option<&ichigo::UploadOpts>,
    out: &mut dyn Write,
    err: &mut dyn Write,
    stop: &AtomicBool,
) -> Result<()> {
    let batches = zipsort::run_pack(opts, out, err)?;
    let Some(upload) = upload else { return Ok(()) };
    writeln!(out)?;
    if opts.dry_run {
        writeln!(out, "Dry run: nothing uploaded.")?;
        return Ok(());
    }
    let zips: Vec<PathBuf> = batches.into_iter().flatten().collect();
    ichigo::run_upload(&zips, upload, out, stop)
}
