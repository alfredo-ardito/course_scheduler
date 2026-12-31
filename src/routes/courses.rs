use std::collections::{HashMap, HashSet};

use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::{delete, get, post},
    Extension, Form, Json, Router,
};
use chrono::{Datelike, Duration, NaiveDate, NaiveTime};
use rust_decimal::{prelude::ToPrimitive, Decimal};
use serde::Deserialize;
use serde_json::json;
use sqlx::{FromRow, PgPool};

use crate::{
    audit,
    auth::AuthUser,
    errors::AppError,
    history,
    i18n::{format_date_it, I18n},
    models::{
        AutoDistributeResponse, BulkScheduleRequest, BulkScheduleResponse, ClearScheduleResponse,
        Course, CourseDetail, CourseHostCompany, CourseHostCompanyView,
        CourseScheduledEmployeeOption, CourseSubject, CourseSubjectProgress, CourseWithProgress,
        CreateCourse, DeleteRangeRequest, DeleteRangeResponse, DeleteRangeSubjectSummary,
        EnrollStudentRequest, Enrollment, Holiday, LinkCourseSubjectRequest,
        LinkHostCompanyRequest, ProjectedEndDate, ReplaceEmployeeRequest, ReplaceEmployeeResponse,
        ScheduleEntryView, ShiftBlockRequest, ShiftBlockResponse, ShiftCourseStartRequest,
        ShiftCourseStartResponse, Student, UpdateCourse,
        UpdateCourseSubjectRequest, UpdateTimesRequest, UpdateTimesResponse,
    },
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/courses", get(list_courses).post(create_course))
        .route(
            "/api/courses/{id}",
            get(get_course)
                .put(update_course)
                .patch(update_course)
                .delete(delete_course),
        )
        .route(
            "/api/courses/{id}/projected-end-date",
            get(get_projected_end_date),
        )
        .route(
            "/api/courses/{id}/enrollments",
            get(list_enrollments).post(enroll_student),
        )
        .route(
            "/api/courses/{id}/enrollments/{student_id}",
            delete(unenroll_student),
        )
        .route(
            "/api/courses/{id}/host-companies",
            get(list_course_host_companies).post(link_host_company),
        )
        .route(
            "/api/courses/{id}/host-companies/{host_company_id}",
            delete(unlink_host_company),
        )
        .route(
            "/api/courses/{id}/subjects",
            get(list_course_subjects).post(link_course_subject),
        )
        .route(
            "/api/courses/{id}/subjects/{subject_id}",
            axum::routing::put(update_course_subject)
                .patch(update_course_subject)
                .delete(unlink_course_subject),
        )
        .route(
            "/api/courses/{id}/auto-distribute",
            post(auto_distribute_course),
        )
        .route(
            "/api/courses/{id}/schedule",
            delete(clear_course_schedule),
        )
        .route(
            "/api/courses/{id}/schedule/bulk",
            post(bulk_schedule_course),
        )
        .route(
            "/api/courses/{id}/schedule/shift-block",
            post(shift_block_course),
        )
        .route(
            "/api/courses/{id}/schedule/shift-start",
            post(shift_course_start),
        )
        .route(
            "/api/courses/{id}/schedule/delete-range",
            post(delete_range_course),
        )
        .route(
            "/api/courses/{id}/schedule/update-times",
            post(update_times_course),
        )
        .route(
            "/api/courses/{id}/scheduled-employees",
            get(list_course_scheduled_employees),
        )
        .route(
            "/api/courses/{id}/schedule/replace-employee",
            post(replace_employee_course),
        )
        .route("/api/courses/{id}/export/csv", get(export_course_csv))
        .route("/courses/{id}/clone", post(clone_course))
}

fn validate_active_weekdays(weekdays: &[i32]) -> Result<(), AppError> {
    if weekdays.is_empty() {
        return Err(AppError::BadRequest(
            "active_weekdays must contain at least one weekday (1=Mon..7=Sun).".to_string(),
        ));
    }
    if weekdays.iter().any(|&d| !(1..=7).contains(&d)) {
        return Err(AppError::BadRequest(
            "active_weekdays values must be ISO weekdays between 1 (Monday) and 7 (Sunday)."
                .to_string(),
        ));
    }
    Ok(())
}

pub async fn calculate_projected_end_date(
    pool: &PgPool,
    start_date: NaiveDate,
    total_hours: Decimal,
    daily_hours: Decimal,
    active_weekdays: &[i32],
) -> Result<ProjectedEndDate, AppError> {
    validate_active_weekdays(active_weekdays)?;

    if daily_hours <= Decimal::ZERO || total_hours <= Decimal::ZERO {
        return Err(AppError::BadRequest(
            "total_hours and daily_hours must be greater than zero.".to_string(),
        ));
    }

    let all_holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(pool)
    .await?;

    let active_set: HashSet<i32> = active_weekdays.iter().copied().collect();

    let mut current_date = start_date;
    let mut accumulated_hours = Decimal::ZERO;
    let mut total_lesson_days = 0_i32;
    let mut holidays_skipped = 0_i32;

    const MAX_DAYS: i32 = 36_500;
    for _ in 0..MAX_DAYS {
        let iso_weekday = current_date.weekday().number_from_monday() as i32;
        if active_set.contains(&iso_weekday) {
            let is_holiday = all_holidays.iter().any(|h| h.matches_date(current_date));
            if is_holiday {
                holidays_skipped += 1;
            } else {
                total_lesson_days += 1;
                accumulated_hours += daily_hours;
                if accumulated_hours >= total_hours {
                    return Ok(ProjectedEndDate {
                        start_date,
                        projected_end_date: current_date,
                        total_lesson_days,
                        holidays_skipped,
                    });
                }
            }
        }
        current_date += Duration::days(1);
    }

    Err(AppError::Internal(
        "Unable to compute projected end date within reasonable timeframe.".to_string(),
    ))
}

fn sanitize_optional_hex_color(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let valid = trimmed.starts_with('#')
        && (trimmed.len() == 4 || trimmed.len() == 7)
        && trimmed[1..].chars().all(|c| c.is_ascii_hexdigit());
    if !valid {
        return Err(AppError::BadRequest(
            "color_code must be a valid hex color such as #2563eb.".to_string(),
        ));
    }
    Ok(Some(trimmed.to_ascii_lowercase()))
}

async fn fetch_course_with_progress(
    pool: &PgPool,
    id: i32,
) -> Result<CourseWithProgress, AppError> {
    let course = sqlx::query_as::<_, CourseWithProgress>(
        "SELECT
             c.id,
             c.name,
             c.description,
             c.total_hours,
             c.classroom_hours,
             c.stage_hours,
             c.start_date,
             c.session_type,
             c.daily_start_time,
             c.daily_hours,
             c.classroom_id,
             c.active_weekdays,
             c.parent_course_id,
             c.color_code,
             cp.scheduled_hours,
             cp.remaining_hours
         FROM courses c
         JOIN course_progress cp ON cp.course_id = c.id
         WHERE c.id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;

    Ok(course)
}

async fn list_courses(
    State(state): State<AppState>,
) -> Result<Json<Vec<CourseWithProgress>>, AppError> {
    let courses = sqlx::query_as::<_, CourseWithProgress>(
        "SELECT
             c.id,
             c.name,
             c.description,
             c.total_hours,
             c.classroom_hours,
             c.stage_hours,
             c.start_date,
             c.session_type,
             c.daily_start_time,
             c.daily_hours,
             c.classroom_id,
             c.active_weekdays,
             c.parent_course_id,
             c.color_code,
             cp.scheduled_hours,
             cp.remaining_hours
         FROM courses c
         JOIN course_progress cp ON cp.course_id = c.id
         ORDER BY c.start_date, c.id",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(courses))
}

async fn get_course(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<CourseDetail>, AppError> {
    let course = fetch_course_with_progress(&state.pool, id).await?;
    let projection = calculate_projected_end_date(
        &state.pool,
        course.start_date,
        course.total_hours,
        course.daily_hours,
        &course.active_weekdays,
    )
    .await?;

    Ok(Json(CourseDetail {
        course,
        projected_end_date: projection.projected_end_date,
        total_lesson_days: projection.total_lesson_days,
        holidays_skipped: projection.holidays_skipped,
    }))
}

async fn get_projected_end_date(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<ProjectedEndDate>, AppError> {
    let course = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    let projection = calculate_projected_end_date(
        &state.pool,
        course.start_date,
        course.total_hours,
        course.daily_hours,
        &course.active_weekdays,
    )
    .await?;

    Ok(Json(projection))
}

pub async fn ensure_course_subjects_schema(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS course_subjects (
             course_id BIGINT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
             subject_id BIGINT NOT NULL REFERENCES subjects(id) ON DELETE CASCADE,
             required_hours NUMERIC(6, 2) NOT NULL CHECK (required_hours > 0),
             PRIMARY KEY (course_id, subject_id)
         )",
    )
    .execute(pool)
    .await?;

    // Backfill course_subjects from existing schedule_entries so legacy courses retain their subjects
    sqlx::query(
        "INSERT INTO course_subjects (course_id, subject_id, required_hours)
         SELECT se.course_id::BIGINT,
                se.subject_id::BIGINT,
                GREATEST(COALESCE(SUM(se.hours_count), 0), COALESCE(s.default_hours, 1), 1)
         FROM schedule_entries se
         JOIN subjects s ON s.id = se.subject_id
         LEFT JOIN course_subjects cs
           ON cs.course_id = se.course_id AND cs.subject_id = se.subject_id
         WHERE cs.course_id IS NULL
         GROUP BY se.course_id, se.subject_id, s.default_hours
         ON CONFLICT (course_id, subject_id) DO NOTHING",
    )
    .execute(pool)
    .await?;

    Ok(())
}

async fn create_course(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<CreateCourse>,
) -> Result<(StatusCode, Json<Course>), AppError> {
    if payload.name.trim().is_empty() {
        return Err(AppError::BadRequest("Course name is required.".to_string()));
    }
    if payload.total_hours <= Decimal::ZERO {
        return Err(AppError::BadRequest(
            "Total hours must be greater than 0.".to_string(),
        ));
    }
    if payload.daily_hours <= Decimal::ZERO {
        return Err(AppError::BadRequest(
            "Daily hours must be greater than 0.".to_string(),
        ));
    }
    if let Some(ch) = payload.classroom_hours {
        if ch < Decimal::ZERO {
            return Err(AppError::BadRequest(
                "Classroom hours cannot be negative.".to_string(),
            ));
        }
    }
    let stage_hours = payload.stage_hours.unwrap_or(Decimal::ZERO);
    if stage_hours < Decimal::ZERO {
        return Err(AppError::BadRequest(
            "Stage hours cannot be negative.".to_string(),
        ));
    }

    let active_weekdays = payload.active_weekdays.unwrap_or_else(|| vec![1, 2, 3, 4, 5]);
    validate_active_weekdays(&active_weekdays)?;
    let color_code = sanitize_optional_hex_color(payload.color_code.as_deref())?;

    let mut tx = state.pool.begin().await?;

    let course = sqlx::query_as::<_, Course>(
        "INSERT INTO courses (
             name, description, total_hours, classroom_hours, stage_hours,
             start_date, session_type, daily_start_time, daily_hours,
             classroom_id, active_weekdays, parent_course_id, color_code
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         RETURNING id, name, description, total_hours, classroom_hours, stage_hours,
                   start_date, session_type, daily_start_time, daily_hours,
                   classroom_id, active_weekdays, parent_course_id, color_code",
    )
    .bind(payload.name.trim())
    .bind(&payload.description)
    .bind(payload.total_hours)
    .bind(payload.classroom_hours)
    .bind(stage_hours)
    .bind(payload.start_date)
    .bind(payload.session_type)
    .bind(payload.daily_start_time)
    .bind(payload.daily_hours)
    .bind(payload.classroom_id)
    .bind(&active_weekdays)
    .bind(payload.parent_course_id)
    .bind(&color_code)
    .fetch_one(&mut *tx)
    .await?;

    let mut assigned_subjects_log: Vec<serde_json::Value> = Vec::new();
    let mut seen_subject_ids: HashSet<i64> = HashSet::new();
    if !payload.subjects.is_empty() {
        for item in &payload.subjects {
            if item.subject_id <= 0 {
                continue;
            }
            if item.target_hours <= Decimal::ZERO {
                return Err(AppError::BadRequest(
                    "Each assigned subject must have hours greater than 0.".to_string(),
                ));
            }
            if seen_subject_ids.insert(item.subject_id) {
                let res = sqlx::query(
                    "INSERT INTO course_subjects (course_id, subject_id, required_hours)
                     SELECT $1, s.id, $3
                     FROM subjects s
                     WHERE s.id = $2
                     ON CONFLICT (course_id, subject_id)
                     DO UPDATE SET required_hours = EXCLUDED.required_hours",
                )
                .bind(i64::from(course.id))
                .bind(item.subject_id)
                .bind(item.target_hours)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    assigned_subjects_log.push(json!({
                        "subject_id": item.subject_id,
                        "target_hours": item.target_hours,
                    }));
                }
            }
        }
    } else {
        for sid in payload.subject_ids {
            if sid > 0 && seen_subject_ids.insert(sid) {
                let res = sqlx::query(
                    "INSERT INTO course_subjects (course_id, subject_id, required_hours)
                     SELECT $1, s.id, GREATEST(COALESCE(s.default_hours, 1), 1)
                     FROM subjects s
                     WHERE s.id = $2
                     ON CONFLICT (course_id, subject_id) DO NOTHING",
                )
                .bind(i64::from(course.id))
                .bind(sid)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    assigned_subjects_log.push(json!({ "subject_id": sid }));
                }
            }
        }
    }

    let mut audit_after = serde_json::to_value(&course).ok();
    if !assigned_subjects_log.is_empty() {
        if let Some(serde_json::Value::Object(ref mut map)) = audit_after {
            map.insert("subjects".to_string(), json!(assigned_subjects_log));
        }
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "course",
        Some(&course.id.to_string()),
        &format!(
            "Created course '{}' ({}h, start {})",
            course.name,
            course.total_hours,
            format_date_it(course.start_date)
        ),
        None,
        audit_after,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(course)))
}

