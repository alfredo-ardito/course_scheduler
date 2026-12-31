use std::collections::{HashMap, HashSet};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Extension, Json, Router,
};
use chrono::{NaiveDate, NaiveTime};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;

use crate::{
    audit,
    auth::AuthUser,
    conflicts::{self, CandidateLesson, ConflictCheckResponse},
    errors::AppError,
    history::{self, LessonSnapshot},
    i18n::{format_date_it, I18n},
    models::{
        AvailabilityQuery, AvailabilityResponse, CheckConflictsQuery, Classroom,
        ClassroomAvailability, CollisionOverwritePreview, CollisionShiftItem,
        CollisionShiftPreview, Course, CreateScheduleEntry, CreateScheduleOutcome, Employee,
        EmployeeAvailability, Holiday, OccupyingLessonInfo, ScheduleEntry, ScheduleEntryView,
        ScheduleQuery, ShiftChangeItem, ShiftScheduleRequest, ShiftScheduleResponse,
        SlotCollisionResponse, SwapScheduleRequest, SwapScheduleResponse, UpdateScheduleEntry,
    },
    routes::courses::step_active_days,
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/schedule", get(list_schedule).post(create_schedule_entry))
        .route("/api/schedule/check-conflicts", get(check_lesson_conflicts))
        .route("/api/schedule/swap", post(swap_schedule_entries))
        .route("/api/schedule/swap-classroom", post(swap_lesson_classrooms))
        .route("/lessons/swap-classroom", post(swap_lesson_classrooms))
        .route(
            "/api/schedule/{id}/swap-classroom-candidates",
            get(get_swap_classroom_candidates),
        )
        .route("/api/schedule/swap-date", post(swap_lesson_dates))
        .route("/lessons/swap-date", post(swap_lesson_dates))
        .route(
            "/api/schedule/{id}/swap-date-candidates",
            get(get_swap_date_candidates),
        )
        .route("/api/schedule/shift", post(shift_schedule_entries))
        .route(
            "/api/schedule/{id}",
            delete(delete_schedule_entry).put(update_schedule_entry),
        )
        .route("/api/availability", get(check_availability))
}

