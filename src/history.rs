use std::collections::{HashMap, HashSet};

use axum::{
    extract::{Path, State},
    routing::{get, post},
    Extension, Json, Router,
};
use chrono::{NaiveDate, NaiveTime};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgPool, Postgres, Transaction};

use crate::{
    audit,
    auth::AuthUser,
    errors::AppError,
    i18n::I18n,
    models::{ScheduleEntry, ScheduleEntryView},
    AppState,
};

const MAX_HISTORY_PER_COURSE: i64 = 50;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct LessonSnapshot {
    pub id: i32,
    pub course_id: i32,
    pub employee_id: i32,
    pub subject_id: i32,
    pub classroom_id: i32,
    pub lesson_date: NaiveDate,
    pub start_time: NaiveTime,
    pub end_time: NaiveTime,
    pub hours_count: Decimal,
    pub notes: Option<String>,
}

impl From<&ScheduleEntry> for LessonSnapshot {
    fn from(e: &ScheduleEntry) -> Self {
        Self {
            id: e.id,
            course_id: e.course_id,
            employee_id: e.employee_id,
            subject_id: e.subject_id,
            classroom_id: e.classroom_id,
            lesson_date: e.lesson_date,
            start_time: e.start_time,
            end_time: e.end_time,
            hours_count: e.hours_count,
            notes: e.notes.clone(),
        }
    }
}

impl From<&ScheduleEntryView> for LessonSnapshot {
    fn from(e: &ScheduleEntryView) -> Self {
        Self {
            id: e.id,
            course_id: e.course_id,
            employee_id: e.employee_id,
            subject_id: e.subject_id,
            classroom_id: e.classroom_id,
            lesson_date: e.lesson_date,
            start_time: e.start_time,
            end_time: e.end_time,
            hours_count: e.hours_count,
            notes: e.notes.clone(),
        }
    }
}

#[derive(Debug, FromRow)]
struct CourseHistoryRow {
    id: i64,
    action_type: String,
    description_en: String,
    description_it: String,
    before_state: serde_json::Value,
    after_state: serde_json::Value,
}

#[derive(Debug, FromRow)]
struct HistoryLabelRow {
    description_en: String,
    description_it: String,
}

#[derive(Debug, Serialize)]
pub struct HistoryStatusResponse {
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_count: i64,
    pub redo_count: i64,
    pub undo_label: Option<String>,
    pub redo_label: Option<String>,
}

#[derive(Debug, Serialize)]
struct HistoryActionResponse {
    ok: bool,
    action_type: String,
    label: String,
    message: String,
    status: HistoryStatusResponse,
}

#[derive(Debug, FromRow)]
struct HistoryListDbRow {
    id: i64,
    action_type: String,
    description_en: String,
    description_it: String,
    status: String,
    user_name: Option<String>,
    created_at_iso: String,
    created_at_short: String,
    created_at_full: String,
}

#[derive(Debug, Serialize)]
struct HistoryListItem {
    id: i64,
    action_type: String,
    description_en: String,
    description_it: String,
    label: String,
    status: String,
    user_name: Option<String>,
    created_at: String,
    created_at_short: String,
    created_at_full: String,
}

#[derive(Debug, Serialize)]
struct HistoryListResponse {
    items: Vec<HistoryListItem>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/courses/{id}/history", get(history_list_handler))
        .route("/api/courses/{id}/history", get(history_list_handler))
        .route("/api/courses/{id}/history/status", get(history_status_handler))
        .route("/api/courses/{id}/undo", post(undo_course_handler))
        .route("/api/courses/{id}/redo", post(redo_course_handler))
}

pub async fn ensure_schema(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS course_history (
             id             BIGSERIAL PRIMARY KEY,
             course_id      INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
             user_id        BIGINT REFERENCES users(id) ON DELETE SET NULL,
             action_type    TEXT NOT NULL,
             description_en TEXT NOT NULL,
             description_it TEXT NOT NULL,
             before_state   JSONB NOT NULL DEFAULT '[]'::jsonb,
             after_state    JSONB NOT NULL DEFAULT '[]'::jsonb,
             status         TEXT NOT NULL DEFAULT 'applied' CHECK (status IN ('applied', 'undone')),
             created_at     TIMESTAMPTZ NOT NULL DEFAULT NOW()
         )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_course_history_course_status
         ON course_history (course_id, status, id DESC)",
    )
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn fetch_snapshots_by_ids(
    tx: &mut Transaction<'_, Postgres>,
    ids: &[i32],
) -> Result<Vec<LessonSnapshot>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as::<_, LessonSnapshot>(
        "SELECT id, course_id, employee_id, subject_id, classroom_id,
                lesson_date, start_time, end_time, hours_count, notes
         FROM schedule_entries
         WHERE id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(ids)
    .fetch_all(&mut **tx)
    .await
}