async fn update_course(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateCourse>,
) -> Result<Json<Course>, AppError> {
    if let Some(ref name) = payload.name {
        if name.trim().is_empty() {
            return Err(AppError::BadRequest("Course name is required.".to_string()));
        }
    }
    if let Some(total_hours) = payload.total_hours {
        if total_hours <= Decimal::ZERO {
            return Err(AppError::BadRequest(
                "Total hours must be greater than 0.".to_string(),
            ));
        }
    }
    if let Some(daily_hours) = payload.daily_hours {
        if daily_hours <= Decimal::ZERO {
            return Err(AppError::BadRequest(
                "Daily hours must be greater than 0.".to_string(),
            ));
        }
    }
    if let Some(Some(ch)) = payload.classroom_hours {
        if ch < Decimal::ZERO {
            return Err(AppError::BadRequest(
                "Classroom hours cannot be negative.".to_string(),
            ));
        }
    }
    if let Some(sh) = payload.stage_hours {
        if sh < Decimal::ZERO {
            return Err(AppError::BadRequest(
                "Stage hours cannot be negative.".to_string(),
            ));
        }
    }
    if let Some(ref weekdays) = payload.active_weekdays {
        validate_active_weekdays(weekdays)?;
    }

    let trimmed_name = payload.name.as_deref().map(|s| s.trim().to_string());
    let (set_description, description_val) = match payload.description {
        Some(v) => (true, v),
        None => (false, None),
    };
    let (set_classroom_hours, classroom_hours_val) = match payload.classroom_hours {
        Some(v) => (true, v),
        None => (false, None),
    };
    let (set_classroom_id, classroom_id_val) = match payload.classroom_id {
        Some(v) => (true, v),
        None => (false, None),
    };
    let (set_parent_course_id, parent_course_id_val) = match payload.parent_course_id {
        Some(Some(pid)) if pid == i64::from(id) => {
            return Err(AppError::BadRequest(
                "A course cannot be its own parent course.".to_string(),
            ));
        }
        Some(v) => (true, v),
        None => (false, None),
    };
    let (set_color_code, color_code_val) = match payload.color_code {
        Some(v) => (true, sanitize_optional_hex_color(v.as_deref())?),
        None => (false, None),
    };

    let mut tx = state.pool.begin().await?;

    let old_course = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let course = sqlx::query_as::<_, Course>(
        "UPDATE courses
         SET name             = COALESCE($1, name),
             description      = CASE WHEN $2 THEN $3 ELSE description END,
             total_hours      = COALESCE($4, total_hours),
             classroom_hours  = CASE WHEN $5 THEN $6 ELSE classroom_hours END,
             stage_hours      = COALESCE($7, stage_hours),
             start_date       = COALESCE($8, start_date),
             session_type     = COALESCE($9, session_type),
             daily_start_time = COALESCE($10, daily_start_time),
             daily_hours      = COALESCE($11, daily_hours),
             classroom_id     = CASE WHEN $12 THEN $13 ELSE classroom_id END,
             active_weekdays  = COALESCE($14, active_weekdays),
             parent_course_id = CASE WHEN $15 THEN $16 ELSE parent_course_id END,
             color_code       = CASE WHEN $17 THEN $18 ELSE color_code END
         WHERE id = $19
         RETURNING id, name, description, total_hours, classroom_hours, stage_hours,
                   start_date, session_type, daily_start_time, daily_hours,
                   classroom_id, active_weekdays, parent_course_id, color_code",
    )
    .bind(&trimmed_name)
    .bind(set_description)
    .bind(&description_val)
    .bind(payload.total_hours)
    .bind(set_classroom_hours)
    .bind(classroom_hours_val)
    .bind(payload.stage_hours)
    .bind(payload.start_date)
    .bind(payload.session_type)
    .bind(payload.daily_start_time)
    .bind(payload.daily_hours)
    .bind(set_classroom_id)
    .bind(classroom_id_val)
    .bind(&payload.active_weekdays)
    .bind(set_parent_course_id)
    .bind(parent_course_id_val)
    .bind(set_color_code)
    .bind(&color_code_val)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let mut updated_subjects_log: Option<Vec<serde_json::Value>> = None;
    if let Some(ref raw_items) = payload.subjects {
        let mut desired: Vec<(i64, Decimal)> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        for item in raw_items {
            if item.subject_id <= 0 {
                continue;
            }
            if item.target_hours <= Decimal::ZERO {
                return Err(AppError::BadRequest(
                    "Each assigned subject must have hours greater than 0.".to_string(),
                ));
            }
            if seen.insert(item.subject_id) {
                desired.push((item.subject_id, item.target_hours));
            }
        }

        let desired_ids: Vec<i64> = desired.iter().map(|(sid, _)| *sid).collect();
        if desired_ids.is_empty() {
            sqlx::query("DELETE FROM course_subjects WHERE course_id = $1")
                .bind(i64::from(id))
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "DELETE FROM course_subjects
                 WHERE course_id = $1
                   AND NOT (subject_id = ANY($2))",
            )
            .bind(i64::from(id))
            .bind(&desired_ids)
            .execute(&mut *tx)
            .await?;

            for &(sid, hours) in &desired {
                sqlx::query(
                    "INSERT INTO course_subjects (course_id, subject_id, required_hours)
                     SELECT $1, s.id, $3
                     FROM subjects s
                     WHERE s.id = $2
                     ON CONFLICT (course_id, subject_id)
                     DO UPDATE SET required_hours = EXCLUDED.required_hours",
                )
                .bind(i64::from(id))
                .bind(sid)
                .bind(hours)
                .execute(&mut *tx)
                .await?;
            }
        }

        updated_subjects_log = Some(
            desired
                .into_iter()
                .map(|(sid, hours)| json!({ "subject_id": sid, "target_hours": hours }))
                .collect(),
        );
    } else if let Some(ref raw_ids) = payload.subject_ids {
        let mut desired_ids: Vec<i64> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        for &sid in raw_ids {
            if sid > 0 && seen.insert(sid) {
                desired_ids.push(sid);
            }
        }

        if desired_ids.is_empty() {
            sqlx::query("DELETE FROM course_subjects WHERE course_id = $1")
                .bind(i64::from(id))
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "DELETE FROM course_subjects
                 WHERE course_id = $1
                   AND NOT (subject_id = ANY($2))",
            )
            .bind(i64::from(id))
            .bind(&desired_ids)
            .execute(&mut *tx)
            .await?;

            for &sid in &desired_ids {
                sqlx::query(
                    "INSERT INTO course_subjects (course_id, subject_id, required_hours)
                     SELECT $1, s.id, GREATEST(COALESCE(s.default_hours, 1), 1)
                     FROM subjects s
                     WHERE s.id = $2
                     ON CONFLICT (course_id, subject_id) DO NOTHING",
                )
                .bind(i64::from(id))
                .bind(sid)
                .execute(&mut *tx)
                .await?;
            }
        }
        updated_subjects_log = Some(
            desired_ids
                .into_iter()
                .map(|sid| json!({ "subject_id": sid }))
                .collect(),
        );
    }

    let mut audit_after = serde_json::to_value(&course).ok();
    if let Some(ref items) = updated_subjects_log {
        if let Some(serde_json::Value::Object(ref mut map)) = audit_after {
            map.insert("subjects".to_string(), json!(items));
        }
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course",
        Some(&course.id.to_string()),
        &format!("Updated course '{}'", course.name),
        serde_json::to_value(&old_course).ok(),
        audit_after,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(course))
}

async fn delete_course(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, Course>(
        "DELETE FROM courses
         WHERE id = $1
         RETURNING id, name, description, total_hours, classroom_hours, stage_hours,
                   start_date, session_type, daily_start_time, daily_hours,
                   classroom_id, active_weekdays, parent_course_id, color_code",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Course {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "course",
        Some(&deleted.id.to_string()),
        &format!("Deleted course '{}'", deleted.name),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

async fn list_enrollments(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
) -> Result<Json<Vec<Student>>, AppError> {
    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&state.pool)
        .await?;

    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    let students = sqlx::query_as::<_, Student>(
        "SELECT s.id, s.first_name, s.last_name, s.email, s.phone
         FROM students s
         JOIN enrollments e ON e.student_id = s.id
         WHERE e.course_id = $1
         ORDER BY s.last_name, s.first_name, s.id",
    )
    .bind(course_id)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(students))
}

async fn enroll_student(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(course_id): Path<i32>,
    Json(payload): Json<EnrollStudentRequest>,
) -> Result<(StatusCode, Json<Enrollment>), AppError> {
    let mut tx = state.pool.begin().await?;

    let enrollment = sqlx::query_as::<_, Enrollment>(
        "INSERT INTO enrollments (course_id, student_id)
         VALUES ($1, $2)
         RETURNING course_id, student_id",
    )
    .bind(course_id)
    .bind(payload.student_id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course",
        Some(&course_id.to_string()),
        &format!("Enrolled student #{} in course #{}", payload.student_id, course_id),
        None,
        Some(json!({ "course_id": course_id, "student_id": payload.student_id })),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(enrollment)))
}

async fn unenroll_student(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((course_id, student_id)): Path<(i32, i32)>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let result =
        sqlx::query("DELETE FROM enrollments WHERE course_id = $1 AND student_id = $2")
            .bind(course_id)
            .bind(student_id)
            .execute(&mut *tx)
            .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Enrollment for student {student_id} in course {course_id} not found."
        )));
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course",
        Some(&course_id.to_string()),
        &format!("Unenrolled student #{} from course #{}", student_id, course_id),
        Some(json!({ "course_id": course_id, "student_id": student_id })),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

async fn list_course_host_companies(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
) -> Result<Json<Vec<CourseHostCompanyView>>, AppError> {
    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&state.pool)
        .await?;

    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    let companies = sqlx::query_as::<_, CourseHostCompanyView>(
        "SELECT
             chc.course_id,
             chc.host_company_id,
             hc.name AS company_name,
             hc.description AS company_description,
             chc.max_slots,
             chc.notes
         FROM course_host_companies chc
         JOIN host_companies hc ON hc.id = chc.host_company_id
         WHERE chc.course_id = $1
         ORDER BY hc.name ASC, hc.id ASC",
    )
    .bind(i64::from(course_id))
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(companies))
}

async fn link_host_company(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(course_id): Path<i32>,
    Json(payload): Json<LinkHostCompanyRequest>,
) -> Result<(StatusCode, Json<CourseHostCompany>), AppError> {
    if let Some(slots) = payload.max_slots {
        if slots <= 0 {
            return Err(AppError::BadRequest(
                "max_slots must be greater than 0.".to_string(),
            ));
        }
    }

    let notes = payload
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let mut tx = state.pool.begin().await?;

    let link = sqlx::query_as::<_, CourseHostCompany>(
        "INSERT INTO course_host_companies (course_id, host_company_id, max_slots, notes)
         VALUES ($1, $2, $3, $4)
         RETURNING course_id, host_company_id, max_slots, notes",
    )
    .bind(i64::from(course_id))
    .bind(payload.host_company_id)
    .bind(payload.max_slots)
    .bind(&notes)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course",
        Some(&course_id.to_string()),
        &format!("Linked host company #{} to course #{}", payload.host_company_id, course_id),
        None,
        serde_json::to_value(&link).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(link)))
}

async fn unlink_host_company(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((course_id, host_company_id)): Path<(i32, i64)>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let result = sqlx::query(
        "DELETE FROM course_host_companies WHERE course_id = $1 AND host_company_id = $2",
    )
    .bind(i64::from(course_id))
    .bind(host_company_id)
    .execute(&mut *tx)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Host company {host_company_id} is not linked to course {course_id}."
        )));
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course",
        Some(&course_id.to_string()),
        &format!("Unlinked host company #{} from course #{}", host_company_id, course_id),
        Some(json!({ "course_id": course_id, "host_company_id": host_company_id })),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

async fn list_course_subjects(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
) -> Result<Json<Vec<CourseSubjectProgress>>, AppError> {
    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&state.pool)
        .await?;

    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    let subjects = sqlx::query_as::<_, CourseSubjectProgress>(
        "SELECT
             cs.course_id,
             cs.subject_id,
             s.name AS subject_name,
             s.category,
             cs.required_hours,
             COALESCE(SUM(se.hours_count), 0) AS scheduled_hours,
             cs.required_hours - COALESCE(SUM(se.hours_count), 0) AS remaining_hours
         FROM course_subjects cs
         JOIN subjects s ON s.id = cs.subject_id
         LEFT JOIN schedule_entries se
           ON se.course_id = cs.course_id AND se.subject_id = cs.subject_id
         WHERE cs.course_id = $1
         GROUP BY cs.course_id, cs.subject_id, s.name, s.category, cs.required_hours
         ORDER BY
           CASE s.category
             WHEN 'CLASSROOM' THEN 1
             WHEN 'STAGE' THEN 2
             WHEN 'ORIENTAMENTO' THEN 3
             WHEN 'STARTUP' THEN 4
             ELSE 5
           END,
           s.name ASC",
    )
    .bind(i64::from(course_id))
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(subjects))
}

async fn link_course_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(course_id): Path<i32>,
    Json(payload): Json<LinkCourseSubjectRequest>,
) -> Result<(StatusCode, Json<CourseSubject>), AppError> {
    if payload.required_hours <= Decimal::ZERO {
        return Err(AppError::BadRequest(
            "required_hours must be greater than 0.".to_string(),
        ));
    }

    let mut tx = state.pool.begin().await?;

    let link = sqlx::query_as::<_, CourseSubject>(
        "INSERT INTO course_subjects (course_id, subject_id, required_hours)
         VALUES ($1, $2, $3)
         RETURNING course_id, subject_id, required_hours",
    )
    .bind(i64::from(course_id))
    .bind(payload.subject_id)
    .bind(payload.required_hours)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course",
        Some(&course_id.to_string()),
        &format!(
            "Linked subject #{} ({}h) to course #{}",
            payload.subject_id, payload.required_hours, course_id
        ),
        None,
        serde_json::to_value(&link).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(link)))
}

async fn update_course_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((course_id, subject_id)): Path<(i32, i64)>,
    Json(payload): Json<UpdateCourseSubjectRequest>,
) -> Result<Json<CourseSubject>, AppError> {
    if payload.required_hours <= Decimal::ZERO {
        return Err(AppError::BadRequest(
            "required_hours must be greater than 0.".to_string(),
        ));
    }

    let mut tx = state.pool.begin().await?;

    let old_link = sqlx::query_as::<_, CourseSubject>(
        "SELECT course_id, subject_id, required_hours
         FROM course_subjects
         WHERE course_id = $1 AND subject_id = $2
         FOR UPDATE",
    )
    .bind(i64::from(course_id))
    .bind(subject_id)
    .fetch_one(&mut *tx)
    .await?;

    let updated = sqlx::query_as::<_, CourseSubject>(
        "UPDATE course_subjects
         SET required_hours = $1
         WHERE course_id = $2 AND subject_id = $3
         RETURNING course_id, subject_id, required_hours",
    )
    .bind(payload.required_hours)
    .bind(i64::from(course_id))
    .bind(subject_id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course",
        Some(&course_id.to_string()),
        &format!(
            "Updated subject #{} required hours to {}h in course #{}",
            subject_id, updated.required_hours, course_id
        ),
        serde_json::to_value(&old_link).ok(),
        serde_json::to_value(&updated).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(updated))
}

