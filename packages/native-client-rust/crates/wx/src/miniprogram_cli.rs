//! `wx miniprogram`: look up a Mini Program and download its package.
//!
//! The package is a third party's code. It is only saved or unpacked, never run.
use super::{bounded_bytes, encode, private_output, Remote};
use crate::downloads_cli::{check_output_noclobber, parent_dir};
use anyhow::{ensure, Context, Result};
use clap::Subcommand;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use wechat_core::{MiniProgram, MINI_PROGRAM_WHOLE_PACKAGE};
use wechat_miniprogram::{Archive, MAX_PACKAGE_BYTES};

/// The daemon asks WeChat twice and downloads up to 32 MiB before it answers.
const PACKAGE_TIMEOUT: Duration = Duration::from_secs(240);
/// The most bytes one package may unpack to. Files in a package may share bytes, so the
/// limit on the package itself doesn't bound this.
const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;
/// The most directories a file may be nested in, itself included.
const MAX_DEPTH: usize = 32;

#[derive(Subcommand)]
pub(crate) enum MiniProgramCommand {
    /// Show a Mini Program's name, description, icon, released version and the addresses it
    /// may connect to.
    Info {
        /// Public AppID: wx and 16 lowercase hex digits.
        #[arg(value_name = "APP_ID")]
        app: String,
    },
    /// Download the released package, checked against WeChat's MD5. The code is never run.
    #[command(group(clap::ArgGroup::new("destination").required(true).multiple(true)))]
    Fetch {
        /// Public AppID: wx and 16 lowercase hex digits.
        #[arg(value_name = "APP_ID")]
        app: String,
        /// Save the package (.wxapkg) to this new file.
        #[arg(short, long, value_name = "FILE", group = "destination")]
        output: Option<PathBuf>,
        /// Unpack the package's files into this new directory.
        #[arg(long, value_name = "DIR", group = "destination")]
        unpack: Option<PathBuf>,
    },
}

pub(crate) async fn run(r: &Remote, command: MiniProgramCommand) -> Result<Value> {
    match command {
        MiniProgramCommand::Info { app } => r.get(&program_path(r, &app)?).await,
        MiniProgramCommand::Fetch {
            app,
            output,
            unpack,
        } => fetch(r, &app, output.as_deref(), unpack.as_deref()).await,
    }
}

fn program_path(r: &Remote, app: &str) -> Result<String> {
    r.path(&format!("mini-programs/{}", encode(app)))
}

async fn fetch(
    r: &Remote,
    app: &str,
    output: Option<&Path>,
    unpack: Option<&Path>,
) -> Result<Value> {
    let output_path = output.map(destination).transpose()?;
    let unpack_path = unpack.map(destination).transpose()?;
    ensure!(
        output_path.is_none() || output_path != unpack_path,
        "--output and --unpack name the same path"
    );
    let program = program_path(r, app)?;
    let info: MiniProgram = serde_json::from_value(r.get(&program).await?)?;
    let release = info
        .release
        .context("this Mini Program has no released version")?;
    let path = format!(
        "{program}/packages/{}/{MINI_PROGRAM_WHOLE_PACKAGE}",
        release.version
    );
    let response = r
        .response_with_timeout(reqwest::Method::GET, &path, None, None, PACKAGE_TIMEOUT)
        .await?;
    let bytes = bounded_bytes(response, MAX_PACKAGE_BYTES).await?;

    // Everything that can be refused is refused before anything is put in place.
    let unpacked = unpack_path
        .map(|target| Unpacked::stage(app, bytes.clone(), target))
        .transpose()?;
    if let Some(path) = &output_path {
        private_output(path, &bytes)?;
    }
    let unpacked = unpacked
        .map(|unpacked| {
            unpacked.publish().inspect_err(|_| {
                // This call made the file, and reports that it failed.
                if let Some(path) = &output_path {
                    let _ = fs::remove_file(path);
                }
            })
        })
        .transpose()?
        .map(|(files, bytes)| json!({"directory": unpack, "files": files, "bytes": bytes}));
    Ok(json!({
        "appId": app,
        "version": release.version,
        "md5": release.md5,
        "byteLength": bytes.len(),
        "output": output,
        "unpacked": unpacked,
    }))
}

