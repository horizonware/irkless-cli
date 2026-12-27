//! `irkless export`: download a copy of the account's data from the server.
//!
//! Read-only: it changes nothing on the server or in the local cache, and
//! there is no import counterpart. A read-only (expired) account may still
//! export — the server's 402 gate allows `/api/export/` until the account is
//! locked — so nothing here checks the account's standing first; a locked
//! account's 402 is turned into a plain message instead.
//!
//! Every file is written to a private temp file beside the target and moved
//! into place only once complete, so the target is never a partial file. A
//! failed download removes the temp file; one killed mid-way (Ctrl-C) can
//! leave the hidden `.<name>.part-<pid>` beside it (tokio's `signal` feature
//! isn't enabled, so there's no handler to tidy up).

use std::fs::{self, File, OpenOptions};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::api::{self, Client, ExportBody};
use crate::core::account::AccountStanding;
use crate::core::sanitize::{escape_json, sanitize};
use crate::fs_security;
use crate::profile::ResolvedProfile;

/// What to download. The CLI names map onto the server's format names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ExportFormat {
    /// Everything, as JSON
    Json,
    /// A shorter JSON with the main fields only
    JsonBrief,
    /// Tasks as a spreadsheet
    Csv,
    /// Everything, as XML with the main fields only
    Xml,
    /// The complete Irkless backup, the format the web app can import
    Backup,
}

impl ExportFormat {
    const fn server_name(self) -> &'static str {
        match self {
            Self::Json => "json-full",
            Self::JsonBrief => "json-brief",
            Self::Csv => "csv",
            Self::Xml => "xml",
            Self::Backup => "irkless",
        }
    }

    const fn extension(self, zip: bool) -> &'static str {
        if zip {
            return "zip";
        }
        match self {
            Self::Csv => "csv",
            Self::Xml => "xml",
            Self::Json | Self::JsonBrief | Self::Backup => "json",
        }
    }

    /// The zip holds a JSON file plus the attachments; csv / xml have no zip.
    const fn zippable(self) -> bool {
        !matches!(self, Self::Csv | Self::Xml)
    }
}

#[derive(Debug, clap::Args)]
pub(crate) struct ExportArgs {
    /// What to download
    #[arg(long, value_enum, default_value_t = ExportFormat::Json)]
    pub format: ExportFormat,

    /// Download one .zip that also holds your attachment files
    #[arg(long)]
    pub zip: bool,

    /// Where to write: a file, a directory, or - for standard output
    /// (default: the current directory, under the server's file name)
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Replace the file if it already exists
    #[arg(long)]
    pub force: bool,
}

/// Where `-o` points before the file name is known.
#[derive(Debug, PartialEq, Eq)]
enum OutputSpec {
    Stdout,
    /// A directory: the file name comes from the server, else the fallback.
    Dir(PathBuf),
    /// An exact file path.
    File(PathBuf),
}

impl OutputSpec {
    fn from_arg(output: Option<&Path>) -> Self {
        match output {
            None => Self::Dir(PathBuf::from(".")),
            Some(p) if p.as_os_str() == "-" => Self::Stdout,
            Some(p) if p.is_dir() => Self::Dir(p.to_path_buf()),
            Some(p) => Self::File(p.to_path_buf()),
        }
    }

    /// The file to write, or `None` for stdout. In a directory the server's
    /// name is used only when it is an Irkless export name with the extension
    /// of the chosen format (the fallback's), never another kind of file.
    fn target(&self, server_name: Option<&str>, fallback: &str) -> Option<PathBuf> {
        match self {
            Self::Stdout => None,
            Self::File(p) => Some(p.clone()),
            Self::Dir(dir) => {
                let extension = Path::new(fallback).extension();
                let name = server_name
                    .and_then(safe_file_name)
                    .filter(|name| Path::new(name).extension() == extension)
                    .unwrap_or_else(|| fallback.to_string());
                Some(dir.join(name))
            }
        }
    }
}

/// What was written: the file (`None` = stdout) and its size in bytes.
#[derive(Debug)]
pub(crate) struct Written {
    pub path: Option<PathBuf>,
    pub bytes: u64,
}

/// `irkless export`. `offline`: the global `--offline` flag.
pub(crate) async fn run(args: ExportArgs, profile: &ResolvedProfile, offline: bool) -> Result<()> {
    validate(&args)?;
    require_account(offline, profile)?;
    let client = signed_in_client(profile)?;
    let written = export_with(&client, &args).await?;
    match &written.path {
        Some(path) => println!("Exported {} bytes to {}", written.bytes, path.display()),
        // stdout carries the export: the summary goes to stderr.
        None => eprintln!("Exported {} bytes to standard output", written.bytes),
    }
    Ok(())
}

