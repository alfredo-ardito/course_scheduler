use std::collections::{HashMap, HashSet};

use askama::Template;
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime};
use rust_decimal::{prelude::ToPrimitive, Decimal};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgPool};

use crate::{
    audit,
    auth::AuthUser,
    email,
    errors::AppError,
    history,
    i18n::{format_date_it, I18n},
    models::{
        Classroom, Course, CourseHostCompanyView, CourseSubjectProgress, Holiday, HostCompany,
        ScheduleEntry, SchoolSettings, Student, Subject,
    },
    routes::{
        course_students,
        courses::calculate_projected_end_date,
        pages::{
            load_course_email_recipients, load_course_shell_context, parse_extra_emails,
            slugify_filename_part, BulkEmployeeOption, CourseHeaderView, CourseOption,
            EmailRecipientOption, ModalSubjectOption,
        },
    },
    AppState,
};

const MAX_PRINT_MONTHS: usize = 36;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/courses/{id}/matrix", get(course_matrix_page))
        .route("/courses/{id}/matrix/print", get(course_matrix_print_page))
        .route("/courses/{id}/matrix/print/csv", get(course_matrix_print_csv))
        .route("/courses/{id}/matrix/print/email", post(course_matrix_print_email))
        .route("/api/courses/{id}/matrix/cell", post(upsert_matrix_cell))
}

// --- Formatting & Date Helpers ---

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_y, next_m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_first = NaiveDate::from_ymd_opt(next_y, next_m, 1)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(year, 1, 1).expect("valid fallback date"));
    (next_first - Duration::days(1)).day()
}

fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let total = year * 12 + (month as i32 - 1) + delta;
    let new_year = total.div_euclid(12);
    let new_month = (total.rem_euclid(12) + 1) as u32;
    (new_year, new_month)
}

fn parse_ym(raw: Option<&str>) -> Option<(i32, u32)> {
    let s = raw?.trim();
    let (y_s, m_s) = s.split_once('-')?;
    let y: i32 = y_s.parse().ok()?;
    let m: u32 = m_s.parse().ok()?;
    if (1..=12).contains(&m) && (1970..=2200).contains(&y) {
        Some((y, m))
    } else {
        None
    }
}

fn format_hours_compact(val: Decimal) -> String {
    if val <= Decimal::ZERO {
        return String::new();
    }
    let norm = val.normalize();
    if norm.fract().is_zero() {
        format!("{}", norm.trunc())
    } else {
        norm.to_string()
    }
}

fn format_hours_or_zero(val: Decimal) -> String {
    if val.is_zero() {
        "0".to_string()
    } else {
        let norm = val.normalize();
        if norm.fract().is_zero() {
            format!("{}", norm.trunc())
        } else {
            norm.to_string()
        }
    }
}

fn normalize_group(raw: Option<&str>) -> &'static str {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("subject") | Some("subjects") => "subject",
        _ => "teacher",
    }
}

fn parse_hide_empty(raw: Option<&str>) -> bool {
    matches!(
        raw.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1") | Some("true") | Some("yes") | Some("on")
    )
}

fn parse_flag_default_true(raw: Option<&str>) -> bool {
    !matches!(
        raw.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("0") | Some("false") | Some("no") | Some("off")
    )
}

fn normalize_print_orientation(raw: Option<&str>) -> &'static str {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("portrait") => "portrait",
        _ => "landscape",
    }
}

fn add_hours_to_time(start: NaiveTime, hours: Decimal) -> Result<NaiveTime, AppError> {
    let mins = (hours * Decimal::from(60))
        .round()
        .to_i64()
        .unwrap_or(0);
    if mins <= 0 {
        return Err(AppError::BadRequest(
            "Hours must be greater than 0.".to_string(),
        ));
    }
    let (end, overflow_days) = start.overflowing_add_signed(Duration::minutes(mins));
    if overflow_days != 0 || end <= start {
        return Err(AppError::BadRequest(
            "Time window extends past midnight.".to_string(),
        ));
    }
    Ok(end)
}

// --- DB Row Structs ---

#[derive(Debug, FromRow)]
struct MatrixEntryRow {
    id: i32,
    employee_id: i32,
    employee_name: String,
    employee_display_name: String,
    employee_color: String,
    subject_id: i32,
    subject_name: String,
    classroom_name: String,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
}

#[derive(Debug, FromRow)]
struct SimpleEmployeeRow {
    id: i32,
    first_name: String,
    last_name: String,
    color_code: String,
    role_function: String,
}

#[derive(Debug, FromRow)]
struct CourseSubjectRow {
    subject_id: i64,
    subject_name: String,
    category: String,
    required_hours: Decimal,
    scheduled_hours: Decimal,
}

#[derive(Debug, FromRow)]
struct EmpSubjPair {
    employee_id: i64,
    subject_id: i64,
}

#[derive(Debug, FromRow)]
struct CourseOptionRow {
    id: i32,
    name: String,
}

#[derive(Debug, FromRow)]
struct ConflictInfoRow {
    course_name: String,
    classroom_name: String,
    start_time: NaiveTime,
    end_time: NaiveTime,
}

#[derive(Debug, FromRow)]
struct ExistingCellEntryRow {
    id: i32,
    employee_id: i32,
    subject_id: i32,
    classroom_id: i32,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
}

// --- Shared Matrix View Models ---

pub struct MatrixDayCol {
    pub day: u32,
    pub date_iso: String,
    pub date_it: String,
    pub weekday_short: &'static str,
    pub is_blocked: bool,
    pub is_holiday: bool,
    pub holiday_name: String,
}

pub struct MatrixOptionItem {
    pub id: i32,
    pub label: String,
}

pub struct MatrixYearOption {
    pub value: i32,
    pub selected: bool,
}

pub struct MatrixCellView {
    pub day: u32,
    pub date_iso: String,
    pub hours_display: String,
    pub hours_value: String,
    pub is_blocked: bool,
    pub has_value: bool,
    pub tooltip: String,
    pub empty_tooltip: String,
    pub entries_json: String,
    pub entry_count: usize,
    pub entry_id: i32,
    pub entry_subject_id: i32,
    pub entry_employee_id: i32,
    pub entry_summary: String,
    pub entry_subject_name: String,
    pub entry_employee_name: String,
}

pub struct MatrixRowView {
    pub row_id: i32,
    pub label: String,
    pub subtitle: String,
    pub secondary_summary: String,
    pub color_code: String,
    pub default_secondary_id: i32,
    pub secondary_options: Vec<MatrixOptionItem>,
    pub cells: Vec<MatrixCellView>,
    pub row_total_display: String,
    pub has_hours: bool,
}

pub struct MatrixMonthGrid {
    pub year: i32,
    pub month: u32,
    pub month_title: String,
    pub days: Vec<MatrixDayCol>,
    pub rows: Vec<MatrixRowView>,
    pub day_totals: Vec<String>,
    pub grand_total_display: String,
}

struct CourseSummaryInfo {
    course: Course,
    classroom_name: String,
    start_date_it: String,
    projected_end_date: NaiveDate,
    projected_end_it: String,
    scheduled_hours: Decimal,
    daily_hours_compact: String,
}

async fn fetch_course_summary(
    pool: &PgPool,
    course_id: i32,
) -> Result<CourseSummaryInfo, AppError> {
    let course = sqlx::query_as::<_, Course>(
        "SELECT id, name, description, total_hours, classroom_hours, stage_hours,
                start_date, session_type, daily_start_time, daily_hours,
                classroom_id, active_weekdays, parent_course_id, color_code
         FROM courses
         WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Course {course_id} not found.")))?;

    let classroom_name: String = if let Some(cid) = course.classroom_id {
        sqlx::query_scalar::<_, String>("SELECT name FROM classrooms WHERE id = $1")
            .bind(cid)
            .fetch_optional(pool)
            .await?
            .unwrap_or_else(|| "—".to_string())
    } else {
        "—".to_string()
    };

    let scheduled_hours: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(hours_count), 0) FROM schedule_entries WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let projection = calculate_projected_end_date(
        pool,
        course.start_date,
        course.total_hours,
        course.daily_hours,
        &course.active_weekdays,
    )
    .await?;
    let projected_end_date = projection.projected_end_date;
    let start_date_it = format_date_it(course.start_date);
    let projected_end_it = format_date_it(projected_end_date);
    let daily_hours_compact = format_hours_or_zero(course.daily_hours);

    Ok(CourseSummaryInfo {
        course,
        classroom_name,
        start_date_it,
        projected_end_date,
        projected_end_it,
        scheduled_hours,
        daily_hours_compact,
    })
}

