use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Extension, Json, Router,
};
use serde::Deserialize;

use crate::{
    audit,
    auth::AuthUser,
    errors::AppError,
    i18n::I18n,
    models::{Classroom, CreateClassroom, UpdateClassroom},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/classrooms",
            get(list_classrooms).post(create_classroom),
        )
        .route("/api/classrooms/quick-create", post(quick_create_classroom))
        .route(
            "/api/classrooms/{id}",
            get(get_classroom)
                .put(update_classroom)
                .patch(update_classroom)
                .delete(delete_classroom),
        )
        .route("/api/classrooms/{id}/edit", post(update_classroom))
}

async fn list_classrooms(State(state): State<AppState>) -> Result<Json<Vec<Classroom>>, AppError> {
    let classrooms = sqlx::query_as::<_, Classroom>(
        "SELECT id, name, capacity, location
         FROM classrooms
         ORDER BY name, id",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(classrooms))
}

async fn get_classroom(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Classroom>, AppError> {
    let classroom = sqlx::query_as::<_, Classroom>(
        "SELECT id, name, capacity, location
         FROM classrooms
         WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(classroom))
}

async fn create_classroom(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<CreateClassroom>,
) -> Result<(StatusCode, Json<Classroom>), AppError> {
    let mut tx = state.pool.begin().await?;

    let classroom = sqlx::query_as::<_, Classroom>(
        "INSERT INTO classrooms (name, capacity, location)
         VALUES ($1, $2, $3)
         RETURNING id, name, capacity, location",
    )
    .bind(&payload.name)
    .bind(payload.capacity)
    .bind(&payload.location)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "classroom",
        Some(&classroom.id.to_string()),
        &format!("Created classroom '{}'", classroom.name),
        None,
        serde_json::to_value(&classroom).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(classroom)))
}

#[derive(Debug, Deserialize)]
struct QuickCreateClassroomRequest {
    name: String,
    #[serde(default, alias = "seats")]
    capacity: Option<i32>,
    #[serde(default)]
    location: Option<String>,
}

async fn quick_create_classroom(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<QuickCreateClassroomRequest>,
) -> Result<(StatusCode, Json<Classroom>), AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            tr.t("qc.classroom_name_required").to_string(),
        ));
    }
    if let Some(cap) = payload.capacity {
        if cap <= 0 {
            return Err(AppError::BadRequest(
                tr.t("qc.classroom_capacity_invalid").to_string(),
            ));
        }
    }
    let location = payload
        .location
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let mut tx = state.pool.begin().await?;

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM classrooms WHERE LOWER(BTRIM(name)) = LOWER($1))",
    )
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;

    if exists {
        return Err(AppError::Conflict(
            tr.t("qc.classroom_duplicate").replace("{name}", name),
        ));
    }

    let classroom = sqlx::query_as::<_, Classroom>(
        "INSERT INTO classrooms (name, capacity, location)
         VALUES ($1, $2, $3)
         RETURNING id, name, capacity, location",
    )
    .bind(name)
    .bind(payload.capacity)
    .bind(&location)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "classroom",
        Some(&classroom.id.to_string()),
        &format!("Quick-created classroom '{}'", classroom.name),
        None,
        serde_json::to_value(&classroom).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(classroom)))
}

async fn update_classroom(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateClassroom>,
) -> Result<Json<Classroom>, AppError> {
    let trimmed_name = match payload.name {
        Some(ref s) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(AppError::BadRequest(
                    "Classroom name is required.".to_string(),
                ));
            }
            Some(t.to_string())
        }
        None => None,
    };

    if let Some(Some(cap)) = payload.capacity {
        if cap <= 0 {
            return Err(AppError::BadRequest(
                "Capacity must be greater than 0.".to_string(),
            ));
        }
    }

    let (set_capacity, capacity_val) = match payload.capacity {
        Some(v) => (true, v),
        None => (false, None),
    };
    let (set_location, location_val) = match payload.location {
        Some(v) => (
            true,
            v.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
        ),
        None => (false, None),
    };

    let mut tx = state.pool.begin().await?;

    let old_classroom = sqlx::query_as::<_, Classroom>(
        "SELECT id, name, capacity, location
         FROM classrooms
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let classroom = sqlx::query_as::<_, Classroom>(
        "UPDATE classrooms
         SET name     = COALESCE($1, name),
             capacity = CASE WHEN $2 THEN $3 ELSE capacity END,
             location = CASE WHEN $4 THEN $5 ELSE location END
         WHERE id = $6
         RETURNING id, name, capacity, location",
    )
    .bind(&trimmed_name)
    .bind(set_capacity)
    .bind(capacity_val)
    .bind(set_location)
    .bind(&location_val)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "classroom",
        Some(&classroom.id.to_string()),
        &format!("Updated classroom '{}'", classroom.name),
        serde_json::to_value(&old_classroom).ok(),
        serde_json::to_value(&classroom).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(classroom))
}

async fn delete_classroom(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, Classroom>(
        "DELETE FROM classrooms
         WHERE id = $1
         RETURNING id, name, capacity, location",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Classroom {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "classroom",
        Some(&deleted.id.to_string()),
        &format!("Deleted classroom '{}'", deleted.name),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}