pub async fn fetch_snapshots_for_course(
    tx: &mut Transaction<'_, Postgres>,
    course_id: i32,
) -> Result<Vec<LessonSnapshot>, sqlx::Error> {
    sqlx::query_as::<_, LessonSnapshot>(
        "SELECT id, course_id, employee_id, subject_id, classroom_id,
                lesson_date, start_time, end_time, hours_count, notes
         FROM schedule_entries
         WHERE course_id = $1
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(&mut **tx)
    .await
}

pub async fn record_history(
    tx: &mut Transaction<'_, Postgres>,
    course_id: i32,
    user_id: Option<i64>,
    action_type: &str,
    description_en: impl Into<String>,
    description_it: impl Into<String>,
    before_state: &[LessonSnapshot],
    after_state: &[LessonSnapshot],
) -> Result<(), AppError> {
    let desc_en = description_en.into();
    let desc_it = description_it.into();
    let before_json = serde_json::to_value(before_state)
        .map_err(|e| AppError::Internal(format!("Failed to serialize before_state: {e}")))?;
    let after_json = serde_json::to_value(after_state)
        .map_err(|e| AppError::Internal(format!("Failed to serialize after_state: {e}")))?;

    // Any new action invalidates the redo branch for this course
    sqlx::query("DELETE FROM course_history WHERE course_id = $1 AND status = 'undone'")
        .bind(course_id)
        .execute(&mut **tx)
        .await?;

    sqlx::query(
        "INSERT INTO course_history (
             course_id, user_id, action_type,
             description_en, description_it,
             before_state, after_state, status
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'applied')",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(action_type)
    .bind(&desc_en)
    .bind(&desc_it)
    .bind(before_json)
    .bind(after_json)
    .execute(&mut **tx)
    .await?;

    // Prune oldest history rows beyond MAX_HISTORY_PER_COURSE
    sqlx::query(
        "DELETE FROM course_history
         WHERE course_id = $1
           AND id NOT IN (
               SELECT id FROM course_history
               WHERE course_id = $1
               ORDER BY id DESC
               LIMIT $2
           )",
    )
    .bind(course_id)
    .bind(MAX_HISTORY_PER_COURSE)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

async fn load_history_status_with<'e, E>(
    executor: E,
    course_id: i32,
    tr: I18n,
) -> Result<HistoryStatusResponse, sqlx::Error>
where
    E: sqlx::PgExecutor<'e> + Copy,
{
    let undo_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM course_history WHERE course_id = $1 AND status = 'applied'",
    )
    .bind(course_id)
    .fetch_one(executor)
    .await?;

    let redo_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM course_history WHERE course_id = $1 AND status = 'undone'",
    )
    .bind(course_id)
    .fetch_one(executor)
    .await?;

    let next_undo = sqlx::query_as::<_, HistoryLabelRow>(
        "SELECT description_en, description_it
         FROM course_history
         WHERE course_id = $1 AND status = 'applied'
         ORDER BY id DESC
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(executor)
    .await?;

    let next_redo = sqlx::query_as::<_, HistoryLabelRow>(
        "SELECT description_en, description_it
         FROM course_history
         WHERE course_id = $1 AND status = 'undone'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(executor)
    .await?;

    let pick = |row: HistoryLabelRow| {
        if tr.is_it() {
            row.description_it
        } else {
            row.description_en
        }
    };

    Ok(HistoryStatusResponse {
        can_undo: undo_count > 0,
        can_redo: redo_count > 0,
        undo_count,
        redo_count,
        undo_label: next_undo.map(pick),
        redo_label: next_redo.map(pick),
    })
}

async fn apply_snapshot_transition(
    tx: &mut Transaction<'_, Postgres>,
    current_rows: &[LessonSnapshot],
    target_rows: &[LessonSnapshot],
) -> Result<(), AppError> {
    let mut involved_courses: Vec<i32> = current_rows
        .iter()
        .chain(target_rows.iter())
        .map(|r| r.course_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    involved_courses.sort_unstable();

    if !involved_courses.is_empty() {
        let _locked: Vec<i32> = sqlx::query_scalar(
            "SELECT id FROM schedule_entries WHERE course_id = ANY($1) ORDER BY id ASC FOR UPDATE",
        )
        .bind(&involved_courses)
        .fetch_all(&mut **tx)
        .await?;
    }

    let current_ids: HashSet<i32> = current_rows.iter().map(|r| r.id).collect();
    let target_map: HashMap<i32, &LessonSnapshot> =
        target_rows.iter().map(|r| (r.id, r)).collect();

    // 1. Delete rows that existed in current_rows but should not exist in target_rows
    let to_delete: Vec<i32> = current_ids
        .iter()
        .copied()
        .filter(|id| !target_map.contains_key(id))
        .collect();
    if !to_delete.is_empty() {
        sqlx::query("DELETE FROM schedule_entries WHERE id = ANY($1)")
            .bind(&to_delete)
            .execute(&mut **tx)
            .await?;
    }

    // 2. Partition target rows into updates (currently present in DB) and inserts (absent)
    let target_ids: Vec<i32> = target_rows.iter().map(|r| r.id).collect();
    let existing_ids: HashSet<i32> = if target_ids.is_empty() {
        HashSet::new()
    } else {
        sqlx::query_scalar::<_, i32>("SELECT id FROM schedule_entries WHERE id = ANY($1)")
            .bind(&target_ids)
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .collect()
    };

    let to_update: Vec<&LessonSnapshot> = target_rows
        .iter()
        .filter(|r| existing_ids.contains(&r.id))
        .collect();
    let to_insert: Vec<&LessonSnapshot> = target_rows
        .iter()
        .filter(|r| !existing_ids.contains(&r.id))
        .collect();

    // Two-pass sentinel dates for multi-row updates to stay safe against any range constraint
    if to_update.len() > 1 {
        for r in &to_update {
            sqlx::query(
                "UPDATE schedule_entries
                 SET lesson_date = DATE '1900-01-01' + ($1::INT % 30000)
                 WHERE id = $1",
            )
            .bind(r.id)
            .execute(&mut **tx)
            .await?;
        }
    }

    for r in &to_update {
        sqlx::query(
            "UPDATE schedule_entries
             SET course_id    = $1,
                 employee_id  = $2,
                 subject_id   = $3,
                 classroom_id = $4,
                 lesson_date  = $5,
                 start_time   = $6,
                 end_time     = $7,
                 hours_count  = $8,
                 notes        = $9
             WHERE id = $10",
        )
        .bind(r.course_id)
        .bind(r.employee_id)
        .bind(r.subject_id)
        .bind(r.classroom_id)
        .bind(r.lesson_date)
        .bind(r.start_time)
        .bind(r.end_time)
        .bind(r.hours_count)
        .bind(&r.notes)
        .bind(r.id)
        .execute(&mut **tx)
        .await?;
    }

    for r in &to_insert {
        sqlx::query(
            "INSERT INTO schedule_entries (
                 id, course_id, employee_id, subject_id, classroom_id,
                 lesson_date, start_time, end_time, hours_count, notes
             )
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             ON CONFLICT (id) DO UPDATE SET
                 course_id    = EXCLUDED.course_id,
                 employee_id  = EXCLUDED.employee_id,
                 subject_id   = EXCLUDED.subject_id,
                 classroom_id = EXCLUDED.classroom_id,
                 lesson_date  = EXCLUDED.lesson_date,
                 start_time   = EXCLUDED.start_time,
                 end_time     = EXCLUDED.end_time,
                 hours_count  = EXCLUDED.hours_count,
                 notes        = EXCLUDED.notes",
        )
        .bind(r.id)
        .bind(r.course_id)
        .bind(r.employee_id)
        .bind(r.subject_id)
        .bind(r.classroom_id)
        .bind(r.lesson_date)
        .bind(r.start_time)
        .bind(r.end_time)
        .bind(r.hours_count)
        .bind(&r.notes)
        .execute(&mut **tx)
        .await?;
    }

    if !to_insert.is_empty() {
        sqlx::query(
            "SELECT setval(
                 pg_get_serial_sequence('schedule_entries', 'id'),
                 GREATEST((SELECT COALESCE(MAX(id), 1) FROM schedule_entries), 1),
                 true
             )",
        )
        .execute(&mut **tx)
        .await?;
    }

    Ok(())
}