#[allow(clippy::too_many_arguments)]
async fn build_matrix_month_grid(
    pool: &PgPool,
    course: &Course,
    holidays: &[Holiday],
    all_employees: &[SimpleEmployeeRow],
    course_subjects: &[CourseSubjectRow],
    emp_subj_pairs: &[EmpSubjPair],
    course_scheduled_emp_ids: &HashSet<i32>,
    course_scheduled_emp_subj_pairs: &[(i32, i32)],
    emp_preferred_subject: &HashMap<i32, i32>,
    subj_preferred_emp: &HashMap<i32, i32>,
    year: i32,
    month: u32,
    group: &str,
    filter_empty_rows: bool,
    tr: I18n,
) -> Result<(MatrixMonthGrid, Vec<MatrixOptionItem>), AppError> {
    let dim = days_in_month(year, month);
    let first_day = NaiveDate::from_ymd_opt(year, month, 1)
        .ok_or_else(|| AppError::BadRequest("Invalid year/month.".to_string()))?;
    let last_day = NaiveDate::from_ymd_opt(year, month, dim)
        .ok_or_else(|| AppError::BadRequest("Invalid year/month.".to_string()))?;

    let active_set: HashSet<i32> = course.active_weekdays.iter().copied().collect();

    let mut days: Vec<MatrixDayCol> = Vec::with_capacity(dim as usize);
    for d in 1..=dim {
        let date = NaiveDate::from_ymd_opt(year, month, d).expect("valid day");
        let iso_wd = date.weekday().number_from_monday() as i32;
        let is_inactive = !active_set.contains(&iso_wd);
        let hol = holidays.iter().find(|h| h.matches_date(date));
        let is_holiday = hol.is_some();
        let holiday_name = hol.map(|h| h.name.clone()).unwrap_or_default();
        days.push(MatrixDayCol {
            day: d,
            date_iso: date.format("%Y-%m-%d").to_string(),
            date_it: format_date_it(date),
            weekday_short: tr.weekday_short(date.weekday()),
            is_blocked: is_inactive || is_holiday,
            is_holiday,
            holiday_name,
        });
    }

    let entries = sqlx::query_as::<_, MatrixEntryRow>(
        "SELECT
             se.id,
             se.employee_id,
             e.last_name || ' ' || e.first_name AS employee_name,
             e.first_name || ' ' || e.last_name AS employee_display_name,
             e.color_code AS employee_color,
             se.subject_id,
             s.name AS subject_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count
         FROM schedule_entries se
         JOIN employees e ON e.id = se.employee_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.course_id = $1
           AND se.lesson_date >= $2
           AND se.lesson_date <= $3
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course.id)
    .bind(first_day)
    .bind(last_day)
    .fetch_all(pool)
    .await?;

    // Map (row_id, day) -> Vec<&MatrixEntryRow>
    let mut cell_map: HashMap<(i32, u32), Vec<&MatrixEntryRow>> = HashMap::new();
    let mut day_totals_dec: Vec<Decimal> = vec![Decimal::ZERO; dim as usize];

    for entry in &entries {
        let day_num = entry.lesson_date.day();
        let key_id = if group == "subject" {
            entry.subject_id
        } else {
            entry.employee_id
        };
        cell_map.entry((key_id, day_num)).or_default().push(entry);
        if (1..=dim).contains(&day_num) {
            day_totals_dec[(day_num - 1) as usize] += entry.hours_count;
        }
    }

    let course_subject_ids: HashSet<i32> = course_subjects
        .iter()
        .filter_map(|cs| i32::try_from(cs.subject_id).ok())
        .collect();

    let mut emp_to_subjects: HashMap<i32, Vec<i32>> = HashMap::new();
    let mut subj_to_emps: HashMap<i32, Vec<i32>> = HashMap::new();
    for pair in emp_subj_pairs {
        if let (Ok(eid), Ok(sid)) = (
            i32::try_from(pair.employee_id),
            i32::try_from(pair.subject_id),
        ) {
            if course_subject_ids.contains(&sid) {
                emp_to_subjects.entry(eid).or_default().push(sid);
            }
            subj_to_emps.entry(sid).or_default().push(eid);
        }
    }

    let mut sched_emp_to_subjs: HashMap<i32, Vec<i32>> = HashMap::new();
    let mut sched_subj_to_emps: HashMap<i32, Vec<i32>> = HashMap::new();
    for &(eid, sid) in course_scheduled_emp_subj_pairs {
        sched_emp_to_subjs.entry(eid).or_default().push(sid);
        sched_subj_to_emps.entry(sid).or_default().push(eid);
    }

    let subj_name_map: HashMap<i32, &str> = course_subjects
        .iter()
        .filter_map(|cs| Some((i32::try_from(cs.subject_id).ok()?, cs.subject_name.as_str())))
        .collect();
    let emp_name_map: HashMap<i32, String> = all_employees
        .iter()
        .map(|e| (e.id, format!("{} {}", e.last_name, e.first_name)))
        .collect();

    let mut rows: Vec<MatrixRowView> = Vec::new();
    let mut extra_employees: Vec<MatrixOptionItem> = Vec::new();

    if group == "subject" {
        let mut seen_subjects: HashSet<i32> = HashSet::new();
        for cs in course_subjects {
            let Ok(sid) = i32::try_from(cs.subject_id) else {
                continue;
            };
            seen_subjects.insert(sid);
            let rem = cs.required_hours - cs.scheduled_hours;
            let subtitle = format!(
                "{}h / {}h ({}: {}h)",
                format_hours_or_zero(cs.scheduled_hours),
                format_hours_or_zero(cs.required_hours),
                tr.t("matrix.rem_short"),
                format_hours_or_zero(rem)
            );

            let qual_emps = subj_to_emps.get(&sid).cloned().unwrap_or_default();
            let mut assigned_emp_names: Vec<String> = Vec::new();
            let mut seen_emp_ids: HashSet<i32> = HashSet::new();
            for eid in qual_emps
                .iter()
                .chain(sched_subj_to_emps.get(&sid).into_iter().flatten())
            {
                if seen_emp_ids.insert(*eid) {
                    if let Some(name) = emp_name_map.get(eid) {
                        assigned_emp_names.push(name.clone());
                    }
                }
            }
            assigned_emp_names.sort();
            let secondary_summary = assigned_emp_names.join(", ");

            let secondary_options: Vec<MatrixOptionItem> = if !qual_emps.is_empty() {
                qual_emps
                    .iter()
                    .filter_map(|eid| {
                        Some(MatrixOptionItem {
                            id: *eid,
                            label: emp_name_map.get(eid)?.clone(),
                        })
                    })
                    .collect()
            } else {
                all_employees
                    .iter()
                    .map(|e| MatrixOptionItem {
                        id: e.id,
                        label: format!("{} {}", e.last_name, e.first_name),
                    })
                    .collect()
            };

            let default_secondary_id = subj_preferred_emp
                .get(&sid)
                .copied()
                .filter(|eid| secondary_options.iter().any(|o| o.id == *eid))
                .or_else(|| secondary_options.first().map(|o| o.id))
                .unwrap_or(0);

            let (cells, row_total) = build_row_cells(&days, &cell_map, sid, tr);
            rows.push(MatrixRowView {
                row_id: sid,
                label: cs.subject_name.clone(),
                subtitle,
                secondary_summary,
                color_code: if cs.category.eq_ignore_ascii_case("STAGE") {
                    "#D97706".to_string()
                } else {
                    "#4F46E5".to_string()
                },
                default_secondary_id,
                secondary_options,
                cells,
                has_hours: row_total > Decimal::ZERO,
                row_total_display: format_hours_or_zero(row_total),
            });
        }

        // Also include any subject scheduled in this month not in course_subjects
        for entry in &entries {
            if seen_subjects.insert(entry.subject_id) {
                let mut names: Vec<String> = entries
                    .iter()
                    .filter(|e| e.subject_id == entry.subject_id)
                    .map(|e| e.employee_name.clone())
                    .collect();
                names.sort();
                names.dedup();
                let (cells, row_total) = build_row_cells(&days, &cell_map, entry.subject_id, tr);
                rows.push(MatrixRowView {
                    row_id: entry.subject_id,
                    label: entry.subject_name.clone(),
                    subtitle: String::new(),
                    secondary_summary: names.join(", "),
                    color_code: "#64748B".to_string(),
                    default_secondary_id: entry.employee_id,
                    secondary_options: all_employees
                        .iter()
                        .map(|e| MatrixOptionItem {
                            id: e.id,
                            label: format!("{} {}", e.last_name, e.first_name),
                        })
                        .collect(),
                    cells,
                    has_hours: row_total > Decimal::ZERO,
                    row_total_display: format_hours_or_zero(row_total),
                });
            }
        }
    } else {
        // Group by Teacher
        let mut shown_emp_ids: HashSet<i32> = HashSet::new();
        for e in all_employees {
            let is_assigned_to_course = emp_to_subjects.contains_key(&e.id)
                || course_scheduled_emp_ids.contains(&e.id)
                || entries.iter().any(|en| en.employee_id == e.id);

            let full_label = format!("{} {}", e.last_name, e.first_name);
            if !is_assigned_to_course {
                extra_employees.push(MatrixOptionItem {
                    id: e.id,
                    label: format!("{full_label} ({})", e.role_function),
                });
                continue;
            }
            shown_emp_ids.insert(e.id);

            let linked_sids = emp_to_subjects.get(&e.id).cloned().unwrap_or_default();
            let mut assigned_subj_names: Vec<String> = Vec::new();
            let mut seen_sids: HashSet<i32> = HashSet::new();
            for sid in linked_sids
                .iter()
                .chain(sched_emp_to_subjs.get(&e.id).into_iter().flatten())
            {
                if seen_sids.insert(*sid) {
                    if let Some(sname) = subj_name_map.get(sid) {
                        assigned_subj_names.push((*sname).to_string());
                    }
                }
            }
            for en in entries.iter().filter(|en| en.employee_id == e.id) {
                if seen_sids.insert(en.subject_id) {
                    assigned_subj_names.push(en.subject_name.clone());
                }
            }
            assigned_subj_names.sort();
            let secondary_summary = assigned_subj_names.join(", ");

            let (secondary_options, default_secondary_id) = build_teacher_subject_options(
                e.id,
                &entries,
                &linked_sids,
                &subj_name_map,
                course_subjects,
                emp_preferred_subject,
                tr,
            );

            let (cells, row_total) = build_row_cells(&days, &cell_map, e.id, tr);
            rows.push(MatrixRowView {
                row_id: e.id,
                label: full_label,
                subtitle: e.role_function.clone(),
                secondary_summary,
                color_code: e.color_code.clone(),
                default_secondary_id,
                secondary_options,
                cells,
                has_hours: row_total > Decimal::ZERO,
                row_total_display: format_hours_or_zero(row_total),
            });
        }

        // Fallback if any scheduled employee wasn't in all_employees
        for entry in &entries {
            if shown_emp_ids.insert(entry.employee_id) {
                let mut snames: Vec<String> = entries
                    .iter()
                    .filter(|en| en.employee_id == entry.employee_id)
                    .map(|en| en.subject_name.clone())
                    .collect();
                snames.sort();
                snames.dedup();
                let (secondary_options, default_secondary_id) = build_teacher_subject_options(
                    entry.employee_id,
                    &entries,
                    &[],
                    &subj_name_map,
                    course_subjects,
                    emp_preferred_subject,
                    tr,
                );
                let (cells, row_total) = build_row_cells(&days, &cell_map, entry.employee_id, tr);
                rows.push(MatrixRowView {
                    row_id: entry.employee_id,
                    label: entry.employee_name.clone(),
                    subtitle: String::new(),
                    secondary_summary: snames.join(", "),
                    color_code: entry.employee_color.clone(),
                    default_secondary_id,
                    secondary_options,
                    cells,
                    has_hours: row_total > Decimal::ZERO,
                    row_total_display: format_hours_or_zero(row_total),
                });
            }
        }
    }

    if filter_empty_rows {
        rows.retain(|r| r.has_hours);
    }

    let grand_total: Decimal = day_totals_dec
        .iter()
        .copied()
        .fold(Decimal::ZERO, |acc, v| acc + v);
    let day_totals: Vec<String> = day_totals_dec
        .into_iter()
        .map(format_hours_compact)
        .collect();

    let grid = MatrixMonthGrid {
        year,
        month,
        month_title: format!("{} {}", tr.month_name(month), year),
        days,
        rows,
        day_totals,
        grand_total_display: format_hours_or_zero(grand_total),
    };

    Ok((grid, extra_employees))
}

