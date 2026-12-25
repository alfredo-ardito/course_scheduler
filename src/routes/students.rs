use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Extension, Json, Router,
};

use crate::{
    audit,
    auth::AuthUser,
    errors::AppError,
    models::{CreateStudent, Student, UpdateStudent},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/students", get(list_students).post(create_student))
        .route(
            "/api/students/{id}",
            get(get_student)
                .put(update_student)
                .patch(update_student)
                .delete(delete_student),
        )
}

async fn list_students(State(state): State<AppState>) -> Result<Json<Vec<Student>>, AppError> {
    let students = sqlx::query_as::<_, Student>(
        "SELECT id, first_name, last_name, email, phone
         FROM students
         ORDER BY last_name, first_name, id",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(students))
}

async fn get_student(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Student>, AppError> {
    let student = sqlx::query_as::<_, Student>(
        "SELECT id, first_name, last_name, email, phone
         FROM students
         WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(student))
}

async fn create_student(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<CreateStudent>,
) -> Result<(StatusCode, Json<Student>), AppError> {
    let first_name = payload.first_name.trim();
    let last_name = payload.last_name.trim();
    if first_name.is_empty() || last_name.is_empty() {
        return Err(AppError::BadRequest(
            "First name and last name are required.".to_string(),
        ));
    }
    let email = payload
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let phone = payload
        .phone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut tx = state.pool.begin().await?;

    let student = sqlx::query_as::<_, Student>(
        "INSERT INTO students (first_name, last_name, email, phone)
         VALUES ($1, $2, $3, $4)
         RETURNING id, first_name, last_name, email, phone",
    )
    .bind(first_name)
    .bind(last_name)
    .bind(&email)
    .bind(&phone)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "student",
        Some(&student.id.to_string()),
        &format!("Created student '{} {}'", student.first_name, student.last_name),
        None,
        serde_json::to_value(&student).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(student)))
}

async fn update_student(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateStudent>,
) -> Result<Json<Student>, AppError> {
    let first_name = payload
        .first_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let last_name = payload
        .last_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut tx = state.pool.begin().await?;

    let old_student = sqlx::query_as::<_, Student>(
        "SELECT id, first_name, last_name, email, phone
         FROM students
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let student = sqlx::query_as::<_, Student>(
        "UPDATE students
         SET first_name = COALESCE($1, first_name),
             last_name  = COALESCE($2, last_name),
             email      = CASE WHEN $3::TEXT IS NULL THEN email ELSE NULLIF(BTRIM($3), '') END,
             phone      = CASE WHEN $4::TEXT IS NULL THEN phone ELSE NULLIF(BTRIM($4), '') END
         WHERE id = $5
         RETURNING id, first_name, last_name, email, phone",
    )
    .bind(&first_name)
    .bind(&last_name)
    .bind(&payload.email)
    .bind(&payload.phone)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "student",
        Some(&student.id.to_string()),
        &format!("Updated student '{} {}'", student.first_name, student.last_name),
        serde_json::to_value(&old_student).ok(),
        serde_json::to_value(&student).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(student))
}

async fn delete_student(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, Student>(
        "DELETE FROM students
         WHERE id = $1
         RETURNING id, first_name, last_name, email, phone",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Student {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "student",
        Some(&deleted.id.to_string()),
        &format!("Deleted student '{} {}'", deleted.first_name, deleted.last_name),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}