async fn unlink_course_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((course_id, subject_id)): Path<(i32, i64)>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, CourseSubject>(
        "DELETE FROM course_subjects
         WHERE course_id = $1 AND subject_id = $2
         RETURNING course_id, subject_id, required_hours",
    )
    .bind(i64::from(course_id))
    .bind(subject_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        AppError::NotFound(format!(
            "Subject {subject_id} is not linked to course {course_id}."
        ))
    })?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course",
        Some(&course_id.to_string()),
        &format!("Unlinked subject #{} from course #{}", subject_id, course_id),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

fn add_hours_to_time(start: NaiveTime, hours: Decimal) -> Result<NaiveTime, AppError> {
    let mins = (hours * Decimal::from(60))
        .round()
        .to_i64()
        .unwrap_or(0);
    if mins <= 0 {
        return Err(AppError::BadRequest(
            "Lesson duration must be greater than 0 minutes.".to_string(),
        ));
    }
    let (end, overflow_days) = start.overflowing_add_signed(Duration::minutes(mins));
    if overflow_days != 0 || end <= start {
        return Err(AppError::BadRequest(
            "Course daily time slot extends past midnight.".to_string(),
        ));
    }
    Ok(end)
}

#[derive(Debug, FromRow)]
struct AutoDistSubjectRow {
    subject_id: i64,
    subject_name: String,
    category: String,
    required_hours: Decimal,
    scheduled_hours: Decimal,
}

#[derive(Debug, FromRow)]
struct EmpSubjRow {
    subject_id: i64,
    employee_id: i64,
}

#[derive(Debug, FromRow)]
struct EmpMetaRow {
    id: i32,
    role_function: String,
    assigned_units: Option<String>,
}

struct SubjectTracker {
    subject_id: i32,
    subject_name: String,
    is_stage: bool,
    required_hours: Decimal,
    remaining_hours: Decimal,
    eligible_employees: Vec<i32>,
    used_tutor_fallback: bool,
}

fn stage_tutor_priority(course_name: &str, assigned_units: Option<&str>) -> u8 {
    let course_lower = course_name.trim().to_lowercase();
    let units_lower = assigned_units.unwrap_or("").trim().to_lowercase();
    if !course_lower.is_empty() && units_lower.contains(&course_lower) {
        0 // Explicitly assigned to this course
    } else if !units_lower.contains('(') {
        1 // Unscoped tutor (e.g. "Tutoraggio" for default/first course)
    } else {
        2 // Scoped to another course (fallback only)
    }
}

async fn auto_distribute_course(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
) -> Result<Json<AutoDistributeResponse>, AppError> {
    let mut tx = state.pool.begin().await?;

    let course = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(course_id)
    .fetch_one(&mut *tx)
    .await?;

    // Serialize concurrent auto-distribute / scheduling writes on this course
    let _locked_entries: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE course_id = $1 ORDER BY id ASC FOR UPDATE",
    )
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?;

    validate_active_weekdays(&course.active_weekdays)?;
    if course.daily_hours <= Decimal::ZERO || course.total_hours <= Decimal::ZERO {
        return Err(AppError::BadRequest(
            "Course total_hours and daily_hours must be greater than 0.".to_string(),
        ));
    }

    let subject_rows = sqlx::query_as::<_, AutoDistSubjectRow>(
        "SELECT
             cs.subject_id,
             s.name AS subject_name,
             s.category,
             cs.required_hours,
             COALESCE(SUM(se.hours_count), 0) AS scheduled_hours
         FROM course_subjects cs
         JOIN subjects s ON s.id = cs.subject_id
         LEFT JOIN schedule_entries se
           ON se.course_id = cs.course_id AND se.subject_id = cs.subject_id
         WHERE cs.course_id = $1
         GROUP BY cs.subject_id, s.name, s.category, cs.required_hours
         ORDER BY cs.subject_id ASC",
    )
    .bind(i64::from(course_id))
    .fetch_all(&mut *tx)
    .await?;

    if subject_rows.is_empty() {
        return Err(AppError::BadRequest(
            tr.t("auto_dist.no_subjects").to_string(),
        ));
    }

    let classroom_id = course
        .classroom_id
        .ok_or_else(|| AppError::BadRequest(tr.t("auto_dist.no_classroom").to_string()))?;

    let default_slot_end = add_hours_to_time(course.daily_start_time, course.daily_hours)?;

    let sum_required: Decimal = subject_rows.iter().map(|s| s.required_hours).sum();
    if sum_required > course.total_hours {
        let msg = tr
            .t("auto_dist.exceeds_total_tpl")
            .replace("{assigned}", &sum_required.to_string())
            .replace("{total}", &course.total_hours.to_string());
        return Err(AppError::BadRequest(msg));
    }
    let partial_hours_note = if sum_required < course.total_hours {
        Some(
            tr.t("auto_dist.partial_hours_note_tpl")
                .replace("{assigned}", &sum_required.to_string())
                .replace("{total}", &course.total_hours.to_string()),
        )
    } else {
        None
    };

    let emp_subj_rows = sqlx::query_as::<_, EmpSubjRow>(
        "SELECT subject_id, employee_id
         FROM employee_subjects
         ORDER BY subject_id ASC, employee_id ASC",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut eligible_map: HashMap<i64, Vec<i32>> = HashMap::new();
    for row in emp_subj_rows {
        eligible_map
            .entry(row.subject_id)
            .or_default()
            .push(row.employee_id as i32);
    }

    let emp_meta_rows = sqlx::query_as::<_, EmpMetaRow>(
        "SELECT id, role_function, assigned_units
         FROM employees
         ORDER BY id ASC",
    )
    .fetch_all(&mut *tx)
    .await?;

    let emp_units_map: HashMap<i32, Option<String>> = emp_meta_rows
        .iter()
        .map(|e| (e.id, e.assigned_units.clone()))
        .collect();

    let mut fallback_tutors: Vec<i32> = emp_meta_rows
        .iter()
        .filter(|e| e.role_function.to_lowercase().contains("tutor"))
        .map(|e| e.id)
        .collect();
    fallback_tutors.sort_by_key(|eid| {
        let units = emp_units_map.get(eid).and_then(|u| u.as_deref());
        (stage_tutor_priority(&course.name, units), *eid)
    });

    let mut trackers: Vec<SubjectTracker> = subject_rows
        .into_iter()
        .filter_map(|row| {
            // Strict per-subject cap: never schedule any subject already at or above required_hours
            let remaining = row.required_hours - row.scheduled_hours;
            if remaining > Decimal::ZERO {
                let is_stage = row.category.eq_ignore_ascii_case("STAGE");
                let mut eligible_employees = eligible_map
                    .get(&row.subject_id)
                    .cloned()
                    .unwrap_or_default();
                let mut used_tutor_fallback = false;

                if is_stage {
                    if eligible_employees.is_empty() && !fallback_tutors.is_empty() {
                        eligible_employees = fallback_tutors.clone();
                        used_tutor_fallback = true;
                    } else {
                        eligible_employees.sort_by_key(|eid| {
                            let units = emp_units_map.get(eid).and_then(|u| u.as_deref());
                            (stage_tutor_priority(&course.name, units), *eid)
                        });
                    }
                }

                Some(SubjectTracker {
                    subject_id: row.subject_id as i32,
                    subject_name: row.subject_name,
                    is_stage,
                    required_hours: row.required_hours,
                    remaining_hours: remaining,
                    eligible_employees,
                    used_tutor_fallback,
                })
            } else {
                None
            }
        })
        .collect();

    if trackers.is_empty() {
        tx.commit().await?;
        return Ok(Json(AutoDistributeResponse {
            created_entries: 0,
            total_hours_placed: Decimal::ZERO,
            unplaced_hours: Decimal::ZERO,
            warnings: Vec::new(),
        }));
    }

    let before_auto_ids: HashSet<i32> = sqlx::query_scalar::<_, i32>(
        "SELECT id FROM schedule_entries WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();

    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(&mut *tx)
    .await?;

    let active_set: HashSet<i32> = course.active_weekdays.iter().copied().collect();
    let mut emp_load: HashMap<i32, usize> = HashMap::new();
    let mut last_subject_id: Option<i32> = None;

    let mut created_entries: usize = 0;
    let mut total_hours_placed = Decimal::ZERO;
    let mut day_warnings: Vec<String> = Vec::new();
    let mut stage_fallback_notified = false;
    let mut current_date = course.start_date;

    const MAX_DAYS: i32 = 730;
    for _ in 0..MAX_DAYS {
        let has_assignable_classroom = trackers.iter().any(|t| {
            !t.is_stage && t.remaining_hours > Decimal::ZERO && !t.eligible_employees.is_empty()
        });
        let has_assignable_stage = trackers.iter().any(|t| {
            t.is_stage && t.remaining_hours > Decimal::ZERO && !t.eligible_employees.is_empty()
        });
        if !has_assignable_classroom && !has_assignable_stage {
            break;
        }

        let stage_phase = !has_assignable_classroom;

        let iso_weekday = current_date.weekday().number_from_monday() as i32;
        if active_set.contains(&iso_weekday)
            && !holidays.iter().any(|h| h.matches_date(current_date))
        {
            // Skip day if this course already has a lesson overlapping its default slot
            let course_slot_taken: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                     SELECT 1 FROM schedule_entries
                     WHERE course_id = $1
                       AND lesson_range && tsrange($2::date + $3::time, $2::date + $4::time, '[)')
                 )",
            )
            .bind(course_id)
            .bind(current_date)
            .bind(course.daily_start_time)
            .bind(default_slot_end)
            .fetch_one(&mut *tx)
            .await?;

            if !course_slot_taken {
                // Phase 1: balanced non-STAGE (CLASSROOM) subjects first;
                // Phase 2: once all assignable classroom subjects reach 0, place STAGE consecutively.
                let mut candidate_indices: Vec<usize> = trackers
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        t.is_stage == stage_phase
                            && t.remaining_hours > Decimal::ZERO
                            && !t.eligible_employees.is_empty()
                    })
                    .map(|(idx, _)| idx)
                    .collect();

                if !stage_phase {
                    let avoid_repeat = candidate_indices.len() > 1;
                    candidate_indices.sort_by(|&a_idx, &b_idx| {
                        let a = &trackers[a_idx];
                        let b = &trackers[b_idx];
                        let a_rep = avoid_repeat && Some(a.subject_id) == last_subject_id;
                        let b_rep = avoid_repeat && Some(b.subject_id) == last_subject_id;
                        a_rep
                            .cmp(&b_rep)
                            .then_with(|| {
                                let a_ratio = a.remaining_hours / a.required_hours;
                                let b_ratio = b.remaining_hours / b.required_hours;
                                b_ratio.cmp(&a_ratio)
                            })
                            .then_with(|| b.remaining_hours.cmp(&a.remaining_hours))
                            .then_with(|| a.subject_id.cmp(&b.subject_id))
                    });
                } else {
                    // Consecutive Stage placement (deterministic order)
                    candidate_indices.sort_by_key(|&idx| trackers[idx].subject_id);
                }

                let mut placed_today = false;
                let mut classroom_blocked = false;

                for idx in candidate_indices {
                    if trackers[idx].remaining_hours <= Decimal::ZERO {
                        continue;
                    }
                    let capped_hours = course.daily_hours.min(trackers[idx].remaining_hours);
                    if capped_hours <= Decimal::ZERO {
                        continue;
                    }
                    let slot_end = add_hours_to_time(course.daily_start_time, capped_hours)?;
                    let actual_secs = (slot_end - course.daily_start_time).num_seconds();
                    if actual_secs <= 0 {
                        continue;
                    }
                    let duration = (Decimal::from(actual_secs) / Decimal::from(3600)).round_dp(2);
                    // Guard against rounding ever pushing scheduled_hours above required_hours
                    if duration <= Decimal::ZERO || duration > trackers[idx].remaining_hours {
                        continue;
                    }

                    let room_busy: bool = sqlx::query_scalar(
                        "SELECT EXISTS(
                             SELECT 1 FROM schedule_entries
                             WHERE classroom_id = $1
                               AND lesson_range && tsrange($2::date + $3::time, $2::date + $4::time, '[)')
                         )",
                    )
                    .bind(classroom_id)
                    .bind(current_date)
                    .bind(course.daily_start_time)
                    .bind(slot_end)
                    .fetch_one(&mut *tx)
                    .await?;

                    if room_busy {
                        classroom_blocked = true;
                        break;
                    }

                    let mut emp_candidates = trackers[idx].eligible_employees.clone();
                    if trackers[idx].is_stage {
                        // Prefer this course's dedicated Stage tutor first
                        emp_candidates.sort_by_key(|eid| {
                            let units = emp_units_map.get(eid).and_then(|u| u.as_deref());
                            (
                                stage_tutor_priority(&course.name, units),
                                emp_load.get(eid).copied().unwrap_or(0),
                                *eid,
                            )
                        });
                    } else {
                        // Order eligible classroom teachers by fewest auto-assigned sessions for fair rotation
                        emp_candidates
                            .sort_by_key(|eid| (emp_load.get(eid).copied().unwrap_or(0), *eid));
                    }

                    let mut chosen_emp: Option<i32> = None;
                    for emp_id in emp_candidates {
                        let emp_busy: bool = sqlx::query_scalar(
                            "SELECT EXISTS(
                                 SELECT 1 FROM schedule_entries
                                 WHERE employee_id = $1
                                   AND lesson_range && tsrange($2::date + $3::time, $2::date + $4::time, '[)')
                             )",
                        )
                        .bind(emp_id)
                        .bind(current_date)
                        .bind(course.daily_start_time)
                        .bind(slot_end)
                        .fetch_one(&mut *tx)
                        .await?;

                        if !emp_busy {
                            chosen_emp = Some(emp_id);
                            break;
                        }
                    }

                    if let Some(emp_id) = chosen_emp {
                        let note = if trackers[idx].is_stage {
                            "Auto-distributed (Stage)"
                        } else {
                            "Auto-distributed"
                        };

                        sqlx::query(
                            "INSERT INTO schedule_entries (
                                 course_id, employee_id, subject_id, classroom_id,
                                 lesson_date, start_time, end_time, hours_count, notes
                             )
                             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
                        )
                        .bind(course_id)
                        .bind(emp_id)
                        .bind(trackers[idx].subject_id)
                        .bind(classroom_id)
                        .bind(current_date)
                        .bind(course.daily_start_time)
                        .bind(slot_end)
                        .bind(duration)
                        .bind(Some(note))
                        .execute(&mut *tx)
                        .await?;

                        if trackers[idx].used_tutor_fallback && !stage_fallback_notified {
                            stage_fallback_notified = true;
                        }

                        trackers[idx].remaining_hours -= duration;
                        created_entries += 1;
                        total_hours_placed += duration;
                        *emp_load.entry(emp_id).or_insert(0) += 1;
                        last_subject_id = Some(trackers[idx].subject_id);
                        placed_today = true;
                        break;
                    }
                }

                if !placed_today {
                    if classroom_blocked {
                        day_warnings.push(format!(
                            "Skipped {}: default classroom is already booked.",
                            format_date_it(current_date)
                        ));
                    } else if stage_phase {
                        day_warnings.push(format!(
                            "Skipped {}: no Stage tutor available.",
                            format_date_it(current_date)
                        ));
                    } else {
                        day_warnings.push(format!(
                            "Skipped {}: no qualified employee available for remaining subjects.",
                            format_date_it(current_date)
                        ));
                    }
                }
            }
        }

        current_date += Duration::days(1);
    }

    let mut warnings: Vec<String> = Vec::new();
    if let Some(note) = partial_hours_note {
        warnings.push(note);
    }
    if stage_fallback_notified {
        warnings.push(
            "No employee was explicitly linked to Stage in employee_subjects; assigned an available Tutor automatically.".to_string(),
        );
    }

    let mut unplaced_hours = Decimal::ZERO;
    for t in &trackers {
        if t.remaining_hours > Decimal::ZERO {
            unplaced_hours += t.remaining_hours;
            if t.eligible_employees.is_empty() {
                if t.is_stage {
                    warnings.push(format!(
                        "Subject '{}' needs a tutor assigned in employee_subjects; {}h left unplaced.",
                        t.subject_name, t.remaining_hours
                    ));
                } else {
                    warnings.push(format!(
                        "Subject '{}' has no qualified employees assigned; {}h left unplaced.",
                        t.subject_name, t.remaining_hours
                    ));
                }
            } else {
                warnings.push(format!(
                    "Subject '{}' still has {}h unplaced (exceeded 730-day window or scheduling conflicts).",
                    t.subject_name, t.remaining_hours
                ));
            }
        }
    }

    const MAX_DAY_WARNINGS: usize = 8;
    if day_warnings.len() <= MAX_DAY_WARNINGS {
        warnings.extend(day_warnings);
    } else {
        let extra = day_warnings.len() - MAX_DAY_WARNINGS;
        warnings.extend(day_warnings.into_iter().take(MAX_DAY_WARNINGS));
        warnings.push(format!("...and {extra} additional skipped day(s) due to conflicts."));
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "AUTO_DISTRIBUTE",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!(
            "Auto-distributed course '{}': {} lessons ({}h placed, {}h unplaced)",
            course.name, created_entries, total_hours_placed, unplaced_hours
        ),
        None,
        Some(json!({
            "course_id": course_id,
            "course_name": course.name,
            "created_entries": created_entries,
            "total_hours_placed": total_hours_placed,
            "unplaced_hours": unplaced_hours
        })),
        false,
    )
    .await?;

    if created_entries > 0 {
        let all_after = history::fetch_snapshots_for_course(&mut tx, course_id).await?;
        let new_snaps: Vec<history::LessonSnapshot> = all_after
            .into_iter()
            .filter(|s| !before_auto_ids.contains(&s.id))
            .collect();
        if !new_snaps.is_empty() {
            history::record_history(
                &mut tx,
                course_id,
                Some(user.id),
                "auto_distribute",
                format!("Auto-Distribute ({created_entries} lessons)"),
                format!("Distribuisci Auto ({created_entries} lezioni)"),
                &[],
                &new_snaps,
            )
            .await?;
        }
    }

    tx.commit().await?;

    Ok(Json(AutoDistributeResponse {
        created_entries,
        total_hours_placed,
        unplaced_hours,
        warnings,
    }))
}

