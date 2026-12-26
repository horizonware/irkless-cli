use std::path::{Path, PathBuf};

use super::*;
use crate::api::test_server::{client_for, serve_once, serve_raw};
use crate::environment::Environment;
use crate::profile::{ProfileConfig, ProfileMode};

fn args(format: ExportFormat, zip: bool, output: Option<PathBuf>, force: bool) -> ExportArgs {
    ExportArgs {
        format,
        zip,
        output,
        force,
    }
}

fn profile(mode: ProfileMode) -> ResolvedProfile {
    ResolvedProfile {
        config: ProfileConfig {
            slug: "p".into(),
            name: "p".into(),
            mode,
            environment: Some(Environment::Qa),
            username: None,
        },
        root_dir: PathBuf::from("/nonexistent"),
        data_dir: PathBuf::from("/nonexistent"),
        environment: Environment::Qa,
    }
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn zip_response(disposition: Option<&str>, body: &[u8], declared_len: usize) -> Vec<u8> {
    let mut head = String::from("HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\n");
    if let Some(d) = disposition {
        head.push_str(&format!("Content-Disposition: {d}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {declared_len}\r\nConnection: close\r\n\r\n"
    ));
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
}

const ZIP_BODY: &[u8] = b"PK\x03\x04binary\x00\xffzip";

// ---- pure parts ----

#[test]
fn zip_refuses_csv_and_xml() {
    assert!(validate(&args(ExportFormat::Csv, true, None, false)).is_err());
    assert!(validate(&args(ExportFormat::Xml, true, None, false)).is_err());
    assert!(validate(&args(ExportFormat::Backup, true, None, false)).is_ok());
    assert!(validate(&args(ExportFormat::Csv, false, None, false)).is_ok());
}

#[test]
fn formats_map_to_server_names() {
    assert_eq!(ExportFormat::Json.server_name(), "json-full");
    assert_eq!(ExportFormat::JsonBrief.server_name(), "json-brief");
    assert_eq!(ExportFormat::Backup.server_name(), "irkless");
    assert_eq!(ExportFormat::Csv.extension(false), "csv");
    assert_eq!(ExportFormat::Backup.extension(true), "zip");
}

#[test]
fn offline_profile_or_flag_needs_an_account() {
    let err = require_account(false, &profile(ProfileMode::Offline)).unwrap_err();
    assert!(err.to_string().contains("export needs an account"), "{err}");
    let err = require_account(true, &profile(ProfileMode::Online)).unwrap_err();
    assert!(err.to_string().contains("export needs an account"), "{err}");
    assert!(require_account(false, &profile(ProfileMode::Online)).is_ok());
}

#[test]
fn signed_out_profile_needs_an_account() {
    let dir = tempfile::TempDir::new().unwrap();
    let mut p = profile(ProfileMode::Online);
    p.root_dir = dir.path().to_path_buf();
    let err = signed_in_client(&p).err().expect("no saved session");
    assert!(err.to_string().contains("irkless login"), "{err}");
}

#[test]
fn server_file_names_are_reduced_to_a_safe_basename() {
    assert_eq!(
        safe_file_name("irkless_export_2026-12-26_10-11-12.zip").as_deref(),
        Some("irkless_export_2026-12-26_10-11-12.zip")
    );
    for bad in [
        "", "..", ".hidden", "../x.zip", "a/b.zip", "a\\b.zip", "x y.zip", "a\nb",
    ] {
        assert_eq!(safe_file_name(bad), None, "{bad:?}");
    }
}

#[test]
fn content_disposition_filename_forms() {
    let cd = content_disposition_filename;
    assert_eq!(cd("attachment; filename=a.zip").as_deref(), Some("a.zip"));
    assert_eq!(
        cd("attachment; filename=\"a b.zip\"").as_deref(),
        Some("a b.zip")
    );
    assert_eq!(
        cd("attachment; FILENAME=a.zip; filename*=utf-8''b.zip").as_deref(),
        Some("a.zip")
    );
    assert_eq!(
        cd("attachment; filename*=utf-8''b.zip").as_deref(),
        Some("b.zip")
    );
    assert_eq!(cd("attachment; filename*=utf-8''%C3%A9.zip"), None);
    assert_eq!(cd("attachment"), None);
}

#[test]
fn output_spec_and_target() {
    let dir = tempfile::TempDir::new().unwrap();
    assert_eq!(
        OutputSpec::from_arg(None),
        OutputSpec::Dir(PathBuf::from("."))
    );
    assert_eq!(
        OutputSpec::from_arg(Some(Path::new("-"))),
        OutputSpec::Stdout
    );
    let spec = OutputSpec::from_arg(Some(dir.path()));
    assert_eq!(spec, OutputSpec::Dir(dir.path().to_path_buf()));
    assert_eq!(
        spec.target(Some("srv.json"), "fb.json"),
        Some(dir.path().join("srv.json"))
    );
    assert_eq!(
        spec.target(Some("../evil"), "fb.json"),
        Some(dir.path().join("fb.json"))
    );
    assert_eq!(
        spec.target(None, "fb.json"),
        Some(dir.path().join("fb.json"))
    );
    let file = dir.path().join("mine.csv");
    let spec = OutputSpec::from_arg(Some(&file));
    assert_eq!(spec.target(Some("srv.csv"), "fb.csv"), Some(file));
    assert_eq!(OutputSpec::Stdout.target(Some("srv"), "fb"), None);
}

#[test]
fn fallback_name_is_dated() {
    let name = fallback_file_name(ExportFormat::Csv, false);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    assert_eq!(name, format!("irkless-export-{today}.csv"));
    assert!(fallback_file_name(ExportFormat::Json, true).ends_with(".zip"));
}

#[test]
fn failed_write_leaves_no_part_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let target = dir.path().join("out.json");
    {
        let mut part = PartFile::create(&target).unwrap();
        part.write(b"half").unwrap();
        assert_eq!(
            entries(dir.path()).len(),
            1,
            "the part file exists mid-write"
        );
    } // dropped without commit, like an error return
    assert!(entries(dir.path()).is_empty());
}

// ---- against a loopback server ----

#[tokio::test]
async fn existing_file_is_refused_without_force_before_any_request() {
    let dir = tempfile::TempDir::new().unwrap();
    let file = dir.path().join("out.csv");
    fs::write(&file, "keep").unwrap();
    // Port 1: any request would fail with a connection error instead.
    let (client, _t) = client_for("http://127.0.0.1:1".into());
    let err = export_with(
        &client,
        &args(ExportFormat::Csv, false, Some(file.clone()), false),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("--force"), "{err}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
}

#[tokio::test]
async fn force_overwrites_the_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let file = dir.path().join("out.csv");
    fs::write(&file, "old").unwrap();
    let (base, _seen) = serve_once(
        "200 OK",
        r#"{"success":true,"data":"new\n","filename":"x.csv"}"#,
    )
    .await;
    let (client, _t) = client_for(base);
    let written = export_with(
        &client,
        &args(ExportFormat::Csv, false, Some(file.clone()), true),
    )
    .await
    .unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "new\n");
    assert_eq!(written.bytes, 4);
    assert_eq!(entries(dir.path()), ["out.csv"]);
}