/// The full path of a file or directory to create. Its parent must exist, and it must not.
fn destination(path: &Path) -> Result<PathBuf> {
    check_output_noclobber(path)?;
    let name = path
        .file_name()
        .with_context(|| format!("not a path that can be created: {}", path.display()))?;
    let parent = parent_dir(path);
    let parent = fs::canonicalize(parent)
        .with_context(|| format!("cannot open the directory {}", parent.display()))?;
    Ok(parent.join(name))
}

/// A package's files, written beside the target directory but not yet moved to it.
struct Unpacked {
    staging: wechat_platform::PrivateTempDir,
    target: PathBuf,
    files: usize,
    bytes: u64,
}

impl Unpacked {
    fn stage(app: &str, package: Vec<u8>, target: PathBuf) -> Result<Self> {
        let archive = Archive::open(app, package)?;
        let files = checked_files(&archive, cfg!(windows))?;
        let staging = wechat_platform::private_tempdir_in(parent_dir(&target), ".wx-unpack-")
            .context("cannot create a directory beside the --unpack directory")?;
        let root = staged_root(&staging);
        fs::create_dir(&root)?;
        let mut bytes = 0;
        for (name, contents) in &files {
            write_file(&root, name, contents)
                .with_context(|| format!("cannot unpack the file {name:?}"))?;
            bytes += contents.len() as u64;
        }
        Ok(Self {
            staging,
            target,
            files: files.len(),
            bytes,
        })
    }

    /// Move the files to the target directory, which must still not exist. Returns the number
    /// of files and bytes.
    fn publish(self) -> Result<(usize, u64)> {
        wechat_platform::publish_directory(&staged_root(&self.staging), &self.target)
            .context("the --unpack directory already exists or cannot be created")?;
        Ok((self.files, self.bytes))
    }
}

fn staged_root(staging: &wechat_platform::PrivateTempDir) -> PathBuf {
    staging.path().join("files")
}

/// Every file with its contents, or an error if any of them can't be unpacked safely.
/// `Archive` has already refused names that leave the directory.
fn checked_files(archive: &Archive, windows: bool) -> Result<Vec<(&str, &[u8])>> {
    let mut files = Vec::new();
    let mut total = 0u64;
    for (name, contents) in archive.files() {
        let contents =
            contents.with_context(|| format!("the package lists the file {name:?} twice"))?;
        ensure!(
            name.split('/').count() <= MAX_DEPTH,
            "the package nests the file {name:?} too deeply"
        );
        ensure!(
            !windows || name.split('/').all(windows_can_store),
            "Windows cannot store the file {name:?}; use --output instead"
        );
        total += contents.len() as u64;
        ensure!(
            total <= MAX_UNPACKED_BYTES,
            "the package unpacks to more than {MAX_UNPACKED_BYTES} bytes; use --output instead"
        );
        files.push((name, contents));
    }
    Ok(files)
}

/// Whether Windows stores a file under exactly this name. `C:x` and `a:b` name something
/// else there, as do device names and names that end in a dot or a space.
fn windows_can_store(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end();
    let stem = stem.to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|rest| {
            let mut rest = rest.chars();
            matches!(rest.next(), Some('0'..='9' | '¹' | '²' | '³')) && rest.next().is_none()
        })
    };
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT");
    !device && !part.contains([':', '<', '>', '"', '|', '?', '*']) && !part.ends_with(['.', ' '])
}

/// Write one new file below `root`. Two names that the disk treats as one are an error.
fn write_file(root: &Path, name: &str, contents: &[u8]) -> Result<()> {
    let path = root.join(name.split('/').collect::<PathBuf>());
    fs::create_dir_all(parent_dir(&path))?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?
        .write_all(contents)?;
    Ok(())
}

#[cfg(test)]
#[path = "miniprogram_cli_tests.rs"]
mod tests;
