use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
};

use askama::Template;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Extension, Router,
};
use chrono::Local;
use serde_json::json;

use crate::{audit, auth::AuthUser, errors::AppError, i18n::I18n, AppState};

const MAX_RESTORE_UPLOAD_BYTES: usize = 100 * 1024 * 1024; // 100 MiB

#[derive(Template)]
#[template(path = "admin_backup.html")]
struct AdminBackupTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    error: String,
    success: String,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/backup-restore", get(backup_restore_page))
        .route(
            "/admin/backup",
            get(download_database_backup).post(download_database_backup),
        )
        .route(
            "/admin/restore",
            post(restore_database_backup).layer(DefaultBodyLimit::max(MAX_RESTORE_UPLOAD_BYTES)),
        )
}

fn render_backup_page(
    status: StatusCode,
    current_user: AuthUser,
    tr: I18n,
    error: &str,
    success: &str,
) -> Response {
    let tpl = AdminBackupTemplate {
        active_nav: "backup",
        current_user,
        tr,
        error: error.to_string(),
        success: success.to_string(),
    };
    match tpl.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to render backup & restore page: {err}"),
        )
            .into_response(),
    }
}

async fn backup_restore_page(
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<Response, AppError> {
    if !user.is_admin() {
        return Err(AppError::Forbidden(tr.t("backup.forbidden").to_string()));
    }
    Ok(render_backup_page(StatusCode::OK, user, tr, "", ""))
}

// --- pg_dump + gzip worker ---

enum BackupWorkerError {
    PgDumpNotFound,
    GzipNotFound,
    Failed(String),
}

fn run_pg_dump_gzip(database_url: &str) -> Result<Vec<u8>, BackupWorkerError> {
    let mut dump_child = Command::new("pg_dump")
        .arg("--no-owner")
        .arg("--no-acl")
        .arg("--format=plain")
        .arg("--dbname")
        .arg(database_url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                BackupWorkerError::PgDumpNotFound
            } else {
                BackupWorkerError::Failed(format!("Failed to launch pg_dump: {err}"))
            }
        })?;

    let dump_stdout = dump_child
        .stdout
        .take()
        .ok_or_else(|| BackupWorkerError::Failed("Failed to capture pg_dump stdout".to_string()))?;

    let gzip_child = match Command::new("gzip")
        .arg("-c")
        .stdin(Stdio::from(dump_stdout))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            let _ = dump_child.kill();
            let _ = dump_child.wait();
            return Err(if err.kind() == ErrorKind::NotFound {
                BackupWorkerError::GzipNotFound
            } else {
                BackupWorkerError::Failed(format!("Failed to launch gzip: {err}"))
            });
        }
    };

    let gzip_output = gzip_child.wait_with_output().map_err(|err| {
        let _ = dump_child.kill();
        let _ = dump_child.wait();
        BackupWorkerError::Failed(format!("gzip wait failed: {err}"))
    })?;

    let dump_output = dump_child
        .wait_with_output()
        .map_err(|err| BackupWorkerError::Failed(format!("pg_dump wait failed: {err}")))?;

    if !dump_output.status.success() {
        let stderr = String::from_utf8_lossy(&dump_output.stderr);
        return Err(BackupWorkerError::Failed(format!(
            "pg_dump exited with {}: {}",
            dump_output.status,
            stderr.trim()
        )));
    }

    if !gzip_output.status.success() {
        let stderr = String::from_utf8_lossy(&gzip_output.stderr);
        return Err(BackupWorkerError::Failed(format!(
            "gzip exited with {}: {}",
            gzip_output.status,
            stderr.trim()
        )));
    }

    Ok(gzip_output.stdout)
}

