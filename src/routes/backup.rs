use std::{
    env,
    io::ErrorKind,
    process::{Command, Stdio},
};

use axum::{
    http::{header, StatusCode},
    response::IntoResponse,
    routing::get,
    Extension, Router,
};
use chrono::Local;

use crate::{auth::AuthUser, errors::AppError, i18n::I18n, AppState};

pub fn router() -> Router<AppState> {
    Router::new().route(
        "/admin/backup",
        get(download_database_backup).post(download_database_backup),
    )
}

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
