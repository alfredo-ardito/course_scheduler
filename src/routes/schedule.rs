use std::collections::{HashMap, HashSet};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{delete, get},
    Json, Router,
};
use chrono::NaiveTime;
use rust_decimal::Decimal;
use sqlx::FromRow;

use crate::{
    errors::AppError,
    models::{
        AvailabilityQuery, AvailabilityResponse, Classroom, ClassroomAvailability,
        CreateScheduleEntry, Employee, EmployeeAvailability, ScheduleEntry, ScheduleEntryView,
        ScheduleQuery,
    },
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/schedule", get(list_schedule).post(create_schedule_entry))
        .route("/api/schedule/{id}", delete(delete_schedule_entry))
        .route("/api/availability", get(check_availability))
}

async fn list_schedule(
    State(state): State<AppState>,
    Query(query): Query<ScheduleQuery>,
) -> Result<Json<Vec<ScheduleEntryView>>, AppError> {
    let entries = sqlx::query_as::<_, ScheduleEntryView>(
        "SELECT
             se.id,
             se.course_id,
             c.name AS course_name,
             se.employee_id,
             e.first_name || ' ' || e.last_name AS employee_name,
             e.color_code AS employee_color,
             se.subject_id,
             s.name AS subject_name,
             se.classroom_id,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             se.notes
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN employees e ON e.id = se.employee_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE ($1::INT IS NULL OR se.course_id = $1)
           AND ($2::DATE IS NULL OR se.lesson_date >= $2)
           AND ($3::DATE IS NULL OR se.lesson_date <= $3)
         ORDER BY se.lesson_date, se.start_time, se.id",
    )
    .bind(query.course_id)
    .bind(query.from)
    .bind(query.to)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(entries))
}

async fn create_schedule_entry(
    State(state): State<AppState>,
    Json(payload): Json<CreateScheduleEntry>,
) -> Result<(StatusCode, Json<ScheduleEntry>), AppError> {
    if payload.end_time <= payload.start_time {
        return Err(AppError::BadRequest(
            "end_time must be after start_time.".to_string(),
        ));
    }

    let hours_count = match payload.hours_count {
        Some(h) => h,
        None => {
            let secs = (payload.end_time - payload.start_time).num_seconds();
            (Decimal::from(secs) / Decimal::from(3600)).round_dp(2)
        }
    };

    let entry = sqlx::query_as::<_, ScheduleEntry>(
        "INSERT INTO schedule_entries (
             course_id, employee_id, subject_id, classroom_id,
             lesson_date, start_time, end_time, hours_count, notes
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         RETURNING id, course_id, employee_id, subject_id, classroom_id,
                   lesson_date, start_time, end_time, hours_count, notes",
    )
    .bind(payload.course_id)
    .bind(payload.employee_id)
    .bind(payload.subject_id)
    .bind(payload.classroom_id)
    .bind(payload.lesson_date)
    .bind(payload.start_time)
    .bind(payload.end_time)
    .bind(hours_count)
    .bind(&payload.notes)
    .fetch_one(&state.pool)
    .await?;

    Ok((StatusCode::CREATED, Json(entry)))
}

async fn delete_schedule_entry(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let result = sqlx::query("DELETE FROM schedule_entries WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Schedule entry {id} not found.")));
    }

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, FromRow)]
struct ConflictRow {
    employee_id: i32,
    classroom_id: i32,
    course_name: String,
    classroom_name: String,
    employee_name: String,
    start_time: NaiveTime,
    end_time: NaiveTime,
}

async fn check_availability(
    State(state): State<AppState>,
    Query(query): Query<AvailabilityQuery>,
) -> Result<Json<AvailabilityResponse>, AppError> {
    if query.end_time <= query.start_time {
        return Err(AppError::BadRequest(
            "end_time must be after start_time.".to_string(),
        ));
    }

    let conflicts = sqlx::query_as::<_, ConflictRow>(
        "SELECT
             se.employee_id,
             se.classroom_id,
             c.name AS course_name,
             cl.name AS classroom_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             se.start_time,
             se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         JOIN employees e ON e.id = se.employee_id
         WHERE se.lesson_range && tsrange($1::date + $2::time, $1::date + $3::time, '[)')
         ORDER BY se.start_time, se.id",
    )
    .bind(query.date)
    .bind(query.start_time)
    .bind(query.end_time)
    .fetch_all(&state.pool)
    .await?;

    let mut employee_conflicts: HashMap<i32, Vec<String>> = HashMap::new();
    let mut classroom_conflicts: HashMap<i32, Vec<String>> = HashMap::new();

    for c in conflicts {
        let time_window = format!(
            "{}-{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        employee_conflicts
            .entry(c.employee_id)
            .or_default()
            .push(format!(
                "{} in {} ({})",
                c.course_name, c.classroom_name, time_window
            ));
        classroom_conflicts
            .entry(c.classroom_id)
            .or_default()
            .push(format!(
                "{} with {} ({})",
                c.course_name, c.employee_name, time_window
            ));
    }

    let employees = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         ORDER BY last_name, first_name, id",
    )
    .fetch_all(&state.pool)
    .await?;

    let classrooms = sqlx::query_as::<_, Classroom>(
        "SELECT id, name, capacity, location
         FROM classrooms
         ORDER BY name, id",
    )
    .fetch_all(&state.pool)
    .await?;

    let qualified_employee_ids: HashSet<i64> = match query.subject_id {
        Some(sid) => {
            let ids: Vec<i64> = sqlx::query_scalar(
                "SELECT employee_id FROM employee_subjects WHERE subject_id = $1",
            )
            .bind(i64::from(sid))
            .fetch_all(&state.pool)
            .await?;
            ids.into_iter().collect()
        }
        None => HashSet::new(),
    };

    let mut employee_availability: Vec<EmployeeAvailability> = employees
        .into_iter()
        .map(|employee| {
            let conflict_info = employee_conflicts
                .remove(&employee.id)
                .map(|list| list.join("; "));
            let available = conflict_info.is_none();
            let teaches_subject = query.subject_id.is_some()
                && qualified_employee_ids.contains(&i64::from(employee.id));
            EmployeeAvailability {
                employee,
                available,
                conflict_info,
                teaches_subject,
            }
        })
        .collect();

    if query.subject_id.is_some() {
        employee_availability.sort_by(|a, b| b.teaches_subject.cmp(&a.teaches_subject));
    }

    let classroom_availability = classrooms
        .into_iter()
        .map(|classroom| {
            let conflict_info = classroom_conflicts
                .remove(&classroom.id)
                .map(|list| list.join("; "));
            let available = conflict_info.is_none();
            ClassroomAvailability {
                classroom,
                available,
                conflict_info,
            }
        })
        .collect();

    Ok(Json(AvailabilityResponse {
        date: query.date,
        start_time: query.start_time,
        end_time: query.end_time,
        employees: employee_availability,
        classrooms: classroom_availability,
    }))
}
