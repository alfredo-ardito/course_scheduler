use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};

use crate::{
    errors::AppError,
    models::{Classroom, CreateClassroom, UpdateClassroom},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/classrooms",
            get(list_classrooms).post(create_classroom),
        )
        .route(
            "/api/classrooms/{id}",
            get(get_classroom)
                .put(update_classroom)
                .patch(update_classroom)
                .delete(delete_classroom),
        )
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
    Json(payload): Json<CreateClassroom>,
) -> Result<(StatusCode, Json<Classroom>), AppError> {
    let classroom = sqlx::query_as::<_, Classroom>(
        "INSERT INTO classrooms (name, capacity, location)
         VALUES ($1, $2, $3)
         RETURNING id, name, capacity, location",
    )
    .bind(&payload.name)
    .bind(payload.capacity)
    .bind(&payload.location)
    .fetch_one(&state.pool)
    .await?;

    Ok((StatusCode::CREATED, Json(classroom)))
}

async fn update_classroom(
    State(state): State<AppState>,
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
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(classroom))
}

async fn delete_classroom(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let result = sqlx::query("DELETE FROM classrooms WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Classroom {id} not found.")));
    }

    Ok(StatusCode::NO_CONTENT)
}