async fn clear_course_schedule(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(course_id): Path<i32>,
) -> Result<Json<ClearScheduleResponse>, AppError> {
    let mut tx = state.pool.begin().await?;

    let course_name: Option<String> =
        sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(&mut *tx)
            .await?;

    let Some(course_name) = course_name else {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    };

    let before_clear_snaps = history::fetch_snapshots_for_course(&mut tx, course_id).await?;

    let result = sqlx::query("DELETE FROM schedule_entries WHERE course_id = $1")
        .bind(course_id)
        .execute(&mut *tx)
        .await?;

    let deleted_entries = result.rows_affected();

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CLEAR_SCHEDULE",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!("Cleared {deleted_entries} lesson(s) from course '{course_name}'"),
        Some(json!({ "course_id": course_id, "deleted_entries": deleted_entries })),
        None,
        false,
    )
    .await?;

    if !before_clear_snaps.is_empty() {
        history::record_history(
            &mut tx,
            course_id,
            Some(user.id),
            "clear_calendar",
            format!("Clear calendar ({deleted_entries} lessons)"),
            format!("Svuota calendario ({deleted_entries} lezioni)"),
            &before_clear_snaps,
            &[],
        )
        .await?;
    }

    tx.commit().await?;

    Ok(Json(ClearScheduleResponse { deleted_entries }))
}

#[derive(Debug, FromRow)]
struct BulkSubjectInfo {
    id: i32,
    name: String,
    category: String,
}

#[derive(Debug, FromRow)]
struct ConflictDetailRow {
    course_name: String,
    subject_name: String,
    classroom_name: String,
    start_time: NaiveTime,
    end_time: NaiveTime,
}

async fn bulk_schedule_course(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(course_id): Path<i32>,
    Json(req): Json<BulkScheduleRequest>,
) -> Result<Json<BulkScheduleResponse>, AppError> {
    if req.end_date < req.start_date {
        return Err(AppError::BadRequest(
            "end_date must be on or after start_date.".to_string(),
        ));
    }

    let span_days = (req.end_date - req.start_date).num_days();
    if span_days > 365 {
        return Err(AppError::BadRequest(
            "Date range cannot exceed 365 days.".to_string(),
        ));
    }

    validate_active_weekdays(&req.weekdays)?;

    let mut tx = state.pool.begin().await?;

    let course = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Course {course_id} not found.")))?;

    let start_time = req.start_time.unwrap_or(course.daily_start_time);
    let duration_hours = req.duration_hours.unwrap_or(course.daily_hours);
    if duration_hours <= Decimal::ZERO {
        return Err(AppError::BadRequest(
            "duration_hours must be greater than zero.".to_string(),
        ));
    }
    let end_time = add_hours_to_time(start_time, duration_hours)?;

    let subject_id_i32 = i32::try_from(req.subject_id)
        .map_err(|_| AppError::BadRequest("Invalid subject_id.".to_string()))?;
    let classroom_id_i32 = i32::try_from(req.classroom_id)
        .map_err(|_| AppError::BadRequest("Invalid classroom_id.".to_string()))?;

    let subject = sqlx::query_as::<_, BulkSubjectInfo>(
        "SELECT id, name, category FROM subjects WHERE id = $1",
    )
    .bind(subject_id_i32)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::BadRequest(format!("Subject {} not found.", req.subject_id)))?;

    let classroom_name: String = sqlx::query_scalar("SELECT name FROM classrooms WHERE id = $1")
        .bind(classroom_id_i32)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            AppError::BadRequest(format!("Classroom {} not found.", req.classroom_id))
        })?;

    let is_stage = subject.category.eq_ignore_ascii_case("STAGE");

    // Determine explicit employee or Stage auto-tutor candidates
    let mut explicit_employee: Option<(i32, String)> = None;
    let mut stage_tutor_candidates: Vec<i32> = Vec::new();

    if let Some(eid) = req.employee_id {
        let eid_i32 = i32::try_from(eid)
            .map_err(|_| AppError::BadRequest("Invalid employee_id.".to_string()))?;
        let emp_name: String =
            sqlx::query_scalar("SELECT first_name || ' ' || last_name FROM employees WHERE id = $1")
                .bind(eid_i32)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::BadRequest(format!("Employee {eid} not found.")))?;
        explicit_employee = Some((eid_i32, emp_name));
    } else if is_stage {
        let linked_tutors: Vec<i64> = sqlx::query_scalar(
            "SELECT employee_id FROM employee_subjects WHERE subject_id = $1 ORDER BY employee_id ASC",
        )
        .bind(i64::from(subject.id))
        .fetch_all(&mut *tx)
        .await?;

        let emp_meta_rows = sqlx::query_as::<_, EmpMetaRow>(
            "SELECT id, role_function, assigned_units FROM employees ORDER BY id ASC",
        )
        .fetch_all(&mut *tx)
        .await?;

        let emp_units_map: HashMap<i32, Option<String>> = emp_meta_rows
            .iter()
            .map(|e| (e.id, e.assigned_units.clone()))
            .collect();

        if !linked_tutors.is_empty() {
            stage_tutor_candidates = linked_tutors.into_iter().map(|id| id as i32).collect();
        } else {
            stage_tutor_candidates = emp_meta_rows
                .iter()
                .filter(|e| e.role_function.to_lowercase().contains("tutor"))
                .map(|e| e.id)
                .collect();
        }

        stage_tutor_candidates.sort_by_key(|eid| {
            let units = emp_units_map.get(eid).and_then(|u| u.as_deref());
            (stage_tutor_priority(&course.name, units), *eid)
        });

        if stage_tutor_candidates.is_empty() {
            return Err(AppError::BadRequest(
                "No Stage tutor is available. Please select an employee or link a tutor to Stage."
                    .to_string(),
            ));
        }
    } else {
        return Err(AppError::BadRequest(
            "employee_id is required for non-STAGE subjects.".to_string(),
        ));
    }

    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(&mut *tx)
    .await?;

    let weekday_set: HashSet<i32> = req.weekdays.iter().copied().collect();
    let notes = req
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut created_entries: usize = 0;
    let mut created_ids: Vec<i32> = Vec::new();
    let mut total_hours_added = Decimal::ZERO;
    let mut skipped_holidays: usize = 0;
    let mut skipped_conflicts: usize = 0;
    let mut warnings: Vec<String> = Vec::new();

    let mut current_date = req.start_date;
    while current_date <= req.end_date {
        let iso_weekday = current_date.weekday().number_from_monday() as i32;
        if !weekday_set.contains(&iso_weekday) {
            current_date += Duration::days(1);
            continue;
        }

        if holidays.iter().any(|h| h.matches_date(current_date)) {
            skipped_holidays += 1;
            current_date += Duration::days(1);
            continue;
        }

        // 1. Check existing overlapping entry for this course
        let course_conflict = sqlx::query_as::<_, ConflictDetailRow>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.course_id = $1
               AND se.lesson_range && tsrange($2::date + $3::time, $2::date + $4::time, '[)')
             LIMIT 1",
        )
        .bind(course_id)
        .bind(current_date)
        .bind(start_time)
        .bind(end_time)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(c) = course_conflict {
            let reason = format!(
                "course already has '{}' ({}–{})",
                c.subject_name,
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            if req.skip_conflicts {
                skipped_conflicts += 1;
                warnings.push(format!("Skipped {}: {}", format_date_it(current_date), reason));
                current_date += Duration::days(1);
                continue;
            } else {
                return Err(AppError::Conflict(format!(
                    "Conflict on {}: {}.",
                    format_date_it(current_date),
                    reason
                )));
            }
        }

        // 2. Check classroom overlap
        let room_conflict = sqlx::query_as::<_, ConflictDetailRow>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.classroom_id = $1
               AND se.lesson_range && tsrange($2::date + $3::time, $2::date + $4::time, '[)')
             LIMIT 1",
        )
        .bind(classroom_id_i32)
        .bind(current_date)
        .bind(start_time)
        .bind(end_time)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(c) = room_conflict {
            let reason = format!(
                "classroom '{}' is already booked by '{}' ({}–{})",
                classroom_name,
                c.course_name,
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            if req.skip_conflicts {
                skipped_conflicts += 1;
                warnings.push(format!("Skipped {}: {}", format_date_it(current_date), reason));
                current_date += Duration::days(1);
                continue;
            } else {
                return Err(AppError::Conflict(format!(
                    "Conflict on {}: {}.",
                    format_date_it(current_date),
                    reason
                )));
            }
        }

        // 3. Check employee overlap (explicit employee or first free Stage tutor)
        let chosen_emp_id: Option<i32> = if let Some((eid, ref emp_name)) = explicit_employee {
            let emp_conflict = sqlx::query_as::<_, ConflictDetailRow>(
                "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                        se.start_time, se.end_time
                 FROM schedule_entries se
                 JOIN courses c ON c.id = se.course_id
                 JOIN subjects s ON s.id = se.subject_id
                 JOIN classrooms cl ON cl.id = se.classroom_id
                 WHERE se.employee_id = $1
                   AND se.lesson_range && tsrange($2::date + $3::time, $2::date + $4::time, '[)')
                 LIMIT 1",
            )
            .bind(eid)
            .bind(current_date)
            .bind(start_time)
            .bind(end_time)
            .fetch_optional(&mut *tx)
            .await?;

            if let Some(c) = emp_conflict {
                let reason = format!(
                    "employee '{}' is already scheduled in '{}' for '{}' ({}–{})",
                    emp_name,
                    c.classroom_name,
                    c.course_name,
                    c.start_time.format("%H:%M"),
                    c.end_time.format("%H:%M")
                );
                if req.skip_conflicts {
                    skipped_conflicts += 1;
                    warnings.push(format!(
                        "Skipped {}: {}",
                        format_date_it(current_date),
                        reason
                    ));
                    current_date += Duration::days(1);
                    continue;
                } else {
                    return Err(AppError::Conflict(format!(
                        "Conflict on {}: {}.",
                        format_date_it(current_date),
                        reason
                    )));
                }
            }
            Some(eid)
        } else {
            let mut found = None;
            for &cand_id in &stage_tutor_candidates {
                let busy: bool = sqlx::query_scalar(
                    "SELECT EXISTS(
                         SELECT 1 FROM schedule_entries
                         WHERE employee_id = $1
                           AND lesson_range && tsrange($2::date + $3::time, $2::date + $4::time, '[)')
                     )",
                )
                .bind(cand_id)
                .bind(current_date)
                .bind(start_time)
                .bind(end_time)
                .fetch_one(&mut *tx)
                .await?;
                if !busy {
                    found = Some(cand_id);
                    break;
                }
            }
            if found.is_none() {
                let reason = format!(
                    "no Stage tutor available for '{}' ({}–{})",
                    subject.name,
                    start_time.format("%H:%M"),
                    end_time.format("%H:%M")
                );
                if req.skip_conflicts {
                    skipped_conflicts += 1;
                    warnings.push(format!(
                        "Skipped {}: {}",
                        format_date_it(current_date),
                        reason
                    ));
                    current_date += Duration::days(1);
                    continue;
                } else {
                    return Err(AppError::Conflict(format!(
                        "Conflict on {}: {}.",
                        format_date_it(current_date),
                        reason
                    )));
                }
            }
            found
        };

        let emp_id = chosen_emp_id.expect("chosen_emp_id must be Some when not conflicted");

        let inserted_id: i32 = sqlx::query_scalar(
            "INSERT INTO schedule_entries (
                 course_id, employee_id, subject_id, classroom_id,
                 lesson_date, start_time, end_time, hours_count, notes
             )
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             RETURNING id",
        )
        .bind(course_id)
        .bind(emp_id)
        .bind(subject.id)
        .bind(classroom_id_i32)
        .bind(current_date)
        .bind(start_time)
        .bind(end_time)
        .bind(duration_hours)
        .bind(&notes)
        .fetch_one(&mut *tx)
        .await?;

        created_ids.push(inserted_id);
        created_entries += 1;
        total_hours_added += duration_hours;
        current_date += Duration::days(1);
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "BULK_FILL",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!(
            "Bulk-filled {} lesson(s) ({}h) of '{}' in course #{} ({} to {})",
            created_entries,
            total_hours_added.normalize(),
            subject.name,
            course_id,
            format_date_it(req.start_date),
            format_date_it(req.end_date)
        ),
        None,
        Some(json!({
            "course_id": course_id,
            "subject_id": subject.id,
            "subject_name": subject.name,
            "start_date": req.start_date,
            "end_date": req.end_date,
            "created_entries": created_entries,
            "total_hours_added": total_hours_added.normalize(),
            "skipped_holidays": skipped_holidays,
            "skipped_conflicts": skipped_conflicts
        })),
        false,
    )
    .await?;

    if !created_ids.is_empty() {
        let after_snaps = history::fetch_snapshots_by_ids(&mut tx, &created_ids).await?;
        history::record_history(
            &mut tx,
            course_id,
            Some(user.id),
            "fill_range",
            format!("Fill Date Range ({created_entries} lessons)"),
            format!("Compila intervallo ({created_entries} lezioni)"),
            &[],
            &after_snaps,
        )
        .await?;
    }

    tx.commit().await?;

    Ok(Json(BulkScheduleResponse {
        created_entries,
        total_hours_added: total_hours_added.normalize(),
        skipped_holidays,
        skipped_conflicts,
        warnings,
    }))
}

