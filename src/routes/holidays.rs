use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Extension, Json, Router,
};
use chrono::NaiveDate;

use crate::{
    audit,
    auth::AuthUser,
    errors::AppError,
    models::{CreateHoliday, Holiday, UpdateHoliday},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/holidays", get(list_holidays).post(create_holiday))
        .route(
            "/api/holidays/{id}",
            get(get_holiday)
                .put(update_holiday)
                .patch(update_holiday)
                .delete(delete_holiday),
        )
        .route("/api/holidays/{id}/edit", post(update_holiday))
}

struct NormalizedHoliday {
    name: String,
    day: i32,
    month: i32,
    year: Option<i32>,
    end_day: Option<i32>,
    end_month: Option<i32>,
    end_year: Option<i32>,
    is_recurring: bool,
}

#[allow(clippy::too_many_arguments)]
fn validate_holiday_fields(
    name: &str,
    day: i32,
    month: i32,
    year: Option<i32>,
    end_day: Option<i32>,
    end_month: Option<i32>,
    end_year: Option<i32>,
    is_recurring: bool,
) -> Result<NormalizedHoliday, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest(
            "Holiday name/description is required.".to_string(),
        ));
    }
    if !(1..=12).contains(&month) {
        return Err(AppError::BadRequest(
            "Month must be between 1 and 12.".to_string(),
        ));
    }
    if !(1..=31).contains(&day) {
        return Err(AppError::BadRequest(
            "Day must be between 1 and 31.".to_string(),
        ));
    }

    let normalized_year = if is_recurring {
        if NaiveDate::from_ymd_opt(2024, month as u32, day as u32).is_none() {
            return Err(AppError::BadRequest(format!(
                "Invalid calendar day {day} for month {month}."
            )));
        }
        None
    } else {
        let y = year.ok_or_else(|| {
            AppError::BadRequest("Year is required for non-recurring holidays.".to_string())
        })?;
        if NaiveDate::from_ymd_opt(y, month as u32, day as u32).is_none() {
            return Err(AppError::BadRequest(format!(
                "Invalid start date {y:04}-{month:02}-{day:02}."
            )));
        }
        Some(y)
    };

    let (norm_end_day, norm_end_month, norm_end_year) = match (end_day, end_month) {
        (None, None) => (None, None, None),
        (Some(ed), Some(em)) => {
            if !(1..=12).contains(&em) {
                return Err(AppError::BadRequest(
                    "End month must be between 1 and 12.".to_string(),
                ));
            }
            if !(1..=31).contains(&ed) {
                return Err(AppError::BadRequest(
                    "End day must be between 1 and 31.".to_string(),
                ));
            }

            if is_recurring {
                if NaiveDate::from_ymd_opt(2024, em as u32, ed as u32).is_none() {
                    return Err(AppError::BadRequest(format!(
                        "Invalid calendar end day {ed} for month {em}."
                    )));
                }
                if ed == day && em == month {
                    (None, None, None)
                } else {
                    (Some(ed), Some(em), None)
                }
            } else {
                let sy = normalized_year.expect("start year validated");
                let ey = end_year.unwrap_or(sy);
                let start_date = NaiveDate::from_ymd_opt(sy, month as u32, day as u32)
                    .expect("start date validated");
                let end_date = NaiveDate::from_ymd_opt(ey, em as u32, ed as u32).ok_or_else(
                    || {
                        AppError::BadRequest(format!(
                            "Invalid end date {ey:04}-{em:02}-{ed:02}."
                        ))
                    },
                )?;
                if end_date < start_date {
                    return Err(AppError::BadRequest(
                        "End date cannot be earlier than start date.".to_string(),
                    ));
                }
                if end_date == start_date {
                    (None, None, None)
                } else {
                    (Some(ed), Some(em), Some(ey))
                }
            }
        }
        _ => {
            return Err(AppError::BadRequest(
                "Both end_day and end_month must be provided for a holiday range.".to_string(),
            ));
        }
    };

    Ok(NormalizedHoliday {
        name: trimmed.to_string(),
        day,
        month,
        year: normalized_year,
        end_day: norm_end_day,
        end_month: norm_end_month,
        end_year: norm_end_year,
        is_recurring,
    })
}