async fn download_database_backup(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
    if !user.is_admin() {
        return Err(AppError::Forbidden(tr.t("backup.forbidden").to_string()));
    }

    let database_url = env::var("DATABASE_URL")
        .map_err(|_| AppError::Internal(tr.t("backup.missing_db_url").to_string()))?;

    let dump_result = tokio::task::spawn_blocking(move || run_pg_dump_gzip(&database_url))
        .await
        .map_err(|e| {
            tracing::error!("Database backup worker task failed: {}", e);
            AppError::Internal(tr.t("backup.failed").to_string())
        })?;

    let gz_bytes = match dump_result {
        Ok(bytes) => bytes,
        Err(BackupWorkerError::PgDumpNotFound) => {
            tracing::error!("pg_dump executable not found in PATH");
            return Err(AppError::Internal(
                tr.t("backup.not_available").to_string(),
            ));
        }
        Err(BackupWorkerError::GzipNotFound) => {
            tracing::error!("gzip executable not found in PATH");
            return Err(AppError::Internal(tr.t("backup.failed").to_string()));
        }
        Err(BackupWorkerError::Failed(msg)) => {
            tracing::error!("Database backup error: {}", msg);
            return Err(AppError::Internal(tr.t("backup.failed").to_string()));
        }
    };

    let timestamp = Local::now().format("%Y-%m-%d_%H-%M").to_string();
    let filename = format!("course_scheduler_backup_{timestamp}.sql.gz");
    let disposition = format!("attachment; filename=\"{filename}\"");

    tracing::info!(
        "Admin '{}' generated compressed database backup '{}' ({} bytes)",
        user.username,
        filename,
        gz_bytes.len()
    );

    let _ = audit::log_event(
        &state.pool,
        Some(&user),
        "BACKUP",
        "database",
        None,
        &format!("Downloaded compressed database backup '{filename}' ({} bytes)", gz_bytes.len()),
        None,
        Some(json!({ "filename": filename, "size_bytes": gz_bytes.len() })),
        false,
    )
    .await;

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/gzip".to_string()),
            (header::CONTENT_DISPOSITION, disposition),
            (
                header::CACHE_CONTROL,
                "no-store, no-cache, must-revalidate".to_string(),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        gz_bytes,
    ))
}

// --- Zero-dependency multipart/form-data parser ---

struct ParsedRestoreForm {
    confirm: String,
    filename: Option<String>,
    file_bytes: Vec<u8>,
}