#[tokio::test]
async fn data_export_into_a_directory_uses_the_server_name() {
    let dir = tempfile::TempDir::new().unwrap();
    let (base, seen) = serve_once(
        "200 OK",
        r#"{"success":true,"data":{"tasks":[{"title":"t"}]},"filename":"irkless_export_1.json"}"#,
    )
    .await;
    let (client, _t) = client_for(base);
    let written = export_with(
        &client,
        &args(ExportFormat::Json, false, Some(dir.path().into()), false),
    )
    .await
    .unwrap();
    let path = dir.path().join("irkless_export_1.json");
    assert_eq!(written.path.as_deref(), Some(path.as_path()));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(value["tasks"][0]["title"], "t");
    assert!(seen.await.unwrap().contains(r#"{"format":"json-full"}"#));
}

#[tokio::test]
async fn existing_server_named_file_is_refused_without_force() {
    let dir = tempfile::TempDir::new().unwrap();
    fs::write(dir.path().join("x.csv"), "keep").unwrap();
    let (base, _seen) = serve_once(
        "200 OK",
        r#"{"success":true,"data":"new","filename":"x.csv"}"#,
    )
    .await;
    let (client, _t) = client_for(base);
    let err = export_with(
        &client,
        &args(ExportFormat::Csv, false, Some(dir.path().into()), false),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("already exists"), "{err}");
    assert_eq!(
        fs::read_to_string(dir.path().join("x.csv")).unwrap(),
        "keep"
    );
    assert_eq!(entries(dir.path()), ["x.csv"]);
}

/// A read-only (lapsed) account may export: the CLI asks nothing first —
/// the export POST is the one and only request.
#[tokio::test]
async fn lapsed_account_is_not_blocked_client_side() {
    let dir = tempfile::TempDir::new().unwrap();
    let (base, seen) = serve_once(
        "200 OK",
        r#"{"success":true,"data":"t","filename":"x.csv"}"#,
    )
    .await;
    let (client, _t) = client_for(base);
    export_with(
        &client,
        &args(ExportFormat::Csv, false, Some(dir.path().into()), false),
    )
    .await
    .unwrap();
    let raw = seen.await.unwrap();
    assert!(raw.starts_with("POST /export/data "), "{raw}");
}

#[tokio::test]
async fn locked_account_gets_a_plain_message_and_no_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let (base, _seen) = serve_once(
        "402 Payment Required",
        r#"{"error":"account_locked","message":"Your read-only period has ended."}"#,
    )
    .await;
    let (client, _t) = client_for(base);
    let err = export_with(
        &client,
        &args(ExportFormat::Json, false, Some(dir.path().into()), false),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("account is locked"), "{err}");
    assert!(entries(dir.path()).is_empty());
}

#[tokio::test]
async fn zip_streams_to_the_content_disposition_name() {
    let dir = tempfile::TempDir::new().unwrap();
    let (base, seen) = serve_raw(zip_response(
        Some("attachment; filename=irkless_backup_2026-12-26_01-02-03.zip"),
        ZIP_BODY,
        ZIP_BODY.len(),
    ))
    .await;
    let (client, _t) = client_for(base);
    let written = export_with(
        &client,
        &args(ExportFormat::Backup, true, Some(dir.path().into()), false),
    )
    .await
    .unwrap();
    let path = dir.path().join("irkless_backup_2026-12-26_01-02-03.zip");
    assert_eq!(fs::read(&path).unwrap(), ZIP_BODY);
    assert_eq!(written.bytes, ZIP_BODY.len() as u64);
    assert_eq!(entries(dir.path()).len(), 1);
    let raw = seen.await.unwrap();
    assert!(raw.starts_with("POST /export/zip "), "{raw}");
    assert!(raw.contains(r#"{"format":"irkless"}"#), "{raw}");
}

#[tokio::test]
async fn zip_without_a_name_uses_the_fallback() {
    let dir = tempfile::TempDir::new().unwrap();
    let (base, _seen) = serve_raw(zip_response(None, ZIP_BODY, ZIP_BODY.len())).await;
    let (client, _t) = client_for(base);
    export_with(
        &client,
        &args(ExportFormat::Json, true, Some(dir.path().into()), false),
    )
    .await
    .unwrap();
    assert_eq!(
        entries(dir.path()),
        [fallback_file_name(ExportFormat::Json, true)]
    );
}

#[tokio::test]
async fn cut_short_zip_leaves_no_file() {
    let dir = tempfile::TempDir::new().unwrap();
    // Declares more bytes than it sends, then closes.
    let (base, _seen) = serve_raw(zip_response(
        Some("attachment; filename=x.zip"),
        ZIP_BODY,
        ZIP_BODY.len() + 1000,
    ))
    .await;
    let (client, _t) = client_for(base);
    let err = export_with(
        &client,
        &args(ExportFormat::Json, true, Some(dir.path().into()), false),
    )
    .await
    .unwrap_err();
    assert!(format!("{err:#}").contains("interrupted"), "{err:#}");
    assert!(entries(dir.path()).is_empty(), "{:?}", entries(dir.path()));
}

#[tokio::test]
async fn non_zip_body_leaves_no_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let body = b"<html>oops</html>";
    let (base, _seen) = serve_raw(zip_response(
        Some("attachment; filename=x.zip"),
        body,
        body.len(),
    ))
    .await;
    let (client, _t) = client_for(base);
    let err = export_with(
        &client,
        &args(ExportFormat::Json, true, Some(dir.path().into()), false),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("not a zip"), "{err}");
    assert!(entries(dir.path()).is_empty());
}