fn build_teacher_subject_options(
    emp_id: i32,
    entries: &[MatrixEntryRow],
    linked_sids: &[i32],
    subj_name_map: &HashMap<i32, &str>,
    course_subjects: &[CourseSubjectRow],
    emp_preferred_subject: &HashMap<i32, i32>,
    tr: I18n,
) -> (Vec<MatrixOptionItem>, i32) {
    let mut month_subj_hours: HashMap<i32, (String, Decimal)> = HashMap::new();
    for en in entries.iter().filter(|en| en.employee_id == emp_id) {
        let entry = month_subj_hours
            .entry(en.subject_id)
            .or_insert_with(|| (en.subject_name.clone(), Decimal::ZERO));
        entry.1 += en.hours_count;
    }

    let mut sched_subjs: Vec<(i32, String, Decimal)> = month_subj_hours
        .into_iter()
        .map(|(sid, (name, hrs))| (sid, name, hrs))
        .collect();
    sched_subjs.sort_by(|a, b| {
        a.1.to_lowercase()
            .cmp(&b.1.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });

    let base_candidates: Vec<(i32, String)> = if !linked_sids.is_empty() {
        linked_sids
            .iter()
            .filter_map(|sid| Some((*sid, (*subj_name_map.get(sid)?).to_string())))
            .collect()
    } else {
        course_subjects
            .iter()
            .filter_map(|cs| Some((i32::try_from(cs.subject_id).ok()?, cs.subject_name.clone())))
            .collect()
    };

    if sched_subjs.len() >= 2 {
        let mut options: Vec<MatrixOptionItem> = Vec::new();
        let all_label = tr
            .t("matrix.all_subjects_tpl")
            .replace("{count}", &sched_subjs.len().to_string());
        options.push(MatrixOptionItem {
            id: 0,
            label: all_label,
        });

        let mut added_ids: HashSet<i32> = HashSet::new();
        for (sid, name, hrs) in &sched_subjs {
            added_ids.insert(*sid);
            options.push(MatrixOptionItem {
                id: *sid,
                label: format!("{name} ({}h)", format_hours_or_zero(*hrs)),
            });
        }
        for (sid, name) in base_candidates {
            if added_ids.insert(sid) {
                options.push(MatrixOptionItem { id: sid, label: name });
            }
        }
        return (options, 0);
    }

    let mut options: Vec<MatrixOptionItem> = Vec::new();
    let mut added_ids: HashSet<i32> = HashSet::new();
    for (sid, name, _) in &sched_subjs {
        if added_ids.insert(*sid) {
            options.push(MatrixOptionItem {
                id: *sid,
                label: name.clone(),
            });
        }
    }
    for (sid, name) in base_candidates {
        if added_ids.insert(sid) {
            options.push(MatrixOptionItem { id: sid, label: name });
        }
    }

    let default_id = sched_subjs
        .first()
        .map(|(sid, _, _)| *sid)
        .or_else(|| {
            emp_preferred_subject
                .get(&emp_id)
                .copied()
                .filter(|sid| options.iter().any(|o| o.id == *sid))
        })
        .or_else(|| options.first().map(|o| o.id))
        .unwrap_or(0);

    (options, default_id)
}

fn build_row_cells(
    days: &[MatrixDayCol],
    cell_map: &HashMap<(i32, u32), Vec<&MatrixEntryRow>>,
    row_id: i32,
    tr: I18n,
) -> (Vec<MatrixCellView>, Decimal) {
    let mut cells: Vec<MatrixCellView> = Vec::with_capacity(days.len());
    let mut row_total = Decimal::ZERO;

    for col in days {
        let list = cell_map.get(&(row_id, col.day));
        let sum: Decimal = list
            .map(|items| {
                items
                    .iter()
                    .fold(Decimal::ZERO, |acc, item| acc + item.hours_count)
            })
            .unwrap_or(Decimal::ZERO);
        row_total += sum;

        let empty_tooltip = if col.is_holiday {
            format!("{} — {} ({})", col.date_it, tr.t("cal.holiday"), col.holiday_name)
        } else if col.is_blocked {
            format!("{} — {}", col.date_it, tr.t("matrix.inactive_day"))
        } else {
            format!("{} ({})", col.date_it, col.weekday_short)
        };

        let tooltip = if let Some(items) = list {
            items
                .iter()
                .map(|it| {
                    format!(
                        "{} · {}: {}h ({}–{} · {})",
                        col.date_it,
                        it.subject_name,
                        format_hours_or_zero(it.hours_count),
                        it.start_time.format("%H:%M"),
                        it.end_time.format("%H:%M"),
                        it.classroom_name
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            empty_tooltip.clone()
        };

        let entries_json = if let Some(items) = list {
            let serialized: Vec<serde_json::Value> = items
                .iter()
                .map(|it| {
                    json!({
                        "id": it.id,
                        "sid": it.subject_id,
                        "sname": it.subject_name,
                        "eid": it.employee_id,
                        "ename": it.employee_display_name,
                        "h": it.hours_count.to_f64().unwrap_or(0.0),
                        "hs": format_hours_or_zero(it.hours_count),
                        "time": format!("{}–{}", it.start_time.format("%H:%M"), it.end_time.format("%H:%M")),
                        "room": it.classroom_name,
                        "date_it": col.date_it,
                    })
                })
                .collect();
            serde_json::to_string(&serialized).unwrap_or_default()
        } else {
            String::new()
        };

        let hours_display = format_hours_compact(sum);
        let (
            entry_count,
            entry_id,
            entry_subject_id,
            entry_employee_id,
            entry_summary,
            entry_subject_name,
            entry_employee_name,
        ) = if let Some(items) = list {
            if let Some(first) = items.first() {
                let summary = if items.len() == 1 {
                    format!(
                        "{}–{} · {} · {}",
                        first.start_time.format("%H:%M"),
                        first.end_time.format("%H:%M"),
                        first.subject_name,
                        first.employee_display_name
                    )
                } else {
                    format!(
                        "{} ({}h)",
                        items
                            .iter()
                            .map(|it| format!(
                                "{}–{} {}",
                                it.start_time.format("%H:%M"),
                                it.end_time.format("%H:%M"),
                                it.subject_name
                            ))
                            .collect::<Vec<_>>()
                            .join(", "),
                        hours_display
                    )
                };
                (
                    items.len(),
                    first.id,
                    first.subject_id,
                    first.employee_id,
                    summary,
                    first.subject_name.clone(),
                    first.employee_display_name.clone(),
                )
            } else {
                (0, 0, 0, 0, String::new(), String::new(), String::new())
            }
        } else {
            (0, 0, 0, 0, String::new(), String::new(), String::new())
        };

        cells.push(MatrixCellView {
            day: col.day,
            date_iso: col.date_iso.clone(),
            has_value: sum > Decimal::ZERO,
            hours_value: if sum > Decimal::ZERO {
                hours_display.clone()
            } else {
                String::new()
            },
            hours_display,
            is_blocked: col.is_blocked,
            tooltip,
            empty_tooltip,
            entries_json,
            entry_count,
            entry_id,
            entry_subject_id,
            entry_employee_id,
            entry_summary,
            entry_subject_name,
            entry_employee_name,
        });
    }

    (cells, row_total)
}

async fn load_course_matrix_context(
    pool: &PgPool,
    course_id: i32,
) -> Result<
    (
        Vec<Holiday>,
        Vec<SimpleEmployeeRow>,
        Vec<CourseSubjectRow>,
        Vec<EmpSubjPair>,
        HashSet<i32>,
        Vec<(i32, i32)>,
        HashMap<i32, i32>,
        HashMap<i32, i32>,
    ),
    AppError,
> {
    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(pool)
    .await?;

    let all_employees = sqlx::query_as::<_, SimpleEmployeeRow>(
        "SELECT id, first_name, last_name, color_code, role_function
         FROM employees
         ORDER BY last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;

    let course_subjects = sqlx::query_as::<_, CourseSubjectRow>(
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
    .fetch_all(pool)
    .await?;

    let emp_subj_pairs = sqlx::query_as::<_, EmpSubjPair>(
        "SELECT employee_id, subject_id FROM employee_subjects",
    )
    .fetch_all(pool)
    .await?;

    let scheduled_emps: Vec<i32> = sqlx::query_scalar(
        "SELECT DISTINCT employee_id FROM schedule_entries WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let course_scheduled_emp_ids: HashSet<i32> = scheduled_emps.into_iter().collect();

    let course_scheduled_emp_subj_pairs: Vec<(i32, i32)> = sqlx::query_as(
        "SELECT DISTINCT employee_id, subject_id
         FROM schedule_entries
         WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    // Most-used subject per employee on this course
    let emp_top_subjs: Vec<(i32, i32)> = sqlx::query_as(
        "SELECT DISTINCT ON (employee_id) employee_id, subject_id
         FROM (
             SELECT employee_id, subject_id, COUNT(*) AS cnt
             FROM schedule_entries
             WHERE course_id = $1
             GROUP BY employee_id, subject_id
         ) t
         ORDER BY employee_id, cnt DESC, subject_id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let emp_preferred_subject: HashMap<i32, i32> = emp_top_subjs.into_iter().collect();

    // Most-used employee per subject on this course
    let subj_top_emps: Vec<(i32, i32)> = sqlx::query_as(
        "SELECT DISTINCT ON (subject_id) subject_id, employee_id
         FROM (
             SELECT subject_id, employee_id, COUNT(*) AS cnt
             FROM schedule_entries
             WHERE course_id = $1
             GROUP BY subject_id, employee_id
         ) t
         ORDER BY subject_id, cnt DESC, employee_id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let subj_preferred_emp: HashMap<i32, i32> = subj_top_emps.into_iter().collect();

    Ok((
        holidays,
        all_employees,
        course_subjects,
        emp_subj_pairs,
        course_scheduled_emp_ids,
        course_scheduled_emp_subj_pairs,
        emp_preferred_subject,
        subj_preferred_emp,
    ))
}

// --- Route 1: Interactive Course Matrix View ---

#[derive(Debug, Deserialize, Default)]
struct MatrixPageQuery {
    year: Option<i32>,
    month: Option<u32>,
    group: Option<String>,
    hide_empty: Option<String>,
    show_subject: Option<String>,
    show_teacher: Option<String>,
}

#[derive(Template)]
#[template(path = "course_matrix.html")]
struct CourseMatrixTemplate {
    active_nav: &'static str,
    active_course_view: &'static str,
    current_user: AuthUser,
    tr: I18n,
    course_id: i32,
    header: CourseHeaderView,
    daily_hours_compact: String,
    group: &'static str,
    hide_empty: bool,
    hide_empty_param: &'static str,
    show_subject_param: &'static str,
    show_teacher_param: &'static str,
    active_show_sub: bool,
    grid: MatrixMonthGrid,
    prev_year: i32,
    prev_month: u32,
    next_year: i32,
    next_month: u32,
    year_options: Vec<MatrixYearOption>,
    extra_employees: Vec<MatrixOptionItem>,
    course_subject_options: Vec<MatrixOptionItem>,
    modal_subjects: Vec<ModalSubjectOption>,
    bulk_employees: Vec<BulkEmployeeOption>,
    linked_subjects: Vec<CourseSubjectProgress>,
    available_subjects: Vec<Subject>,
    all_subjects: Vec<Subject>,
    classrooms: Vec<Classroom>,
    parent_course_options: Vec<CourseOption>,
    enrolled_students: Vec<Student>,
    available_students: Vec<Student>,
    linked_host_companies: Vec<CourseHostCompanyView>,
    available_host_companies: Vec<HostCompany>,
    all_employee_options: Vec<MatrixOptionItem>,
    default_classroom_id: Option<i32>,
    after_lesson_save: String,
    day_modal_start_time: String,
    day_modal_end_time: String,
}

async fn course_matrix_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
    Query(query): Query<MatrixPageQuery>,
) -> Result<Response, AppError> {
    let summary = fetch_course_summary(&state.pool, course_id).await?;
    let (_course_row, shell) = load_course_shell_context(&state.pool, course_id, tr).await?;
    let year = query
        .year
        .filter(|y| (1970..=2200).contains(y))
        .unwrap_or_else(|| summary.course.start_date.year());
    let month = query
        .month
        .filter(|m| (1..=12).contains(m))
        .unwrap_or_else(|| summary.course.start_date.month());
    let group = normalize_group(query.group.as_deref());
    let hide_empty = parse_hide_empty(query.hide_empty.as_deref());
    let hide_empty_param = if hide_empty { "1" } else { "0" };
    let show_subject = parse_flag_default_true(query.show_subject.as_deref());
    let show_subject_param = if show_subject { "1" } else { "0" };
    let show_teacher = parse_flag_default_true(query.show_teacher.as_deref());
    let show_teacher_param = if show_teacher { "1" } else { "0" };
    let active_show_sub = if group == "subject" {
        show_teacher
    } else {
        show_subject
    };

    let (
        holidays,
        all_employees,
        course_subjects,
        emp_subj_pairs,
        course_scheduled_emp_ids,
        course_scheduled_emp_subj_pairs,
        emp_preferred_subject,
        subj_preferred_emp,
    ) = load_course_matrix_context(&state.pool, course_id).await?;

    let (grid, extra_employees) = build_matrix_month_grid(
        &state.pool,
        &summary.course,
        &holidays,
        &all_employees,
        &course_subjects,
        &emp_subj_pairs,
        &course_scheduled_emp_ids,
        &course_scheduled_emp_subj_pairs,
        &emp_preferred_subject,
        &subj_preferred_emp,
        year,
        month,
        group,
        false,
        tr,
    )
    .await?;

    let course_subject_options: Vec<MatrixOptionItem> = shell
        .modal_subjects
        .iter()
        .filter_map(|ms| {
            Some(MatrixOptionItem {
                id: i32::try_from(ms.id).ok()?,
                label: ms.name.clone(),
            })
        })
        .collect();

    let all_employee_options: Vec<MatrixOptionItem> = all_employees
        .iter()
        .map(|e| MatrixOptionItem {
            id: e.id,
            label: format!("{} {} ({})", e.first_name, e.last_name, e.role_function),
        })
        .collect();

    let day_modal_start_time = shell.header.daily_start_time.clone();
    let day_modal_end_time = shell.header.default_end_time.clone();
    let default_classroom_id = shell.header.classroom_id;

    let (prev_year, prev_month) = shift_month(year, month, -1);
    let (next_year, next_month) = shift_month(year, month, 1);
    let year_options: Vec<MatrixYearOption> = ((year - 2)..=(year + 4))
        .map(|y| MatrixYearOption {
            value: y,
            selected: y == year,
        })
        .collect();

    let tpl = CourseMatrixTemplate {
        active_nav: "courses",
        active_course_view: "matrix",
        current_user,
        tr,
        course_id,
        header: shell.header,
        daily_hours_compact: summary.daily_hours_compact,
        group,
        hide_empty,
        hide_empty_param,
        show_subject_param,
        show_teacher_param,
        active_show_sub,
        grid,
        prev_year,
        prev_month,
        next_year,
        next_month,
        year_options,
        extra_employees,
        course_subject_options,
        modal_subjects: shell.modal_subjects,
        bulk_employees: shell.bulk_employees,
        linked_subjects: shell.linked_subjects,
        available_subjects: shell.available_subjects,
        all_subjects: shell.all_subjects,
        classrooms: shell.classrooms,
        parent_course_options: shell.parent_course_options,
        enrolled_students: shell.enrolled_students,
        available_students: shell.available_students,
        linked_host_companies: shell.linked_host_companies,
        available_host_companies: shell.available_host_companies,
        all_employee_options,
        default_classroom_id,
        after_lesson_save: shell.after_lesson_save,
        day_modal_start_time,
        day_modal_end_time,
    };

    match tpl.render() {
        Ok(html) => Ok(Html(html).into_response()),
        Err(err) => Err(AppError::Internal(format!(
            "Failed to render course matrix page: {err}"
        ))),
    }
}

// --- Route 2: Matrix Print View (A4 Landscape) ---

#[derive(Debug, Deserialize, Default)]
struct MatrixPrintQuery {
    from: Option<String>,
    to: Option<String>,
    from_year: Option<i32>,
    from_month: Option<u32>,
    to_year: Option<i32>,
    to_month: Option<String>,
    group: Option<String>,
    page_break: Option<String>,
    hide_empty: Option<String>,
    show_subject: Option<String>,
    show_teacher: Option<String>,
    orientation: Option<String>,
}

#[derive(Template)]
#[template(path = "course_matrix_print.html")]
struct CourseMatrixPrintTemplate {
    tr: I18n,
    school_name: String,
    school_accreditation: String,
    school_address: String,
    course_id: i32,
    course_name: String,
    start_date_it: String,
    projected_end_it: String,
    classroom_name: String,
    total_hours_display: String,
    scheduled_hours_display: String,
    group: &'static str,
    page_break: bool,
    hide_empty: bool,
    show_subject_param: &'static str,
    show_teacher_param: &'static str,
    active_show_sub: bool,
    use_last_course_month: bool,
    orientation: &'static str,
    from_year_options: Vec<MatrixYearOption>,
    to_year_options: Vec<MatrixYearOption>,
    from_month: u32,
    to_month: u32,
    all_courses: Vec<CourseOptionRow>,
    months: Vec<MatrixMonthGrid>,
    generated_at_it: String,
    back_matrix_url: String,
    csv_download_url: String,
    date_range_label: String,
    active_filters_label: String,
    range_total_hours_display: String,
    smtp_configured: bool,
    email_students: Vec<EmailRecipientOption>,
    students_with_email_count: usize,
    email_staff: Vec<EmailRecipientOption>,
    staff_with_email_count: usize,
    default_email_subject: String,
    default_email_body: String,
}

struct MatrixPrintDataset {
    summary: CourseSummaryInfo,
    group: &'static str,
    hide_empty: bool,
    hide_empty_param: &'static str,
    show_subject_param: &'static str,
    show_teacher_param: &'static str,
    active_show_sub: bool,
    use_last_course_month: bool,
    orientation: &'static str,
    page_break: bool,
    from_y: i32,
    from_m: u32,
    to_y: i32,
    to_m: u32,
    months: Vec<MatrixMonthGrid>,
    date_range_label: String,
    active_filters_label: String,
    range_total_hours_display: String,
    csv_filename: String,
    csv_download_url: String,
}

async fn load_matrix_print_dataset(
    pool: &PgPool,
    course_id: i32,
    query: &MatrixPrintQuery,
    tr: I18n,
) -> Result<MatrixPrintDataset, AppError> {
    let summary = fetch_course_summary(pool, course_id).await?;
    let group = normalize_group(query.group.as_deref());
    let hide_empty = parse_hide_empty(query.hide_empty.as_deref());
    let hide_empty_param = if hide_empty { "1" } else { "0" };
    let show_subject = parse_flag_default_true(query.show_subject.as_deref());
    let show_subject_param = if show_subject { "1" } else { "0" };
    let show_teacher = parse_flag_default_true(query.show_teacher.as_deref());
    let show_teacher_param = if show_teacher { "1" } else { "0" };
    let active_show_sub = if group == "subject" {
        show_teacher
    } else {
        show_subject
    };
    let orientation = normalize_print_orientation(query.orientation.as_deref());
    let page_break = match query
        .page_break
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("false") | Some("0") | Some("no") => false,
        _ => true,
    };

    let default_ym = (
        summary.course.start_date.year(),
        summary.course.start_date.month(),
    );

    let (from_y, from_m) = match (query.from_year, query.from_month) {
        (Some(y), Some(m)) if (1970..=2200).contains(&y) && (1..=12).contains(&m) => (y, m),
        _ => parse_ym(query.from.as_deref()).unwrap_or(default_ym),
    };

    let use_last_course_month = query
        .to
        .as_deref()
        .map(str::trim)
        .map(|s| s.eq_ignore_ascii_case("last_course_month"))
        .unwrap_or(false)
        || query
            .to_month
            .as_deref()
            .map(str::trim)
            .map(|s| s.eq_ignore_ascii_case("last_course_month"))
            .unwrap_or(false);

    let (mut to_y, mut to_m) = if use_last_course_month {
        let max_sched_date: Option<NaiveDate> = sqlx::query_scalar(
            "SELECT MAX(lesson_date) FROM schedule_entries WHERE course_id = $1",
        )
        .bind(course_id)
        .fetch_one(pool)
        .await?;
        let end_date = max_sched_date.unwrap_or(summary.projected_end_date);
        (end_date.year(), end_date.month())
    } else {
        let parsed_to_m = query
            .to_month
            .as_deref()
            .and_then(|s| s.trim().parse::<u32>().ok());
        match (query.to_year, parsed_to_m) {
            (Some(y), Some(m)) if (1970..=2200).contains(&y) && (1..=12).contains(&m) => (y, m),
            _ => parse_ym(query.to.as_deref()).unwrap_or((from_y, from_m)),
        }
    };

    if (to_y, to_m) < (from_y, from_m) {
        to_y = from_y;
        to_m = from_m;
    }

    let (
        holidays,
        all_employees,
        course_subjects,
        emp_subj_pairs,
        course_scheduled_emp_ids,
        course_scheduled_emp_subj_pairs,
        emp_preferred_subject,
        subj_preferred_emp,
    ) = load_course_matrix_context(pool, course_id).await?;

    let mut months: Vec<MatrixMonthGrid> = Vec::new();
    let mut range_total = Decimal::ZERO;
    let mut cur_y = from_y;
    let mut cur_m = from_m;
    while (cur_y, cur_m) <= (to_y, to_m) && months.len() < MAX_PRINT_MONTHS {
        let (grid, _) = build_matrix_month_grid(
            pool,
            &summary.course,
            &holidays,
            &all_employees,
            &course_subjects,
            &emp_subj_pairs,
            &course_scheduled_emp_ids,
            &course_scheduled_emp_subj_pairs,
            &emp_preferred_subject,
            &subj_preferred_emp,
            cur_y,
            cur_m,
            group,
            hide_empty,
            tr,
        )
        .await?;
        if let Ok(parsed) = grid.grand_total_display.parse::<Decimal>() {
            range_total += parsed;
        }
        months.push(grid);
        let (ny, nm) = shift_month(cur_y, cur_m, 1);
        cur_y = ny;
        cur_m = nm;
    }

    let date_range_label = if (from_y, from_m) == (to_y, to_m) {
        format!("{} {}", tr.month_name(from_m), from_y)
    } else {
        format!(
            "{} {} → {} {}",
            tr.month_name(from_m),
            from_y,
            tr.month_name(to_m),
            to_y
        )
    };

    let mut filter_parts: Vec<String> = Vec::new();
    let axis_val = if group == "subject" {
        tr.t("matrix.group_subjects_plural")
    } else {
        tr.t("matrix.group_teachers_plural")
    };
    filter_parts.push(format!("{}: {}", tr.t("matrix.print_axis"), axis_val));
    if hide_empty {
        filter_parts.push(
            if group == "subject" {
                tr.t("matrix.hide_empty_subjects")
            } else {
                tr.t("matrix.hide_empty_teachers")
            }
            .to_string(),
        );
    }
    if active_show_sub {
        filter_parts.push(
            if group == "subject" {
                tr.t("matrix.show_sub_teacher")
            } else {
                tr.t("matrix.show_sub_subject")
            }
            .to_string(),
        );
    }
    let active_filters_label = filter_parts.join(" · ");

    let course_slug = slugify_filename_part(&summary.course.name);
    let csv_filename = format!(
        "matrix-{course_slug}-{from_y:04}-{from_m:02}-to-{to_y:04}-{to_m:02}.csv"
    );
    let to_param = if use_last_course_month {
        "last_course_month".to_string()
    } else {
        format!("{to_y:04}-{to_m:02}")
    };
    let csv_download_url = format!(
        "/courses/{course_id}/matrix/print/csv?from={from_y:04}-{from_m:02}&to={to_param}&group={group}&hide_empty={hide_empty_param}&show_subject={show_subject_param}&show_teacher={show_teacher_param}"
    );

    Ok(MatrixPrintDataset {
        summary,
        group,
        hide_empty,
        hide_empty_param,
        show_subject_param,
        show_teacher_param,
        active_show_sub,
        use_last_course_month,
        orientation,
        page_break,
        from_y,
        from_m,
        to_y,
        to_m,
        months,
        date_range_label,
        active_filters_label,
        range_total_hours_display: format_hours_or_zero(range_total),
        csv_filename,
        csv_download_url,
    })
}

fn csv_escape_field(val: &str) -> String {
    if val.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val.to_string()
    }
}

fn build_matrix_csv(
    course_name: &str,
    group: &str,
    active_show_sub: bool,
    months: &[MatrixMonthGrid],
    tr: I18n,
) -> String {
    let mut out = String::from("\u{FEFF}");
    let primary_col = if group == "subject" {
        tr.t("matrix.col_subject")
    } else {
        tr.t("matrix.col_teacher")
    };
    let secondary_col = if group == "subject" {
        tr.t("matrix.col_teacher")
    } else {
        tr.t("matrix.col_subject")
    };

    for (idx, grid) in months.iter().enumerate() {
        if idx > 0 {
            out.push_str("\r\n");
        }
        // Month header line
        out.push_str(&csv_escape_field(course_name));
        out.push(',');
        out.push_str(&csv_escape_field(&grid.month_title));
        out.push_str("\r\n");

        // Column headers
        let mut hdr: Vec<String> = Vec::with_capacity(grid.days.len() + 3);
        hdr.push(csv_escape_field(primary_col));
        if active_show_sub {
            hdr.push(csv_escape_field(secondary_col));
        }
        for col in &grid.days {
            hdr.push(csv_escape_field(&format!("{} {}", col.day, col.weekday_short)));
        }
        hdr.push(csv_escape_field(tr.t("matrix.tot_hours")));
        out.push_str(&hdr.join(","));
        out.push_str("\r\n");

        // Data rows
        for row in &grid.rows {
            let mut cols: Vec<String> = Vec::with_capacity(grid.days.len() + 3);
            cols.push(csv_escape_field(&row.label));
            if active_show_sub {
                cols.push(csv_escape_field(&row.secondary_summary));
            }
            for cell in &row.cells {
                cols.push(csv_escape_field(&cell.hours_display));
            }
            cols.push(csv_escape_field(&row.row_total_display));
            out.push_str(&cols.join(","));
            out.push_str("\r\n");
        }

        // Totals row
        let mut tot: Vec<String> = Vec::with_capacity(grid.days.len() + 3);
        tot.push(csv_escape_field(tr.t("matrix.tot_hours")));
        if active_show_sub {
            tot.push(String::new());
        }
        for dt in &grid.day_totals {
            tot.push(csv_escape_field(dt));
        }
        tot.push(csv_escape_field(&grid.grand_total_display));
        out.push_str(&tot.join(","));
        out.push_str("\r\n");
    }

    out
}

fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn build_matrix_email_html(
    ds: &MatrixPrintDataset,
    school_name: &str,
    message_text: &str,
    tr: I18n,
) -> String {
    let primary_col = if ds.group == "subject" {
        tr.t("matrix.col_subject")
    } else {
        tr.t("matrix.col_teacher")
    };
    let mut html = String::with_capacity(8192);
    html.push_str("<!DOCTYPE html><html><body style=\"margin:0;padding:16px;font-family:system-ui,-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;color:#0f172a;background:#f8fafc;font-size:13px;line-height:1.4;\">");
    html.push_str("<div style=\"max-width:1100px;margin:0 auto;background:#ffffff;border:1px solid #cbd5e1;border-radius:8px;padding:18px;\">");
    html.push_str(&format!(
        "<div style=\"font-size:12px;color:#475569;font-weight:600;\">{}</div><h2 style=\"margin:2px 0 6px;font-size:18px;color:#0f172a;\">{}</h2>",
        html_escape(school_name),
        html_escape(&ds.summary.course.name)
    ));
    html.push_str(&format!(
        "<div style=\"font-size:12px;color:#334155;margin-bottom:12px;\"><strong>{}:</strong> {} &middot; <strong>{}:</strong> {}</div>",
        html_escape(tr.t("print.date_range_label")),
        html_escape(&ds.date_range_label),
        html_escape(tr.t("print.filters_label")),
        html_escape(&ds.active_filters_label)
    ));
    if !message_text.trim().is_empty() {
        html.push_str(&format!(
            "<div style=\"margin:0 0 14px;padding:10px 12px;background:#f1f5f9;border-radius:6px;white-space:pre-line;\">{}</div>",
            html_escape(message_text.trim())
        ));
    }

    for grid in &ds.months {
        html.push_str(&format!(
            "<h3 style=\"margin:14px 0 6px;font-size:14px;color:#1d4ed8;text-transform:uppercase;\">{}</h3>",
            html_escape(&grid.month_title)
        ));
        html.push_str("<div style=\"overflow-x:auto;\"><table style=\"width:100%;border-collapse:collapse;font-size:11px;font-variant-numeric:tabular-nums;\"><thead><tr>");
        html.push_str(&format!(
            "<th style=\"border:1px solid #94a3b8;padding:4px 6px;background:#f1f5f9;text-align:left;min-width:140px;\">{}</th>",
            html_escape(primary_col)
        ));
        for col in &grid.days {
            let bg = if col.is_blocked { "#fecaca" } else { "#f1f5f9" };
            let fg = if col.is_blocked { "#991b1b" } else { "#0f172a" };
            html.push_str(&format!(
                "<th style=\"border:1px solid #94a3b8;padding:3px 2px;background:{bg};color:{fg};text-align:center;min-width:24px;\"><div>{}</div><div style=\"font-size:9px;font-weight:600;\">{}</div></th>",
                col.day,
                html_escape(col.weekday_short)
            ));
        }
        html.push_str(&format!(
            "<th style=\"border:1px solid #94a3b8;padding:4px 6px;background:#e2e8f0;text-align:center;min-width:44px;\">{}</th></tr></thead><tbody>",
            html_escape(tr.t("matrix.tot_hours"))
        ));

        if grid.rows.is_empty() {
            html.push_str(&format!(
                "<tr><td colspan=\"{}\" style=\"border:1px solid #94a3b8;padding:8px;text-align:center;color:#64748b;\">{}</td></tr>",
                grid.days.len() + 2,
                html_escape(tr.t("matrix.empty_rows"))
            ));
        } else {
            for row in &grid.rows {
                html.push_str("<tr><th style=\"border:1px solid #94a3b8;padding:4px 6px;text-align:left;font-weight:700;background:#ffffff;\">");
                html.push_str(&format!("<div>{}</div>", html_escape(&row.label)));
                if ds.active_show_sub && !row.secondary_summary.is_empty() {
                    html.push_str(&format!(
                        "<div style=\"font-size:10px;font-weight:500;color:#475569;margin-top:1px;\">{}</div>",
                        html_escape(&row.secondary_summary)
                    ));
                }
                html.push_str("</th>");
                for cell in &row.cells {
                    let style = if cell.is_blocked {
                        "border:1px solid #94a3b8;padding:3px 2px;text-align:center;background:#fee2e2;color:#991b1b;"
                    } else if cell.has_value {
                        "border:1px solid #94a3b8;padding:3px 2px;text-align:center;background:#eff6ff;color:#1e3a8a;font-weight:700;"
                    } else {
                        "border:1px solid #94a3b8;padding:3px 2px;text-align:center;"
                    };
                    html.push_str(&format!("<td style=\"{style}\">{}</td>", html_escape(&cell.hours_display)));
                }
                html.push_str(&format!(
                    "<td style=\"border:1px solid #94a3b8;padding:4px 6px;text-align:center;font-weight:800;background:#f8fafc;\">{}</td></tr>",
                    html_escape(&row.row_total_display)
                ));
            }
        }

        html.push_str(&format!(
            "</tbody><tfoot><tr><th style=\"border:1px solid #94a3b8;border-top:2px solid #334155;padding:4px 6px;text-align:left;background:#e2e8f0;font-weight:800;\">{}</th>",
            html_escape(tr.t("matrix.tot_hours"))
        ));
        for (i, col) in grid.days.iter().enumerate() {
            let bg = if col.is_blocked { "#fecaca" } else { "#e2e8f0" };
            let val = grid.day_totals.get(i).map(String::as_str).unwrap_or("");
            html.push_str(&format!(
                "<td style=\"border:1px solid #94a3b8;border-top:2px solid #334155;padding:3px 2px;text-align:center;background:{bg};font-weight:800;\">{}</td>",
                html_escape(val)
            ));
        }
        html.push_str(&format!(
            "<td style=\"border:1px solid #94a3b8;border-top:2px solid #334155;padding:4px 6px;text-align:center;background:#bfdbfe;color:#1e3a8a;font-weight:800;\">{}</td></tr></tfoot></table></div>",
            html_escape(&grid.grand_total_display)
        ));
    }

    html.push_str(&format!(
        "<div style=\"margin-top:12px;font-size:11px;color:#64748b;\">{}</div>",
        html_escape(tr.t("matrix.print_legend_red"))
    ));
    html.push_str("</div></body></html>");
    html
}

async fn course_matrix_print_page(
    State(state): State<AppState>,
    Extension(_current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
    Query(query): Query<MatrixPrintQuery>,
) -> Result<Response, AppError> {
    let ds = load_matrix_print_dataset(&state.pool, course_id, &query, tr).await?;

    let all_courses = sqlx::query_as::<_, CourseOptionRow>(
        "SELECT id, name
         FROM courses
         ORDER BY COALESCE(parent_course_id, id), parent_course_id IS NOT NULL, name ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let school = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language, after_lesson_save
         FROM school_settings
         ORDER BY id ASC
         LIMIT 1",
    )
    .fetch_optional(&state.pool)
    .await?;

    let school_name = school
        .as_ref()
        .map(|s| s.name.clone())
        .unwrap_or_else(|| "Course Scheduler".to_string());
    let school_accreditation = school
        .as_ref()
        .and_then(|s| s.accreditation_code.clone())
        .unwrap_or_default();
    let school_address = school
        .as_ref()
        .map(|s| {
            let mut parts = Vec::new();
            if let Some(ref a) = s.address {
                if !a.trim().is_empty() {
                    parts.push(a.trim().to_string());
                }
            }
            if let Some(ref c) = s.city {
                if !c.trim().is_empty() {
                    parts.push(c.trim().to_string());
                }
            }
            parts.join(", ")
        })
        .unwrap_or_default();

    let min_y = ds.from_y.min(ds.to_y) - 2;
    let max_y = ds.from_y.max(ds.to_y) + 4;
    let from_year_options: Vec<MatrixYearOption> = (min_y..=max_y)
        .map(|y| MatrixYearOption {
            value: y,
            selected: y == ds.from_y,
        })
        .collect();
    let to_year_options: Vec<MatrixYearOption> = (min_y..=max_y)
        .map(|y| MatrixYearOption {
            value: y,
            selected: y == ds.to_y,
        })
        .collect();
    let generated_at_it = Local::now().format("%d-%m-%Y %H:%M").to_string();
    let back_matrix_url = format!(
        "/courses/{course_id}/matrix?year={}&month={}&group={}&hide_empty={}&show_subject={}&show_teacher={}",
        ds.from_y,
        ds.from_m,
        ds.group,
        ds.hide_empty_param,
        ds.show_subject_param,
        ds.show_teacher_param
    );

    let (email_students, students_with_email_count, email_staff, staff_with_email_count) =
        load_course_email_recipients(&state.pool, course_id, 0).await;

    let default_email_subject = format!(
        "{} — {}",
        tr.t("matrix.print_title"),
        ds.summary.course.name
    );
    let default_email_body = format!(
        "{}\n\n{}: {}\n{}: {}",
        tr.t("matrix.email_default_body"),
        tr.t("master.course"),
        ds.summary.course.name,
        tr.t("print.date_range_label"),
        ds.date_range_label
    );

    let tpl = CourseMatrixPrintTemplate {
        tr,
        school_name,
        school_accreditation,
        school_address,
        course_id,
        course_name: ds.summary.course.name,
        start_date_it: ds.summary.start_date_it,
        projected_end_it: ds.summary.projected_end_it,
        classroom_name: ds.summary.classroom_name,
        total_hours_display: format_hours_or_zero(ds.summary.course.total_hours),
        scheduled_hours_display: format_hours_or_zero(ds.summary.scheduled_hours),
        group: ds.group,
        page_break: ds.page_break,
        hide_empty: ds.hide_empty,
        show_subject_param: ds.show_subject_param,
        show_teacher_param: ds.show_teacher_param,
        active_show_sub: ds.active_show_sub,
        use_last_course_month: ds.use_last_course_month,
        orientation: ds.orientation,
        from_year_options,
        to_year_options,
        from_month: ds.from_m,
        to_month: ds.to_m,
        all_courses,
        months: ds.months,
        generated_at_it,
        back_matrix_url,
        csv_download_url: ds.csv_download_url,
        date_range_label: ds.date_range_label,
        active_filters_label: ds.active_filters_label,
        range_total_hours_display: ds.range_total_hours_display,
        smtp_configured: state.smtp.is_some(),
        email_students,
        students_with_email_count,
        email_staff,
        staff_with_email_count,
        default_email_subject,
        default_email_body,
    };

    match tpl.render() {
        Ok(html) => Ok(Html(html).into_response()),
        Err(err) => Err(AppError::Internal(format!(
            "Failed to render course matrix print page: {err}"
        ))),
    }
}

async fn course_matrix_print_csv(
    State(state): State<AppState>,
    Extension(_current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
    Query(query): Query<MatrixPrintQuery>,
) -> Result<Response, AppError> {
    let ds = load_matrix_print_dataset(&state.pool, course_id, &query, tr).await?;
    let csv = build_matrix_csv(
        &ds.summary.course.name,
        ds.group,
        ds.active_show_sub,
        &ds.months,
        tr,
    );
    let content_disp = format!("attachment; filename=\"{}\"", ds.csv_filename);
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, content_disp),
        ],
        csv,
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
struct MatrixPrintEmailRequest {
    #[serde(default)]
    student_ids: Vec<String>,
    #[serde(default)]
    staff_ids: Vec<i32>,
    #[serde(default)]
    extra_emails: Option<String>,
    subject: Option<String>,
    #[serde(alias = "message")]
    body: Option<String>,
    #[serde(default)]
    attach_ical: Option<bool>,
    from: Option<String>,
    to: Option<String>,
    from_year: Option<i32>,
    from_month: Option<u32>,
    to_year: Option<i32>,
    to_month: Option<String>,
    group: Option<String>,
    hide_empty: Option<String>,
    show_subject: Option<String>,
    show_teacher: Option<String>,
    orientation: Option<String>,
    page_break: Option<String>,
}

struct MatrixEmailTarget {
    email: String,
    recipient_type: &'static str,
    staff_id: Option<i64>,
}

async fn course_matrix_print_email(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Path(course_id): Path<i32>,
    Json(req): Json<MatrixPrintEmailRequest>,
) -> Response {
    let Some(smtp_cfg) = &state.smtp else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": tr.t("print.email_smtp_not_configured")
            })),
        )
            .into_response();
    };

    let extra_emails = match parse_extra_emails(req.extra_emails.as_deref()) {
        Ok(list) => list,
        Err(bad) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("{}: {}", tr.t("print.email_invalid_extra"), bad)
                })),
            )
                .into_response();
        }
    };

    let mut targets: Vec<MatrixEmailTarget> = Vec::new();
    let mut seen_emails: HashSet<String> = HashSet::new();

    if !req.student_ids.is_empty() {
        let selected_keys: HashSet<String> = req
            .student_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let roster = match course_students::fetch_unified_course_students(&state.pool, course_id)
            .await
        {
            Ok(r) => r,
            Err(err) => return err.into_response(),
        };

        for row in roster {
            let full_key = format!("{}:{}", row.source, row.id);
            let bare_key = row.id.to_string();
            if !selected_keys.contains(&full_key) && !selected_keys.contains(&bare_key) {
                continue;
            }
            if let Some(em) = course_students::normalize_valid_email(&row.email) {
                if seen_emails.insert(em.to_ascii_lowercase()) {
                    targets.push(MatrixEmailTarget {
                        email: em,
                        recipient_type: "student",
                        staff_id: None,
                    });
                }
            }
        }
    }

    if !req.staff_ids.is_empty() {
        let staff_rows: Vec<(i32, Option<String>)> = match sqlx::query_as(
            "SELECT id, NULLIF(BTRIM(email), '') AS email
             FROM employees
             WHERE id = ANY($1)
             ORDER BY LOWER(last_name) ASC, LOWER(first_name) ASC, id ASC",
        )
        .bind(&req.staff_ids)
        .fetch_all(&state.pool)
        .await
        {
            Ok(r) => r,
            Err(err) => return AppError::from(err).into_response(),
        };

        for (emp_id, email_opt) in staff_rows {
            if let Some(em) = course_students::normalize_valid_email(&email_opt) {
                if seen_emails.insert(em.to_ascii_lowercase()) {
                    targets.push(MatrixEmailTarget {
                        email: em,
                        recipient_type: "staff",
                        staff_id: Some(i64::from(emp_id)),
                    });
                }
            }
        }
    }

    for em in extra_emails {
        if seen_emails.insert(em.to_ascii_lowercase()) {
            targets.push(MatrixEmailTarget {
                email: em,
                recipient_type: "test",
                staff_id: None,
            });
        }
    }

    if targets.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": tr.t("print.email_no_recipients")
            })),
        )
            .into_response();
    }

    let query = MatrixPrintQuery {
        from: req.from,
        to: req.to,
        from_year: req.from_year,
        from_month: req.from_month,
        to_year: req.to_year,
        to_month: req.to_month,
        group: req.group,
        page_break: req.page_break,
        hide_empty: req.hide_empty,
        show_subject: req.show_subject,
        show_teacher: req.show_teacher,
        orientation: req.orientation,
    };

    let ds = match load_matrix_print_dataset(&state.pool, course_id, &query, tr).await {
        Ok(d) => d,
        Err(err) => return err.into_response(),
    };

    let school_name: String = sqlx::query_scalar(
        "SELECT COALESCE((SELECT name FROM school_settings ORDER BY id ASC LIMIT 1), 'Course Scheduler')",
    )
    .fetch_one(&state.pool)
    .await
    .unwrap_or_else(|_| "Course Scheduler".to_string());

    let email_subject = req
        .subject
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} — {}", tr.t("matrix.print_title"), ds.summary.course.name));
    let email_body_text = req
        .body
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| tr.t("matrix.email_default_body").to_string());

    let csv_bytes = build_matrix_csv(
        &ds.summary.course.name,
        ds.group,
        ds.active_show_sub,
        &ds.months,
        tr,
    )
    .into_bytes();
    let html_body = build_matrix_email_html(&ds, &school_name, &email_body_text, tr);

    let attach_ical = req.attach_ical.unwrap_or(true);
    let uid_host = crate::ical::resolve_uid_host(&headers);
    let course_ics_shared: Option<(String, Vec<u8>)> = if attach_ical {
        crate::ical::generate_filtered_ics(
            &state.pool,
            &ds.summary.course.name,
            &ds.summary.course.name,
            Some(course_id),
            None,
            None,
            None,
            None,
            None,
            None,
            &uid_host,
            tr,
        )
        .await
        .ok()
        .map(|(n, b)| (n, b.into_bytes()))
    } else {
        None
    };

    let mut sent: usize = 0;
    let mut failed: usize = 0;
    let mut student_count: usize = 0;
    let mut staff_count: usize = 0;
    let mut test_count: usize = 0;

    for target in &targets {
        match target.recipient_type {
            "student" => student_count += 1,
            "staff" => staff_count += 1,
            _ => test_count += 1,
        }

        let mut attachments = vec![email::EmailAttachment {
            filename: ds.csv_filename.clone(),
            content_type: "text/csv; charset=utf-8".to_string(),
            body: csv_bytes.clone(),
        }];

        if attach_ical {
            if let Some(emp_id_i64) = target.staff_id {
                let emp_id = emp_id_i64 as i32;
                if let Ok((ics_name, ics_body)) = crate::ical::generate_filtered_ics(
                    &state.pool,
                    &ds.summary.course.name,
                    &format!("{}_staff_{emp_id}", ds.summary.course.name),
                    Some(course_id),
                    Some(emp_id),
                    None,
                    None,
                    None,
                    None,
                    None,
                    &uid_host,
                    tr,
                )
                .await
                {
                    attachments.push(email::EmailAttachment {
                        filename: ics_name,
                        content_type: "text/calendar; charset=utf-8".to_string(),
                        body: ics_body.into_bytes(),
                    });
                }
            } else if let Some((ref ics_name, ref ics_bytes)) = course_ics_shared {
                attachments.push(email::EmailAttachment {
                    filename: ics_name.clone(),
                    content_type: "text/calendar; charset=utf-8".to_string(),
                    body: ics_bytes.clone(),
                });
            }
        }

        let send_res = email::send_html_email_with_attachments(
            smtp_cfg,
            &target.email,
            &email_subject,
            &email_body_text,
            &html_body,
            attachments,
        )
        .await;

        match send_res {
            Ok(()) => {
                sent += 1;
                email::record_email_log(
                    &state.pool,
                    &target.email,
                    target.recipient_type,
                    Some(i64::from(course_id)),
                    target.staff_id,
                    &email_subject,
                    "sent",
                    None,
                )
                .await;
            }
            Err(err) => {
                failed += 1;
                tracing::warn!(
                    "Course matrix email failed for '{}' ({}, course {}): {}",
                    target.email,
                    target.recipient_type,
                    course_id,
                    err
                );
                email::record_email_log(
                    &state.pool,
                    &target.email,
                    target.recipient_type,
                    Some(i64::from(course_id)),
                    target.staff_id,
                    &email_subject,
                    "failed",
                    Some(&err),
                )
                .await;
            }
        }
    }

    let course_id_str = course_id.to_string();
    let _ = audit::log_event(
        &state.pool,
        Some(&current_user),
        "EMAIL_COURSE_MATRIX",
        "course",
        Some(course_id_str.as_str()),
        &format!(
            "Emailed Matrix '{}' for course #{} (sent: {}, failed: {}, students: {}, staff: {}, extra: {})",
            ds.csv_filename, course_id, sent, failed, student_count, staff_count, test_count
        ),
        None,
        Some(json!({
            "filename": ds.csv_filename,
            "sent": sent,
            "failed": failed,
            "students": student_count,
            "staff": staff_count,
            "extra": test_count,
            "date_range": ds.date_range_label,
            "group": ds.group,
        })),
        false,
    )
    .await;

    let msg = format!(
        "{}: {} · {}: {}",
        tr.t("print.email_students_sent_label"),
        sent,
        tr.t("print.email_students_failed_label"),
        failed
    );

    if sent == 0 && failed > 0 {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "ok": false,
                "sent": sent,
                "failed": failed,
                "error": msg
            })),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "sent": sent,
            "failed": failed,
            "message": msg
        })),
    )
        .into_response()
}

