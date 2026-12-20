use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

#[derive(Debug)]
pub enum AppError {
    NotFound(String),
    BadRequest(String),
    Unauthorized(String),
    Forbidden(String),
    #[allow(dead_code)]
    Conflict(String),
    Database(sqlx::Error),
    Internal(String),
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        Self::Database(err)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
            AppError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg),
            AppError::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, msg),
            AppError::Forbidden(msg) => (StatusCode::FORBIDDEN, msg),
            AppError::Conflict(msg) => (StatusCode::CONFLICT, msg),
            AppError::Internal(msg) => {
                tracing::error!("Internal server error: {}", msg);
                (StatusCode::INTERNAL_SERVER_ERROR, msg)
            }
            AppError::Database(err) => map_sqlx_error(err),
        };

        (status, Json(json!({ "error": message }))).into_response()
    }
}

fn map_sqlx_error(err: sqlx::Error) -> (StatusCode, String) {
    if matches!(err, sqlx::Error::RowNotFound) {
        return (StatusCode::NOT_FOUND, "Resource not found.".to_string());
    }

    if let Some(db_err) = err.as_database_error() {
        let code = db_err.code().unwrap_or_default();
        match code.as_ref() {
            "23P01" => match db_err.constraint() {
                Some("no_employee_overlap") | Some("no_teacher_overlap") => (
                    StatusCode::CONFLICT,
                    "This employee is already scheduled in another classroom during this time window."
                        .to_string(),
                ),
                Some("no_classroom_overlap") => (
                    StatusCode::CONFLICT,
                    "This classroom is already booked during this time window.".to_string(),
                ),
                _ => (
                    StatusCode::CONFLICT,
                    "Scheduling conflict: overlapping time window.".to_string(),
                ),
            },
            "23505" => {
                let detail = db_err
                    .constraint()
                    .map(|c| format!(" ({c})"))
                    .unwrap_or_default();
                (
                    StatusCode::CONFLICT,
                    format!("A record with these unique values already exists{detail}."),
                )
            }
            "23503" => {
                let detail = db_err
                    .constraint()
                    .map(|c| format!(" ({c})"))
                    .unwrap_or_default();
                (
                    StatusCode::BAD_REQUEST,
                    format!("Referenced record does not exist or is still in use{detail}."),
                )
            }
            "23514" => {
                let detail = db_err
                    .constraint()
                    .map(|c| format!(" ({c})"))
                    .unwrap_or_default();
                (
                    StatusCode::BAD_REQUEST,
                    format!("Input violates constraint{detail}."),
                )
            }
            _ => {
                tracing::error!("Unhandled database error ({}): {}", code, db_err);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal database error.".to_string(),
                )
            }
        }
    } else {
        tracing::error!("Database error: {}", err);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal database error.".to_string(),
        )
    }
}