fn extract_boundary(content_type: &str) -> Option<String> {
    let lower = content_type.to_ascii_lowercase();
    if !lower.starts_with("multipart/form-data") {
        return None;
    }
    for part in content_type.split(';').skip(1) {
        let trimmed = part.trim();
        if let Some(rest) = trimmed
            .strip_prefix("boundary=")
            .or_else(|| trimmed.strip_prefix("BOUNDARY="))
        {
            let b = rest.trim().trim_matches('"');
            if !b.is_empty() {
                return Some(b.to_string());
            }
        }
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn extract_header_param(header_val: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=\"");
    let idx = header_val.find(&prefix)?;
    let rest = &header_val[idx + prefix.len()..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn parse_multipart_restore(headers: &HeaderMap, body: &[u8]) -> Result<ParsedRestoreForm, String> {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| "Missing Content-Type header.".to_string())?;
    let boundary = extract_boundary(ct)
        .ok_or_else(|| "Expected multipart/form-data request.".to_string())?;

    let delimiter = format!("--{boundary}").into_bytes();
    let mut confirm = String::new();
    let mut filename: Option<String> = None;
    let mut file_bytes: Vec<u8> = Vec::new();

    let mut pos = match find_subslice(body, &delimiter) {
        Some(idx) => idx + delimiter.len(),
        None => return Err("Invalid multipart payload.".to_string()),
    };

    while pos < body.len() {
        // Closing boundary "--"
        if body[pos..].starts_with(b"--") {
            break;
        }
        // Strip CRLF or LF after delimiter
        if body[pos..].starts_with(b"\r\n") {
            pos += 2;
        } else if body[pos..].starts_with(b"\n") {
            pos += 1;
        }

        let next_rel = match find_subslice(&body[pos..], &delimiter) {
            Some(i) => i,
            None => break,
        };
        let mut part = &body[pos..pos + next_rel];
        pos += next_rel + delimiter.len();

        // Strip trailing CRLF or LF right before next boundary
        if part.ends_with(b"\r\n") {
            part = &part[..part.len() - 2];
        } else if part.ends_with(b"\n") {
            part = &part[..part.len() - 1];
        }

        // Split part headers from part body
        let (hdr_bytes, val_bytes) = if let Some(sep) = find_subslice(part, b"\r\n\r\n") {
            (&part[..sep], &part[sep + 4..])
        } else if let Some(sep) = find_subslice(part, b"\n\n") {
            (&part[..sep], &part[sep + 2..])
        } else {
            continue;
        };

        let hdr_str = String::from_utf8_lossy(hdr_bytes);
        let mut field_name: Option<String> = None;
        let mut part_filename: Option<String> = None;

        for line in hdr_str.lines() {
            if line
                .to_ascii_lowercase()
                .starts_with("content-disposition:")
            {
                field_name = extract_header_param(line, "name");
                part_filename = extract_header_param(line, "filename");
            }
        }

        match field_name.as_deref() {
            Some("confirm") => {
                confirm = String::from_utf8_lossy(val_bytes).to_string();
            }
            Some("backup_file") => {
                filename = part_filename;
                file_bytes = val_bytes.to_vec();
            }
            _ => {}
        }
    }

    Ok(ParsedRestoreForm {
        confirm,
        filename,
        file_bytes,
    })
}

// --- Restore workers ---

enum RestoreWorkerError {
    CorruptGzip,
    EmptyOrInvalidSql,
    SnapshotFailed(String),
    PsqlNotFound,
    PsqlFailed(String),
}

fn decompress_gzip_bytes(gz_bytes: Vec<u8>) -> Result<Vec<u8>, RestoreWorkerError> {
    let mut child = Command::new("gzip")
        .arg("-dc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| RestoreWorkerError::CorruptGzip)?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or(RestoreWorkerError::CorruptGzip)?;

    let writer = thread::spawn(move || {
        let _ = stdin.write_all(&gz_bytes);
    });

    let output = child
        .wait_with_output()
        .map_err(|_| RestoreWorkerError::CorruptGzip)?;
    let _ = writer.join();

    if !output.status.success() || output.stdout.is_empty() {
        return Err(RestoreWorkerError::CorruptGzip);
    }
    Ok(output.stdout)
}

fn resolve_snapshot_dir() -> PathBuf {
    if let Ok(custom) = env::var("PRE_RESTORE_BACKUP_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                return p;
            }
        }
    }
    let persist_dir = PathBuf::from("./persist/backups");
    if persist_dir.is_dir() {
        let probe = persist_dir.join(".write_probe");
        if fs::write(&probe, b"").is_ok() {
            let _ = fs::remove_file(&probe);
            return persist_dir;
        }
    }
    env::temp_dir()
}

fn sanitize_sql_for_restore(sql: &str) -> Vec<u8> {
    let mut out = String::with_capacity(sql.len());
    for line in sql.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("SET transaction_timeout = 0;") {
            continue;
        }
        out.push_str(line);
    }
    out.into_bytes()
}

