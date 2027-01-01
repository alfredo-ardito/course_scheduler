use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Extension, Json, Router,
};
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::{
    audit,
    auth::AuthUser,
    errors::AppError,
    i18n::I18n,
    models::{CreateSubject, Subject, UpdateSubject},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/subjects", get(list_subjects).post(create_subject))
        .route("/api/subjects/quick-create", post(quick_create_subject))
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

#[derive(Debug, Deserialize)]
struct QuickCreateSubjectRequest {
    name: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

async fn quick_create_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<QuickCreateSubjectRequest>,
) -> Result<(StatusCode, Json<Subject>), AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            tr.t("qc.subject_name_required").to_string(),
        ));
    }
    let category = match payload.category.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => validate_category(c)?,
        None => "CLASSROOM".to_string(),
    };
    let description = payload
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let mut tx = state.pool.begin().await?;

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM subjects WHERE LOWER(BTRIM(name)) = LOWER($1))",
    )
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;

    if exists {
        return Err(AppError::Conflict(
            tr.t("qc.subject_duplicate").replace("{name}", name),
        ));
    }

    let subject = sqlx::query_as::<_, Subject>(
        "INSERT INTO subjects (name, description, default_hours, category)
         VALUES ($1, $2, $3, $4)
         RETURNING id, name, description, default_hours, category",
    )
    .bind(name)
    .bind(&description)
    .bind(Decimal::ZERO)
    .bind(&category)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "subject",
        Some(&subject.id.to_string()),
        &format!("Quick-created subject '{}' ({})", subject.name, subject.category),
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
    Extension(tr): Extension<I18n>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM subjects WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Subject {id} not found.")));
    }

    let (courses_count, lessons_count, teachers_count): (i64, i64, i64) = sqlx::query_as(
        "SELECT
             (SELECT COUNT(*) FROM course_subjects WHERE subject_id = $1) AS courses_count,
             (SELECT COUNT(*) FROM schedule_entries WHERE subject_id = $2) AS lessons_count,
             (SELECT COUNT(*) FROM employee_subjects WHERE subject_id = $1) AS teachers_count",
    )
    .bind(i64::from(id))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    if courses_count > 0 || lessons_count > 0 || teachers_count > 0 {
        let mut parts: Vec<String> = Vec::new();
        if courses_count > 0 {
            parts.push(
                tr.t("subj.in_use_courses_tpl")
                    .replace("{n}", &courses_count.to_string()),
            );
        }
        if lessons_count > 0 {
            parts.push(
                tr.t("subj.in_use_lessons_tpl")
                    .replace("{n}", &lessons_count.to_string()),
            );
        }
        if teachers_count > 0 {
            parts.push(
                tr.t("subj.in_use_teachers_tpl")
                    .replace("{n}", &teachers_count.to_string()),
            );
        }
        let msg = tr
            .t("subj.cannot_delete_tpl")
            .replace("{items}", &parts.join(", "));
        return Err(AppError::Conflict(msg));
    }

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