fn validate(args: &ExportArgs) -> Result<()> {
    if args.zip && !args.format.zippable() {
        anyhow::bail!("--zip works with --format json, json-brief or backup");
    }
    Ok(())
}

fn require_account(offline: bool, profile: &ResolvedProfile) -> Result<()> {
    if profile.is_offline() {
        anyhow::bail!(
            "export needs an account: profile '{}' is offline-only",
            profile.display_name()
        );
    }
    if offline {
        anyhow::bail!(
            "export needs an account: it downloads from the server, so it can't run with --offline"
        );
    }
    Ok(())
}

/// The saved session, never a prompt: export is meant for scripts.
fn signed_in_client(profile: &ResolvedProfile) -> Result<Client> {
    let env = profile.environment;
    let client = Client::new(env.base_url())
        .with_environment(env)
        .with_token_dir(profile.root_dir.clone());
    let signed_in = api::token_store::load_client_auth(&client, &env)
        .context("Failed to load the saved sign-in")?;
    if !signed_in {
        anyhow::bail!("export needs an account: not signed in; run `irkless login` first");
    }
    Ok(client)
}

/// The export itself, against an authenticated `client`.
pub(crate) async fn export_with(client: &Client, args: &ExportArgs) -> Result<Written> {
    let spec = OutputSpec::from_arg(args.output.as_deref());
    // Before the request: a known target that already exists fails fast.
    if let OutputSpec::File(path) = &spec {
        check_overwrite(path, args.force)?;
    }
    if args.zip && spec == OutputSpec::Stdout && std::io::stdout().is_terminal() {
        anyhow::bail!(
            "refusing to write a zip archive to the terminal; redirect it or use -o PATH"
        );
    }
    let fallback = fallback_file_name(args.format, args.zip);
    let format = args.format.server_name();
    if args.zip {
        let mut resp = client.export_zip(format).await.map_err(explain_refusal)?;
        let server_name = resp
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(content_disposition_filename);
        let target = spec.target(server_name.as_deref(), &fallback);
        write_zip(&mut resp, target, args.force).await
    } else {
        let payload = client.export_data(format).await.map_err(explain_refusal)?;
        let target = spec.target(payload.filename.as_deref(), &fallback);
        let mut bytes = match payload.body {
            ExportBody::Text(text) => text.into_bytes(),
            ExportBody::Json(value) => json_file_bytes(&value)?,
        };
        if target.is_none() && std::io::stdout().is_terminal() {
            bytes = terminal_bytes(&bytes, args.format);
        }
        write_bytes(&bytes, target, args.force)
    }
}

/// The key the importer sniffs for to recognise a backup. It reads only the
/// file's first 64 KiB, so this key must come first.
const EXPORT_INFO_KEY: &str = "exportInfo";

/// Pretty JSON (two-space indent, trailing newline) with `exportInfo` as the
/// first top-level key. serde_json here sorts object keys, and a backup whose
/// `areas` / `attachments` / `collections` run past 64 KiB would otherwise push
/// `exportInfo` beyond what the importer reads. Applied to every JSON format.
fn json_file_bytes(value: &serde_json::Value) -> Result<Vec<u8>> {
    let encode = |v: &serde_json::Value| {
        serde_json::to_string_pretty(v).context("Failed to encode the export")
    };
    let serde_json::Value::Object(map) = value else {
        let mut out = encode(value)?.into_bytes();
        out.push(b'\n');
        return Ok(out);
    };
    let entries: Vec<(&String, &serde_json::Value)> = map
        .iter()
        .filter(|(k, _)| k.as_str() == EXPORT_INFO_KEY)
        .chain(map.iter().filter(|(k, _)| k.as_str() != EXPORT_INFO_KEY))
        .collect();
    if entries.is_empty() {
        return Ok(b"{}\n".to_vec());
    }
    let mut out = String::from("{\n");
    for (i, (key, val)) in entries.iter().enumerate() {
        out.push_str("  ");
        out.push_str(&encode(&serde_json::Value::String((*key).clone()))?);
        out.push_str(": ");
        // Pretty output never holds a raw newline inside a string (they are
        // escaped), so re-indenting every line nests the value correctly.
        out.push_str(&encode(val)?.replace('\n', "\n  "));
        out.push_str(if i + 1 < entries.len() { ",\n" } else { "\n" });
    }
    out.push_str("}\n");
    Ok(out.into_bytes())
}