fn execute_safe_restore(
    database_url: &str,
    raw_bytes: Vec<u8>,
    is_gzip: bool,
) -> Result<String, RestoreWorkerError> {
    // 1. Validate & decompress before touching the database
    let sql_bytes = if is_gzip {
        decompress_gzip_bytes(raw_bytes)?
    } else {
        raw_bytes
    };

    let sql_text =
        std::str::from_utf8(&sql_bytes).map_err(|_| RestoreWorkerError::EmptyOrInvalidSql)?;
    if sql_text.trim().is_empty() {
        return Err(RestoreWorkerError::EmptyOrInvalidSql);
    }
    let clean_sql_bytes = sanitize_sql_for_restore(sql_text);

    // 2. Automatic pre-restore safety snapshot
    let snapshot_gz = run_pg_dump_gzip(database_url).map_err(|err| match err {
        BackupWorkerError::PgDumpNotFound => {
            RestoreWorkerError::SnapshotFailed("pg_dump not found".to_string())
        }
        BackupWorkerError::GzipNotFound => {
            RestoreWorkerError::SnapshotFailed("gzip not found".to_string())
        }
        BackupWorkerError::Failed(m) => RestoreWorkerError::SnapshotFailed(m),
    })?;

    let snapshot_dir = resolve_snapshot_dir();
    let ts = Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let snapshot_path = snapshot_dir.join(format!("pre_restore_{ts}.sql.gz"));
    fs::write(&snapshot_path, &snapshot_gz).map_err(|err| {
        RestoreWorkerError::SnapshotFailed(format!(
            "Failed to write snapshot '{}': {err}",
            snapshot_path.display()
        ))
    })?;

    // 3. Execute atomic restore inside a single transaction with ON_ERROR_STOP=1
    let mut child = Command::new("psql")
        .arg("--single-transaction")
        .arg("-v")
        .arg("ON_ERROR_STOP=1")
        .arg("--dbname")
        .arg(database_url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                RestoreWorkerError::PsqlNotFound
            } else {
                RestoreWorkerError::PsqlFailed(format!("Failed to launch psql: {err}"))
            }
        })?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| RestoreWorkerError::PsqlFailed("Failed to open psql stdin".to_string()))?;

    let writer = thread::spawn(move || {
        let prefix =
            b"SET client_min_messages = warning;\nDROP SCHEMA public CASCADE;\nCREATE SCHEMA public;\n";
        let _ = stdin.write_all(prefix);
        let _ = stdin.write_all(&clean_sql_bytes);
    });

    let output = child
        .wait_with_output()
        .map_err(|err| RestoreWorkerError::PsqlFailed(format!("psql wait failed: {err}")))?;
    let _ = writer.join();

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let error_lines: Vec<&str> = stderr
            .lines()
            .filter(|l| l.contains("ERROR:") || l.contains("FATAL:"))
            .take(4)
            .collect();
        let brief = if !error_lines.is_empty() {
            error_lines.join(" | ")
        } else {
            stderr.lines().take(4).collect::<Vec<_>>().join(" | ")
        };
        return Err(RestoreWorkerError::PsqlFailed(if brief.is_empty() {
            format!("psql exited with {}", output.status)
        } else {
            brief
        }));
    }

    // Recycle all other pooled connections so SQLx re-fetches fresh schema & custom enum OIDs
    // on the next query without requiring a server restart.
    let _ = Command::new("psql")
        .arg("--dbname")
        .arg(database_url)
        .arg("-c")
        .arg("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid();")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    Ok(snapshot_path.display().to_string())
}