#[derive(Debug, FromRow)]
struct CsvScheduleRow {
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
    subject_category: String,
    subject_name: String,
    employee_name: String,
    employee_role: String,
    classroom_name: String,
}

fn slugify_filename(input: &str) -> String {
    let mut slug = String::with_capacity(input.len());
    let mut last_was_sep = false;

    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_was_sep = false;
        } else if !last_was_sep && !slug.is_empty() {
            slug.push('_');
            last_was_sep = true;
        }
    }

    while slug.ends_with('_') {
        slug.pop();
    }

    if slug.is_empty() {
        "course".to_string()
    } else {
        slug
    }
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let escaped = field.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        field.to_string()
    }
}

fn weekday_name(date: NaiveDate) -> &'static str {
    match date.weekday() {
        chrono::Weekday::Mon => "Monday",
        chrono::Weekday::Tue => "Tuesday",
        chrono::Weekday::Wed => "Wednesday",
        chrono::Weekday::Thu => "Thursday",
        chrono::Weekday::Fri => "Friday",
        chrono::Weekday::Sat => "Saturday",
        chrono::Weekday::Sun => "Sunday",
    }
}

#[derive(Debug, Deserialize)]
struct ExportCourseCsvQuery {
    from_month: Option<String>,
    from_year: Option<String>,
    to_month: Option<String>,
    to_year: Option<String>,
    subject_id: Option<String>,
    staff_id: Option<String>,
}

async fn export_course_csv(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Query(query): Query<ExportCourseCsvQuery>,
) -> Result<impl IntoResponse, AppError> {
    let course_name: Option<String> = sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&state.pool)
        .await?;

    let Some(course_name) = course_name else {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    };

    let subject_filter: Option<i32> = query
        .subject_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i32>().ok());
    let staff_filter: Option<i32> = query
        .staff_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i32>().ok());

    let parsed_from_month: Option<u32> = query
        .from_month
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .parse::<u32>()
        .ok()
        .filter(|m| (1..=12).contains(m));
    let parsed_from_year: Option<i32> = query
        .from_year
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|y| (1970..=2200).contains(y));

    let to_month_raw = query.to_month.as_deref().map(str::trim).unwrap_or("");
    let parsed_to_month: Option<u32> = if to_month_raw.is_empty()
        || to_month_raw.eq_ignore_ascii_case("last_course_month")
    {
        None
    } else {
        to_month_raw
            .parse::<u32>()
            .ok()
            .filter(|m| (1..=12).contains(m))
    };
    let parsed_to_year: Option<i32> = query
        .to_year
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|y| (1970..=2200).contains(y));

    let mut rows = sqlx::query_as::<_, CsvScheduleRow>(
        "SELECT
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             s.category AS subject_category,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             e.role_function AS employee_role,
             cl.name AS classroom_name
         FROM schedule_entries se
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.course_id = $1
           AND ($2::INT IS NULL OR se.subject_id = $2)
           AND ($3::INT IS NULL OR se.employee_id = $3)
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .bind(subject_filter)
    .bind(staff_filter)
    .fetch_all(&state.pool)
    .await?;

    if let Some(fm) = parsed_from_month {
        let fy = parsed_from_year.unwrap_or_else(|| {
            rows.first().map(|r| r.lesson_date.year()).unwrap_or(2027)
        });
        rows.retain(|r| (r.lesson_date.year(), r.lesson_date.month()) >= (fy, fm));
    }
    if let Some(tm) = parsed_to_month {
        let ty = parsed_to_year.unwrap_or_else(|| {
            rows.last().map(|r| r.lesson_date.year()).unwrap_or(2027)
        });
        rows.retain(|r| (r.lesson_date.year(), r.lesson_date.month()) <= (ty, tm));
    }

    let mut csv = String::with_capacity(256 + rows.len() * 120);
    // UTF-8 BOM for Microsoft Excel / LibreOffice Calc accented character compatibility
    csv.push('\u{FEFF}');
    csv.push_str("Date,Weekday,Start Time,End Time,Hours,Category,Subject,Staff,Role,Classroom\r\n");

    for row in rows {
        let fields = [
            format_date_it(row.lesson_date),
            weekday_name(row.lesson_date).to_string(),
            row.start_time.format("%H:%M").to_string(),
            row.end_time.format("%H:%M").to_string(),
            row.hours_count.normalize().to_string(),
            csv_escape(&row.subject_category),
            csv_escape(&row.subject_name),
            csv_escape(&row.employee_name),
            csv_escape(&row.employee_role),
            csv_escape(&row.classroom_name),
        ];
        csv.push_str(&fields.join(","));
        csv.push_str("\r\n");
    }

    let slug = slugify_filename(&course_name);
    let content_disposition = format!("attachment; filename=\"timetable_{slug}.csv\"");

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, content_disposition),
        ],
        csv,
    ))
}

// --- Shift Block / Insert Gap ---

#[derive(Debug, FromRow)]
struct ShiftBlockConflictDetail {
    course_name: String,
    subject_name: String,
    classroom_name: String,
    start_time: NaiveTime,
    end_time: NaiveTime,
}

fn is_active_teaching_day(date: NaiveDate, active_set: &HashSet<i32>, holidays: &[Holiday]) -> bool {
    let iso_weekday = date.weekday().number_from_monday() as i32;
    active_set.contains(&iso_weekday) && !holidays.iter().any(|h| h.matches_date(date))
}

pub fn step_active_days(
    start: NaiveDate,
    delta: i32,
    active_set: &HashSet<i32>,
    holidays: &[Holiday],
) -> NaiveDate {
    let step: i64 = if delta >= 0 { 1 } else { -1 };
    let mut remaining = delta.abs();
    let mut cur = start;
    // Safety guard prevents infinite loop even if active_set/holidays were degenerate
    let mut guard = 0_i32;
    while remaining > 0 && guard < 10_000 {
        cur += Duration::days(step);
        if is_active_teaching_day(cur, active_set, holidays) {
            remaining -= 1;
        }
        guard += 1;
    }
    cur
}

async fn shift_block_course(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<ShiftBlockRequest>,
) -> Result<Json<ShiftBlockResponse>, AppError> {
    if payload.shift_days == 0 || payload.shift_days < -365 || payload.shift_days > 365 {
        return Err(AppError::BadRequest(tr.shift_block_days_range_err()));
    }

    let subject_filter: Option<i32> = match payload.subject_id {
        Some(sid) => Some(
            i32::try_from(sid)
                .map_err(|_| AppError::BadRequest("Invalid subject_id.".to_string()))?,
        ),
        None => None,
    };

    let mut tx = state.pool.begin().await?;

    let course = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Course {course_id} not found.")))?;

    validate_active_weekdays(&course.active_weekdays)?;
    let active_set: HashSet<i32> = course.active_weekdays.iter().copied().collect();

    // Lock all schedule entries of this course in deterministic ID order
    let _locked: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE course_id = $1 ORDER BY id ASC FOR UPDATE",
    )
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?;

    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(&mut *tx)
    .await?;

    let matching = sqlx::query_as::<_, ScheduleEntryView>(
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
         WHERE se.course_id = $1
           AND se.lesson_date >= $2
           AND ($3::INT IS NULL OR se.subject_id = $3)
           AND (NOT $4::BOOL OR UPPER(s.category) = 'STAGE')
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .bind(payload.from_date)
    .bind(subject_filter)
    .bind(payload.only_stage)
    .fetch_all(&mut *tx)
    .await?;

    if matching.is_empty() {
        return Err(AppError::BadRequest(tr.shift_block_no_entries_err(
            &format_date_it(payload.from_date),
        )));
    }

    let planned: Vec<(&ScheduleEntryView, NaiveDate)> = matching
        .iter()
        .map(|entry| {
            let new_date = step_active_days(
                entry.lesson_date,
                payload.shift_days,
                &active_set,
                &holidays,
            );
            (entry, new_date)
        })
        .collect();

    let exclude_ids: Vec<i32> = matching.iter().map(|e| e.id).collect();
    let mut conflicts: Vec<String> = Vec::new();

    for &(entry, new_date) in &planned {
        let target_date_str = format_date_it(new_date);

        // 1. External employee overlap
        let emp_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.employee_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time, se.id",
        )
        .bind(entry.employee_id)
        .bind(&exclude_ids)
        .bind(new_date)
        .bind(entry.start_time)
        .bind(entry.end_time)
        .fetch_all(&mut *tx)
        .await?;

        for c in emp_conflicts {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            let msg = tr.swap_employee_conflict_err(
                &entry.employee_name,
                &target_date_str,
                &c.course_name,
                &c.classroom_name,
                &win,
            );
            if !conflicts.contains(&msg) {
                conflicts.push(msg);
            }
        }

        // 2. External classroom overlap
        let room_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.classroom_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time, se.id",
        )
        .bind(entry.classroom_id)
        .bind(&exclude_ids)
        .bind(new_date)
        .bind(entry.start_time)
        .bind(entry.end_time)
        .fetch_all(&mut *tx)
        .await?;

        for c in room_conflicts {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            let msg = tr.swap_classroom_conflict_err(
                &entry.classroom_name,
                &target_date_str,
                &c.course_name,
                &win,
            );
            if !conflicts.contains(&msg) {
                conflicts.push(msg);
            }
        }

        // 3. Same-course overlap against unshifted entries
        let course_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.course_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time, se.id",
        )
        .bind(entry.course_id)
        .bind(&exclude_ids)
        .bind(new_date)
        .bind(entry.start_time)
        .bind(entry.end_time)
        .fetch_all(&mut *tx)
        .await?;

        for c in course_conflicts {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            let msg = tr.swap_course_conflict_err(
                &entry.course_name,
                &target_date_str,
                &c.subject_name,
                &win,
            );
            if !conflicts.contains(&msg) {
                conflicts.push(msg);
            }
        }
    }

    let old_start = matching.first().map(|e| e.lesson_date);
    let old_end = matching.last().map(|e| e.lesson_date);
    let new_start = planned.first().map(|(_, d)| *d);
    let new_end = planned.last().map(|(_, d)| *d);

    let (gap_start, gap_end) = if payload.shift_days > 0 {
        match (old_start, new_start) {
            (Some(os), Some(ns)) => {
                let ge = step_active_days(ns, -1, &active_set, &holidays);
                if ge >= os {
                    (Some(os), Some(ge))
                } else {
                    (Some(os), Some(os))
                }
            }
            _ => (None, None),
        }
    } else {
        (None, None)
    };

    let count = matching.len();

    if payload.dry_run {
        tx.rollback().await?;
        return Ok(Json(ShiftBlockResponse {
            ok: conflicts.is_empty(),
            dry_run: true,
            affected_count: count,
            moved_count: 0,
            old_start,
            old_end,
            new_start,
            new_end,
            gap_start,
            gap_end,
            conflicts,
        }));
    }

    if !conflicts.is_empty() {
        return Err(AppError::Conflict(conflicts.join(" | ")));
    }

    let matching_ids: Vec<i32> = matching.iter().map(|e| e.id).collect();
    let before_shift_snaps = history::fetch_snapshots_by_ids(&mut tx, &matching_ids).await?;

    // 2-pass GiST-safe atomic update inside transaction:
    // Pass 1: Move all affected entries to unique sentinel dates outside real schedules
    for entry in &matching {
        sqlx::query(
            "UPDATE schedule_entries
             SET lesson_date = DATE '1800-01-01' + ($1::INT % 50000)
             WHERE id = $1",
        )
        .bind(entry.id)
        .execute(&mut *tx)
        .await?;
    }

    // Pass 2: Assign each entry its new active lesson_date
    for &(entry, new_date) in &planned {
        sqlx::query("UPDATE schedule_entries SET lesson_date = $1 WHERE id = $2")
            .bind(new_date)
            .bind(entry.id)
            .execute(&mut *tx)
            .await?;
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "BULK_SHIFT",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!(
            "Shifted {} lesson(s) in course #{} from {} by {:+} active day(s)",
            count,
            course_id,
            format_date_it(payload.from_date),
            payload.shift_days
        ),
        Some(json!({ "old_start": old_start, "old_end": old_end })),
        Some(json!({
            "course_id": course_id,
            "from_date": payload.from_date,
            "shift_days": payload.shift_days,
            "moved_count": count,
            "new_start": new_start,
            "new_end": new_end
        })),
        false,
    )
    .await?;

    let after_shift_snaps = history::fetch_snapshots_by_ids(&mut tx, &matching_ids).await?;
    history::record_history(
        &mut tx,
        course_id,
        Some(user.id),
        "shift_block",
        format!("Shift Block ({count} lessons, {:+}d)", payload.shift_days),
        format!("Sposta Blocco ({count} lezioni, {:+}g)", payload.shift_days),
        &before_shift_snaps,
        &after_shift_snaps,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(ShiftBlockResponse {
        ok: true,
        dry_run: false,
        affected_count: count,
        moved_count: count,
        old_start,
        old_end,
        new_start,
        new_end,
        gap_start,
        gap_end,
        conflicts: Vec::new(),
    }))
}