async fn list_holidays(State(state): State<AppState>) -> Result<Json<Vec<Holiday>>, AppError> {
    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring
         FROM holidays
         ORDER BY is_recurring DESC, year ASC NULLS FIRST, month ASC, day ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(holidays))
}

async fn get_holiday(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Holiday>, AppError> {
    let holiday = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring
         FROM holidays
         WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(holiday))
}

async fn create_holiday(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<CreateHoliday>,
) -> Result<(StatusCode, Json<Holiday>), AppError> {
    let norm = validate_holiday_fields(
        &payload.name,
        payload.day,
        payload.month,
        payload.year,
        payload.end_day,
        payload.end_month,
        payload.end_year,
        payload.is_recurring,
    )?;

    let mut tx = state.pool.begin().await?;

    let holiday = sqlx::query_as::<_, Holiday>(
        "INSERT INTO holidays (name, day, month, year, end_day, end_month, end_year, is_recurring)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, name, day, month, year, end_day, end_month, end_year, is_recurring",
    )
    .bind(&norm.name)
    .bind(norm.day)
    .bind(norm.month)
    .bind(norm.year)
    .bind(norm.end_day)
    .bind(norm.end_month)
    .bind(norm.end_year)
    .bind(norm.is_recurring)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "holiday",
        Some(&holiday.id.to_string()),
        &format!("Created holiday '{}'", holiday.name),
        None,
        serde_json::to_value(&holiday).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(holiday)))
}

async fn update_holiday(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateHoliday>,
) -> Result<Json<Holiday>, AppError> {
    let mut tx = state.pool.begin().await?;

    let existing = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring
         FROM holidays
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let old_snapshot = serde_json::to_value(&existing).ok();

    let merged_name = payload.name.unwrap_or(existing.name);
    let merged_day = payload.day.unwrap_or(existing.day);
    let merged_month = payload.month.unwrap_or(existing.month);
    let merged_recurring = payload.is_recurring.unwrap_or(existing.is_recurring);
    let merged_year = match payload.year {
        Some(y) => y,
        None => existing.year,
    };
    let merged_end_day = match payload.end_day {
        Some(v) => v,
        None => existing.end_day,
    };
    let merged_end_month = match payload.end_month {
        Some(v) => v,
        None => existing.end_month,
    };
    let merged_end_year = match payload.end_year {
        Some(v) => v,
        None => existing.end_year,
    };

    let norm = validate_holiday_fields(
        &merged_name,
        merged_day,
        merged_month,
        merged_year,
        merged_end_day,
        merged_end_month,
        merged_end_year,
        merged_recurring,
    )?;

    let holiday = sqlx::query_as::<_, Holiday>(
        "UPDATE holidays
         SET name         = $1,
             day          = $2,
             month        = $3,
             year         = $4,
             end_day      = $5,
             end_month    = $6,
             end_year     = $7,
             is_recurring = $8
         WHERE id = $9
         RETURNING id, name, day, month, year, end_day, end_month, end_year, is_recurring",
    )
    .bind(&norm.name)
    .bind(norm.day)
    .bind(norm.month)
    .bind(norm.year)
    .bind(norm.end_day)
    .bind(norm.end_month)
    .bind(norm.end_year)
    .bind(norm.is_recurring)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "holiday",
        Some(&holiday.id.to_string()),
        &format!("Updated holiday '{}'", holiday.name),
        old_snapshot,
        serde_json::to_value(&holiday).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(holiday))
}

async fn delete_holiday(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, Holiday>(
        "DELETE FROM holidays
         WHERE id = $1
         RETURNING id, name, day, month, year, end_day, end_month, end_year, is_recurring",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Holiday {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "holiday",
        Some(&deleted.id.to_string()),
        &format!("Deleted holiday '{}'", deleted.name),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}