async fn list_schedule(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<ScheduleQuery>,
) -> Result<Json<Vec<ScheduleEntryView>>, AppError> {
    let mut entries = sqlx::query_as::<_, ScheduleEntryView>(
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

    if let (Some(min_d), Some(max_d)) = (
        entries.iter().map(|e| e.lesson_date).min(),
        entries.iter().map(|e| e.lesson_date).max(),
    ) {
        let mut conflict_map =
            conflicts::detect_conflicts_for_range(&state.pool, min_d, max_d, tr).await?;
        for e in &mut entries {
            if let Some(badges) = conflict_map.remove(&e.id) {
                e.conflicts = badges;
            }
        }
    }

    Ok(Json(entries))
}

async fn check_lesson_conflicts(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Query(q): Query<CheckConflictsQuery>,
) -> Result<Json<ConflictCheckResponse>, AppError> {
    if q.end_time <= q.start_time {
        return Ok(Json(ConflictCheckResponse {
            has_conflicts: false,
            has_danger: false,
            warnings: Vec::new(),
        }));
    }
    let secs = (q.end_time - q.start_time).num_seconds();
    let hours_count = (Decimal::from(secs) / Decimal::from(3600)).round_dp(2);
    let cand = CandidateLesson {
        course_id: q.course_id,
        employee_id: q.employee_id,
        subject_id: q.subject_id,
        classroom_id: q.classroom_id,
        lesson_date: q.lesson_date,
        start_time: q.start_time,
        end_time: q.end_time,
        hours_count,
        exclude_entry_id: q.exclude_entry_id,
    };
    let resp = conflicts::check_candidate_lesson_conflicts(&state.pool, &cand, tr).await?;
    Ok(Json(resp))
}

async fn collect_slot_external_conflicts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tr: I18n,
    employee_id: i32,
    employee_name: &str,
    classroom_id: i32,
    classroom_name: &str,
    course_id: i32,
    course_name: &str,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    exclude_ids: &[i32],
    conflicts: &mut Vec<String>,
) -> Result<(), sqlx::Error> {
    let date_str = format_date_it(lesson_date);

    // 1. External employee overlap
    let emp_conflicts = sqlx::query_as::<_, SwapConflictDetail>(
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
    .bind(employee_id)
    .bind(exclude_ids)
    .bind(lesson_date)
    .bind(start_time)
    .bind(end_time)
    .fetch_all(&mut **tx)
    .await?;

    for c in emp_conflicts {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        let msg = tr.swap_employee_conflict_err(
            employee_name,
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
    let room_conflicts = sqlx::query_as::<_, SwapConflictDetail>(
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
    .bind(classroom_id)
    .bind(exclude_ids)
    .bind(lesson_date)
    .bind(start_time)
    .bind(end_time)
    .fetch_all(&mut **tx)
    .await?;

    for c in room_conflicts {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        let msg =
            tr.swap_classroom_conflict_err(classroom_name, &date_str, &c.course_name, &win);
        if !conflicts.contains(&msg) {
            conflicts.push(msg);
        }
    }

    // 3. Same-course overlap outside excluded entries
    let course_conflicts = sqlx::query_as::<_, SwapConflictDetail>(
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
    .bind(course_id)
    .bind(exclude_ids)
    .bind(lesson_date)
    .bind(start_time)
    .bind(end_time)
    .fetch_all(&mut **tx)
    .await?;

    for c in course_conflicts {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        let msg = tr.swap_course_conflict_err(course_name, &date_str, &c.subject_name, &win);
        if !conflicts.contains(&msg) {
            conflicts.push(msg);
        }
    }

    Ok(())
}

async fn create_schedule_entry(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<CreateScheduleEntry>,
) -> Result<Response, AppError> {
    if payload.end_time <= payload.start_time {
        return Err(AppError::BadRequest(
            "end_time must be after start_time.".to_string(),
        ));
    }

    let mode = payload
        .collision_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    if let Some(ref m) = mode {
        if m != "check" && m != "overwrite" && m != "shift" && m != "allow" {
            return Err(AppError::BadRequest(
                "collision_mode must be 'check', 'overwrite', 'shift', or 'allow'.".to_string(),
            ));
        }
    }

    let hours_count = match payload.hours_count {
        Some(h) => h,
        None => {
            let secs = (payload.end_time - payload.start_time).num_seconds();
            (Decimal::from(secs) / Decimal::from(3600)).round_dp(2)
        }
    };

    let mut tx = state.pool.begin().await?;

    let course = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1",
    )
    .bind(payload.course_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Course {} not found.", payload.course_id)))?;

    // Lock all schedule entries of this course in deterministic ID order
    let _locked: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE course_id = $1 ORDER BY id ASC FOR UPDATE",
    )
    .bind(payload.course_id)
    .fetch_all(&mut *tx)
    .await?;

    // Guard against creating an exact duplicate lesson on the same course & day
    if mode.as_deref() != Some("overwrite") {
        let exact_dup: Option<i32> = sqlx::query_scalar(
            "SELECT id
             FROM schedule_entries
             WHERE course_id = $1
               AND lesson_date = $2
               AND start_time = $3
               AND end_time = $4
               AND subject_id = $5
               AND employee_id = $6
               AND classroom_id = $7
             LIMIT 1",
        )
        .bind(payload.course_id)
        .bind(payload.lesson_date)
        .bind(payload.start_time)
        .bind(payload.end_time)
        .bind(payload.subject_id)
        .bind(payload.employee_id)
        .bind(payload.classroom_id)
        .fetch_optional(&mut *tx)
        .await?;

        if exact_dup.is_some() {
            return Err(AppError::Conflict(
                tr.t("conflict.duplicate_lesson").to_string(),
            ));
        }
    }

    // Check for same-course overlapping entries on the target date/time window
    let overlapping = sqlx::query_as::<_, ScheduleEntryView>(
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
           AND se.lesson_range && tsrange($2::date + $3::time, $2::date + $4::time, '[)')
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(payload.course_id)
    .bind(payload.lesson_date)
    .bind(payload.start_time)
    .bind(payload.end_time)
    .fetch_all(&mut *tx)
    .await?;

    // Fast path: no same-course collision (or explicit 'allow' overlap) -> insert directly (unless explicit 'check' only)
    if (overlapping.is_empty() && mode.as_deref() != Some("check"))
        || mode.as_deref() == Some("allow")
    {
        let cand = CandidateLesson {
            course_id: payload.course_id,
            employee_id: payload.employee_id,
            subject_id: payload.subject_id,
            classroom_id: payload.classroom_id,
            lesson_date: payload.lesson_date,
            start_time: payload.start_time,
            end_time: payload.end_time,
            hours_count,
            exclude_entry_id: None,
        };
        let conflict_check =
            conflicts::check_candidate_lesson_conflicts(&state.pool, &cand, tr).await?;
        let warnings = conflict_check.warnings;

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
        .fetch_one(&mut *tx)
        .await?;

        let warn_suffix = if warnings.is_empty() {
            String::new()
        } else {
            let labels: Vec<&str> = warnings.iter().map(|w| w.label.as_str()).collect();
            format!(" [{}]", labels.join(", "))
        };

        audit::log_event(
            &mut *tx,
            Some(&user),
            "CREATE",
            "schedule_entry",
            Some(&entry.id.to_string()),
            &format!(
                "Scheduled lesson in '{}' on {} ({}–{}){}",
                course.name,
                format_date_it(entry.lesson_date),
                entry.start_time.format("%H:%M"),
                entry.end_time.format("%H:%M"),
                warn_suffix
            ),
            None,
            Some(json!({
                "entry": &entry,
                "warnings": &warnings
            })),
            false,
        )
        .await?;

        let date_it = format_date_it(entry.lesson_date);
        let time_str = format!(
            "{}–{}",
            entry.start_time.format("%H:%M"),
            entry.end_time.format("%H:%M")
        );
        history::record_history(
            &mut tx,
            entry.course_id,
            Some(user.id),
            "add_lesson",
            format!("Add lesson ({date_it} {time_str})"),
            format!("Aggiungi lezione ({date_it} {time_str})"),
            &[],
            &[LessonSnapshot::from(&entry)],
        )
        .await?;

        tx.commit().await?;
        return Ok((
            StatusCode::CREATED,
            Json(CreateScheduleOutcome {
                entry,
                replaced_count: 0,
                shifted_count: 0,
                warnings,
            }),
        )
            .into_response());
    }

    // Fetch new employee & classroom display names for clear localized conflict messages
    let new_emp_name: String = sqlx::query_scalar(
        "SELECT first_name || ' ' || last_name FROM employees WHERE id = $1",
    )
    .bind(payload.employee_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::BadRequest("Selected employee not found.".to_string()))?;

    let new_room_name: String =
        sqlx::query_scalar("SELECT name FROM classrooms WHERE id = $1")
            .bind(payload.classroom_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::BadRequest("Selected classroom not found.".to_string()))?;

    let overlap_ids: Vec<i32> = overlapping.iter().map(|e| e.id).collect();

    // --- Compute Overwrite conflict check ---
    let mut overwrite_conflicts: Vec<String> = Vec::new();
    collect_slot_external_conflicts(
        &mut tx,
        tr,
        payload.employee_id,
        &new_emp_name,
        payload.classroom_id,
        &new_room_name,
        payload.course_id,
        &course.name,
        payload.lesson_date,
        payload.start_time,
        payload.end_time,
        &overlap_ids,
        &mut overwrite_conflicts,
    )
    .await?;

    // If caller explicitly chose OVERWRITE, execute atomically inside transaction
    if mode.as_deref() == Some("overwrite") {
        if !overwrite_conflicts.is_empty() {
            return Err(AppError::Conflict(overwrite_conflicts.join(" | ")));
        }

        let before_overlap_snaps: Vec<LessonSnapshot> =
            overlapping.iter().map(LessonSnapshot::from).collect();

        let replaced_count = if !overlap_ids.is_empty() {
            sqlx::query("DELETE FROM schedule_entries WHERE id = ANY($1)")
                .bind(&overlap_ids)
                .execute(&mut *tx)
                .await?
                .rows_affected() as usize
        } else {
            0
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
        .fetch_one(&mut *tx)
        .await?;

        audit::log_event(
            &mut *tx,
            Some(&user),
            "UPDATE",
            "schedule_entry",
            Some(&entry.id.to_string()),
            &format!(
                "Overwrote {} lesson(s) in '{}' on {} ({}–{})",
                replaced_count,
                course.name,
                format_date_it(entry.lesson_date),
                entry.start_time.format("%H:%M"),
                entry.end_time.format("%H:%M")
            ),
            Some(json!({ "replaced_ids": overlap_ids, "replaced_count": replaced_count })),
            serde_json::to_value(&entry).ok(),
            false,
        )
        .await?;

        let date_it = format_date_it(entry.lesson_date);
        history::record_history(
            &mut tx,
            entry.course_id,
            Some(user.id),
            "add_lesson",
            format!("Overwrite lesson ({date_it})"),
            format!("Sovrascrivi lezione ({date_it})"),
            &before_overlap_snaps,
            &[LessonSnapshot::from(&entry)],
        )
        .await?;

        tx.commit().await?;
        return Ok((
            StatusCode::CREATED,
            Json(CreateScheduleOutcome {
                entry,
                replaced_count,
                shifted_count: 0,
                warnings: Vec::new(),
            }),
        )
            .into_response());
    }

    // --- Compute Shift Right (+1 active teaching day) plan & conflict check ---
    let active_set: HashSet<i32> = course.active_weekdays.iter().copied().collect();
    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(&mut *tx)
    .await?;

    // Shift the overlapping entry(ies) on payload.lesson_date AND all chronologically subsequent entries in this course
    let shift_entries = sqlx::query_as::<_, ScheduleEntryView>(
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
           AND (
               se.id = ANY($2)
               OR se.lesson_date > $3
               OR (se.lesson_date = $3 AND se.start_time >= $4)
           )
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(payload.course_id)
    .bind(&overlap_ids)
    .bind(payload.lesson_date)
    .bind(payload.start_time)
    .fetch_all(&mut *tx)
    .await?;

    let shift_exclude_ids: Vec<i32> = shift_entries.iter().map(|e| e.id).collect();
    let shift_plan: Vec<(&ScheduleEntryView, NaiveDate)> = shift_entries
        .iter()
        .map(|e| {
            let next_d = step_active_days(e.lesson_date, 1, &active_set, &holidays);
            (e, next_d)
        })
        .collect();

    let mut shift_conflicts: Vec<String> = Vec::new();

    // Check conflicts for the newly inserted lesson at (payload.lesson_date, start_time..end_time)
    collect_slot_external_conflicts(
        &mut tx,
        tr,
        payload.employee_id,
        &new_emp_name,
        payload.classroom_id,
        &new_room_name,
        payload.course_id,
        &course.name,
        payload.lesson_date,
        payload.start_time,
        payload.end_time,
        &shift_exclude_ids,
        &mut shift_conflicts,
    )
    .await?;

    // Check conflicts for EVERY shifted lesson at its new active date
    for &(entry, new_date) in &shift_plan {
        collect_slot_external_conflicts(
            &mut tx,
            tr,
            entry.employee_id,
            &entry.employee_name,
            entry.classroom_id,
            &entry.classroom_name,
            entry.course_id,
            &entry.course_name,
            new_date,
            entry.start_time,
            entry.end_time,
            &shift_exclude_ids,
            &mut shift_conflicts,
        )
        .await?;
    }

    // If caller explicitly chose SHIFT, execute atomically inside transaction
    if mode.as_deref() == Some("shift") {
        if !shift_conflicts.is_empty() {
            return Err(AppError::Conflict(shift_conflicts.join(" | ")));
        }

        let shift_ids: Vec<i32> = shift_entries.iter().map(|e| e.id).collect();
        let before_shift_snaps = history::fetch_snapshots_by_ids(&mut tx, &shift_ids).await?;

        // 2-pass GiST-safe update for all shifted entries
        for entry in &shift_entries {
            sqlx::query(
                "UPDATE schedule_entries
                 SET lesson_date = DATE '1800-01-01' + ($1::INT % 50000)
                 WHERE id = $1",
            )
            .bind(entry.id)
            .execute(&mut *tx)
            .await?;
        }
        for &(entry, new_date) in &shift_plan {
            sqlx::query("UPDATE schedule_entries SET lesson_date = $1 WHERE id = $2")
                .bind(new_date)
                .bind(entry.id)
                .execute(&mut *tx)
                .await?;
        }

        // Insert the new lesson into the freed slot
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
        .fetch_one(&mut *tx)
        .await?;

        audit::log_event(
            &mut *tx,
            Some(&user),
            "BULK_SHIFT",
            "schedule_entry",
            Some(&entry.id.to_string()),
            &format!(
                "Inserted lesson in '{}' on {} ({}–{}) and shifted {} lesson(s) right by +1 active day",
                course.name,
                format_date_it(entry.lesson_date),
                entry.start_time.format("%H:%M"),
                entry.end_time.format("%H:%M"),
                shift_entries.len()
            ),
            None,
            Some(json!({
                "entry": entry,
                "shifted_count": shift_entries.len()
            })),
            false,
        )
        .await?;

        let mut after_shift_ids = shift_ids;
        after_shift_ids.push(entry.id);
        let after_shift_snaps = history::fetch_snapshots_by_ids(&mut tx, &after_shift_ids).await?;
        let date_it = format_date_it(entry.lesson_date);
        history::record_history(
            &mut tx,
            entry.course_id,
            Some(user.id),
            "add_lesson",
            format!("Insert & shift right ({date_it}, {} shifted)", shift_entries.len()),
            format!("Inserisci e sposta a destra ({date_it}, {} spostate)", shift_entries.len()),
            &before_shift_snaps,
            &after_shift_snaps,
        )
        .await?;

        tx.commit().await?;
        return Ok((
            StatusCode::CREATED,
            Json(CreateScheduleOutcome {
                entry,
                replaced_count: 0,
                shifted_count: shift_entries.len(),
                warnings: Vec::new(),
            }),
        )
            .into_response());
    }

    // Otherwise (mode is None or "check"): roll back and return rich 409 collision preview payload
    tx.rollback().await?;

    let time_window = format!(
        "{}–{}",
        payload.start_time.format("%H:%M"),
        payload.end_time.format("%H:%M")
    );
    let occupying_entries: Vec<OccupyingLessonInfo> = overlapping
        .iter()
        .map(|e| OccupyingLessonInfo {
            id: e.id,
            time_window: format!(
                "{}–{}",
                e.start_time.format("%H:%M"),
                e.end_time.format("%H:%M")
            ),
            subject_name: e.subject_name.clone(),
            employee_name: e.employee_name.clone(),
            employee_color: e.employee_color.clone(),
            classroom_name: e.classroom_name.clone(),
        })
        .collect();

    let preview_items: Vec<CollisionShiftItem> = shift_plan
        .iter()
        .take(25)
        .map(|&(e, new_date)| CollisionShiftItem {
            entry_id: e.id,
            subject_name: e.subject_name.clone(),
            employee_name: e.employee_name.clone(),
            employee_color: e.employee_color.clone(),
            before_date: e.lesson_date,
            after_date: new_date,
            time_window: format!(
                "{}–{}",
                e.start_time.format("%H:%M"),
                e.end_time.format("%H:%M")
            ),
        })
        .collect();

    let resp = SlotCollisionResponse {
        collision: true,
        error: tr.slot_collision_err(&format_date_it(payload.lesson_date), &time_window),
        lesson_date: payload.lesson_date,
        time_window,
        occupying_entries,
        overwrite: CollisionOverwritePreview {
            can_proceed: overwrite_conflicts.is_empty(),
            replaced_count: overlap_ids.len(),
            conflicts: overwrite_conflicts,
        },
        shift: CollisionShiftPreview {
            can_proceed: shift_conflicts.is_empty(),
            shifted_count: shift_entries.len(),
            old_start: shift_entries.first().map(|e| e.lesson_date),
            old_end: shift_entries.last().map(|e| e.lesson_date),
            new_start: shift_plan.first().map(|(_, d)| *d),
            new_end: shift_plan.last().map(|(_, d)| *d),
            preview_items,
            conflicts: shift_conflicts,
        },
    };

    Ok((StatusCode::CONFLICT, Json(resp)).into_response())
}

async fn update_schedule_entry(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateScheduleEntry>,
) -> Result<Json<CreateScheduleOutcome>, AppError> {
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

    let mut tx = state.pool.begin().await?;

    let existing = sqlx::query_as::<_, ScheduleEntry>(
        "SELECT id, course_id, employee_id, subject_id, classroom_id,
                lesson_date, start_time, end_time, hours_count, notes
         FROM schedule_entries
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Schedule entry {id} not found.")))?;

    let cand = CandidateLesson {
        course_id: existing.course_id,
        employee_id: payload.employee_id,
        subject_id: payload.subject_id,
        classroom_id: payload.classroom_id,
        lesson_date: payload.lesson_date,
        start_time: payload.start_time,
        end_time: payload.end_time,
        hours_count,
        exclude_entry_id: Some(id),
    };
    let warnings = conflicts::check_candidate_lesson_conflicts(&state.pool, &cand, tr)
        .await?
        .warnings;

    let updated = sqlx::query_as::<_, ScheduleEntry>(
        "UPDATE schedule_entries
         SET employee_id = $1,
             subject_id = $2,
             classroom_id = $3,
             lesson_date = $4,
             start_time = $5,
             end_time = $6,
             hours_count = $7,
             notes = $8
         WHERE id = $9
         RETURNING id, course_id, employee_id, subject_id, classroom_id,
                   lesson_date, start_time, end_time, hours_count, notes",
    )
    .bind(payload.employee_id)
    .bind(payload.subject_id)
    .bind(payload.classroom_id)
    .bind(payload.lesson_date)
    .bind(payload.start_time)
    .bind(payload.end_time)
    .bind(hours_count)
    .bind(&payload.notes)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let warn_suffix = if warnings.is_empty() {
        String::new()
    } else {
        let labels: Vec<&str> = warnings.iter().map(|w| w.label.as_str()).collect();
        format!(" [{}]", labels.join(", "))
    };

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "schedule_entry",
        Some(&updated.id.to_string()),
        &format!(
            "Updated lesson #{} in course #{} on {} ({}–{}){}",
            updated.id,
            updated.course_id,
            format_date_it(updated.lesson_date),
            updated.start_time.format("%H:%M"),
            updated.end_time.format("%H:%M"),
            warn_suffix
        ),
        serde_json::to_value(&existing).ok(),
        Some(json!({
            "entry": &updated,
            "warnings": &warnings
        })),
        false,
    )
    .await?;

    let date_it = format_date_it(updated.lesson_date);
    history::record_history(
        &mut tx,
        updated.course_id,
        Some(user.id),
        "edit_lesson",
        format!("Edit lesson ({date_it})"),
        format!("Modifica lezione ({date_it})"),
        &[LessonSnapshot::from(&existing)],
        &[LessonSnapshot::from(&updated)],
    )
    .await?;

    tx.commit().await?;

    Ok(Json(CreateScheduleOutcome {
        entry: updated,
        replaced_count: 0,
        shifted_count: 0,
        warnings,
    }))
}

async fn delete_schedule_entry(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, ScheduleEntry>(
        "DELETE FROM schedule_entries
         WHERE id = $1
         RETURNING id, course_id, employee_id, subject_id, classroom_id,
                   lesson_date, start_time, end_time, hours_count, notes",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Schedule entry {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "schedule_entry",
        Some(&deleted.id.to_string()),
        &format!(
            "Deleted lesson #{} in course #{} on {} ({}–{})",
            deleted.id,
            deleted.course_id,
            format_date_it(deleted.lesson_date),
            deleted.start_time.format("%H:%M"),
            deleted.end_time.format("%H:%M")
        ),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    let date_it = format_date_it(deleted.lesson_date);
    history::record_history(
        &mut tx,
        deleted.course_id,
        Some(user.id),
        "delete_lesson",
        format!("Delete lesson ({date_it})"),
        format!("Elimina lezione ({date_it})"),
        &[LessonSnapshot::from(&deleted)],
        &[],
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, FromRow)]
struct ConflictRow {
    course_id: i32,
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
             se.course_id,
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
    let mut same_course_employees: HashSet<i32> = HashSet::new();
    let mut same_course_classrooms: HashSet<i32> = HashSet::new();

    for c in conflicts {
        if query.course_id == Some(c.course_id) {
            same_course_employees.insert(c.employee_id);
            same_course_classrooms.insert(c.classroom_id);
            continue;
        }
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
            let same_course_occupied = same_course_employees.contains(&employee.id);
            EmployeeAvailability {
                employee,
                available,
                conflict_info,
                same_course_occupied,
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
            let same_course_occupied = same_course_classrooms.contains(&classroom.id);
            ClassroomAvailability {
                classroom,
                available,
                conflict_info,
                same_course_occupied,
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

#[derive(Debug, FromRow)]
struct SwapConflictDetail {
    course_name: String,
    subject_name: String,
    classroom_name: String,
    start_time: NaiveTime,
    end_time: NaiveTime,
}

async fn fetch_schedule_entry_view_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: i32,
) -> Result<Option<ScheduleEntryView>, sqlx::Error> {
    sqlx::query_as::<_, ScheduleEntryView>(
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
         WHERE se.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
}

async fn check_swap_target_conflicts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tr: I18n,
    moving: &ScheduleEntryView,
    target_slot: &ScheduleEntryView,
    exclude_a: i32,
    exclude_b: i32,
) -> Result<(), AppError> {
    let target_date_str = format_date_it(target_slot.lesson_date);

    // 1. Employee overlap check (excluding both swapped entries)
    let emp_conflict = sqlx::query_as::<_, SwapConflictDetail>(
        "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                se.start_time, se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.employee_id = $1
           AND se.id <> $2
           AND se.id <> $3
           AND se.lesson_range && tsrange($4::date + $5::time, $4::date + $6::time, '[)')
         LIMIT 1",
    )
    .bind(moving.employee_id)
    .bind(exclude_a)
    .bind(exclude_b)
    .bind(target_slot.lesson_date)
    .bind(target_slot.start_time)
    .bind(target_slot.end_time)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some(c) = emp_conflict {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        return Err(AppError::Conflict(tr.swap_employee_conflict_err(
            &moving.employee_name,
            &target_date_str,
            &c.course_name,
            &c.classroom_name,
            &win,
        )));
    }

    // 2. Classroom overlap check (excluding both swapped entries)
    let room_conflict = sqlx::query_as::<_, SwapConflictDetail>(
        "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                se.start_time, se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.classroom_id = $1
           AND se.id <> $2
           AND se.id <> $3
           AND se.lesson_range && tsrange($4::date + $5::time, $4::date + $6::time, '[)')
         LIMIT 1",
    )
    .bind(target_slot.classroom_id)
    .bind(exclude_a)
    .bind(exclude_b)
    .bind(target_slot.lesson_date)
    .bind(target_slot.start_time)
    .bind(target_slot.end_time)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some(c) = room_conflict {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        return Err(AppError::Conflict(tr.swap_classroom_conflict_err(
            &target_slot.classroom_name,
            &target_date_str,
            &c.course_name,
            &win,
        )));
    }

    // 3. Course overlap check (excluding both swapped entries)
    let course_conflict = sqlx::query_as::<_, SwapConflictDetail>(
        "SELECT c.name AS course_name, s.name AS subject_name, cl.name AS classroom_name,
                se.start_time, se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.course_id = $1
           AND se.id <> $2
           AND se.id <> $3
           AND se.lesson_range && tsrange($4::date + $5::time, $4::date + $6::time, '[)')
         LIMIT 1",
    )
    .bind(moving.course_id)
    .bind(exclude_a)
    .bind(exclude_b)
    .bind(target_slot.lesson_date)
    .bind(target_slot.start_time)
    .bind(target_slot.end_time)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some(c) = course_conflict {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        return Err(AppError::Conflict(tr.swap_course_conflict_err(
            &moving.course_name,
            &target_date_str,
            &c.subject_name,
            &win,
        )));
    }

    Ok(())
}

async fn swap_schedule_entries(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<SwapScheduleRequest>,
) -> Result<Json<SwapScheduleResponse>, AppError> {
    if payload.entry_a_id == payload.entry_b_id {
        return Err(AppError::BadRequest(tr.swap_same_entry_err()));
    }

    let a_id = i32::try_from(payload.entry_a_id)
        .map_err(|_| AppError::BadRequest(tr.swap_not_found_err(payload.entry_a_id)))?;
    let b_id = i32::try_from(payload.entry_b_id)
        .map_err(|_| AppError::BadRequest(tr.swap_not_found_err(payload.entry_b_id)))?;

    let mut tx = state.pool.begin().await?;

    // Lock both rows in deterministic ID order to avoid deadlocks
    let (low_id, high_id) = if a_id < b_id {
        (a_id, b_id)
    } else {
        (b_id, a_id)
    };
    let locked_ids: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE id IN ($1, $2) ORDER BY id ASC FOR UPDATE",
    )
    .bind(low_id)
    .bind(high_id)
    .fetch_all(&mut *tx)
    .await?;

    if !locked_ids.contains(&a_id) {
        return Err(AppError::NotFound(tr.swap_not_found_err(payload.entry_a_id)));
    }
    if !locked_ids.contains(&b_id) {
        return Err(AppError::NotFound(tr.swap_not_found_err(payload.entry_b_id)));
    }

    let entry_a = fetch_schedule_entry_view_tx(&mut tx, a_id)
        .await?
        .ok_or_else(|| AppError::NotFound(tr.swap_not_found_err(payload.entry_a_id)))?;
    let entry_b = fetch_schedule_entry_view_tx(&mut tx, b_id)
        .await?
        .ok_or_else(|| AppError::NotFound(tr.swap_not_found_err(payload.entry_b_id)))?;

    // Check holidays on either target date
    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(&mut *tx)
    .await?;

    for target_date in [entry_b.lesson_date, entry_a.lesson_date] {
        if let Some(h) = holidays.iter().find(|h| h.matches_date(target_date)) {
            return Err(AppError::Conflict(
                tr.swap_holiday_err(&format_date_it(target_date), &h.name),
            ));
        }
    }

    // Check conflicts for moving A -> B's slot and B -> A's slot
    check_swap_target_conflicts(&mut tx, tr, &entry_a, &entry_b, a_id, b_id).await?;
    check_swap_target_conflicts(&mut tx, tr, &entry_b, &entry_a, a_id, b_id).await?;

    // Perform atomic 3-step swap inside transaction to satisfy immediate GiST exclusion constraints
    // Step 1: Move A temporarily to a unique sentinel date outside real schedules
    sqlx::query(
        "UPDATE schedule_entries
         SET lesson_date = DATE '1900-01-01' + ($1::INT % 30000)
         WHERE id = $1",
    )
    .bind(a_id)
    .execute(&mut *tx)
    .await?;

    // Step 2: Move B into A's original date/time/room
    sqlx::query(
        "UPDATE schedule_entries
         SET lesson_date = $1,
             start_time  = $2,
             end_time    = $3,
             hours_count = $4,
             classroom_id = $5
         WHERE id = $6",
    )
    .bind(entry_a.lesson_date)
    .bind(entry_a.start_time)
    .bind(entry_a.end_time)
    .bind(entry_a.hours_count)
    .bind(entry_a.classroom_id)
    .bind(b_id)
    .execute(&mut *tx)
    .await?;

    // Step 3: Move A into B's original date/time/room
    sqlx::query(
        "UPDATE schedule_entries
         SET lesson_date = $1,
             start_time  = $2,
             end_time    = $3,
             hours_count = $4,
             classroom_id = $5
         WHERE id = $6",
    )
    .bind(entry_b.lesson_date)
    .bind(entry_b.start_time)
    .bind(entry_b.end_time)
    .bind(entry_b.hours_count)
    .bind(entry_b.classroom_id)
    .bind(a_id)
    .execute(&mut *tx)
    .await?;

    let updated_a = fetch_schedule_entry_view_tx(&mut tx, a_id)
        .await?
        .ok_or_else(|| AppError::Internal("Failed to reload swapped entry A.".to_string()))?;
    let updated_b = fetch_schedule_entry_view_tx(&mut tx, b_id)
        .await?
        .ok_or_else(|| AppError::Internal("Failed to reload swapped entry B.".to_string()))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "SWAP",
        "schedule_entry",
        Some(&format!("{a_id},{b_id}")),
        &format!(
            "Swapped lessons #{} ({}, {}) and #{} ({}, {})",
            a_id,
            entry_a.subject_name,
            format_date_it(entry_a.lesson_date),
            b_id,
            entry_b.subject_name,
            format_date_it(entry_b.lesson_date)
        ),
        Some(json!({
            "entry_a_before": { "id": a_id, "date": entry_a.lesson_date, "start": entry_a.start_time, "end": entry_a.end_time, "classroom_id": entry_a.classroom_id },
            "entry_b_before": { "id": b_id, "date": entry_b.lesson_date, "start": entry_b.start_time, "end": entry_b.end_time, "classroom_id": entry_b.classroom_id }
        })),
        Some(json!({
            "entry_a_after": { "id": a_id, "date": updated_a.lesson_date, "start": updated_a.start_time, "end": updated_a.end_time, "classroom_id": updated_a.classroom_id },
            "entry_b_after": { "id": b_id, "date": updated_b.lesson_date, "start": updated_b.start_time, "end": updated_b.end_time, "classroom_id": updated_b.classroom_id }
        })),
        false,
    )
    .await?;

    let date_a_it = format_date_it(entry_a.lesson_date);
    let date_b_it = format_date_it(entry_b.lesson_date);
    history::record_history(
        &mut tx,
        entry_a.course_id,
        Some(user.id),
        "swap_date",
        format!("Swap lessons ({date_a_it} ⇄ {date_b_it})"),
        format!("Scambia lezioni ({date_a_it} ⇄ {date_b_it})"),
        &[LessonSnapshot::from(&entry_a), LessonSnapshot::from(&entry_b)],
        &[LessonSnapshot::from(&updated_a), LessonSnapshot::from(&updated_b)],
    )
    .await?;

    tx.commit().await?;

    Ok(Json(SwapScheduleResponse {
        ok: true,
        entry_a: updated_a,
        entry_b: updated_b,
    }))
}

async fn collect_shift_target_conflicts(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tr: I18n,
    moving: &ScheduleEntryView,
    target_slot: &ScheduleEntryView,
    exclude_ids: &[i32],
    conflicts: &mut Vec<String>,
) -> Result<(), sqlx::Error> {
    let target_date_str = format_date_it(target_slot.lesson_date);

    // 1. External employee overlap check (excluding all entries in the shifted slice)
    let emp_conflicts = sqlx::query_as::<_, SwapConflictDetail>(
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
    .bind(moving.employee_id)
    .bind(exclude_ids)
    .bind(target_slot.lesson_date)
    .bind(target_slot.start_time)
    .bind(target_slot.end_time)
    .fetch_all(&mut **tx)
    .await?;

    for c in emp_conflicts {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        let msg = tr.swap_employee_conflict_err(
            &moving.employee_name,
            &target_date_str,
            &c.course_name,
            &c.classroom_name,
            &win,
        );
        if !conflicts.contains(&msg) {
            conflicts.push(msg);
        }
    }

    // 2. External classroom overlap check
    let room_conflicts = sqlx::query_as::<_, SwapConflictDetail>(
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
    .bind(target_slot.classroom_id)
    .bind(exclude_ids)
    .bind(target_slot.lesson_date)
    .bind(target_slot.start_time)
    .bind(target_slot.end_time)
    .fetch_all(&mut **tx)
    .await?;

    for c in room_conflicts {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        let msg = tr.swap_classroom_conflict_err(
            &target_slot.classroom_name,
            &target_date_str,
            &c.course_name,
            &win,
        );
        if !conflicts.contains(&msg) {
            conflicts.push(msg);
        }
    }

    // 3. Course overlap check (outside shifted slice)
    let course_conflicts = sqlx::query_as::<_, SwapConflictDetail>(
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
    .bind(moving.course_id)
    .bind(exclude_ids)
    .bind(target_slot.lesson_date)
    .bind(target_slot.start_time)
    .bind(target_slot.end_time)
    .fetch_all(&mut **tx)
    .await?;

    for c in course_conflicts {
        let win = format!(
            "{}–{}",
            c.start_time.format("%H:%M"),
            c.end_time.format("%H:%M")
        );
        let msg = tr.swap_course_conflict_err(
            &moving.course_name,
            &target_date_str,
            &c.subject_name,
            &win,
        );
        if !conflicts.contains(&msg) {
            conflicts.push(msg);
        }
    }

    Ok(())
}

async fn shift_schedule_entries(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<ShiftScheduleRequest>,
) -> Result<Json<ShiftScheduleResponse>, AppError> {
    if payload.source_entry_id == payload.target_entry_id {
        return Err(AppError::BadRequest(tr.shift_same_entry_err()));
    }

    let source_id = i32::try_from(payload.source_entry_id)
        .map_err(|_| AppError::BadRequest(tr.swap_not_found_err(payload.source_entry_id)))?;
    let target_id = i32::try_from(payload.target_entry_id)
        .map_err(|_| AppError::BadRequest(tr.swap_not_found_err(payload.target_entry_id)))?;

    let mut tx = state.pool.begin().await?;

    // Verify both entries exist and belong to the same course
    let source_course: Option<i32> =
        sqlx::query_scalar("SELECT course_id FROM schedule_entries WHERE id = $1")
            .bind(source_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(source_course_id) = source_course else {
        return Err(AppError::NotFound(
            tr.swap_not_found_err(payload.source_entry_id),
        ));
    };

    let target_course: Option<i32> =
        sqlx::query_scalar("SELECT course_id FROM schedule_entries WHERE id = $1")
            .bind(target_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(target_course_id) = target_course else {
        return Err(AppError::NotFound(
            tr.swap_not_found_err(payload.target_entry_id),
        ));
    };

    if source_course_id != target_course_id {
        return Err(AppError::BadRequest(tr.shift_same_course_err()));
    }

    // Lock all schedule entries of this course in deterministic ID order to avoid deadlocks
    let _locked: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE course_id = $1 ORDER BY id ASC FOR UPDATE",
    )
    .bind(source_course_id)
    .fetch_all(&mut *tx)
    .await?;

    // Fetch all entries for the course ordered chronologically
    let course_entries = sqlx::query_as::<_, ScheduleEntryView>(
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
    .bind(source_course_id)
    .fetch_all(&mut *tx)
    .await?;

    let source_idx = course_entries
        .iter()
        .position(|e| e.id == source_id)
        .ok_or_else(|| AppError::NotFound(tr.swap_not_found_err(payload.source_entry_id)))?;
    let target_idx = course_entries
        .iter()
        .position(|e| e.id == target_id)
        .ok_or_else(|| AppError::NotFound(tr.swap_not_found_err(payload.target_entry_id)))?;

    let lo = source_idx.min(target_idx);
    let hi = source_idx.max(target_idx);
    let slice = &course_entries[lo..=hi];
    let m = slice.len();
    let moving_earlier = source_idx > target_idx;

    // Build assignments in chronological order of the target (After) slot: (moving_entry, target_slot)
    let mut assignments: Vec<(&ScheduleEntryView, &ScheduleEntryView)> = Vec::with_capacity(m);
    if moving_earlier {
        // source = slice[m-1] -> slot[0]; slice[i] -> slot[i+1] for i in 0..m-1
        assignments.push((&slice[m - 1], &slice[0]));
        for i in 0..(m - 1) {
            assignments.push((&slice[i], &slice[i + 1]));
        }
    } else {
        // source = slice[0] -> slot[m-1]; slice[i] -> slot[i-1] for i in 1..m
        for i in 1..m {
            assignments.push((&slice[i], &slice[i - 1]));
        }
        assignments.push((&slice[0], &slice[m - 1]));
    }

    let exclude_ids: Vec<i32> = slice.iter().map(|e| e.id).collect();
    let mut conflicts: Vec<String> = Vec::new();
    let mut changes: Vec<ShiftChangeItem> = Vec::with_capacity(m);

    for &(moving, target_slot) in &assignments {
        collect_shift_target_conflicts(
            &mut tx,
            tr,
            moving,
            target_slot,
            &exclude_ids,
            &mut conflicts,
        )
        .await?;

        changes.push(ShiftChangeItem {
            entry_id: moving.id,
            subject_name: moving.subject_name.clone(),
            employee_name: moving.employee_name.clone(),
            employee_color: moving.employee_color.clone(),
            before_date: moving.lesson_date,
            before_time: format!(
                "{}–{}",
                moving.start_time.format("%H:%M"),
                moving.end_time.format("%H:%M")
            ),
            before_classroom: moving.classroom_name.clone(),
            after_date: target_slot.lesson_date,
            after_time: format!(
                "{}–{}",
                target_slot.start_time.format("%H:%M"),
                target_slot.end_time.format("%H:%M")
            ),
            after_classroom: target_slot.classroom_name.clone(),
            is_source: moving.id == source_id,
        });
    }

    if payload.dry_run {
        tx.rollback().await?;
        return Ok(Json(ShiftScheduleResponse {
            ok: conflicts.is_empty(),
            dry_run: true,
            moved_count: changes.len(),
            changes,
            conflicts,
        }));
    }

    if !conflicts.is_empty() {
        return Err(AppError::Conflict(conflicts.join(" | ")));
    }

    let slice_ids: Vec<i32> = slice.iter().map(|e| e.id).collect();
    let before_ripple_snaps = history::fetch_snapshots_by_ids(&mut tx, &slice_ids).await?;

    // 2-pass GiST-safe atomic update inside transaction:
    // Pass 1: Move all affected entries to unique sentinel dates outside real schedules
    for entry in slice {
        sqlx::query(
            "UPDATE schedule_entries
             SET lesson_date = DATE '1800-01-01' + ($1::INT % 50000)
             WHERE id = $1",
        )
        .bind(entry.id)
        .execute(&mut *tx)
        .await?;
    }

    // Pass 2: Assign each entry its new target slot
    for &(moving, target_slot) in &assignments {
        sqlx::query(
            "UPDATE schedule_entries
             SET lesson_date = $1,
                 start_time  = $2,
                 end_time    = $3,
                 hours_count = $4,
                 classroom_id = $5
             WHERE id = $6",
        )
        .bind(target_slot.lesson_date)
        .bind(target_slot.start_time)
        .bind(target_slot.end_time)
        .bind(target_slot.hours_count)
        .bind(target_slot.classroom_id)
        .bind(moving.id)
        .execute(&mut *tx)
        .await?;
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "RIPPLE_SHIFT",
        "schedule_entry",
        Some(&source_course_id.to_string()),
        &format!(
            "Ripple-shifted {} lesson(s) in course #{} (source #{} → target #{})",
            changes.len(),
            source_course_id,
            source_id,
            target_id
        ),
        None,
        Some(json!({
            "course_id": source_course_id,
            "source_entry_id": source_id,
            "target_entry_id": target_id,
            "moved_count": changes.len()
        })),
        false,
    )
    .await?;

    let after_ripple_snaps = history::fetch_snapshots_by_ids(&mut tx, &slice_ids).await?;
    history::record_history(
        &mut tx,
        source_course_id,
        Some(user.id),
        "shift_block",
        format!("Shift {} lesson(s)", changes.len()),
        format!("Slitta {} lezione/i", changes.len()),
        &before_ripple_snaps,
        &after_ripple_snaps,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(ShiftScheduleResponse {
        ok: true,
        dry_run: false,
        moved_count: changes.len(),
        changes,
        conflicts: Vec::new(),
    }))
}

#[derive(Debug, FromRow)]
struct SwapClassroomLessonRow {
    id: i32,
    course_id: i32,
    course_name: String,
    subject_name: String,
    employee_name: String,
    classroom_id: i32,
    classroom_name: String,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
}

#[derive(Debug, Serialize)]
struct SwapClassroomLessonInfo {
    id: i32,
    course_name: String,
    subject_name: String,
    employee_name: String,
    classroom_id: i32,
    classroom_name: String,
    lesson_date: String,
    time_window: String,
    is_overlapping: bool,
}

#[derive(Debug, FromRow, Serialize)]
struct AvailableClassroomOption {
    id: i32,
    name: String,
    capacity: Option<i32>,
}

#[derive(Debug, Serialize)]
struct SwapClassroomCandidatesResponse {
    lesson: SwapClassroomLessonInfo,
    available_classrooms: Vec<AvailableClassroomOption>,
    candidates: Vec<SwapClassroomLessonInfo>,
}

async fn get_swap_classroom_candidates(
    State(state): State<AppState>,
    Path(lesson_id): Path<i32>,
) -> Result<Json<SwapClassroomCandidatesResponse>, AppError> {
    let lesson_row = sqlx::query_as::<_, SwapClassroomLessonRow>(
        "SELECT
             se.id,
             se.course_id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             se.classroom_id,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.id = $1",
    )
    .bind(lesson_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Lesson {lesson_id} not found.")))?;

    let other_rows = sqlx::query_as::<_, SwapClassroomLessonRow>(
        "SELECT
             se.id,
             se.course_id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             se.classroom_id,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.lesson_date = $1
           AND se.id <> $2
           AND se.classroom_id <> $3
         ORDER BY
           CASE WHEN se.start_time < $5 AND se.end_time > $4 THEN 0 ELSE 1 END,
           se.start_time ASC,
           c.name ASC,
           se.id ASC",
    )
    .bind(lesson_row.lesson_date)
    .bind(lesson_row.id)
    .bind(lesson_row.classroom_id)
    .bind(lesson_row.start_time)
    .bind(lesson_row.end_time)
    .fetch_all(&state.pool)
    .await?;

    let available_classrooms = sqlx::query_as::<_, AvailableClassroomOption>(
        "SELECT cl.id, cl.name, cl.capacity
         FROM classrooms cl
         WHERE cl.id <> $1
           AND NOT EXISTS (
               SELECT 1
               FROM schedule_entries se
               WHERE se.classroom_id = cl.id
                 AND se.lesson_date = $2
                 AND se.start_time < $4
                 AND se.end_time > $3
           )
         ORDER BY cl.name ASC, cl.id ASC",
    )
    .bind(lesson_row.classroom_id)
    .bind(lesson_row.lesson_date)
    .bind(lesson_row.start_time)
    .bind(lesson_row.end_time)
    .fetch_all(&state.pool)
    .await?;

    let to_info = |r: &SwapClassroomLessonRow, is_overlapping: bool| SwapClassroomLessonInfo {
        id: r.id,
        course_name: r.course_name.clone(),
        subject_name: r.subject_name.clone(),
        employee_name: r.employee_name.clone(),
        classroom_id: r.classroom_id,
        classroom_name: r.classroom_name.clone(),
        lesson_date: r.lesson_date.format("%Y-%m-%d").to_string(),
        time_window: format!(
            "{}–{}",
            r.start_time.format("%H:%M"),
            r.end_time.format("%H:%M")
        ),
        is_overlapping,
    };

    let candidates: Vec<SwapClassroomLessonInfo> = other_rows
        .iter()
        .map(|r| {
            let overlaps =
                r.start_time < lesson_row.end_time && r.end_time > lesson_row.start_time;
            to_info(r, overlaps)
        })
        .collect();

    Ok(Json(SwapClassroomCandidatesResponse {
        lesson: to_info(&lesson_row, false),
        available_classrooms,
        candidates,
    }))
}

#[derive(Debug, Deserialize)]
struct SwapClassroomRequest {
    lesson_a_id: i32,
    #[serde(default, alias = "target_lesson_id")]
    lesson_b_id: Option<i32>,
    #[serde(default)]
    target_classroom_id: Option<i32>,
}

#[derive(Debug, Serialize)]
struct SwapClassroomResponse {
    ok: bool,
    mode: &'static str,
    lesson_a_id: i32,
    lesson_b_id: Option<i32>,
    classroom_a_old: String,
    classroom_b_old: String,
    message: String,
}

async fn swap_lesson_classrooms(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<SwapClassroomRequest>,
) -> Result<Json<SwapClassroomResponse>, AppError> {
    if payload.lesson_a_id <= 0 {
        return Err(AppError::BadRequest(
            tr.t("swap_room.same_lesson").to_string(),
        ));
    }

    // Mode 1: Move single lesson into an available/free classroom
    if let Some(target_room_id) = payload.target_classroom_id.filter(|&id| id > 0) {
        let mut tx = state.pool.begin().await?;

        let lesson_a = sqlx::query_as::<_, SwapClassroomLessonRow>(
            "SELECT
                 se.id,
                 se.course_id,
                 c.name AS course_name,
                 s.name AS subject_name,
                 e.first_name || ' ' || e.last_name AS employee_name,
                 se.classroom_id,
                 cl.name AS classroom_name,
                 se.lesson_date,
                 se.start_time,
                 se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN subjects s ON s.id = se.subject_id
             JOIN employees e ON e.id = se.employee_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.id = $1
             FOR UPDATE OF se",
        )
        .bind(payload.lesson_a_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(format!("Lesson {} not found.", payload.lesson_a_id))
        })?;

        if target_room_id == lesson_a.classroom_id {
            return Err(AppError::BadRequest(
                tr.t("swap_room.same_classroom").to_string(),
            ));
        }

        let target_room_name: String =
            sqlx::query_scalar("SELECT name FROM classrooms WHERE id = $1")
                .bind(target_room_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| {
                    AppError::NotFound(format!("Classroom {target_room_id} not found."))
                })?;

        // Re-verify inside the transaction that target_room_id has no overlapping lesson
        let conflicting_entry: Option<i32> = sqlx::query_scalar(
            "SELECT se.id
             FROM schedule_entries se
             WHERE se.classroom_id = $1
               AND se.lesson_date = $2
               AND se.start_time < $4
               AND se.end_time > $3
               AND se.id <> $5
             LIMIT 1",
        )
        .bind(target_room_id)
        .bind(lesson_a.lesson_date)
        .bind(lesson_a.start_time)
        .bind(lesson_a.end_time)
        .bind(lesson_a.id)
        .fetch_optional(&mut *tx)
        .await?;

        if conflicting_entry.is_some() {
            return Err(AppError::Conflict(
                tr.t("swap_room.room_now_busy").to_string(),
            ));
        }

        let before_snaps = history::fetch_snapshots_by_ids(&mut tx, &[lesson_a.id]).await?;

        sqlx::query("UPDATE schedule_entries SET classroom_id = $1 WHERE id = $2")
            .bind(target_room_id)
            .bind(lesson_a.id)
            .execute(&mut *tx)
            .await?;

        let date_it = format_date_it(lesson_a.lesson_date);
        audit::log_event(
            &mut *tx,
            Some(&user),
            "MOVE_CLASSROOM",
            "schedule_entry",
            Some(&lesson_a.id.to_string()),
            &format!(
                "Moved lesson #{} ({}) on {} to free classroom: {} → {}",
                lesson_a.id,
                lesson_a.course_name,
                date_it,
                lesson_a.classroom_name,
                target_room_name
            ),
            Some(json!({
                "lesson_id": lesson_a.id,
                "classroom_id": lesson_a.classroom_id,
                "classroom_name": lesson_a.classroom_name
            })),
            Some(json!({
                "lesson_id": lesson_a.id,
                "classroom_id": target_room_id,
                "classroom_name": target_room_name
            })),
            false,
        )
        .await?;

        let after_snaps = history::fetch_snapshots_by_ids(&mut tx, &[lesson_a.id]).await?;
        history::record_history(
            &mut tx,
            lesson_a.course_id,
            Some(user.id),
            "move_classroom",
            format!("Move Classroom ({} → {})", lesson_a.classroom_name, target_room_name),
            format!("Sposta Aula ({} → {})", lesson_a.classroom_name, target_room_name),
            &before_snaps,
            &after_snaps,
        )
        .await?;

        tx.commit().await?;

        let message = tr
            .t("swap_room.move_success_tpl")
            .replace("{a}", &lesson_a.classroom_name)
            .replace("{b}", &target_room_name);

        return Ok(Json(SwapClassroomResponse {
            ok: true,
            mode: "move",
            lesson_a_id: lesson_a.id,
            lesson_b_id: None,
            classroom_a_old: lesson_a.classroom_name,
            classroom_b_old: target_room_name,
            message,
        }));
    }

    // Mode 2: Exchange classrooms between two scheduled lessons
    let lesson_b_id = payload
        .lesson_b_id
        .filter(|&id| id > 0 && id != payload.lesson_a_id)
        .ok_or_else(|| AppError::BadRequest(tr.t("swap_room.same_lesson").to_string()))?;

    let mut tx = state.pool.begin().await?;

    // Lock both rows in deterministic ID order to avoid deadlocks
    let first_id = payload.lesson_a_id.min(lesson_b_id);
    let second_id = payload.lesson_a_id.max(lesson_b_id);

    let locked_rows = sqlx::query_as::<_, SwapClassroomLessonRow>(
        "SELECT
             se.id,
             se.course_id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             se.classroom_id,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.id IN ($1, $2)
         ORDER BY se.id ASC
         FOR UPDATE OF se",
    )
    .bind(first_id)
    .bind(second_id)
    .fetch_all(&mut *tx)
    .await?;

    let lesson_a = locked_rows
        .iter()
        .find(|r| r.id == payload.lesson_a_id)
        .ok_or_else(|| {
            AppError::NotFound(format!("Lesson {} not found.", payload.lesson_a_id))
        })?;
    let lesson_b = locked_rows
        .iter()
        .find(|r| r.id == lesson_b_id)
        .ok_or_else(|| {
            AppError::NotFound(format!("Lesson {} not found.", lesson_b_id))
        })?;

    if lesson_a.classroom_id == lesson_b.classroom_id {
        return Err(AppError::BadRequest(
            tr.t("swap_room.same_classroom").to_string(),
        ));
    }

    let before_snaps = history::fetch_snapshots_by_ids(&mut tx, &[first_id, second_id]).await?;

    sqlx::query("UPDATE schedule_entries SET classroom_id = $1 WHERE id = $2")
        .bind(lesson_b.classroom_id)
        .bind(lesson_a.id)
        .execute(&mut *tx)
        .await?;

    sqlx::query("UPDATE schedule_entries SET classroom_id = $1 WHERE id = $2")
        .bind(lesson_a.classroom_id)
        .bind(lesson_b.id)
        .execute(&mut *tx)
        .await?;

    let date_it = format_date_it(lesson_a.lesson_date);
    audit::log_event(
        &mut *tx,
        Some(&user),
        "SWAP_CLASSROOM",
        "schedule_entry",
        Some(&lesson_a.id.to_string()),
        &format!(
            "Swapped classrooms on {} between lesson #{} ({}) and lesson #{} ({}): {} ⇄ {}",
            date_it,
            lesson_a.id,
            lesson_a.course_name,
            lesson_b.id,
            lesson_b.course_name,
            lesson_a.classroom_name,
            lesson_b.classroom_name
        ),
        Some(json!({
            "lesson_a": { "id": lesson_a.id, "classroom_id": lesson_a.classroom_id, "classroom_name": lesson_a.classroom_name },
            "lesson_b": { "id": lesson_b.id, "classroom_id": lesson_b.classroom_id, "classroom_name": lesson_b.classroom_name }
        })),
        Some(json!({
            "lesson_a": { "id": lesson_a.id, "classroom_id": lesson_b.classroom_id, "classroom_name": lesson_b.classroom_name },
            "lesson_b": { "id": lesson_b.id, "classroom_id": lesson_a.classroom_id, "classroom_name": lesson_a.classroom_name }
        })),
        false,
    )
    .await?;

    let after_snaps = history::fetch_snapshots_by_ids(&mut tx, &[first_id, second_id]).await?;
    history::record_history(
        &mut tx,
        lesson_a.course_id,
        Some(user.id),
        "swap_classroom",
        format!(
            "Swap Classroom ({} ⇄ {})",
            lesson_a.classroom_name, lesson_b.classroom_name
        ),
        format!(
            "Scambia Aula ({} ⇄ {})",
            lesson_a.classroom_name, lesson_b.classroom_name
        ),
        &before_snaps,
        &after_snaps,
    )
    .await?;

    tx.commit().await?;

    let message = tr
        .t("swap_room.success_tpl")
        .replace("{a}", &lesson_a.classroom_name)
        .replace("{b}", &lesson_b.classroom_name);

    Ok(Json(SwapClassroomResponse {
        ok: true,
        mode: "swap",
        lesson_a_id: lesson_a.id,
        lesson_b_id: Some(lesson_b.id),
        classroom_a_old: lesson_a.classroom_name.clone(),
        classroom_b_old: lesson_b.classroom_name.clone(),
        message,
    }))
}

#[derive(Debug, FromRow)]
struct SwapDateLessonRow {
    id: i32,
    course_id: i32,
    course_name: String,
    subject_name: String,
    employee_name: String,
    classroom_name: String,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
}

#[derive(Debug, Serialize)]
struct SwapDateLessonInfo {
    id: i32,
    course_id: i32,
    course_name: String,
    subject_name: String,
    employee_name: String,
    classroom_name: String,
    lesson_date: String,
    time_window: String,
}

#[derive(Debug, Serialize)]
struct SwapDateCandidatesResponse {
    lesson: SwapDateLessonInfo,
    candidates: Vec<SwapDateLessonInfo>,
}

async fn get_swap_date_candidates(
    State(state): State<AppState>,
    Path(lesson_id): Path<i32>,
) -> Result<Json<SwapDateCandidatesResponse>, AppError> {
    let lesson_row = sqlx::query_as::<_, SwapDateLessonRow>(
        "SELECT
             se.id,
             se.course_id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.id = $1",
    )
    .bind(lesson_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Lesson {lesson_id} not found.")))?;

    let other_rows = sqlx::query_as::<_, SwapDateLessonRow>(
        "SELECT
             se.id,
             se.course_id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.course_id = $1
           AND se.id <> $2
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(lesson_row.course_id)
    .bind(lesson_row.id)
    .fetch_all(&state.pool)
    .await?;

    let to_info = |r: &SwapDateLessonRow| SwapDateLessonInfo {
        id: r.id,
        course_id: r.course_id,
        course_name: r.course_name.clone(),
        subject_name: r.subject_name.clone(),
        employee_name: r.employee_name.clone(),
        classroom_name: r.classroom_name.clone(),
        lesson_date: r.lesson_date.format("%Y-%m-%d").to_string(),
        time_window: format!(
            "{}–{}",
            r.start_time.format("%H:%M"),
            r.end_time.format("%H:%M")
        ),
    };

    let candidates: Vec<SwapDateLessonInfo> = other_rows.iter().map(to_info).collect();

    Ok(Json(SwapDateCandidatesResponse {
        lesson: to_info(&lesson_row),
        candidates,
    }))
}

#[derive(Debug, Deserialize)]
struct SwapDateRequest {
    lesson_a_id: i32,
    lesson_b_id: i32,
}

#[derive(Debug, Serialize)]
struct SwapDateResponse {
    ok: bool,
    lesson_a_id: i32,
    lesson_b_id: i32,
    date_a_old: String,
    date_b_old: String,
    time_a_old: String,
    time_b_old: String,
    message: String,
}

async fn swap_lesson_dates(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<SwapDateRequest>,
) -> Result<Json<SwapDateResponse>, AppError> {
    if payload.lesson_a_id <= 0
        || payload.lesson_b_id <= 0
        || payload.lesson_a_id == payload.lesson_b_id
    {
        return Err(AppError::BadRequest(
            tr.t("swap_date.same_lesson").to_string(),
        ));
    }

    let mut tx = state.pool.begin().await?;

    // Lock both rows in deterministic ID order to avoid deadlocks
    let first_id = payload.lesson_a_id.min(payload.lesson_b_id);
    let second_id = payload.lesson_a_id.max(payload.lesson_b_id);

    let locked_rows = sqlx::query_as::<_, SwapDateLessonRow>(
        "SELECT
             se.id,
             se.course_id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.id IN ($1, $2)
         ORDER BY se.id ASC
         FOR UPDATE OF se",
    )
    .bind(first_id)
    .bind(second_id)
    .fetch_all(&mut *tx)
    .await?;

    let lesson_a = locked_rows
        .iter()
        .find(|r| r.id == payload.lesson_a_id)
        .ok_or_else(|| {
            AppError::NotFound(format!("Lesson {} not found.", payload.lesson_a_id))
        })?;
    let lesson_b = locked_rows
        .iter()
        .find(|r| r.id == payload.lesson_b_id)
        .ok_or_else(|| {
            AppError::NotFound(format!("Lesson {} not found.", payload.lesson_b_id))
        })?;

    if lesson_a.course_id != lesson_b.course_id {
        return Err(AppError::BadRequest(
            tr.t("swap_date.different_course").to_string(),
        ));
    }

    if lesson_a.lesson_date == lesson_b.lesson_date
        && lesson_a.start_time == lesson_b.start_time
        && lesson_a.end_time == lesson_b.end_time
    {
        return Err(AppError::BadRequest(
            tr.t("swap_date.same_slot").to_string(),
        ));
    }

    // 3-step atomic swap of ONLY lesson_date, start_time, end_time, hours_count
    // (course_id, subject_id, employee_id, classroom_id, notes stay untouched on each lesson)
    let before_snaps = history::fetch_snapshots_by_ids(&mut tx, &[first_id, second_id]).await?;

    sqlx::query(
        "UPDATE schedule_entries
         SET lesson_date = DATE '1900-01-01' + ($1::INT % 30000)
         WHERE id = $1",
    )
    .bind(lesson_a.id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE schedule_entries
         SET lesson_date = $1,
             start_time  = $2,
             end_time    = $3,
             hours_count = $4
         WHERE id = $5",
    )
    .bind(lesson_a.lesson_date)
    .bind(lesson_a.start_time)
    .bind(lesson_a.end_time)
    .bind(lesson_a.hours_count)
    .bind(lesson_b.id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE schedule_entries
         SET lesson_date = $1,
             start_time  = $2,
             end_time    = $3,
             hours_count = $4
         WHERE id = $5",
    )
    .bind(lesson_b.lesson_date)
    .bind(lesson_b.start_time)
    .bind(lesson_b.end_time)
    .bind(lesson_b.hours_count)
    .bind(lesson_a.id)
    .execute(&mut *tx)
    .await?;

    let date_a_it = format_date_it(lesson_a.lesson_date);
    let date_b_it = format_date_it(lesson_b.lesson_date);
    let time_a = format!(
        "{}–{}",
        lesson_a.start_time.format("%H:%M"),
        lesson_a.end_time.format("%H:%M")
    );
    let time_b = format!(
        "{}–{}",
        lesson_b.start_time.format("%H:%M"),
        lesson_b.end_time.format("%H:%M")
    );

    let same_time = time_a == time_b;
    let label_a = if same_time {
        date_a_it.clone()
    } else {
        format!("{date_a_it} {time_a}")
    };
    let label_b = if same_time {
        date_b_it.clone()
    } else {
        format!("{date_b_it} {time_b}")
    };

    audit::log_event(
        &mut *tx,
        Some(&user),
        "SWAP_DATE",
        "schedule_entry",
        Some(&lesson_a.id.to_string()),
        &format!(
            "Swapped dates in {} between lesson #{} ({}, {}) and lesson #{} ({}, {}): {} ⇄ {}",
            lesson_a.course_name,
            lesson_a.id,
            lesson_a.subject_name,
            lesson_a.employee_name,
            lesson_b.id,
            lesson_b.subject_name,
            lesson_b.employee_name,
            label_a,
            label_b
        ),
        Some(json!({
            "lesson_a": { "id": lesson_a.id, "lesson_date": lesson_a.lesson_date.format("%Y-%m-%d").to_string(), "time": time_a },
            "lesson_b": { "id": lesson_b.id, "lesson_date": lesson_b.lesson_date.format("%Y-%m-%d").to_string(), "time": time_b }
        })),
        Some(json!({
            "lesson_a": { "id": lesson_a.id, "lesson_date": lesson_b.lesson_date.format("%Y-%m-%d").to_string(), "time": time_b },
            "lesson_b": { "id": lesson_b.id, "lesson_date": lesson_a.lesson_date.format("%Y-%m-%d").to_string(), "time": time_a }
        })),
        false,
    )
    .await?;

    let after_snaps = history::fetch_snapshots_by_ids(&mut tx, &[first_id, second_id]).await?;
    history::record_history(
        &mut tx,
        lesson_a.course_id,
        Some(user.id),
        "swap_date",
        format!("Swap Date ({label_a} ⇄ {label_b})"),
        format!("Scambia Data ({label_a} ⇄ {label_b})"),
        &before_snaps,
        &after_snaps,
    )
    .await?;

    tx.commit().await?;

    let message = tr
        .t("swap_date.success_tpl")
        .replace("{a}", &label_a)
        .replace("{b}", &label_b);

    Ok(Json(SwapDateResponse {
        ok: true,
        lesson_a_id: lesson_a.id,
        lesson_b_id: lesson_b.id,
        date_a_old: lesson_a.lesson_date.format("%Y-%m-%d").to_string(),
        date_b_old: lesson_b.lesson_date.format("%Y-%m-%d").to_string(),
        time_a_old: time_a,
        time_b_old: time_b,
        message,
    }))
}