// --- Delete Range ---

#[derive(Debug, FromRow)]
struct DeleteRangeMatchRow {
    id: i32,
    lesson_date: NaiveDate,
    hours_count: Decimal,
    subject_id: i32,
    subject_name: String,
}

async fn delete_range_course(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<DeleteRangeRequest>,
) -> Result<Json<DeleteRangeResponse>, AppError> {
    let has_filter = payload.from_date.is_some()
        || payload.to_date.is_some()
        || payload.subject_id.is_some()
        || payload.only_stage
        || payload.employee_id.is_some();

    if !has_filter {
        return Err(AppError::BadRequest(tr.delete_range_filter_required_err()));
    }

    if let (Some(from_d), Some(to_d)) = (payload.from_date, payload.to_date) {
        if from_d > to_d {
            return Err(AppError::BadRequest(tr.delete_range_dates_order_err()));
        }
    }

    let subject_filter: Option<i32> = match payload.subject_id {
        Some(sid) => Some(
            i32::try_from(sid)
                .map_err(|_| AppError::BadRequest("Invalid subject_id.".to_string()))?,
        ),
        None => None,
    };

    let employee_filter: Option<i32> = match payload.employee_id {
        Some(eid) => Some(
            i32::try_from(eid)
                .map_err(|_| AppError::BadRequest("Invalid employee_id.".to_string()))?,
        ),
        None => None,
    };

    let mut tx = state.pool.begin().await?;

    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    let matched = sqlx::query_as::<_, DeleteRangeMatchRow>(
        "SELECT
             se.id,
             se.lesson_date,
             se.hours_count,
             se.subject_id,
             s.name AS subject_name
         FROM schedule_entries se
         JOIN subjects s ON s.id = se.subject_id
         WHERE se.course_id = $1
           AND ($2::DATE IS NULL OR se.lesson_date >= $2)
           AND ($3::DATE IS NULL OR se.lesson_date <= $3)
           AND ($4::INT IS NULL OR se.subject_id = $4)
           AND (NOT $5::BOOL OR UPPER(s.category) = 'STAGE')
           AND ($6::INT IS NULL OR se.employee_id = $6)
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC
         FOR UPDATE OF se",
    )
    .bind(course_id)
    .bind(payload.from_date)
    .bind(payload.to_date)
    .bind(subject_filter)
    .bind(payload.only_stage)
    .bind(employee_filter)
    .fetch_all(&mut *tx)
    .await?;

    let matched_count = matched.len();
    let total_hours: Decimal = matched
        .iter()
        .fold(Decimal::ZERO, |acc, r| acc + r.hours_count);
    let first_date = matched.first().map(|r| r.lesson_date);
    let last_date = matched.last().map(|r| r.lesson_date);

    let mut summary_map: HashMap<i32, DeleteRangeSubjectSummary> = HashMap::new();
    for row in &matched {
        let entry = summary_map
            .entry(row.subject_id)
            .or_insert_with(|| DeleteRangeSubjectSummary {
                subject_id: row.subject_id,
                subject_name: row.subject_name.clone(),
                count: 0,
                hours: Decimal::ZERO,
            });
        entry.count += 1;
        entry.hours += row.hours_count;
    }
    let mut subjects_summary: Vec<DeleteRangeSubjectSummary> = summary_map.into_values().collect();
    subjects_summary.sort_by(|a, b| a.subject_name.cmp(&b.subject_name));

    if payload.dry_run {
        tx.rollback().await?;
        return Ok(Json(DeleteRangeResponse {
            ok: true,
            dry_run: true,
            matched_count,
            total_hours,
            deleted_count: 0,
            deleted_hours: Decimal::ZERO,
            first_date,
            last_date,
            subjects_summary,
        }));
    }

    if matched.is_empty() {
        return Err(AppError::BadRequest(tr.delete_range_no_entries_err()));
    }

    let ids: Vec<i32> = matched.iter().map(|r| r.id).collect();
    let before_del_snaps = history::fetch_snapshots_by_ids(&mut tx, &ids).await?;
    let result = sqlx::query("DELETE FROM schedule_entries WHERE id = ANY($1)")
        .bind(&ids)
        .execute(&mut *tx)
        .await?;

    let deleted_count = result.rows_affected() as usize;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE_RANGE",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!(
            "Deleted {} lesson(s) ({}h) in course #{}",
            deleted_count, total_hours, course_id
        ),
        Some(json!({
            "course_id": course_id,
            "deleted_count": deleted_count,
            "deleted_hours": total_hours,
            "first_date": first_date,
            "last_date": last_date,
            "subject_id": payload.subject_id,
            "only_stage": payload.only_stage,
            "employee_id": payload.employee_id
        })),
        None,
        false,
    )
    .await?;

    if !before_del_snaps.is_empty() {
        history::record_history(
            &mut tx,
            course_id,
            Some(user.id),
            "delete_range",
            format!("Delete Range ({deleted_count} lessons)"),
            format!("Elimina intervallo ({deleted_count} lezioni)"),
            &before_del_snaps,
            &[],
        )
        .await?;
    }

    tx.commit().await?;

    Ok(Json(DeleteRangeResponse {
        ok: true,
        dry_run: false,
        matched_count,
        total_hours,
        deleted_count,
        deleted_hours: total_hours,
        first_date,
        last_date,
        subjects_summary,
    }))
}

// --- Change Time Range ---

async fn update_times_course(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<UpdateTimesRequest>,
) -> Result<Json<UpdateTimesResponse>, AppError> {
    if payload.new_end_time <= payload.new_start_time {
        return Err(AppError::BadRequest(tr.update_times_order_err()));
    }

    if let Some(to_d) = payload.to_date {
        if payload.from_date > to_d {
            return Err(AppError::BadRequest(tr.delete_range_dates_order_err()));
        }
    }

    let subject_filter: Option<i32> = match payload.subject_id {
        Some(sid) => Some(
            i32::try_from(sid)
                .map_err(|_| AppError::BadRequest("Invalid subject_id.".to_string()))?,
        ),
        None => None,
    };

    let employee_filter: Option<i32> = match payload.employee_id {
        Some(eid) => Some(
            i32::try_from(eid)
                .map_err(|_| AppError::BadRequest("Invalid employee_id.".to_string()))?,
        ),
        None => None,
    };

    let mut tx = state.pool.begin().await?;

    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    // Lock all course entries in deterministic ID order to avoid deadlocks
    let _locked: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE course_id = $1 ORDER BY id ASC FOR UPDATE",
    )
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?;

    let matched = sqlx::query_as::<_, ScheduleEntryView>(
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
         WHERE se.course_id = $1
           AND se.lesson_date >= $2
           AND ($3::DATE IS NULL OR se.lesson_date <= $3)
           AND ($4::INT IS NULL OR se.subject_id = $4)
           AND (NOT $5::BOOL OR UPPER(s.category) = 'STAGE')
           AND ($6::INT IS NULL OR se.employee_id = $6)
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .bind(payload.from_date)
    .bind(payload.to_date)
    .bind(subject_filter)
    .bind(payload.only_stage)
    .bind(employee_filter)
    .fetch_all(&mut *tx)
    .await?;

    let matched_count = matched.len();
    let old_total_hours: Decimal = matched
        .iter()
        .fold(Decimal::ZERO, |acc, r| acc + r.hours_count);
    let secs = (payload.new_end_time - payload.new_start_time).num_seconds();
    let new_hours_per_entry = (Decimal::from(secs) / Decimal::from(3600)).round_dp(2);
    let new_total_hours = new_hours_per_entry * Decimal::from(matched_count as i64);
    let first_date = matched.first().map(|r| r.lesson_date);
    let last_date = matched.last().map(|r| r.lesson_date);

    let exclude_ids: Vec<i32> = matched.iter().map(|e| e.id).collect();
    let mut conflicts: Vec<String> = Vec::new();
    let mut seen_dates: HashSet<NaiveDate> = HashSet::new();

    for entry in &matched {
        let date_str = format_date_it(entry.lesson_date);

        // 0. Internal collision if two selected entries share the exact same date
        if !seen_dates.insert(entry.lesson_date) {
            let msg = tr.update_times_same_day_conflict_err(&date_str);
            if !conflicts.contains(&msg) {
                conflicts.push(msg);
            }
        }

        // 1. External employee overlap
        let emp_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.employee_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time, se.id",
        )
        .bind(entry.employee_id)
        .bind(&exclude_ids)
        .bind(entry.lesson_date)
        .bind(payload.new_start_time)
        .bind(payload.new_end_time)
        .fetch_all(&mut *tx)
        .await?;

        for c in emp_conflicts {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            let msg = tr.swap_employee_conflict_err(
                &entry.employee_name,
                &date_str,
                &c.course_name,
                &c.classroom_name,
                &win,
            );
            if !conflicts.contains(&msg) {
                conflicts.push(msg);
            }
        }

        // 2. External classroom overlap
        let room_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.classroom_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time, se.id",
        )
        .bind(entry.classroom_id)
        .bind(&exclude_ids)
        .bind(entry.lesson_date)
        .bind(payload.new_start_time)
        .bind(payload.new_end_time)
        .fetch_all(&mut *tx)
        .await?;

        for c in room_conflicts {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            let msg = tr.swap_classroom_conflict_err(
                &entry.classroom_name,
                &date_str,
                &c.course_name,
                &win,
            );
            if !conflicts.contains(&msg) {
                conflicts.push(msg);
            }
        }

        // 3. Overlapping unselected lessons in the same course on the same day
        let course_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.course_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time, se.id",
        )
        .bind(entry.course_id)
        .bind(&exclude_ids)
        .bind(entry.lesson_date)
        .bind(payload.new_start_time)
        .bind(payload.new_end_time)
        .fetch_all(&mut *tx)
        .await?;

        for c in course_conflicts {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            let msg = tr.swap_course_conflict_err(
                &entry.course_name,
                &date_str,
                &c.subject_name,
                &win,
            );
            if !conflicts.contains(&msg) {
                conflicts.push(msg);
            }
        }
    }

    if payload.dry_run {
        tx.rollback().await?;
        return Ok(Json(UpdateTimesResponse {
            ok: conflicts.is_empty(),
            dry_run: true,
            matched_count,
            updated_count: 0,
            first_date,
            last_date,
            old_total_hours,
            new_total_hours,
            conflicts,
        }));
    }

    if matched.is_empty() {
        return Err(AppError::BadRequest(tr.delete_range_no_entries_err()));
    }

    if !conflicts.is_empty() {
        return Err(AppError::Conflict(conflicts.join(" | ")));
    }

    let before_time_snaps = history::fetch_snapshots_by_ids(&mut tx, &exclude_ids).await?;

    let result = sqlx::query(
        "UPDATE schedule_entries
         SET start_time  = $1,
             end_time    = $2,
             hours_count = $3
         WHERE id = ANY($4)",
    )
    .bind(payload.new_start_time)
    .bind(payload.new_end_time)
    .bind(new_hours_per_entry)
    .bind(&exclude_ids)
    .execute(&mut *tx)
    .await?;

    let updated_count = result.rows_affected() as usize;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE_TIMES",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!(
            "Updated time window to {}–{} for {} lesson(s) in course #{} ({}h → {}h)",
            payload.new_start_time.format("%H:%M"),
            payload.new_end_time.format("%H:%M"),
            updated_count,
            course_id,
            old_total_hours,
            new_total_hours
        ),
        Some(json!({ "old_total_hours": old_total_hours, "first_date": first_date, "last_date": last_date })),
        Some(json!({
            "course_id": course_id,
            "updated_count": updated_count,
            "new_start_time": payload.new_start_time.format("%H:%M").to_string(),
            "new_end_time": payload.new_end_time.format("%H:%M").to_string(),
            "new_total_hours": new_total_hours
        })),
        false,
    )
    .await?;

    let after_time_snaps = history::fetch_snapshots_by_ids(&mut tx, &exclude_ids).await?;
    let time_win = format!(
        "{}–{}",
        payload.new_start_time.format("%H:%M"),
        payload.new_end_time.format("%H:%M")
    );
    history::record_history(
        &mut tx,
        course_id,
        Some(user.id),
        "change_times",
        format!("Change times ({time_win}, {updated_count} lessons)"),
        format!("Cambia orari ({time_win}, {updated_count} lezioni)"),
        &before_time_snaps,
        &after_time_snaps,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(UpdateTimesResponse {
        ok: true,
        dry_run: false,
        matched_count,
        updated_count,
        first_date,
        last_date,
        old_total_hours,
        new_total_hours,
        conflicts: Vec::new(),
    }))
}

// --- Bulk Replace Teacher / Tutor ---

#[derive(Debug, FromRow)]
struct CourseScheduledEmpRow {
    employee_id: i32,
    full_name: String,
    role_function: String,
    lesson_count: i64,
    total_hours: Decimal,
    subject_ids: Vec<i32>,
}

async fn list_course_scheduled_employees(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
) -> Result<Json<Vec<CourseScheduledEmployeeOption>>, AppError> {
    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&state.pool)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    let rows = sqlx::query_as::<_, CourseScheduledEmpRow>(
        "SELECT
             se.employee_id,
             e.first_name || ' ' || e.last_name AS full_name,
             e.role_function,
             COUNT(*) AS lesson_count,
             COALESCE(SUM(se.hours_count), 0) AS total_hours,
             ARRAY_AGG(DISTINCT se.subject_id ORDER BY se.subject_id) AS subject_ids
         FROM schedule_entries se
         JOIN employees e ON e.id = se.employee_id
         WHERE se.course_id = $1
         GROUP BY se.employee_id, e.first_name, e.last_name, e.role_function
         ORDER BY e.last_name ASC, e.first_name ASC, se.employee_id ASC",
    )
    .bind(course_id)
    .fetch_all(&state.pool)
    .await?;

    let items = rows
        .into_iter()
        .map(|r| CourseScheduledEmployeeOption {
            employee_id: r.employee_id,
            full_name: r.full_name,
            role_function: r.role_function,
            lesson_count: r.lesson_count,
            total_hours: r.total_hours,
            subject_ids: r.subject_ids,
        })
        .collect();

    Ok(Json(items))
}