async fn restore_database_backup(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !user.is_admin() {
        return Err(AppError::Forbidden(tr.t("backup.forbidden").to_string()));
    }

    let parsed = match parse_multipart_restore(&headers, &body) {
        Ok(p) => p,
        Err(msg) => {
            return Ok(render_backup_page(
                StatusCode::BAD_REQUEST,
                user,
                tr,
                &msg,
                "",
            ));
        }
    };

    if parsed.confirm.trim() != "RESTORE" {
        return Ok(render_backup_page(
            StatusCode::BAD_REQUEST,
            user,
            tr,
            tr.t("backup.restore_err_confirm"),
            "",
        ));
    }

    let Some(filename) = parsed
        .filename
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return Ok(render_backup_page(
            StatusCode::BAD_REQUEST,
            user,
            tr,
            tr.t("backup.restore_err_no_file"),
            "",
        ));
    };

    if parsed.file_bytes.is_empty() {
        return Ok(render_backup_page(
            StatusCode::BAD_REQUEST,
            user,
            tr,
            tr.t("backup.restore_err_no_file"),
            "",
        ));
    }

    let lower_name = filename.to_ascii_lowercase();
    let is_gzip = if lower_name.ends_with(".sql.gz") {
        true
    } else if lower_name.ends_with(".sql") {
        false
    } else {
        return Ok(render_backup_page(
            StatusCode::BAD_REQUEST,
            user,
            tr,
            tr.t("backup.restore_err_ext"),
            "",
        ));
    };

    let database_url = match env::var("DATABASE_URL") {
        Ok(url) => url,
        Err(_) => {
            return Ok(render_backup_page(
                StatusCode::INTERNAL_SERVER_ERROR,
                user,
                tr,
                tr.t("backup.missing_db_url"),
                "",
            ));
        }
    };

    let raw_bytes = parsed.file_bytes;
    let restore_res =
        tokio::task::spawn_blocking(move || execute_safe_restore(&database_url, raw_bytes, is_gzip))
            .await
            .map_err(|e| {
                tracing::error!("Database restore worker task panicked: {}", e);
                AppError::Internal(tr.t("backup.restore_err_failed").to_string())
            })?;

    match restore_res {
        Ok(snapshot_path) => {
            // Ensure audit_logs table exists even if restoring an older dump, then log RESTORE
            // after connections have been recycled so the entry is preserved.
            if let Err(err) = audit::ensure_schema(&state.pool).await {
                tracing::warn!("Failed to ensure audit_logs schema after restore: {}", err);
            } else if let Err(err) = audit::log_event(
                &state.pool,
                Some(&user),
                "RESTORE",
                "database",
                None,
                &format!("Restored PostgreSQL database from '{filename}'"),
                None,
                Some(json!({
                    "filename": filename,
                    "pre_restore_snapshot": snapshot_path
                })),
                false,
            )
            .await
            {
                tracing::warn!("Failed to record RESTORE audit event: {}", err);
            }

            tracing::warn!(
                "Admin '{}' restored PostgreSQL database from '{}' (pre-restore snapshot: '{}')",
                user.username,
                filename,
                snapshot_path
            );
            let msg = format!("{} {}", tr.t("backup.restore_success"), snapshot_path);
            Ok(render_backup_page(StatusCode::OK, user, tr, "", &msg))
        }
        Err(RestoreWorkerError::CorruptGzip) => Ok(render_backup_page(
            StatusCode::BAD_REQUEST,
            user,
            tr,
            tr.t("backup.restore_err_corrupt_gz"),
            "",
        )),
        Err(RestoreWorkerError::EmptyOrInvalidSql) => Ok(render_backup_page(
            StatusCode::BAD_REQUEST,
            user,
            tr,
            tr.t("backup.restore_err_empty_sql"),
            "",
        )),
        Err(RestoreWorkerError::SnapshotFailed(detail)) => {
            tracing::error!("Pre-restore snapshot failed: {}", detail);
            Ok(render_backup_page(
                StatusCode::INTERNAL_SERVER_ERROR,
                user,
                tr,
                tr.t("backup.restore_err_snapshot"),
                "",
            ))
        }
        Err(RestoreWorkerError::PsqlNotFound) => {
            tracing::error!("psql executable not found in PATH");
            Ok(render_backup_page(
                StatusCode::INTERNAL_SERVER_ERROR,
                user,
                tr,
                tr.t("backup.restore_err_psql_missing"),
                "",
            ))
        }
        Err(RestoreWorkerError::PsqlFailed(detail)) => {
            tracing::error!("psql restore failed and rolled back: {}", detail);
            let msg = format!("{} {}", tr.t("backup.restore_err_failed"), detail);
            Ok(render_backup_page(
                StatusCode::BAD_REQUEST,
                user,
                tr,
                &msg,
                "",
            ))
        }
    }
}