async fn history_list_handler(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(tr): Extension<I18n>,
) -> Result<Json<HistoryListResponse>, AppError> {
    let rows = sqlx::query_as::<_, HistoryListDbRow>(
        "SELECT
             ch.id,
             ch.action_type,
             ch.description_en,
             ch.description_it,
             ch.status,
             COALESCE(NULLIF(TRIM(u.full_name), ''), u.username) AS user_name,
             to_char(ch.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at_iso,
             to_char(ch.created_at AT TIME ZONE 'Europe/Rome', 'DD-MM HH24:MI') AS created_at_short,
             to_char(ch.created_at AT TIME ZONE 'Europe/Rome', 'DD-MM-YYYY HH24:MI') AS created_at_full
         FROM course_history ch
         LEFT JOIN users u ON u.id = ch.user_id
         WHERE ch.course_id = $1
         ORDER BY ch.id DESC
         LIMIT 20",
    )
    .bind(course_id)
    .fetch_all(&state.pool)
    .await?;

    let is_it = tr.is_it();
    let items = rows
        .into_iter()
        .map(|r| {
            let label = if is_it {
                r.description_it.clone()
            } else {
                r.description_en.clone()
            };
            HistoryListItem {
                id: r.id,
                action_type: r.action_type,
                description_en: r.description_en,
                description_it: r.description_it,
                label,
                status: r.status,
                user_name: r.user_name,
                created_at: r.created_at_iso,
                created_at_short: r.created_at_short,
                created_at_full: r.created_at_full,
            }
        })
        .collect();

    Ok(Json(HistoryListResponse { items }))
}

async fn history_status_handler(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(tr): Extension<I18n>,
) -> Result<Json<HistoryStatusResponse>, AppError> {
    let status = load_history_status_with(&state.pool, course_id, tr).await?;
    Ok(Json(status))
}

async fn undo_course_handler(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<Json<HistoryActionResponse>, AppError> {
    let mut tx = state.pool.begin().await?;

    let entry = sqlx::query_as::<_, CourseHistoryRow>(
        "SELECT id, action_type, description_en, description_it, before_state, after_state
         FROM course_history
         WHERE course_id = $1 AND status = 'applied'
         ORDER BY id DESC
         LIMIT 1
         FOR UPDATE",
    )
    .bind(course_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::BadRequest(tr.t("history.nothing_to_undo").to_string()))?;

    let before_rows: Vec<LessonSnapshot> = serde_json::from_value(entry.before_state)
        .map_err(|e| AppError::Internal(format!("Corrupt before_state snapshot: {e}")))?;
    let after_rows: Vec<LessonSnapshot> = serde_json::from_value(entry.after_state)
        .map_err(|e| AppError::Internal(format!("Corrupt after_state snapshot: {e}")))?;

    apply_snapshot_transition(&mut tx, &after_rows, &before_rows).await?;

    sqlx::query("UPDATE course_history SET status = 'undone' WHERE id = $1")
        .bind(entry.id)
        .execute(&mut *tx)
        .await?;

    let label = if tr.is_it() {
        entry.description_it.clone()
    } else {
        entry.description_en.clone()
    };

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UNDO",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!("Undid '{}' on course #{}", entry.description_en, course_id),
        None,
        Some(json!({
            "history_id": entry.id,
            "action_type": entry.action_type,
            "course_id": course_id
        })),
        false,
    )
    .await?;

    tx.commit().await?;

    let status = load_history_status_with(&state.pool, course_id, tr).await?;
    let message = tr.t("history.undone_tpl").replace("{label}", &label);

    Ok(Json(HistoryActionResponse {
        ok: true,
        action_type: entry.action_type,
        label,
        message,
        status,
    }))
}

async fn redo_course_handler(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<Json<HistoryActionResponse>, AppError> {
    let mut tx = state.pool.begin().await?;

    let entry = sqlx::query_as::<_, CourseHistoryRow>(
        "SELECT id, action_type, description_en, description_it, before_state, after_state
         FROM course_history
         WHERE course_id = $1 AND status = 'undone'
         ORDER BY id ASC
         LIMIT 1
         FOR UPDATE",
    )
    .bind(course_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::BadRequest(tr.t("history.nothing_to_redo").to_string()))?;

    let before_rows: Vec<LessonSnapshot> = serde_json::from_value(entry.before_state)
        .map_err(|e| AppError::Internal(format!("Corrupt before_state snapshot: {e}")))?;
    let after_rows: Vec<LessonSnapshot> = serde_json::from_value(entry.after_state)
        .map_err(|e| AppError::Internal(format!("Corrupt after_state snapshot: {e}")))?;

    apply_snapshot_transition(&mut tx, &before_rows, &after_rows).await?;

    sqlx::query("UPDATE course_history SET status = 'applied' WHERE id = $1")
        .bind(entry.id)
        .execute(&mut *tx)
        .await?;

    let label = if tr.is_it() {
        entry.description_it.clone()
    } else {
        entry.description_en.clone()
    };

    audit::log_event(
        &mut *tx,
        Some(&user),
        "REDO",
        "schedule_entry",
        Some(&course_id.to_string()),
        &format!("Redid '{}' on course #{}", entry.description_en, course_id),
        None,
        Some(json!({
            "history_id": entry.id,
            "action_type": entry.action_type,
            "course_id": course_id
        })),
        false,
    )
    .await?;

    tx.commit().await?;

    let status = load_history_status_with(&state.pool, course_id, tr).await?;
    let message = tr.t("history.redone_tpl").replace("{label}", &label);

    Ok(Json(HistoryActionResponse {
        ok: true,
        action_type: entry.action_type,
        label,
        message,
        status,
    }))
}