#[derive(Debug, FromRow)]
struct ReplaceMatchRow {
    id: i32,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
    subject_id: i32,
    subject_name: String,
    subject_category: String,
    employee_role: String,
}

async fn replace_employee_course(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<ReplaceEmployeeRequest>,
) -> Result<Json<ReplaceEmployeeResponse>, AppError> {
    if payload.from_employee_id == payload.to_employee_id {
        return Err(AppError::BadRequest(tr.replace_same_employee_err()));
    }

    if let (Some(from_d), Some(to_d)) = (payload.from_date, payload.to_date) {
        if from_d > to_d {
            return Err(AppError::BadRequest(tr.delete_range_dates_order_err()));
        }
    }

    let from_emp_id = i32::try_from(payload.from_employee_id)
        .map_err(|_| AppError::BadRequest("Invalid from_employee_id.".to_string()))?;
    let to_emp_id = i32::try_from(payload.to_employee_id)
        .map_err(|_| AppError::BadRequest("Invalid to_employee_id.".to_string()))?;
    let subject_filter: Option<i32> = match payload.subject_id {
        Some(sid) => Some(
            i32::try_from(sid)
                .map_err(|_| AppError::BadRequest("Invalid subject_id.".to_string()))?,
        ),
        None => None,
    };

    let role_filter = match payload
        .role
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("teacher") => "teacher",
        Some("tutor") => "tutor",
        _ => "all",
    };

    let mut tx = state.pool.begin().await?;

    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    let to_emp_name: String = sqlx::query_scalar(
        "SELECT first_name || ' ' || last_name FROM employees WHERE id = $1",
    )
    .bind(to_emp_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::BadRequest("Replacement employee not found.".to_string()))?;

    // Lock all entries of this course in deterministic ID order
    let _locked: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE course_id = $1 ORDER BY id ASC FOR UPDATE",
    )
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?;

    let raw_matched = sqlx::query_as::<_, ReplaceMatchRow>(
        "SELECT
             se.id,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             se.subject_id,
             s.name AS subject_name,
             s.category AS subject_category,
             e.role_function AS employee_role
         FROM schedule_entries se
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         WHERE se.course_id = $1
           AND se.employee_id = $2
           AND ($3::DATE IS NULL OR se.lesson_date >= $3)
           AND ($4::DATE IS NULL OR se.lesson_date <= $4)
           AND ($5::INT IS NULL OR se.subject_id = $5)
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .bind(from_emp_id)
    .bind(payload.from_date)
    .bind(payload.to_date)
    .bind(subject_filter)
    .fetch_all(&mut *tx)
    .await?;

    let matched: Vec<ReplaceMatchRow> = raw_matched
        .into_iter()
        .filter(|r| match role_filter {
            "tutor" => {
                r.employee_role.to_lowercase().contains("tutor")
                    || r.subject_category.eq_ignore_ascii_case("STAGE")
            }
            "teacher" => {
                !r.subject_category.eq_ignore_ascii_case("STAGE")
                    && (r.employee_role.to_lowercase().contains("docente")
                        || r.employee_role.to_lowercase().contains("teacher"))
            }
            _ => true,
        })
        .collect();

    let matched_count = matched.len();
    let total_hours: Decimal = matched
        .iter()
        .fold(Decimal::ZERO, |acc, r| acc + r.hours_count);
    let first_date = matched.first().map(|r| r.lesson_date);
    let last_date = matched.last().map(|r| r.lesson_date);
    let matched_ids: Vec<i32> = matched.iter().map(|r| r.id).collect();

    // Soft qualification check: detect any matched lesson subjects that to_emp_id is not qualified for
    let qualified_subject_ids: HashSet<i32> = sqlx::query_scalar::<_, i64>(
        "SELECT subject_id FROM employee_subjects WHERE employee_id = $1",
    )
    .bind(i64::from(to_emp_id))
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|id| id as i32)
    .collect();

    let mut unqualified_subjects: Vec<String> = Vec::new();
    let mut unqualified_lesson_count: usize = 0;
    for entry in &matched {
        if !qualified_subject_ids.contains(&entry.subject_id) {
            unqualified_lesson_count += 1;
            if !unqualified_subjects.contains(&entry.subject_name) {
                unqualified_subjects.push(entry.subject_name.clone());
            }
        }
    }

    let mut conflicts: Vec<String> = Vec::new();
    for entry in &matched {
        let date_str = format_date_it(entry.lesson_date);

        // Check if replacement employee already has any overlapping lesson across ALL courses
        let emp_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
            "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                    se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.employee_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time, se.id",
        )
        .bind(to_emp_id)
        .bind(&matched_ids)
        .bind(entry.lesson_date)
        .bind(entry.start_time)
        .bind(entry.end_time)
        .fetch_all(&mut *tx)
        .await?;

        for c in emp_conflicts {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            let msg = tr.swap_employee_conflict_err(
                &to_emp_name,
                &date_str,
                &c.course_name,
                &c.classroom_name,
                &win,
            );
            if !conflicts.contains(&msg) {
                conflicts.push(msg);
            }
        }
    }

    if payload.dry_run {
        tx.rollback().await?;
        return Ok(Json(ReplaceEmployeeResponse {
            ok: conflicts.is_empty(),
            dry_run: true,
            matched_count,
            updated_count: 0,
            total_hours,
            first_date,
            last_date,
            conflicts,
            to_employee_name: to_emp_name,
            unqualified_subjects,
            unqualified_lesson_count,
        }));
    }

    if matched.is_empty() {
        return Err(AppError::BadRequest(tr.delete_range_no_entries_err()));
    }

    if !conflicts.is_empty() {
        return Err(AppError::Conflict(conflicts.join(" | ")));
    }

    let before_rep_snaps = history::fetch_snapshots_by_ids(&mut tx, &matched_ids).await?;

    let result = sqlx::query(
        "UPDATE schedule_entries
         SET employee_id = $1
         WHERE id = ANY($2)",
    )
    .bind(to_emp_id)
    .bind(&matched_ids)
    .execute(&mut *tx)
    .await?;

    let updated_count = result.rows_affected() as usize;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "REPLACE_STAFF",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!(
            "Replaced staff (#{} → {} #{}) on {} lesson(s) ({}h) in course #{}",
            from_emp_id, to_emp_name, to_emp_id, updated_count, total_hours, course_id
        ),
        Some(json!({ "from_employee_id": from_emp_id })),
        Some(json!({
            "course_id": course_id,
            "to_employee_id": to_emp_id,
            "to_employee_name": to_emp_name,
            "updated_count": updated_count,
            "total_hours": total_hours,
            "first_date": first_date,
            "last_date": last_date
        })),
        false,
    )
    .await?;

    let after_rep_snaps = history::fetch_snapshots_by_ids(&mut tx, &matched_ids).await?;
    history::record_history(
        &mut tx,
        course_id,
        Some(user.id),
        "replace_teacher",
        format!("Replace Teacher → {to_emp_name} ({updated_count} lessons)"),
        format!("Sostituisci Docente → {to_emp_name} ({updated_count} lezioni)"),
        &before_rep_snaps,
        &after_rep_snaps,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(ReplaceEmployeeResponse {
        ok: true,
        dry_run: false,
        matched_count,
        updated_count,
        total_hours,
        first_date,
        last_date,
        conflicts: Vec::new(),
        to_employee_name: to_emp_name,
        unqualified_subjects,
        unqualified_lesson_count,
    }))
}

// --- Shift Entire Course Start Date ---

fn next_or_same_active_day(
    start: NaiveDate,
    active_set: &HashSet<i32>,
    holidays: &[Holiday],
) -> NaiveDate {
    let mut cur = start;
    for _ in 0..10_000 {
        if is_active_teaching_day(cur, active_set, holidays) {
            return cur;
        }
        cur += Duration::days(1);
    }
    start
}

fn count_active_days_signed(
    from: NaiveDate,
    to: NaiveDate,
    active_set: &HashSet<i32>,
    holidays: &[Holiday],
) -> i32 {
    if to == from {
        return 0;
    }
    let step: i64 = if to > from { 1 } else { -1 };
    let mut cur = from;
    let mut count = 0_i32;
    let mut guard = 0_i32;
    while cur != to && guard < 10_000 {
        cur += Duration::days(step);
        if is_active_teaching_day(cur, active_set, holidays) {
            count += step as i32;
        }
        guard += 1;
    }
    count
}

fn compute_projection_with_holidays(
    start_date: NaiveDate,
    total_hours: Decimal,
    daily_hours: Decimal,
    active_set: &HashSet<i32>,
    holidays: &[Holiday],
) -> (NaiveDate, i32) {
    let mut current_date = start_date;
    let mut accumulated = Decimal::ZERO;
    let mut holidays_skipped = 0_i32;
    for _ in 0..10_000 {
        let iso_wd = current_date.weekday().number_from_monday() as i32;
        if active_set.contains(&iso_wd) {
            if holidays.iter().any(|h| h.matches_date(current_date)) {
                holidays_skipped += 1;
            } else {
                accumulated += daily_hours;
                if accumulated >= total_hours {
                    return (current_date, holidays_skipped);
                }
            }
        }
        current_date += Duration::days(1);
    }
    (start_date, holidays_skipped)
}

fn count_holidays_in_span(
    from: NaiveDate,
    to: NaiveDate,
    active_set: &HashSet<i32>,
    holidays: &[Holiday],
) -> i32 {
    if to < from {
        return 0;
    }
    let mut cur = from;
    let mut count = 0_i32;
    let mut guard = 0_i32;
    while cur <= to && guard < 10_000 {
        let iso_wd = cur.weekday().number_from_monday() as i32;
        if active_set.contains(&iso_wd) && holidays.iter().any(|h| h.matches_date(cur)) {
            count += 1;
        }
        cur += Duration::days(1);
        guard += 1;
    }
    count
}

async fn shift_course_start(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<ShiftCourseStartRequest>,
) -> Result<Json<ShiftCourseStartResponse>, AppError> {
    let mut tx = state.pool.begin().await?;

    let course = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(course_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Course {course_id} not found.")))?;

    validate_active_weekdays(&course.active_weekdays)?;
    let active_set: HashSet<i32> = course.active_weekdays.iter().copied().collect();

    // Lock all schedule entries of this course in deterministic ID order
    let _locked: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE course_id = $1 ORDER BY id ASC FOR UPDATE",
    )
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?;

    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(&mut *tx)
    .await?;

    let effective_new_start_date =
        next_or_same_active_day(payload.new_start_date, &active_set, &holidays);

    let start_date_note = if effective_new_start_date != payload.new_start_date {
        let chosen_str = format_date_it(payload.new_start_date);
        let eff_str = format_date_it(effective_new_start_date);
        if let Some(hol) = holidays
            .iter()
            .find(|h| h.matches_date(payload.new_start_date))
        {
            Some(tr.shift_start_holiday_note(&chosen_str, &hol.name, &eff_str))
        } else {
            Some(tr.shift_start_inactive_note(&chosen_str, &eff_str))
        }
    } else {
        None
    };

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
         WHERE se.course_id = $1
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .fetch_all(&mut *tx)
    .await?;

    let (new_projected_end_date, proj_holidays_skipped) = compute_projection_with_holidays(
        payload.new_start_date,
        course.total_hours,
        course.daily_hours,
        &active_set,
        &holidays,
    );

    let anchor_old = entries
        .first()
        .map(|e| e.lesson_date)
        .unwrap_or_else(|| next_or_same_active_day(course.start_date, &active_set, &holidays));

    let active_days_offset = count_active_days_signed(
        anchor_old,
        effective_new_start_date,
        &active_set,
        &holidays,
    );

    let mut date_map: HashMap<NaiveDate, NaiveDate> = HashMap::new();
    let mut used_target_dates: HashSet<NaiveDate> = HashSet::new();
    if active_days_offset != 0 {
        for entry in &entries {
            if !date_map.contains_key(&entry.lesson_date) {
                let mut target = step_active_days(
                    entry.lesson_date,
                    active_days_offset,
                    &active_set,
                    &holidays,
                );
                while used_target_dates.contains(&target) {
                    target = step_active_days(target, 1, &active_set, &holidays);
                }
                used_target_dates.insert(target);
                date_map.insert(entry.lesson_date, target);
            }
        }
    }

    let planned: Vec<(&ScheduleEntryView, NaiveDate)> = entries
        .iter()
        .map(|e| {
            let new_date = date_map
                .get(&e.lesson_date)
                .copied()
                .unwrap_or(e.lesson_date);
            (e, new_date)
        })
        .collect();

    let exclude_ids: Vec<i32> = entries.iter().map(|e| e.id).collect();
    let mut conflicts: Vec<String> = Vec::new();

    if active_days_offset != 0 {
        for &(entry, new_date) in &planned {
            let target_date_str = format_date_it(new_date);

            // 1. External employee overlap across all other courses
            let emp_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
                "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                        se.start_time, se.end_time
                 FROM schedule_entries se
                 JOIN courses c ON c.id = se.course_id
                 JOIN subjects s ON s.id = se.subject_id
                 JOIN classrooms cl ON cl.id = se.classroom_id
                 WHERE se.employee_id = $1
                   AND NOT (se.id = ANY($2))
                   AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
                 ORDER BY se.start_time, se.id",
            )
            .bind(entry.employee_id)
            .bind(&exclude_ids)
            .bind(new_date)
            .bind(entry.start_time)
            .bind(entry.end_time)
            .fetch_all(&mut *tx)
            .await?;

            for c in emp_conflicts {
                let win = format!(
                    "{}–{}",
                    c.start_time.format("%H:%M"),
                    c.end_time.format("%H:%M")
                );
                let msg = tr.swap_employee_conflict_err(
                    &entry.employee_name,
                    &target_date_str,
                    &c.course_name,
                    &c.classroom_name,
                    &win,
                );
                if !conflicts.contains(&msg) {
                    conflicts.push(msg);
                }
            }

            // 2. External classroom overlap across all other courses
            let room_conflicts = sqlx::query_as::<_, ShiftBlockConflictDetail>(
                "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                        se.start_time, se.end_time
                 FROM schedule_entries se
                 JOIN courses c ON c.id = se.course_id
                 JOIN subjects s ON s.id = se.subject_id
                 JOIN classrooms cl ON cl.id = se.classroom_id
                 WHERE se.classroom_id = $1
                   AND NOT (se.id = ANY($2))
                   AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
                 ORDER BY se.start_time, se.id",
            )
            .bind(entry.classroom_id)
            .bind(&exclude_ids)
            .bind(new_date)
            .bind(entry.start_time)
            .bind(entry.end_time)
            .fetch_all(&mut *tx)
            .await?;

            for c in room_conflicts {
                let win = format!(
                    "{}–{}",
                    c.start_time.format("%H:%M"),
                    c.end_time.format("%H:%M")
                );
                let msg = tr.swap_classroom_conflict_err(
                    &entry.classroom_name,
                    &target_date_str,
                    &c.course_name,
                    &win,
                );
                if !conflicts.contains(&msg) {
                    conflicts.push(msg);
                }
            }
        }
    }

    let old_first_lesson = entries.first().map(|e| e.lesson_date);
    let old_last_lesson = entries.last().map(|e| e.lesson_date);
    let new_first_lesson = planned.first().map(|(_, d)| *d);
    let new_last_lesson = planned.last().map(|(_, d)| *d);
    let total_hours: Decimal = entries
        .iter()
        .fold(Decimal::ZERO, |acc, e| acc + e.hours_count);
    let affected_count = if active_days_offset != 0 {
        planned.len()
    } else {
        0
    };

    let holidays_skipped = match new_last_lesson {
        Some(last_d) => count_holidays_in_span(
            payload.new_start_date,
            last_d.max(new_projected_end_date),
            &active_set,
            &holidays,
        ),
        None => proj_holidays_skipped,
    };

    if payload.dry_run {
        tx.rollback().await?;
        return Ok(Json(ShiftCourseStartResponse {
            ok: conflicts.is_empty(),
            dry_run: true,
            current_start_date: course.start_date,
            new_start_date: payload.new_start_date,
            effective_new_start_date,
            start_date_note,
            affected_count,
            moved_count: 0,
            total_hours,
            active_days_offset,
            holidays_skipped,
            old_first_lesson,
            new_first_lesson,
            old_last_lesson,
            new_last_lesson,
            new_projected_end_date,
            conflicts,
        }));
    }

    if !conflicts.is_empty() {
        return Err(AppError::Conflict(conflicts.join(" | ")));
    }

    sqlx::query("UPDATE courses SET start_date = $1 WHERE id = $2")
        .bind(payload.new_start_date)
        .bind(course_id)
        .execute(&mut *tx)
        .await?;

    if active_days_offset != 0 && !planned.is_empty() {
        // 2-pass GiST-safe atomic update inside transaction:
        // Pass 1: Move all course entries to unique sentinel dates outside real schedules
        for entry in &entries {
            sqlx::query(
                "UPDATE schedule_entries
                 SET lesson_date = DATE '1800-01-01' + ($1::INT % 50000)
                 WHERE id = $1",
            )
            .bind(entry.id)
            .execute(&mut *tx)
            .await?;
        }

        // Pass 2: Assign each entry its new mapped active lesson_date
        for &(entry, new_date) in &planned {
            sqlx::query("UPDATE schedule_entries SET lesson_date = $1 WHERE id = $2")
                .bind(new_date)
                .bind(entry.id)
                .execute(&mut *tx)
                .await?;
        }
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "SHIFT_START",
        "course",
        Some(&course_id.to_string()),
        &format!(
            "Shifted course '{}' start date from {} to {} ({} lesson(s) moved)",
            course.name,
            format_date_it(course.start_date),
            format_date_it(payload.new_start_date),
            affected_count
        ),
        Some(json!({
            "start_date": course.start_date,
            "old_first_lesson": old_first_lesson,
            "old_last_lesson": old_last_lesson
        })),
        Some(json!({
            "start_date": payload.new_start_date,
            "new_first_lesson": new_first_lesson,
            "new_last_lesson": new_last_lesson,
            "new_projected_end_date": new_projected_end_date,
            "moved_count": affected_count,
            "active_days_offset": active_days_offset
        })),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(ShiftCourseStartResponse {
        ok: true,
        dry_run: false,
        current_start_date: course.start_date,
        new_start_date: payload.new_start_date,
        effective_new_start_date,
        start_date_note,
        affected_count,
        moved_count: affected_count,
        total_hours,
        active_days_offset,
        holidays_skipped,
        old_first_lesson,
        new_first_lesson,
        old_last_lesson,
        new_last_lesson,
        new_projected_end_date,
        conflicts: Vec::new(),
    }))
}