/// A refused export said plainly, without the raw reply that `main` would
/// print as its cause. A locked account's 402 and an expired sign-in's 401 get
/// their own wording; any other refusal keeps the server's. An error that is
/// not a refusal is unchanged. Never retried: each attempt counts against the
/// server's limit.
fn explain_refusal(err: anyhow::Error) -> anyhow::Error {
    let Some(refused) = err.downcast_ref::<api::HttpStatusError>() else {
        return err;
    };
    if refused.status == reqwest::StatusCode::UNAUTHORIZED {
        return anyhow::anyhow!(
            "export refused: your sign-in has expired; run `irkless login` and try again"
        );
    }
    match api::account_refusal(&err, false) {
        Some(AccountStanding::Locked) => anyhow::anyhow!(
            "export refused: this account is locked. Subscribe in the Irkless web app to export your data again."
        ),
        _ => anyhow::anyhow!("{err}"),
    }
}

/// An export as shown on a terminal: control characters are escaped in JSON
/// and replaced in csv / xml. Files and pipes get the exact bytes instead.
fn terminal_bytes(bytes: &[u8], format: ExportFormat) -> Vec<u8> {
    let text = String::from_utf8_lossy(bytes);
    match format {
        ExportFormat::Csv | ExportFormat::Xml => sanitize(&text),
        ExportFormat::Json | ExportFormat::JsonBrief | ExportFormat::Backup => escape_json(&text),
    }
    .into_bytes()
}

fn write_bytes(bytes: &[u8], target: Option<PathBuf>, force: bool) -> Result<Written> {
    let Some(path) = target else {
        let mut out = std::io::stdout().lock();
        out.write_all(bytes)
            .context("Failed to write the export to standard output")?;
        out.flush()
            .context("Failed to write the export to standard output")?;
        return Ok(Written {
            path: None,
            bytes: bytes.len() as u64,
        });
    };
    check_overwrite(&path, force)?;
    let mut part = PartFile::create(&path)?;
    part.write(bytes)?;
    part.commit(&path, force)
}

/// Streams the archive chunk by chunk. A 200 can still be a failed export
/// (the server builds the zip while streaming), so a body that doesn't start
/// with the zip signature, or doesn't end with a zip's end-of-central-directory
/// record, is an error, not a file.
async fn write_zip(
    resp: &mut reqwest::Response,
    target: Option<PathBuf>,
    force: bool,
) -> Result<Written> {
    match target {
        Some(path) => {
            check_overwrite(&path, force)?;
            let mut part = PartFile::create(&path)?;
            copy_zip(resp, |chunk| part.write(chunk)).await?;
            part.commit(&path, force)
        }
        None => {
            let mut out = std::io::stdout().lock();
            let bytes = copy_zip(resp, |chunk| {
                out.write_all(chunk)
                    .context("Failed to write the export to standard output")
            })
            .await?;
            out.flush()
                .context("Failed to write the export to standard output")?;
            Ok(Written { path: None, bytes })
        }
    }
}

async fn copy_zip(
    resp: &mut reqwest::Response,
    mut sink: impl FnMut(&[u8]) -> Result<()>,
) -> Result<u64> {
    let mut total: u64 = 0;
    let mut head: Vec<u8> = Vec::with_capacity(2);
    let mut tail: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .context("The export download was interrupted")?
    {
        if head.len() < 2 {
            head.extend(chunk.iter().take(2 - head.len()));
            if head.len() == 2 && head != b"PK" {
                anyhow::bail!("the server's export is not a zip archive");
            }
        }
        sink(&chunk)?;
        total += chunk.len() as u64;
        tail.extend_from_slice(&chunk);
        if tail.len() > EOCD_SEARCH {
            tail.drain(..tail.len() - EOCD_SEARCH);
        }
    }
    if head.len() < 2 {
        anyhow::bail!("the server sent an empty export");
    }
    if !ends_with_eocd(&tail) {
        anyhow::bail!("the server's export is not a complete zip archive");
    }
    Ok(total)
}

/// End-of-central-directory record: 22 bytes, then a comment of up to 64 KiB.
const EOCD_LEN: usize = 22;
const EOCD_SEARCH: usize = EOCD_LEN + 0xFFFF;

