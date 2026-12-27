use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Extension, Json, Router,
};
use rust_decimal::Decimal;

use crate::{
    audit,
    auth::AuthUser,
    errors::AppError,
    models::{CreateSubject, Subject, UpdateSubject},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/subjects", get(list_subjects).post(create_subject))
        .route(
            "/api/subjects/{id}",
            get(get_subject)
                .put(update_subject)
                .patch(update_subject)
                .delete(delete_subject),
        )
        .route("/api/subjects/{id}/edit", post(update_subject))
}

fn validate_category(value: &str) -> Result<String, AppError> {
    let upper = value.trim().to_uppercase();
    match upper.as_str() {
        "CLASSROOM" | "STAGE" | "ORIENTAMENTO" | "STARTUP" => Ok(upper),
        _ => Err(AppError::BadRequest(
            "category must be one of: CLASSROOM, STAGE, ORIENTAMENTO, STARTUP.".to_string(),
        )),
    }
}

async fn list_subjects(State(state): State<AppState>) -> Result<Json<Vec<Subject>>, AppError> {
    let subjects = sqlx::query_as::<_, Subject>(
        "SELECT id, name, description, default_hours, category
         FROM subjects
         ORDER BY
           CASE category
             WHEN 'CLASSROOM' THEN 1
             WHEN 'STAGE' THEN 2
             WHEN 'ORIENTAMENTO' THEN 3
             WHEN 'STARTUP' THEN 4
             ELSE 5
           END,
           id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(subjects))
}

async fn get_subject(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Subject>, AppError> {
    let subject = sqlx::query_as::<_, Subject>(
        "SELECT id, name, description, default_hours, category
         FROM subjects
         WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(subject))
}

async fn create_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<CreateSubject>,
) -> Result<(StatusCode, Json<Subject>), AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("Subject name is required.".to_string()));
    }
    let default_hours = payload.default_hours.unwrap_or(Decimal::ZERO);
    let category = match payload.category {
        Some(ref c) => validate_category(c)?,
        None => "CLASSROOM".to_string(),
    };

    let mut tx = state.pool.begin().await?;

    let subject = sqlx::query_as::<_, Subject>(
        "INSERT INTO subjects (name, description, default_hours, category)
         VALUES ($1, $2, $3, $4)
         RETURNING id, name, description, default_hours, category",
    )
    .bind(name)
    .bind(&payload.description)
    .bind(default_hours)
    .bind(&category)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "subject",
        Some(&subject.id.to_string()),
        &format!("Created subject '{}' ({})", subject.name, subject.category),
        None,
        serde_json::to_value(&subject).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(subject)))
}

async fn update_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateSubject>,
) -> Result<Json<Subject>, AppError> {
    let trimmed_name = match payload.name {
        Some(ref s) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(AppError::BadRequest("Subject name is required.".to_string()));
            }
            Some(t.to_string())
        }
        None => None,
    };
    let category = match payload.category {
        Some(ref c) => Some(validate_category(c)?),
        None => None,
    };
    let (set_desc, desc_val) = match payload.description {
        Some(v) => (true, v),
        None => (false, None),
    };

    let mut tx = state.pool.begin().await?;

    let old_subject = sqlx::query_as::<_, Subject>(
        "SELECT id, name, description, default_hours, category
         FROM subjects
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let subject = sqlx::query_as::<_, Subject>(
        "UPDATE subjects
         SET name          = COALESCE($1, name),
             description   = CASE WHEN $2 THEN $3 ELSE description END,
             default_hours = COALESCE($4, default_hours),
             category      = COALESCE($5, category)
         WHERE id = $6
         RETURNING id, name, description, default_hours, category",
    )
    .bind(&trimmed_name)
    .bind(set_desc)
    .bind(&desc_val)
    .bind(payload.default_hours)
    .bind(&category)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "subject",
        Some(&subject.id.to_string()),
        &format!("Updated subject '{}'", subject.name),
        serde_json::to_value(&old_subject).ok(),
        serde_json::to_value(&subject).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(subject))
}

async fn delete_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, Subject>(
        "DELETE FROM subjects
         WHERE id = $1
         RETURNING id, name, description, default_hours, category",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Subject {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "subject",
        Some(&deleted.id.to_string()),
        &format!("Deleted subject '{}'", deleted.name),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}