#[derive(Debug, Deserialize)]
struct CloneCourseForm {
    name: String,
    start_date: NaiveDate,
    include_subjects: Option<String>,
    include_lessons: Option<String>,
    skip_holidays_weekends: Option<String>,
}

fn form_flag_is_on(val: Option<&str>) -> bool {
    matches!(
        val.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1") | Some("true") | Some("on") | Some("yes")
    )
}

fn is_weekend_or_holiday(date: NaiveDate, holidays: &[Holiday]) -> bool {
    date.weekday().number_from_monday() >= 6 || holidays.iter().any(|h| h.matches_date(date))
}

/// Pure helper mapping distinct chronological lesson dates to their proportionally
/// shifted target dates, optionally advancing past weekends & configured holidays
/// while preserving chronological separation between distinct original dates.
fn compute_cloned_date_map(
    distinct_orig_dates: &[NaiveDate],
    anchor_date: NaiveDate,
    new_start_date: NaiveDate,
    skip_holidays_weekends: bool,
    holidays: &[Holiday],
) -> (HashMap<NaiveDate, NaiveDate>, usize) {
    let mut map = HashMap::new();
    let mut dates_shifted: usize = 0;
    let mut last_target: Option<NaiveDate> = None;

    for &orig_d in distinct_orig_dates {
        let proportional = new_start_date + (orig_d - anchor_date);
        let mut target = proportional;

        if skip_holidays_weekends {
            if let Some(prev) = last_target {
                if target <= prev {
                    target = prev + Duration::days(1);
                }
            }
            while is_weekend_or_holiday(target, holidays) {
                target += Duration::days(1);
            }
            if target != proportional {
                dates_shifted += 1;
            }
        }

        last_target = Some(target);
        map.insert(orig_d, target);
    }

    (map, dates_shifted)
}

#[derive(Debug, FromRow)]
struct OrigScheduleRow {
    employee_id: i32,
    subject_id: i32,
    classroom_id: i32,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
    notes: Option<String>,
}

async fn clone_course(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
    Form(form): Form<CloneCourseForm>,
) -> Result<Response, AppError> {
    if !user.is_admin() {
        return Err(AppError::Forbidden(tr.t("clone.forbidden").to_string()));
    }

    let new_name = form.name.trim();
    if new_name.is_empty() {
        return Err(AppError::BadRequest(
            "Course name is required.".to_string(),
        ));
    }

    let include_subjects = form_flag_is_on(form.include_subjects.as_deref());
    let include_lessons = form_flag_is_on(form.include_lessons.as_deref());
    let skip_holidays_weekends = form_flag_is_on(form.skip_holidays_weekends.as_deref());

    let mut tx = state.pool.begin().await?;

    let orig = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Course {course_id} not found.")))?;

    let cloned = sqlx::query_as::<_, Course>(
        "INSERT INTO courses (
             name, description, total_hours, classroom_hours, stage_hours,
             start_date, session_type, daily_start_time, daily_hours,
             classroom_id, active_weekdays, parent_course_id, color_code
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         RETURNING id, name, description, total_hours, classroom_hours, stage_hours,
                   start_date, session_type, daily_start_time, daily_hours,
                   classroom_id, active_weekdays, parent_course_id, color_code",
    )
    .bind(new_name)
    .bind(&orig.description)
    .bind(orig.total_hours)
    .bind(orig.classroom_hours)
    .bind(orig.stage_hours)
    .bind(form.start_date)
    .bind(orig.session_type)
    .bind(orig.daily_start_time)
    .bind(orig.daily_hours)
    .bind(orig.classroom_id)
    .bind(&orig.active_weekdays)
    .bind(orig.parent_course_id)
    .bind(&orig.color_code)
    .fetch_one(&mut *tx)
    .await?;

    let mut subjects_copied: u64 = 0;
    if include_subjects {
        let res = sqlx::query(
            "INSERT INTO course_subjects (course_id, subject_id, required_hours)
             SELECT $1, subject_id, required_hours
             FROM course_subjects
             WHERE course_id = $2",
        )
        .bind(i64::from(cloned.id))
        .bind(i64::from(orig.id))
        .execute(&mut *tx)
        .await?;
        subjects_copied = res.rows_affected();
    }

    let mut lessons_created: usize = 0;
    let mut dates_shifted: usize = 0;

    if include_lessons {
        let orig_lessons = sqlx::query_as::<_, OrigScheduleRow>(
            "SELECT employee_id, subject_id, classroom_id, lesson_date,
                    start_time, end_time, hours_count, notes
             FROM schedule_entries
             WHERE course_id = $1
             ORDER BY lesson_date ASC, start_time ASC, id ASC",
        )
        .bind(orig.id)
        .fetch_all(&mut *tx)
        .await?;

        if !orig_lessons.is_empty() {
            let holidays = if skip_holidays_weekends {
                sqlx::query_as::<_, Holiday>(
                    "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
                     FROM holidays",
                )
                .fetch_all(&mut *tx)
                .await?
            } else {
                Vec::new()
            };

            let anchor_date = orig_lessons[0].lesson_date;
            let mut distinct_dates: Vec<NaiveDate> = Vec::new();
            for row in &orig_lessons {
                if distinct_dates.last() != Some(&row.lesson_date) {
                    distinct_dates.push(row.lesson_date);
                }
            }

            let (date_map, shifted_cnt) = compute_cloned_date_map(
                &distinct_dates,
                anchor_date,
                form.start_date,
                skip_holidays_weekends,
                &holidays,
            );
            dates_shifted = shifted_cnt;

            for row in &orig_lessons {
                let target_date = *date_map.get(&row.lesson_date).unwrap_or(&form.start_date);
                sqlx::query(
                    "INSERT INTO schedule_entries (
                         course_id, employee_id, subject_id, classroom_id,
                         lesson_date, start_time, end_time, hours_count, notes
                     )
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
                )
                .bind(cloned.id)
                .bind(row.employee_id)
                .bind(row.subject_id)
                .bind(row.classroom_id)
                .bind(target_date)
                .bind(row.start_time)
                .bind(row.end_time)
                .bind(row.hours_count)
                .bind(&row.notes)
                .execute(&mut *tx)
                .await?;
                lessons_created += 1;
            }
        }
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CLONE",
        "course",
        Some(&cloned.id.to_string()),
        &format!(
            "Cloned course '{}' (#{}) -> '{}' (#{}) starting {} ({} subjects, {} lessons, {} dates shifted)",
            orig.name,
            orig.id,
            cloned.name,
            cloned.id,
            format_date_it(cloned.start_date),
            subjects_copied,
            lessons_created,
            dates_shifted
        ),
        None,
        Some(json!({
            "source_course_id": orig.id,
            "cloned_course_id": cloned.id,
            "new_name": cloned.name,
            "new_start_date": cloned.start_date,
            "include_subjects": include_subjects,
            "subjects_copied": subjects_copied,
            "include_lessons": include_lessons,
            "lessons_created": lessons_created,
            "skip_holidays_weekends": skip_holidays_weekends,
            "dates_shifted": dates_shifted
        })),
        false,
    )
    .await?;

    tx.commit().await?;

    let target = format!(
        "/courses/{}?cloned=1&lessons={}&shifted={}",
        cloned.id, lessons_created, dates_shifted
    );
    Ok(Redirect::to(&target).into_response())
}

#[cfg(test)]
mod clone_tests {
    use super::*;

    #[test]
    fn cloned_dates_shift_proportionally_and_skip_weekends_and_holidays() {
        let anchor = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(); // Tuesday
        let d2 = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap(); // +2 days
        let d3 = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(); // +3 days

        // New start: Thu 2026-12-24 -> +2 days = Sat Dec 26 (weekend + St Stephen),
        // Dec 27 = Sun -> advances to Mon Dec 28; +3 days = Sun Dec 27 -> advances past Dec 28 to Tue Dec 29
        let new_start = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        let holidays = vec![
            Holiday {
                id: 1,
                name: "Christmas".to_string(),
                day: 25,
                month: 12,
                year: None,
                end_day: Some(26),
                end_month: Some(12),
                end_year: None,
                is_recurring: true,
                rule: None,
            },
            Holiday {
                id: 2,
                name: "Pasquetta".to_string(),
                day: 6,
                month: 4,
                year: None,
                end_day: None,
                end_month: None,
                end_year: None,
                is_recurring: true,
                rule: Some("easter:+1".to_string()),
            },
        ];

        let (map, shifted) = compute_cloned_date_map(
            &[anchor, d2, d3],
            anchor,
            new_start,
            true,
            &holidays,
        );

        assert_eq!(map[&anchor], NaiveDate::from_ymd_opt(2026, 12, 24).unwrap());
        assert_eq!(map[&d2], NaiveDate::from_ymd_opt(2026, 12, 28).unwrap());
        assert_eq!(map[&d3], NaiveDate::from_ymd_opt(2026, 12, 29).unwrap());
        assert_eq!(shifted, 2);
    }

    #[test]
    fn clone_skips_movable_pasquetta_holiday() {
        let anchor = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 3, 4).unwrap(); // +3 days

        // New start: Fri 2026-04-03 -> +3 days = Mon 2026-04-06 (Pasquetta via easter:+1) -> advances to Tue 2026-04-07
        let new_start = NaiveDate::from_ymd_opt(2026, 4, 3).unwrap();
        let holidays = vec![Holiday {
            id: 2,
            name: "Pasquetta".to_string(),
            day: 6,
            month: 4,
            year: None,
            end_day: None,
            end_month: None,
            end_year: None,
            is_recurring: true,
            rule: Some("easter:+1".to_string()),
        }];

        let (map, shifted) = compute_cloned_date_map(
            &[anchor, d2],
            anchor,
            new_start,
            true,
            &holidays,
        );
        assert_eq!(map[&anchor], NaiveDate::from_ymd_opt(2026, 4, 3).unwrap());
        assert_eq!(map[&d2], NaiveDate::from_ymd_opt(2026, 4, 7).unwrap());
        assert_eq!(shifted, 1);

        // And in 2027, Pasquetta is Mon 2027-03-29 -> advances to Tue 2027-03-30
        let new_start_2027 = NaiveDate::from_ymd_opt(2027, 3, 26).unwrap();
        let (map27, shifted27) = compute_cloned_date_map(
            &[anchor, d2],
            anchor,
            new_start_2027,
            true,
            &holidays,
        );
        assert_eq!(map27[&d2], NaiveDate::from_ymd_opt(2027, 3, 30).unwrap());
        assert_eq!(shifted27, 1);
    }
}