// --- Route 3: Upsert / Delete Single Matrix Cell ---

#[derive(Debug, Deserialize)]
pub struct MatrixCellUpsertRequest {
    pub group: String,
    pub row_id: i32,
    pub lesson_date: NaiveDate,
    pub hours: Decimal,
    pub subject_id: Option<i32>,
    pub employee_id: Option<i32>,
    pub classroom_id: Option<i32>,
}

#[derive(Debug, Serialize)]
pub struct MatrixCellUpsertResponse {
    pub ok: bool,
    pub cell_hours: String,
    pub has_value: bool,
    pub tooltip: String,
    pub entry_count: usize,
    pub entry_id: i32,
    pub entry_subject_id: i32,
    pub entry_employee_id: i32,
    pub entry_summary: String,
    pub entry_subject_name: String,
    pub entry_employee_name: String,
    pub row_total: String,
    pub day_total: String,
    pub grand_total: String,
    pub course_scheduled_hours: String,
    pub course_remaining_hours: String,
    pub remaining_is_negative: bool,
    pub row_subtitle: Option<String>,
}

async fn upsert_matrix_cell(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
    Json(req): Json<MatrixCellUpsertRequest>,
) -> Result<Json<MatrixCellUpsertResponse>, AppError> {
    let group = normalize_group(Some(&req.group));

    if req.hours < Decimal::ZERO || req.hours > Decimal::from(24) {
        return Err(AppError::BadRequest(
            tr.t("matrix.err_invalid_hours").to_string(),
        ));
    }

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

    // Lock all course schedule entries on lesson_date in deterministic order
    let _locked: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM schedule_entries WHERE course_id = $1 AND lesson_date = $2 ORDER BY id ASC FOR UPDATE",
    )
    .bind(course_id)
    .bind(req.lesson_date)
    .fetch_all(&mut *tx)
    .await?;

    let filter_subject_id = if group == "teacher" {
        req.subject_id.filter(|v| *v > 0)
    } else {
        None
    };

    let existing_for_row: Vec<ExistingCellEntryRow> = if group == "subject" {
        sqlx::query_as::<_, ExistingCellEntryRow>(
            "SELECT id, employee_id, subject_id, classroom_id, start_time, end_time, hours_count
             FROM schedule_entries
             WHERE course_id = $1 AND lesson_date = $2 AND subject_id = $3
             ORDER BY start_time ASC, id ASC",
        )
        .bind(course_id)
        .bind(req.lesson_date)
        .bind(req.row_id)
        .fetch_all(&mut *tx)
        .await?
    } else if let Some(fsid) = filter_subject_id {
        sqlx::query_as::<_, ExistingCellEntryRow>(
            "SELECT id, employee_id, subject_id, classroom_id, start_time, end_time, hours_count
             FROM schedule_entries
             WHERE course_id = $1 AND lesson_date = $2 AND employee_id = $3 AND subject_id = $4
             ORDER BY start_time ASC, id ASC",
        )
        .bind(course_id)
        .bind(req.lesson_date)
        .bind(req.row_id)
        .bind(fsid)
        .fetch_all(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, ExistingCellEntryRow>(
            "SELECT id, employee_id, subject_id, classroom_id, start_time, end_time, hours_count
             FROM schedule_entries
             WHERE course_id = $1 AND lesson_date = $2 AND employee_id = $3
             ORDER BY start_time ASC, id ASC",
        )
        .bind(course_id)
        .bind(req.lesson_date)
        .bind(req.row_id)
        .fetch_all(&mut *tx)
        .await?
    };

    let existing_ids: Vec<i32> = existing_for_row.iter().map(|e| e.id).collect();
    let before_day_snaps = sqlx::query_as::<_, history::LessonSnapshot>(
        "SELECT id, course_id, employee_id, subject_id, classroom_id,
                lesson_date, start_time, end_time, hours_count, notes
         FROM schedule_entries
         WHERE course_id = $1 AND lesson_date = $2
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(req.lesson_date)
    .fetch_all(&mut *tx)
    .await?;
    let date_it = format_date_it(req.lesson_date);
    let tooltip: String;
    let mut resp_entry_count: usize = 0;
    let mut resp_entry_id: i32 = 0;
    let mut resp_entry_subject_id: i32 = 0;
    let mut resp_entry_employee_id: i32 = 0;
    let mut resp_entry_summary = String::new();
    let mut resp_entry_subject_name = String::new();
    let mut resp_entry_employee_name = String::new();

    if req.hours == Decimal::ZERO {
        if !existing_ids.is_empty() {
            let old_hours: Decimal = existing_for_row
                .iter()
                .fold(Decimal::ZERO, |acc, r| acc + r.hours_count);
            sqlx::query("DELETE FROM schedule_entries WHERE id = ANY($1)")
                .bind(&existing_ids)
                .execute(&mut *tx)
                .await?;

            audit::log_event(
                &mut *tx,
                Some(&user),
                "DELETE",
                "schedule_entry",
                Some(&course_id.to_string()),
                &format!(
                    "Cleared {} lesson(s) ({}h) via Matrix in '{}' on {}",
                    existing_ids.len(),
                    format_hours_or_zero(old_hours),
                    course.name,
                    date_it
                ),
                Some(json!({
                    "source": "matrix",
                    "group": group,
                    "row_id": req.row_id,
                    "lesson_date": req.lesson_date,
                    "deleted_ids": existing_ids,
                    "deleted_hours": old_hours
                })),
                None,
                false,
            )
            .await?;
        }
        tooltip = format!("{} ({})", date_it, tr.weekday_short(req.lesson_date.weekday()));
    } else {
        // Resolve classroom
        let classroom_id: i32 = if let Some(cid) = req.classroom_id {
            cid
        } else if let Some(first) = existing_for_row.first() {
            first.classroom_id
        } else if let Some(cid) = course.classroom_id {
            cid
        } else {
            sqlx::query_scalar::<_, i32>("SELECT id FROM classrooms ORDER BY id ASC LIMIT 1")
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| {
                    AppError::BadRequest(tr.t("matrix.err_no_classroom").to_string())
                })?
        };

        // Resolve (employee_id, subject_id)
        let (employee_id, subject_id): (i32, i32) = if group == "subject" {
            let sid = req.row_id;
            let eid = if let Some(e) = req.employee_id.filter(|v| *v > 0) {
                e
            } else if let Some(first) = existing_for_row.first() {
                first.employee_id
            } else {
                // Most-used employee for this subject in this course
                let top_emp: Option<i32> = sqlx::query_scalar(
                    "SELECT employee_id
                     FROM schedule_entries
                     WHERE course_id = $1 AND subject_id = $2
                     GROUP BY employee_id
                     ORDER BY COUNT(*) DESC, employee_id ASC
                     LIMIT 1",
                )
                .bind(course_id)
                .bind(sid)
                .fetch_optional(&mut *tx)
                .await?;

                if let Some(e) = top_emp {
                    e
                } else {
                    // First qualified employee in employee_subjects
                    let qual_emp: Option<i64> = sqlx::query_scalar(
                        "SELECT es.employee_id
                         FROM employee_subjects es
                         JOIN employees e ON e.id = es.employee_id
                         WHERE es.subject_id = $1
                         ORDER BY e.last_name ASC, e.first_name ASC
                         LIMIT 1",
                    )
                    .bind(i64::from(sid))
                    .fetch_optional(&mut *tx)
                    .await?;

                    match qual_emp.and_then(|v| i32::try_from(v).ok()) {
                        Some(e) => e,
                        None => {
                            return Err(AppError::BadRequest(
                                tr.t("matrix.err_no_employee_for_subject").to_string(),
                            ));
                        }
                    }
                }
            };
            (eid, sid)
        } else {
            let eid = req.row_id;
            let sid = if let Some(s) = req.subject_id.filter(|v| *v > 0) {
                s
            } else if let Some(first) = existing_for_row.first() {
                first.subject_id
            } else {
                // Most-used subject for this employee on this course
                let top_subj: Option<i32> = sqlx::query_scalar(
                    "SELECT subject_id
                     FROM schedule_entries
                     WHERE course_id = $1 AND employee_id = $2
                     GROUP BY subject_id
                     ORDER BY COUNT(*) DESC, subject_id ASC
                     LIMIT 1",
                )
                .bind(course_id)
                .bind(eid)
                .fetch_optional(&mut *tx)
                .await?;

                if let Some(s) = top_subj {
                    s
                } else {
                    // Linked subject (course_subjects ∩ employee_subjects)
                    let linked_subj: Option<i64> = sqlx::query_scalar(
                        "SELECT cs.subject_id
                         FROM course_subjects cs
                         JOIN employee_subjects es ON es.subject_id = cs.subject_id
                         WHERE cs.course_id = $1 AND es.employee_id = $2
                         ORDER BY cs.subject_id ASC
                         LIMIT 1",
                    )
                    .bind(i64::from(course_id))
                    .bind(i64::from(eid))
                    .fetch_optional(&mut *tx)
                    .await?;

                    if let Some(s) = linked_subj.and_then(|v| i32::try_from(v).ok()) {
                        s
                    } else {
                        // Fallback: first subject linked to course
                        let any_course_subj: Option<i64> = sqlx::query_scalar(
                            "SELECT subject_id FROM course_subjects WHERE course_id = $1 ORDER BY subject_id ASC LIMIT 1",
                        )
                        .bind(i64::from(course_id))
                        .fetch_optional(&mut *tx)
                        .await?;

                        match any_course_subj.and_then(|v| i32::try_from(v).ok()) {
                            Some(s) => s,
                            None => {
                                return Err(AppError::BadRequest(
                                    tr.t("matrix.err_no_subject_for_course").to_string(),
                                ));
                            }
                        }
                    }
                }
            };
            (eid, sid)
        };

        // Infer start_time:
        // - If replacing an existing entry for this exact row/date, reuse its earliest start_time.
        // - Otherwise if another lesson already exists in this course on lesson_date, stack after its latest end_time.
        // - Otherwise default to course.daily_start_time.
        let start_time: NaiveTime = if let Some(first) = existing_for_row.first() {
            first.start_time
        } else {
            let latest_other_end: Option<NaiveTime> = sqlx::query_scalar(
                "SELECT MAX(end_time)
                 FROM schedule_entries
                 WHERE course_id = $1 AND lesson_date = $2",
            )
            .bind(course_id)
            .bind(req.lesson_date)
            .fetch_one(&mut *tx)
            .await?;

            latest_other_end.unwrap_or(course.daily_start_time)
        };

        let end_time = add_hours_to_time(start_time, req.hours)?;

        // Fetch display names for clear conflict messages & tooltip
        let emp_name: String = sqlx::query_scalar(
            "SELECT first_name || ' ' || last_name FROM employees WHERE id = $1",
        )
        .bind(employee_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::BadRequest("Selected employee not found.".to_string()))?;

        let subj_name: String = sqlx::query_scalar("SELECT name FROM subjects WHERE id = $1")
            .bind(subject_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::BadRequest("Selected subject not found.".to_string()))?;

        let room_name: String = sqlx::query_scalar("SELECT name FROM classrooms WHERE id = $1")
            .bind(classroom_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::BadRequest("Selected classroom not found.".to_string()))?;

        // Explicit external conflict checks (teacher overlap & classroom overlap) for crisp 409 messages
        let emp_conflict = sqlx::query_as::<_, ConflictInfoRow>(
            "SELECT c.name AS course_name, cl.name AS classroom_name, se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.employee_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time ASC
             LIMIT 1",
        )
        .bind(employee_id)
        .bind(&existing_ids)
        .bind(req.lesson_date)
        .bind(start_time)
        .bind(end_time)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(c) = emp_conflict {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            return Err(AppError::Conflict(tr.swap_employee_conflict_err(
                &emp_name,
                &date_it,
                &c.course_name,
                &c.classroom_name,
                &win,
            )));
        }

        let room_conflict = sqlx::query_as::<_, ConflictInfoRow>(
            "SELECT c.name AS course_name, cl.name AS classroom_name, se.start_time, se.end_time
             FROM schedule_entries se
             JOIN courses c ON c.id = se.course_id
             JOIN classrooms cl ON cl.id = se.classroom_id
             WHERE se.classroom_id = $1
               AND NOT (se.id = ANY($2))
               AND se.lesson_range && tsrange($3::date + $4::time, $3::date + $5::time, '[)')
             ORDER BY se.start_time ASC
             LIMIT 1",
        )
        .bind(classroom_id)
        .bind(&existing_ids)
        .bind(req.lesson_date)
        .bind(start_time)
        .bind(end_time)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(c) = room_conflict {
            let win = format!(
                "{}–{}",
                c.start_time.format("%H:%M"),
                c.end_time.format("%H:%M")
            );
            return Err(AppError::Conflict(tr.swap_classroom_conflict_err(
                &room_name,
                &date_it,
                &c.course_name,
                &win,
            )));
        }

        let is_update = !existing_ids.is_empty();
        let old_snapshot = if is_update {
            Some(json!({
                "source": "matrix",
                "replaced_ids": existing_ids,
                "previous_entries": existing_for_row.iter().map(|e| json!({
                    "id": e.id,
                    "start_time": e.start_time.format("%H:%M").to_string(),
                    "end_time": e.end_time.format("%H:%M").to_string(),
                    "hours_count": e.hours_count
                })).collect::<Vec<_>>()
            }))
        } else {
            None
        };

        if is_update {
            sqlx::query("DELETE FROM schedule_entries WHERE id = ANY($1)")
                .bind(&existing_ids)
                .execute(&mut *tx)
                .await?;
        }

        let entry = sqlx::query_as::<_, ScheduleEntry>(
            "INSERT INTO schedule_entries (
                 course_id, employee_id, subject_id, classroom_id,
                 lesson_date, start_time, end_time, hours_count, notes
             )
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NULL)
             RETURNING id, course_id, employee_id, subject_id, classroom_id,
                       lesson_date, start_time, end_time, hours_count, notes",
        )
        .bind(course_id)
        .bind(employee_id)
        .bind(subject_id)
        .bind(classroom_id)
        .bind(req.lesson_date)
        .bind(start_time)
        .bind(end_time)
        .bind(req.hours)
        .fetch_one(&mut *tx)
        .await?;

        let audit_action = if is_update { "UPDATE" } else { "CREATE" };
        let summary = if is_update {
            format!(
                "Updated lesson via Matrix in '{}' on {} ({}–{}, {}h, {} · {})",
                course.name,
                date_it,
                start_time.format("%H:%M"),
                end_time.format("%H:%M"),
                format_hours_or_zero(req.hours),
                subj_name,
                emp_name
            )
        } else {
            format!(
                "Scheduled lesson via Matrix in '{}' on {} ({}–{}, {}h, {} · {})",
                course.name,
                date_it,
                start_time.format("%H:%M"),
                end_time.format("%H:%M"),
                format_hours_or_zero(req.hours),
                subj_name,
                emp_name
            )
        };

        audit::log_event(
            &mut *tx,
            Some(&user),
            audit_action,
            "schedule_entry",
            Some(&entry.id.to_string()),
            &summary,
            old_snapshot,
            serde_json::to_value(&entry).ok(),
            false,
        )
        .await?;

        tooltip = format!(
            "{} · {}–{} ({}h) · {} · {} · {}",
            date_it,
            start_time.format("%H:%M"),
            end_time.format("%H:%M"),
            format_hours_or_zero(req.hours),
            subj_name,
            emp_name,
            room_name
        );
        resp_entry_count = 1;
        resp_entry_id = entry.id;
        resp_entry_subject_id = entry.subject_id;
        resp_entry_employee_id = entry.employee_id;
        resp_entry_summary = format!(
            "{}–{} · {} · {}",
            start_time.format("%H:%M"),
            end_time.format("%H:%M"),
            subj_name,
            emp_name
        );
        resp_entry_subject_name = subj_name;
        resp_entry_employee_name = emp_name;
    }

    // Recompute live totals inside transaction
    let y = req.lesson_date.year();
    let m = req.lesson_date.month();
    let month_start = NaiveDate::from_ymd_opt(y, m, 1).expect("valid month start");
    let month_end = NaiveDate::from_ymd_opt(y, m, days_in_month(y, m)).expect("valid month end");

    let row_total: Decimal = if group == "subject" {
        sqlx::query_scalar(
            "SELECT COALESCE(SUM(hours_count), 0)
             FROM schedule_entries
             WHERE course_id = $1 AND subject_id = $2
               AND lesson_date >= $3 AND lesson_date <= $4",
        )
        .bind(course_id)
        .bind(req.row_id)
        .bind(month_start)
        .bind(month_end)
        .fetch_one(&mut *tx)
        .await?
    } else if let Some(fsid) = filter_subject_id {
        sqlx::query_scalar(
            "SELECT COALESCE(SUM(hours_count), 0)
             FROM schedule_entries
             WHERE course_id = $1 AND employee_id = $2 AND subject_id = $3
               AND lesson_date >= $4 AND lesson_date <= $5",
        )
        .bind(course_id)
        .bind(req.row_id)
        .bind(fsid)
        .bind(month_start)
        .bind(month_end)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT COALESCE(SUM(hours_count), 0)
             FROM schedule_entries
             WHERE course_id = $1 AND employee_id = $2
               AND lesson_date >= $3 AND lesson_date <= $4",
        )
        .bind(course_id)
        .bind(req.row_id)
        .bind(month_start)
        .bind(month_end)
        .fetch_one(&mut *tx)
        .await?
    };

    let day_total: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(hours_count), 0)
         FROM schedule_entries
         WHERE course_id = $1 AND lesson_date = $2",
    )
    .bind(course_id)
    .bind(req.lesson_date)
    .fetch_one(&mut *tx)
    .await?;

    let grand_total: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(hours_count), 0)
         FROM schedule_entries
         WHERE course_id = $1 AND lesson_date >= $2 AND lesson_date <= $3",
    )
    .bind(course_id)
    .bind(month_start)
    .bind(month_end)
    .fetch_one(&mut *tx)
    .await?;

    let course_scheduled: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(hours_count), 0)
         FROM schedule_entries
         WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_one(&mut *tx)
    .await?;

    let row_subtitle: Option<String> = if group == "subject" {
        let req_h: Option<Decimal> = sqlx::query_scalar(
            "SELECT required_hours FROM course_subjects WHERE course_id = $1 AND subject_id = $2",
        )
        .bind(i64::from(course_id))
        .bind(i64::from(req.row_id))
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(required_hours) = req_h {
            let subj_sched: Decimal = sqlx::query_scalar(
                "SELECT COALESCE(SUM(hours_count), 0)
                 FROM schedule_entries
                 WHERE course_id = $1 AND subject_id = $2",
            )
            .bind(course_id)
            .bind(req.row_id)
            .fetch_one(&mut *tx)
            .await?;
            let rem = required_hours - subj_sched;
            Some(format!(
                "{}h / {}h ({}: {}h)",
                format_hours_or_zero(subj_sched),
                format_hours_or_zero(required_hours),
                tr.t("matrix.rem_short"),
                format_hours_or_zero(rem)
            ))
        } else {
            None
        }
    } else {
        None
    };

    let after_day_snaps = sqlx::query_as::<_, history::LessonSnapshot>(
        "SELECT id, course_id, employee_id, subject_id, classroom_id,
                lesson_date, start_time, end_time, hours_count, notes
         FROM schedule_entries
         WHERE course_id = $1 AND lesson_date = $2
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(req.lesson_date)
    .fetch_all(&mut *tx)
    .await?;

    let cell_mutated = req.hours > Decimal::ZERO || !existing_ids.is_empty();
    if cell_mutated {
        let (act_type, desc_en, desc_it) = if req.hours == Decimal::ZERO {
            (
                "delete_lesson",
                format!("Clear Matrix cell ({date_it})"),
                format!("Svuota cella Matrice ({date_it})"),
            )
        } else if existing_ids.is_empty() {
            (
                "add_lesson",
                format!("Matrix +{}h ({date_it})", format_hours_compact(req.hours)),
                format!("Matrice +{}h ({date_it})", format_hours_compact(req.hours)),
            )
        } else {
            (
                "edit_lesson",
                format!("Matrix {}h ({date_it})", format_hours_compact(req.hours)),
                format!("Matrice {}h ({date_it})", format_hours_compact(req.hours)),
            )
        };
        history::record_history(
            &mut tx,
            course_id,
            Some(user.id),
            act_type,
            desc_en,
            desc_it,
            &before_day_snaps,
            &after_day_snaps,
        )
        .await?;
    }

    tx.commit().await?;

    let course_remaining = course.total_hours - course_scheduled;

    Ok(Json(MatrixCellUpsertResponse {
        ok: true,
        cell_hours: format_hours_compact(req.hours),
        has_value: req.hours > Decimal::ZERO,
        tooltip,
        entry_count: resp_entry_count,
        entry_id: resp_entry_id,
        entry_subject_id: resp_entry_subject_id,
        entry_employee_id: resp_entry_employee_id,
        entry_summary: resp_entry_summary,
        entry_subject_name: resp_entry_subject_name,
        entry_employee_name: resp_entry_employee_name,
        row_total: format_hours_or_zero(row_total),
        day_total: format_hours_compact(day_total),
        grand_total: format_hours_or_zero(grand_total),
        course_scheduled_hours: format_hours_or_zero(course_scheduled),
        course_remaining_hours: format_hours_or_zero(course_remaining),
        remaining_is_negative: course_remaining < Decimal::ZERO,
        row_subtitle,
    }))
}