/// Whether `tail` (a zip's last bytes) ends with an EOCD record: its
/// signature `PK\x05\x06`, with a comment length that reaches exactly to the
/// end — so a body cut short mid-archive, or after a stray signature, fails.
fn ends_with_eocd(tail: &[u8]) -> bool {
    if tail.len() < EOCD_LEN {
        return false;
    }
    (0..=tail.len() - EOCD_LEN).rev().any(|p| {
        tail[p..p + 4] == *b"PK\x05\x06"
            && usize::from(u16::from_le_bytes([tail[p + 20], tail[p + 21]]))
                == tail.len() - p - EOCD_LEN
    })
}

fn check_overwrite(path: &Path, force: bool) -> Result<()> {
    if !force && fs::symlink_metadata(path).is_ok() {
        anyhow::bail!(
            "{} already exists; pass --force to replace it",
            path.display()
        );
    }
    Ok(())
}

/// `irkless-export-<YYYY-MM-DD>.<ext>`, for when the server names no file.
fn fallback_file_name(format: ExportFormat, zip: bool) -> String {
    format!(
        "irkless-export-{}.{}",
        chrono::Local::now().format("%Y-%m-%d"),
        format.extension(zip)
    )
}

/// A server-supplied name reduced to something safe to create in the target
/// directory: one plain path component of `[A-Za-z0-9._-]` starting with
/// `irkless`, as every export name does. Any other name (separators, `..`,
/// control characters, `package.json`) → `None`, and the fallback is used
/// instead.
fn safe_file_name(name: &str) -> Option<String> {
    let name = name.trim();
    let plain = name.len() <= 200
        && name.starts_with("irkless")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    plain.then(|| name.to_string())
}

/// The `filename` parameter of a `Content-Disposition` header (quoted or
/// not); `filename*=UTF-8''…` only when it needs no percent-decoding.
fn content_disposition_filename(header: &str) -> Option<String> {
    let mut extended = None;
    for param in header.split(';').skip(1) {
        let Some((key, value)) = param.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "filename" => {
                let unquoted = value
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .map_or_else(|| value.to_string(), |v| v.replace("\\\"", "\""));
                return Some(unquoted);
            }
            "filename*" => {
                extended = value
                    .split_once("''")
                    .map(|(_, v)| v)
                    .filter(|v| !v.contains('%'))
                    .map(str::to_string);
            }
            _ => {}
        }
    }
    extended
}

/// A private temp file beside the target (`.<name>.part-<pid>`), removed on
/// drop unless `commit` renamed it into place.
struct PartFile {
    path: PathBuf,
    file: Option<File>,
    bytes: u64,
}

impl PartFile {
    fn create(target: &Path) -> Result<Self> {
        let dir = match target.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("export");
        let path = dir.join(format!(".{name}.part-{}", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // Private from the first byte, not after a chmod.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options
            .open(&path)
            .with_context(|| format!("Failed to create {}", path.display()))?;
        let part = Self {
            path,
            file: Some(file),
            bytes: 0,
        };
        fs_security::set_private_file_permissions(&part.path)
            .with_context(|| format!("Failed to make {} private", part.path.display()))?;
        Ok(part)
    }

    fn write(&mut self, chunk: &[u8]) -> Result<()> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("export file already closed"))?;
        file.write_all(chunk)
            .with_context(|| format!("Failed to write {}", self.path.display()))?;
        self.bytes += chunk.len() as u64;
        Ok(())
    }

    /// Flush, then move onto `target`. With `force`, a rename (replaces).
    /// Without, a hard link, which fails if the target exists — no window for
    /// a file that appeared during the download to be clobbered; drop then
    /// removes the part name. A filesystem without hard links falls back to
    /// check-then-rename (that narrow window comes back there).
    fn commit(mut self, target: &Path, force: bool) -> Result<Written> {
        if let Some(file) = self.file.take() {
            file.sync_all()
                .with_context(|| format!("Failed to save {}", self.path.display()))?;
        }
        if force {
            self.rename_onto(target)?;
        } else {
            match fs::hard_link(&self.path, target) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    anyhow::bail!(
                        "{} already exists; pass --force to replace it",
                        target.display()
                    );
                }
                Err(e) => {
                    log::warn!(
                        "hard link to {} failed ({e}); falling back to check-then-rename",
                        target.display()
                    );
                    check_overwrite(target, false)?;
                    self.rename_onto(target)?;
                }
            }
        }
        Ok(Written {
            path: Some(target.to_path_buf()),
            bytes: self.bytes,
        })
    }
}

impl PartFile {
    fn rename_onto(&self, target: &Path) -> Result<()> {
        fs::rename(&self.path, target)
            .with_context(|| format!("Failed to move the export to {}", target.display()))
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        // After a rename the part name is gone; after a hard link this drops
        // the extra name, leaving the target.
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests;