#[cfg(test)]
mod matrix_print_tests {
    use super::*;
    use crate::i18n::Lang;

    #[test]
    fn matrix_print_renders_a4_and_auto_apply_without_paper_or_apply_button() {
        assert_eq!(normalize_print_orientation(None), "landscape");
        assert_eq!(normalize_print_orientation(Some("portrait")), "portrait");
        assert_eq!(normalize_print_orientation(Some("other")), "landscape");

        let tpl = CourseMatrixPrintTemplate {
            tr: I18n::new(Lang::En),
            school_name: "Test Academy".to_string(),
            school_accreditation: "ACC1".to_string(),
            school_address: "Via Roma 1".to_string(),
            course_id: 11,
            course_name: "Addetto Amministrativo".to_string(),
            start_date_it: "11-01-2027".to_string(),
            projected_end_it: "30-06-2027".to_string(),
            classroom_name: "Aula 1".to_string(),
            total_hours_display: "900.00".to_string(),
            scheduled_hours_display: "450.00".to_string(),
            group: "teacher",
            page_break: true,
            hide_empty: false,
            show_subject_param: "1",
            show_teacher_param: "1",
            active_show_sub: true,
            use_last_course_month: false,
            orientation: "landscape",
            from_year_options: vec![MatrixYearOption { value: 2027, selected: true }],
            to_year_options: vec![MatrixYearOption { value: 2027, selected: true }],
            from_month: 1,
            to_month: 1,
            all_courses: vec![CourseOptionRow {
                id: 11,
                name: "Addetto Amministrativo".to_string(),
            }],
            months: vec![],
            generated_at_it: "23-12-2026 23:55".to_string(),
            back_matrix_url: "/courses/11/matrix".to_string(),
        };

        let html = tpl.render().unwrap();
        assert!(html.contains("@page { size: A4 landscape; margin: 8mm; }"));
        assert!(!html.contains("id=\"mp-paper\""));
        assert!(!html.contains("type=\"submit\""));
        assert!(html.contains("id=\"mp-orientation\""));
        assert!(html.contains("navigateWithCurrentSettings"));
        assert!(!html.contains("data-paper="));
    }
}
