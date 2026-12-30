use std::collections::{BTreeMap, HashMap, HashSet};

use askama::Template;
use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse},
    routing::get,
    Extension, Router,
};
use chrono::{Datelike, Duration, Local, NaiveDate};
use rust_decimal::{prelude::ToPrimitive, Decimal};
use serde::Deserialize;
use sqlx::FromRow;

use crate::{
    auth::AuthUser,
    errors::AppError,
    i18n::{format_date_it, I18n},
    models::{Holiday, SessionType},
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/reports", get(reports_page))
        .route("/reports/export/courses.csv", get(export_courses_csv))
        .route("/reports/export/teachers.csv", get(export_teachers_csv))
}

// --- Query Filters ---

#[derive(Debug, Default, Deserialize)]
struct ReportsQuery {
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    course_id: Option<String>,
}

struct ParsedReportsFilter {
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    course_id: Option<i32>,
}

impl ParsedReportsFilter {
    fn from_query(q: &ReportsQuery) -> Self {
        let mut from = q
            .from
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
        let mut to = q
            .to
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
        if let (Some(f), Some(t)) = (from, to) {
            if f > t {
                from = Some(t);
                to = Some(f);
            }
        }
        let course_id = q
            .course_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|&id| id > 0);
        Self {
            from,
            to,
            course_id,
        }
    }

    fn query_string(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(f) = self.from {
            parts.push(format!("from={}", f.format("%Y-%m-%d")));
        }
        if let Some(t) = self.to {
            parts.push(format!("to={}", t.format("%Y-%m-%d")));
        }
        if let Some(cid) = self.course_id {
            parts.push(format!("course_id={cid}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("?{}", parts.join("&"))
        }
    }
}

// --- DB Row Structs ---

#[derive(Debug, FromRow)]
struct FilterCourseRow {
    id: i32,
    name: String,
}

#[derive(Debug, FromRow)]
struct ClassroomUtilRow {
    name: String,
    capacity: Option<i32>,
    lesson_count: i64,
    booked_hours: Decimal,
}

#[derive(Debug, FromRow)]
struct ReportCourseRow {
    id: i32,
    name: String,
    session_type: SessionType,
    start_date: NaiveDate,
    total_hours: Decimal,
    daily_hours: Decimal,
    classroom_id: Option<i32>,
    classroom_name: Option<String>,
    active_weekdays: Vec<i32>,
    parent_course_id: Option<i64>,
    color_code: Option<String>,
    scheduled_hours: Decimal,
    remaining_hours: Decimal,
}

#[derive(Debug, FromRow)]
struct CourseLessonStatsRow {
    course_id: i32,
    lesson_count: i64,
    max_lesson_date: Option<NaiveDate>,
}

#[derive(Debug, FromRow)]
struct CourseSubjectReportRow {
    course_id: i64,
    subject_id: i64,
    subject_name: String,
    subject_category: String,
    required_hours: Decimal,
    scheduled_hours: Decimal,
    qualified_count: i64,
}

#[derive(Debug, FromRow)]
struct EmployeeBaseRow {
    id: i32,
    full_name: String,
    role_function: String,
    employment_type: String,
    color_code: String,
}

#[derive(Debug, FromRow)]
struct TeacherCourseBreakdownRow {
    employee_id: i32,
    course_id: i32,
    course_name: String,
    subject_id: i32,
    subject_name: String,
    subject_category: String,
    lesson_count: i64,
    scheduled_hours: Decimal,
}

// --- View Structs ---

pub struct ReportWarningItem {
    pub course_id: i32,
    pub course_name: String,
    pub severity: &'static str, // "danger" | "warning"
    pub badge_label: String,
    pub message: String,
    pub action_href: String,
}

pub struct ReportCourseView {
    pub id: i32,
    pub name: String,
    pub session_label: String,
    pub color_code: String,
    pub classroom_name: String,
    pub status_key: &'static str, // "active" | "upcoming" | "completed"
    pub status_label: String,
    pub start_date_it: String,
    pub projected_end_it: String,
    pub required_hours: Decimal,
    pub scheduled_hours: Decimal,
    pub remaining_hours: Decimal,
    pub remaining_status: &'static str, // "negative" | "zero" | "positive"
    pub progress_pct: i32,
    pub progress_bar_pct: i32,
    pub progress_label: String,
    pub is_over_scheduled: bool,
    pub is_incomplete: bool,
    pub is_ready: bool,
    pub warnings_count: usize,
    pub warnings_summary: String,
}

pub struct ReportTeacherCourseItem {
    pub course_id: i32,
    pub course_name: String,
    pub subject_name: String,
    pub subject_category: String,
    pub lesson_count: i64,
    pub scheduled_hours: Decimal,
}

pub struct ReportTeacherView {
    pub id: i32,
    pub full_name: String,
    pub role_function: String,
    pub employment_type: String,
    pub color_code: String,
    pub total_scheduled_hours: Decimal,
    pub total_lessons: i64,
    pub courses_count: usize,
    pub subjects_count: usize,
    pub breakdown: Vec<ReportTeacherCourseItem>,
}

pub struct ReportSubjectView {
    pub name: String,
    pub category: String,
    pub courses_count: usize,
    pub total_required_hours: Decimal,
    pub total_scheduled_hours: Decimal,
    pub remaining_hours: Decimal,
    pub remaining_status: &'static str, // "negative" | "zero" | "positive"
    pub qualified_count: i64,
    pub missing_instructor: bool,
}

pub struct ReportFilterCourseOption {
    pub id: i32,
    pub name: String,
}

pub struct ChartTeacherBar {
    pub full_name: String,
    pub color_code: String,
    pub hours_label: String,
    pub share_pct: i32,
    pub bar_pct: i32,
    pub is_high_load: bool,
    pub tooltip: String,
}

pub struct ChartClassroomBar {
    pub name: String,
    pub hours_label: String,
    pub lessons_label: String,
    pub bar_pct: i32,
    pub tooltip: String,
}

pub struct ChartProgressBar {
    pub label: String,
    pub href: String,
    pub color_code: String,
    pub scheduled_label: String,
    pub target_label: String,
    pub pct: i32,
    pub bar_pct: i32,
    pub status: &'static str, // "normal" | "complete" | "over"
    pub tooltip: String,
}

struct ReportsData {
    school_name: String,
    generated_at: String,
    filter_from: String,
    filter_to: String,
    filter_course_id: i32,
    selected_course_name: String,
    has_active_filters: bool,
    active_filter_summary: String,
    filter_qs: String,
    filter_courses: Vec<ReportFilterCourseOption>,
    total_courses: usize,
    active_courses: usize,
    upcoming_courses: usize,
    completed_courses: usize,
    kpi_required_hours: Decimal,
    kpi_scheduled_hours: Decimal,
    kpi_remaining_hours: Decimal,
    kpi_remaining_status: &'static str,
    kpi_progress_pct: i32,
    kpi_progress_bar_pct: i32,
    kpi_progress_label: String,
    kpi_warnings_count: usize,
    kpi_missing_subjects_count: usize,
    chart_teachers: Vec<ChartTeacherBar>,
    chart_classrooms: Vec<ChartClassroomBar>,
    chart_progress_is_subject_mode: bool,
    chart_progress: Vec<ChartProgressBar>,
    warnings: Vec<ReportWarningItem>,
    courses: Vec<ReportCourseView>,
    teachers: Vec<ReportTeacherView>,
    subjects: Vec<ReportSubjectView>,
}

#[derive(Template)]
#[template(path = "reports.html")]
struct ReportsTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    school_name: String,
    generated_at: String,
    filter_from: String,
    filter_to: String,
    filter_course_id: i32,
    selected_course_name: String,
    has_active_filters: bool,
    active_filter_summary: String,
    filter_qs: String,
    filter_courses: Vec<ReportFilterCourseOption>,
    total_courses: usize,
    active_courses: usize,
    upcoming_courses: usize,
    completed_courses: usize,
    kpi_required_hours: Decimal,
    kpi_scheduled_hours: Decimal,
    kpi_remaining_hours: Decimal,
    kpi_remaining_status: &'static str,
    kpi_progress_pct: i32,
    kpi_progress_bar_pct: i32,
    kpi_progress_label: String,
    kpi_warnings_count: usize,
    kpi_missing_subjects_count: usize,
    chart_teachers: Vec<ChartTeacherBar>,
    chart_classrooms: Vec<ChartClassroomBar>,
    chart_progress_is_subject_mode: bool,
    chart_progress: Vec<ChartProgressBar>,
    warnings: Vec<ReportWarningItem>,
    courses: Vec<ReportCourseView>,
    teachers: Vec<ReportTeacherView>,
    subjects: Vec<ReportSubjectView>,
}

// --- Helpers ---

fn render_template<T: Template>(tmpl: T) -> Result<Html<String>, AppError> {
    let rendered = tmpl
        .render()
        .map_err(|e| AppError::Internal(format!("Template rendering error: {e}")))?;
    Ok(Html(rendered))
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let escaped = field.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        field.to_string()
    }
}

fn compute_projected_end_in_mem(
    start_date: NaiveDate,
    total_hours: Decimal,
    daily_hours: Decimal,
    active_weekdays: &[i32],
    holidays: &[Holiday],
) -> NaiveDate {
    if total_hours <= Decimal::ZERO || daily_hours <= Decimal::ZERO || active_weekdays.is_empty() {
        return start_date;
    }
    let active_set: HashSet<i32> = active_weekdays.iter().copied().collect();
    let mut cur = start_date;
    let mut accumulated = Decimal::ZERO;
    for _ in 0..10_000 {
        let iso_wd = cur.weekday().number_from_monday() as i32;
        if active_set.contains(&iso_wd) && !holidays.iter().any(|h| h.matches_date(cur)) {
            accumulated += daily_hours;
            if accumulated >= total_hours {
                return cur;
            }
        }
        cur += Duration::days(1);
    }
    start_date
}

fn resolve_color(raw: Option<&str>, session: SessionType) -> String {
    if let Some(c) = raw.map(str::trim).filter(|s| {
        s.starts_with('#')
            && (s.len() == 4 || s.len() == 7)
            && s[1..].chars().all(|ch| ch.is_ascii_hexdigit())
    }) {
        return c.to_ascii_lowercase();
    }
    match session {
        SessionType::Morning => "#2563eb".to_string(),
        SessionType::Afternoon => "#d97706".to_string(),
    }
}

fn format_hours_compact(val: Decimal) -> String {
    let n = val.round_dp(2).normalize();
    if n.is_zero() {
        "0".to_string()
    } else {
        n.to_string()
    }
}

async fn build_reports_data(
    state: &AppState,
    tr: I18n,
    filter: &ParsedReportsFilter,
) -> Result<ReportsData, AppError> {
    let pool = &state.pool;

    let school_name: String = sqlx::query_scalar(
        "SELECT name FROM school_settings ORDER BY id ASC LIMIT 1",
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or_else(|| "Course Scheduler".to_string());

    let filter_course_rows = sqlx::query_as::<_, FilterCourseRow>(
        "SELECT id, name
         FROM courses
         ORDER BY name ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;
    let selected_course_name = filter
        .course_id
        .and_then(|cid| {
            filter_course_rows
                .iter()
                .find(|c| c.id == cid)
                .map(|c| c.name.clone())
        })
        .unwrap_or_default();
    let filter_courses: Vec<ReportFilterCourseOption> = filter_course_rows
        .into_iter()
        .map(|r| ReportFilterCourseOption {
            id: r.id,
            name: r.name,
        })
        .collect();

    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays",
    )
    .fetch_all(pool)
    .await?;

    let mut raw_courses = sqlx::query_as::<_, ReportCourseRow>(
        "SELECT
             c.id,
             c.name,
             c.session_type,
             c.start_date,
             c.total_hours,
             c.daily_hours,
             c.classroom_id,
             cl.name AS classroom_name,
             c.active_weekdays,
             c.parent_course_id,
             c.color_code,
             COALESCE(sched.hours, 0) AS scheduled_hours,
             c.total_hours - COALESCE(sched.hours, 0) AS remaining_hours
         FROM courses c
         LEFT JOIN (
             SELECT course_id, COALESCE(SUM(hours_count), 0) AS hours
             FROM schedule_entries
             WHERE ($2::DATE IS NULL OR lesson_date >= $2)
               AND ($3::DATE IS NULL OR lesson_date <= $3)
             GROUP BY course_id
         ) sched ON sched.course_id = c.id
         LEFT JOIN classrooms cl ON cl.id = c.classroom_id
         WHERE ($1::INT IS NULL OR c.id = $1)
         ORDER BY COALESCE(c.parent_course_id, c.id::BIGINT) ASC,
                  (c.parent_course_id IS NOT NULL) ASC,
                  c.start_date ASC,
                  c.id ASC",
    )
    .bind(filter.course_id)
    .bind(filter.from)
    .bind(filter.to)
    .fetch_all(pool)
    .await?;

    // Preserve clean project grouping order (main courses before child tracks)
    raw_courses.sort_by_key(|c| {
        (
            c.parent_course_id.unwrap_or(i64::from(c.id)),
            c.parent_course_id.is_some(),
            c.id,
        )
    });

    let lesson_stats_rows = sqlx::query_as::<_, CourseLessonStatsRow>(
        "SELECT
             course_id,
             COUNT(*) AS lesson_count,
             MAX(lesson_date) AS max_lesson_date
         FROM schedule_entries
         WHERE ($1::INT IS NULL OR course_id = $1)
           AND ($2::DATE IS NULL OR lesson_date >= $2)
           AND ($3::DATE IS NULL OR lesson_date <= $3)
         GROUP BY course_id",
    )
    .bind(filter.course_id)
    .bind(filter.from)
    .bind(filter.to)
    .fetch_all(pool)
    .await?;

    let lesson_stats_map: HashMap<i32, (i64, Option<NaiveDate>)> = lesson_stats_rows
        .into_iter()
        .map(|r| (r.course_id, (r.lesson_count, r.max_lesson_date)))
        .collect();

    let cs_rows = sqlx::query_as::<_, CourseSubjectReportRow>(
        "SELECT
             cs.course_id,
             cs.subject_id,
             s.name AS subject_name,
             s.category AS subject_category,
             cs.required_hours,
             COALESCE(sched.hours, 0) AS scheduled_hours,
             COALESCE(qual.cnt, 0) AS qualified_count
         FROM course_subjects cs
         JOIN subjects s ON s.id = cs.subject_id
         LEFT JOIN (
             SELECT course_id, subject_id, SUM(hours_count) AS hours
             FROM schedule_entries
             WHERE ($2::DATE IS NULL OR lesson_date >= $2)
               AND ($3::DATE IS NULL OR lesson_date <= $3)
             GROUP BY course_id, subject_id
         ) sched ON sched.course_id = cs.course_id AND sched.subject_id = cs.subject_id
         LEFT JOIN (
             SELECT subject_id, COUNT(*) AS cnt
             FROM employee_subjects
             GROUP BY subject_id
         ) qual ON qual.subject_id = cs.subject_id
         WHERE ($1::INT IS NULL OR cs.course_id = $1::BIGINT)
         ORDER BY cs.course_id ASC, s.name ASC, cs.subject_id ASC",
    )
    .bind(filter.course_id)
    .bind(filter.from)
    .bind(filter.to)
    .fetch_all(pool)
    .await?;

    let mut cs_by_course: HashMap<i32, Vec<&CourseSubjectReportRow>> = HashMap::new();
    for row in &cs_rows {
        cs_by_course
            .entry(row.course_id as i32)
            .or_default()
            .push(row);
    }

    let today = Local::now().date_naive();
    let generated_at = Local::now().format("%d-%m-%Y %H:%M").to_string();

    let mut active_courses = 0_usize;
    let mut upcoming_courses = 0_usize;
    let mut completed_courses = 0_usize;
    let mut kpi_required_hours = Decimal::ZERO;
    let mut kpi_scheduled_hours = Decimal::ZERO;
    let mut kpi_missing_subjects_count = 0_usize;

    let mut warnings: Vec<ReportWarningItem> = Vec::new();
    let mut courses: Vec<ReportCourseView> = Vec::with_capacity(raw_courses.len());

    let is_it = tr.is_it();

    for c in &raw_courses {
        let projected_end = compute_projected_end_in_mem(
            c.start_date,
            c.total_hours,
            c.daily_hours,
            &c.active_weekdays,
            &holidays,
        );
        let (lesson_count, max_lesson_date) =
            lesson_stats_map.get(&c.id).copied().unwrap_or((0, None));

        let end_ref = max_lesson_date
            .map(|m| m.max(projected_end))
            .unwrap_or(projected_end);

        let status_key = if end_ref < today {
            completed_courses += 1;
            "completed"
        } else if c.start_date > today {
            upcoming_courses += 1;
            "upcoming"
        } else {
            active_courses += 1;
            "active"
        };

        let status_label = match status_key {
            "active" => tr.t("rep.status_active").to_string(),
            "upcoming" => tr.t("rep.status_upcoming").to_string(),
            _ => tr.t("rep.status_completed").to_string(),
        };

        kpi_required_hours += c.total_hours;
        kpi_scheduled_hours += c.scheduled_hours;

        let mut course_warnings: Vec<ReportWarningItem> = Vec::new();
        let mut course_over = false;

        // 1. Course-level over-scheduling
        if c.scheduled_hours > c.total_hours {
            course_over = true;
            let over = c.scheduled_hours - c.total_hours;
            let msg = if is_it {
                format!(
                    "Totale corso sovra-pianificato: {:.2}h / {:.2}h (+{:.2}h in eccesso)",
                    c.scheduled_hours, c.total_hours, over
                )
            } else {
                format!(
                    "Course total over-scheduled: {:.2}h / {:.2}h (+{:.2}h over)",
                    c.scheduled_hours, c.total_hours, over
                )
            };
            course_warnings.push(ReportWarningItem {
                course_id: c.id,
                course_name: c.name.clone(),
                severity: "danger",
                badge_label: tr.t("rep.warn_oversched").to_string(),
                message: msg,
                action_href: format!("/courses/{}", c.id),
            });
        }

        // 2. Subject-level over-scheduling & missing instructors
        if let Some(subjs) = cs_by_course.get(&c.id) {
            for s in subjs {
                if s.scheduled_hours > s.required_hours {
                    course_over = true;
                    let over = s.scheduled_hours - s.required_hours;
                    let msg = if is_it {
                        format!(
                            "Materia '{}': {:.2}h / {:.2}h (+{:.2}h in eccesso)",
                            s.subject_name, s.scheduled_hours, s.required_hours, over
                        )
                    } else {
                        format!(
                            "Subject '{}': {:.2}h / {:.2}h (+{:.2}h over)",
                            s.subject_name, s.scheduled_hours, s.required_hours, over
                        )
                    };
                    course_warnings.push(ReportWarningItem {
                        course_id: c.id,
                        course_name: c.name.clone(),
                        severity: "danger",
                        badge_label: tr.t("rep.warn_oversched").to_string(),
                        message: msg,
                        action_href: format!("/courses/{}", c.id),
                    });
                }

                if !s.subject_category.eq_ignore_ascii_case("STAGE") && s.qualified_count == 0 {
                    kpi_missing_subjects_count += 1;
                    let rem = (s.required_hours - s.scheduled_hours).max(Decimal::ZERO);
                    let msg = if is_it {
                        format!(
                            "Materia '{}' senza docenti qualificati ({:.2}h previste, {:.2}h residue)",
                            s.subject_name, s.required_hours, rem
                        )
                    } else {
                        format!(
                            "Subject '{}' has no qualified employee assigned ({:.2}h required, {:.2}h remaining)",
                            s.subject_name, s.required_hours, rem
                        )
                    };
                    course_warnings.push(ReportWarningItem {
                        course_id: c.id,
                        course_name: c.name.clone(),
                        severity: "warning",
                        badge_label: tr.t("rep.warn_missing_teacher").to_string(),
                        message: msg,
                        action_href: format!("/courses/{}", c.id),
                    });
                }
            }
        }

        // 3. Missing default classroom
        if c.classroom_id.is_none() {
            let msg = if is_it {
                "Nessuna aula predefinita assegnata al corso.".to_string()
            } else {
                "No default classroom assigned to this course.".to_string()
            };
            course_warnings.push(ReportWarningItem {
                course_id: c.id,
                course_name: c.name.clone(),
                severity: "warning",
                badge_label: tr.t("rep.warn_missing_room").to_string(),
                message: msg,
                action_href: format!("/courses/{}", c.id),
            });
        }

        // 4. Zero scheduled lessons vs. incomplete schedule
        if lesson_count == 0 {
            let msg = if is_it {
                format!(
                    "Nessuna lezione pianificata (0.00h / {:.2}h previste).",
                    c.total_hours
                )
            } else {
                format!(
                    "Zero scheduled lessons (0.00h / {:.2}h required).",
                    c.total_hours
                )
            };
            course_warnings.push(ReportWarningItem {
                course_id: c.id,
                course_name: c.name.clone(),
                severity: "warning",
                badge_label: tr.t("rep.warn_no_lessons").to_string(),
                message: msg,
                action_href: format!("/courses/{}", c.id),
            });
        } else if c.scheduled_hours < c.total_hours {
            let msg = if is_it {
                format!(
                    "Pianificazione incompleta: {:.2}h / {:.2}h ({:.2}h residue).",
                    c.scheduled_hours, c.total_hours, c.remaining_hours
                )
            } else {
                format!(
                    "Under-scheduled / incomplete: {:.2}h / {:.2}h ({:.2}h remaining).",
                    c.scheduled_hours, c.total_hours, c.remaining_hours
                )
            };
            course_warnings.push(ReportWarningItem {
                course_id: c.id,
                course_name: c.name.clone(),
                severity: "warning",
                badge_label: tr.t("rep.warn_incomplete").to_string(),
                message: msg,
                action_href: format!("/courses/{}", c.id),
            });
        }

        let warnings_count = course_warnings.len();
        let warnings_summary = course_warnings
            .iter()
            .map(|w| w.message.as_str())
            .collect::<Vec<_>>()
            .join(" | ");

        warnings.extend(course_warnings);

        let pct_raw = if c.total_hours > Decimal::ZERO {
            ((c.scheduled_hours / c.total_hours) * Decimal::from(100))
                .round()
                .to_i32()
                .unwrap_or(0)
        } else {
            0
        };
        let progress_bar_pct = pct_raw.clamp(0, 100);
        let remaining_status = if c.remaining_hours < Decimal::ZERO {
            "negative"
        } else if c.remaining_hours == Decimal::ZERO {
            "zero"
        } else {
            "positive"
        };
        let is_incomplete = c.scheduled_hours < c.total_hours;
        let is_ready = warnings_count == 0 && !is_incomplete && !course_over;

        courses.push(ReportCourseView {
            id: c.id,
            name: c.name.clone(),
            session_label: tr.session_label(c.session_type).to_string(),
            color_code: resolve_color(c.color_code.as_deref(), c.session_type),
            classroom_name: c
                .classroom_name
                .clone()
                .unwrap_or_else(|| tr.t("common.unassigned").to_string()),
            status_key,
            status_label,
            start_date_it: format_date_it(c.start_date),
            projected_end_it: format_date_it(projected_end),
            required_hours: c.total_hours,
            scheduled_hours: c.scheduled_hours,
            remaining_hours: c.remaining_hours,
            remaining_status,
            progress_pct: pct_raw,
            progress_bar_pct,
            progress_label: format!("{pct_raw}%"),
            is_over_scheduled: course_over,
            is_incomplete,
            is_ready,
            warnings_count,
            warnings_summary,
        });
    }

    // Sort warnings: danger (over-scheduled) first, then warning
    warnings.sort_by_key(|w| (w.severity != "danger", w.course_id));

    let kpi_remaining_hours = kpi_required_hours - kpi_scheduled_hours;
    let kpi_remaining_status = if kpi_remaining_hours < Decimal::ZERO {
        "negative"
    } else if kpi_remaining_hours == Decimal::ZERO {
        "zero"
    } else {
        "positive"
    };
    let kpi_progress_pct = if kpi_required_hours > Decimal::ZERO {
        ((kpi_scheduled_hours / kpi_required_hours) * Decimal::from(100))
            .round()
            .to_i32()
            .unwrap_or(0)
    } else {
        0
    };
    let kpi_progress_bar_pct = kpi_progress_pct.clamp(0, 100);
    let kpi_progress_label = format!("{kpi_progress_pct}%");
    let kpi_warnings_count = warnings.len();

    // --- Teacher Breakdown ---
    let all_employees = sqlx::query_as::<_, EmployeeBaseRow>(
        "SELECT
             id,
             first_name || ' ' || last_name AS full_name,
             role_function,
             employment_type,
             color_code
         FROM employees
         ORDER BY last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;

    let teacher_rows = sqlx::query_as::<_, TeacherCourseBreakdownRow>(
        "SELECT
             se.employee_id,
             se.course_id,
             c.name AS course_name,
             se.subject_id,
             s.name AS subject_name,
             s.category AS subject_category,
             COUNT(*) AS lesson_count,
             COALESCE(SUM(se.hours_count), 0) AS scheduled_hours
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         WHERE ($1::INT IS NULL OR se.course_id = $1)
           AND ($2::DATE IS NULL OR se.lesson_date >= $2)
           AND ($3::DATE IS NULL OR se.lesson_date <= $3)
         GROUP BY se.employee_id, se.course_id, c.name, se.subject_id, s.name, s.category
         ORDER BY se.employee_id ASC, c.name ASC, s.name ASC",
    )
    .bind(filter.course_id)
    .bind(filter.from)
    .bind(filter.to)
    .fetch_all(pool)
    .await?;

    let mut breakdown_by_emp: HashMap<i32, Vec<TeacherCourseBreakdownRow>> = HashMap::new();
    for r in teacher_rows {
        breakdown_by_emp.entry(r.employee_id).or_default().push(r);
    }

    let mut teachers: Vec<ReportTeacherView> = Vec::with_capacity(all_employees.len());
    for emp in all_employees {
        let rows = breakdown_by_emp.remove(&emp.id).unwrap_or_default();
        let mut total_scheduled_hours = Decimal::ZERO;
        let mut total_lessons = 0_i64;
        let mut course_ids: HashSet<i32> = HashSet::new();
        let mut subject_ids: HashSet<i32> = HashSet::new();
        let mut breakdown: Vec<ReportTeacherCourseItem> = Vec::with_capacity(rows.len());

        for r in rows {
            total_scheduled_hours += r.scheduled_hours;
            total_lessons += r.lesson_count;
            course_ids.insert(r.course_id);
            subject_ids.insert(r.subject_id);
            breakdown.push(ReportTeacherCourseItem {
                course_id: r.course_id,
                course_name: r.course_name,
                subject_name: r.subject_name,
                subject_category: r.subject_category,
                lesson_count: r.lesson_count,
                scheduled_hours: r.scheduled_hours,
            });
        }

        teachers.push(ReportTeacherView {
            id: emp.id,
            full_name: emp.full_name,
            role_function: emp.role_function,
            employment_type: emp.employment_type,
            color_code: emp.color_code,
            total_scheduled_hours,
            total_lessons,
            courses_count: course_ids.len(),
            subjects_count: subject_ids.len(),
            breakdown,
        });
    }
    // Sort teachers with most scheduled hours first, then alphabetically
    teachers.sort_by(|a, b| {
        b.total_scheduled_hours
            .cmp(&a.total_scheduled_hours)
            .then_with(|| a.full_name.cmp(&b.full_name))
    });

    // --- Subject Breakdown ---
    struct SubjectAgg {
        name: String,
        category: String,
        course_ids: HashSet<i64>,
        required_hours: Decimal,
        scheduled_hours: Decimal,
        qualified_count: i64,
    }
    let mut subj_map: BTreeMap<i64, SubjectAgg> = BTreeMap::new();
    for row in &cs_rows {
        let agg = subj_map.entry(row.subject_id).or_insert_with(|| SubjectAgg {
            name: row.subject_name.clone(),
            category: row.subject_category.clone(),
            course_ids: HashSet::new(),
            required_hours: Decimal::ZERO,
            scheduled_hours: Decimal::ZERO,
            qualified_count: row.qualified_count,
        });
        agg.course_ids.insert(row.course_id);
        agg.required_hours += row.required_hours;
        agg.scheduled_hours += row.scheduled_hours;
    }

    let mut subjects: Vec<ReportSubjectView> = subj_map
        .into_values()
        .map(|a| {
            let remaining = a.required_hours - a.scheduled_hours;
            let remaining_status = if remaining < Decimal::ZERO {
                "negative"
            } else if remaining == Decimal::ZERO {
                "zero"
            } else {
                "positive"
            };
            let missing_instructor =
                !a.category.eq_ignore_ascii_case("STAGE") && a.qualified_count == 0;
            ReportSubjectView {
                name: a.name,
                category: a.category,
                courses_count: a.course_ids.len(),
                total_required_hours: a.required_hours,
                total_scheduled_hours: a.scheduled_hours,
                remaining_hours: remaining,
                remaining_status,
                qualified_count: a.qualified_count,
                missing_instructor,
            }
        })
        .collect();

    subjects.sort_by(|a, b| {
        b.missing_instructor
            .cmp(&a.missing_instructor)
            .then_with(|| a.name.cmp(&b.name))
    });

    // --- Chart 1: Teacher Workload Distribution ---
    let active_teachers: Vec<&ReportTeacherView> = teachers
        .iter()
        .filter(|t| t.total_scheduled_hours > Decimal::ZERO)
        .collect();
    let total_teacher_hours: Decimal = active_teachers
        .iter()
        .fold(Decimal::ZERO, |acc, t| acc + t.total_scheduled_hours);
    let max_teacher_hours = active_teachers
        .iter()
        .map(|t| t.total_scheduled_hours)
        .max()
        .unwrap_or(Decimal::ZERO);
    let avg_teacher_hours = if !active_teachers.is_empty() {
        total_teacher_hours / Decimal::from(active_teachers.len())
    } else {
        Decimal::ZERO
    };
    let high_load_threshold = if active_teachers.len() >= 3 {
        avg_teacher_hours * Decimal::new(15, 1) // 1.5x average
    } else {
        Decimal::MAX
    };

    let chart_teachers: Vec<ChartTeacherBar> = active_teachers
        .iter()
        .map(|t| {
            let share_pct = if total_teacher_hours > Decimal::ZERO {
                ((t.total_scheduled_hours / total_teacher_hours) * Decimal::from(100))
                    .round()
                    .to_i32()
                    .unwrap_or(0)
            } else {
                0
            };
            let bar_pct = if max_teacher_hours > Decimal::ZERO {
                ((t.total_scheduled_hours / max_teacher_hours) * Decimal::from(100))
                    .round()
                    .to_i32()
                    .unwrap_or(0)
                    .clamp(3, 100)
            } else {
                0
            };
            let is_high_load = t.total_scheduled_hours > high_load_threshold;
            let hours_label = format!("{}h", format_hours_compact(t.total_scheduled_hours));
            let lesson_w = if t.total_lessons == 1 {
                tr.t("rep.chart_lesson_word")
            } else {
                tr.t("rep.chart_lessons_word")
            };
            let course_w = if t.courses_count == 1 {
                tr.t("rep.chart_course_word")
            } else {
                tr.t("rep.chart_courses_word")
            };
            let high_suffix = if is_high_load {
                format!(" · {}", tr.t("rep.chart_high_load"))
            } else {
                String::new()
            };
            let tooltip = format!(
                "{} — {} ({}%) · {} {} · {} {}{}",
                t.full_name,
                hours_label,
                share_pct,
                t.total_lessons,
                lesson_w,
                t.courses_count,
                course_w,
                high_suffix
            );
            ChartTeacherBar {
                full_name: t.full_name.clone(),
                color_code: t.color_code.clone(),
                hours_label,
                share_pct,
                bar_pct,
                is_high_load,
                tooltip,
            }
        })
        .collect();

    // --- Chart 2: Classroom Utilization ---
    let classroom_rows = sqlx::query_as::<_, ClassroomUtilRow>(
        "SELECT
             cl.id,
             cl.name,
             cl.capacity,
             COUNT(se.id) AS lesson_count,
             COALESCE(SUM(se.hours_count), 0) AS booked_hours
         FROM classrooms cl
         JOIN schedule_entries se ON se.classroom_id = cl.id
         WHERE ($1::INT IS NULL OR se.course_id = $1)
           AND ($2::DATE IS NULL OR se.lesson_date >= $2)
           AND ($3::DATE IS NULL OR se.lesson_date <= $3)
         GROUP BY cl.id, cl.name, cl.capacity
         HAVING COALESCE(SUM(se.hours_count), 0) > 0
         ORDER BY booked_hours DESC, lesson_count DESC, cl.name ASC",
    )
    .bind(filter.course_id)
    .bind(filter.from)
    .bind(filter.to)
    .fetch_all(pool)
    .await?;

    let max_room_hours = classroom_rows
        .iter()
        .map(|r| r.booked_hours)
        .max()
        .unwrap_or(Decimal::ZERO);

    let chart_classrooms: Vec<ChartClassroomBar> = classroom_rows
        .into_iter()
        .map(|r| {
            let bar_pct = if max_room_hours > Decimal::ZERO {
                ((r.booked_hours / max_room_hours) * Decimal::from(100))
                    .round()
                    .to_i32()
                    .unwrap_or(0)
                    .clamp(3, 100)
            } else {
                0
            };
            let hours_label = format!("{}h", format_hours_compact(r.booked_hours));
            let lesson_w = if r.lesson_count == 1 {
                tr.t("rep.chart_lesson_word")
            } else {
                tr.t("rep.chart_lessons_word")
            };
            let lessons_label = format!("{} {}", r.lesson_count, lesson_w);
            let cap_part = r
                .capacity
                .map(|c| format!(" ({} {})", tr.t("common.cap"), c))
                .unwrap_or_default();
            let tooltip = format!(
                "{}{} — {} · {}",
                r.name, cap_part, hours_label, lessons_label
            );
            ChartClassroomBar {
                name: r.name,
                hours_label,
                lessons_label,
                bar_pct,
                tooltip,
            }
        })
        .collect();

    // --- Chart 3: Course Progress Overview (or per-Subject Progress when filtered to 1 course) ---
    let chart_progress_is_subject_mode = filter.course_id.is_some();
    let chart_progress: Vec<ChartProgressBar> = if let Some(cid) = filter.course_id {
        cs_rows
            .iter()
            .filter(|row| row.course_id as i32 == cid)
            .map(|row| {
                let target = row.required_hours;
                let sched = row.scheduled_hours;
                let pct = if target > Decimal::ZERO {
                    ((sched / target) * Decimal::from(100))
                        .round()
                        .to_i32()
                        .unwrap_or(0)
                } else {
                    0
                };
                let bar_pct = if sched > Decimal::ZERO {
                    pct.clamp(2, 100)
                } else {
                    0
                };
                let status = if sched > target {
                    "over"
                } else if target > Decimal::ZERO && sched >= target {
                    "complete"
                } else {
                    "normal"
                };
                let sched_lbl = format_hours_compact(sched);
                let target_lbl = format_hours_compact(target);
                let rem = target - sched;
                let tooltip = format!(
                    "{} [{}] — {} / {}h ({}%) · {}: {}h",
                    row.subject_name,
                    row.subject_category,
                    sched_lbl,
                    target_lbl,
                    pct,
                    tr.t("rep.col_rem_h"),
                    format_hours_compact(rem)
                );
                ChartProgressBar {
                    label: row.subject_name.clone(),
                    href: format!("/courses/{cid}"),
                    color_code: if row.subject_category.eq_ignore_ascii_case("STAGE") {
                        "#0d9488".to_string()
                    } else {
                        "#4f46e5".to_string()
                    },
                    scheduled_label: sched_lbl,
                    target_label: target_lbl,
                    pct,
                    bar_pct,
                    status,
                    tooltip,
                }
            })
            .collect()
    } else {
        courses
            .iter()
            .map(|c| {
                let subj_target_sum: Decimal = cs_by_course
                    .get(&c.id)
                    .map(|list| {
                        list.iter()
                            .fold(Decimal::ZERO, |acc, s| acc + s.required_hours)
                    })
                    .unwrap_or(Decimal::ZERO);
                let target = if subj_target_sum > Decimal::ZERO {
                    subj_target_sum
                } else {
                    c.required_hours
                };
                let sched = c.scheduled_hours;
                let pct = if target > Decimal::ZERO {
                    ((sched / target) * Decimal::from(100))
                        .round()
                        .to_i32()
                        .unwrap_or(0)
                } else {
                    0
                };
                let bar_pct = if sched > Decimal::ZERO {
                    pct.clamp(2, 100)
                } else {
                    0
                };
                let status = if sched > target {
                    "over"
                } else if target > Decimal::ZERO && sched >= target {
                    "complete"
                } else {
                    "normal"
                };
                let sched_lbl = format_hours_compact(sched);
                let target_lbl = format_hours_compact(target);
                let rem = target - sched;
                let tooltip = format!(
                    "{} — {} / {}h ({}%) · {}: {}h",
                    c.name,
                    sched_lbl,
                    target_lbl,
                    pct,
                    tr.t("rep.col_rem_h"),
                    format_hours_compact(rem)
                );
                ChartProgressBar {
                    label: c.name.clone(),
                    href: format!("/courses/{}", c.id),
                    color_code: c.color_code.clone(),
                    scheduled_label: sched_lbl,
                    target_label: target_lbl,
                    pct,
                    bar_pct,
                    status,
                    tooltip,
                }
            })
            .collect()
    };

    // Build human-readable active filter summary (Italian dd-mm-yyyy)
    let mut filter_parts: Vec<String> = Vec::new();
    if let (Some(f), Some(t)) = (filter.from, filter.to) {
        filter_parts.push(format!("{} → {}", format_date_it(f), format_date_it(t)));
    } else if let Some(f) = filter.from {
        filter_parts.push(format!("{} {}", tr.t("rep.filter_from"), format_date_it(f)));
    } else if let Some(t) = filter.to {
        filter_parts.push(format!("{} {}", tr.t("rep.filter_to"), format_date_it(t)));
    }
    if !selected_course_name.is_empty() {
        filter_parts.push(selected_course_name.clone());
    }
    let has_active_filters =
        filter.from.is_some() || filter.to.is_some() || filter.course_id.is_some();
    let active_filter_summary = filter_parts.join(" · ");

    Ok(ReportsData {
        school_name,
        generated_at,
        filter_from: filter
            .from
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default(),
        filter_to: filter
            .to
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default(),
        filter_course_id: filter.course_id.unwrap_or(0),
        selected_course_name,
        has_active_filters,
        active_filter_summary,
        filter_qs: filter.query_string(),
        filter_courses,
        total_courses: courses.len(),
        active_courses,
        upcoming_courses,
        completed_courses,
        kpi_required_hours,
        kpi_scheduled_hours,
        kpi_remaining_hours,
        kpi_remaining_status,
        kpi_progress_pct,
        kpi_progress_bar_pct,
        kpi_progress_label,
        kpi_warnings_count,
        kpi_missing_subjects_count,
        chart_teachers,
        chart_classrooms,
        chart_progress_is_subject_mode,
        chart_progress,
        warnings,
        courses,
        teachers,
        subjects,
    })
}

// --- Handlers ---

async fn reports_page(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<ReportsQuery>,
) -> Result<Html<String>, AppError> {
    let filter = ParsedReportsFilter::from_query(&query);
    let data = build_reports_data(&state, tr, &filter).await?;
    render_template(ReportsTemplate {
        active_nav: "reports",
        current_user: user,
        tr,
        school_name: data.school_name,
        generated_at: data.generated_at,
        filter_from: data.filter_from,
        filter_to: data.filter_to,
        filter_course_id: data.filter_course_id,
        selected_course_name: data.selected_course_name,
        has_active_filters: data.has_active_filters,
        active_filter_summary: data.active_filter_summary,
        filter_qs: data.filter_qs,
        filter_courses: data.filter_courses,
        total_courses: data.total_courses,
        active_courses: data.active_courses,
        upcoming_courses: data.upcoming_courses,
        completed_courses: data.completed_courses,
        kpi_required_hours: data.kpi_required_hours,
        kpi_scheduled_hours: data.kpi_scheduled_hours,
        kpi_remaining_hours: data.kpi_remaining_hours,
        kpi_remaining_status: data.kpi_remaining_status,
        kpi_progress_pct: data.kpi_progress_pct,
        kpi_progress_bar_pct: data.kpi_progress_bar_pct,
        kpi_progress_label: data.kpi_progress_label,
        kpi_warnings_count: data.kpi_warnings_count,
        kpi_missing_subjects_count: data.kpi_missing_subjects_count,
        chart_teachers: data.chart_teachers,
        chart_classrooms: data.chart_classrooms,
        chart_progress_is_subject_mode: data.chart_progress_is_subject_mode,
        chart_progress: data.chart_progress,
        warnings: data.warnings,
        courses: data.courses,
        teachers: data.teachers,
        subjects: data.subjects,
    })
}

async fn export_courses_csv(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<ReportsQuery>,
) -> Result<impl IntoResponse, AppError> {
    let filter = ParsedReportsFilter::from_query(&query);
    let data = build_reports_data(&state, tr, &filter).await?;
    let today_str = format_date_it(Local::now().date_naive());
    let filename = format!("reports_courses_{today_str}.csv");

    let mut csv = String::from("\u{FEFF}");
    if tr.is_it() {
        csv.push_str("Corso,Fascia,Stato,Data Inizio,Fine Stimata,Ore Previste,Ore Pianificate,Ore Residue,Avanzamento %,Avvisi,Dettaglio Avvisi\r\n");
    } else {
        csv.push_str("Course,Session,Status,Start Date,Projected End Date,Required Hours,Scheduled Hours,Remaining Hours,Progress %,Warnings Count,Warnings Detail\r\n");
    }

    for c in &data.courses {
        let fields = [
            csv_escape(&c.name),
            csv_escape(&c.session_label),
            csv_escape(&c.status_label),
            csv_escape(&c.start_date_it),
            csv_escape(&c.projected_end_it),
            format!("{:.2}", c.required_hours),
            format!("{:.2}", c.scheduled_hours),
            format!("{:.2}", c.remaining_hours),
            format!("{}%", c.progress_pct),
            c.warnings_count.to_string(),
            csv_escape(&c.warnings_summary),
        ];
        csv.push_str(&fields.join(","));
        csv.push_str("\r\n");
    }

    let disposition = format!("attachment; filename=\"{filename}\"");
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        csv,
    ))
}

async fn export_teachers_csv(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<ReportsQuery>,
) -> Result<impl IntoResponse, AppError> {
    let filter = ParsedReportsFilter::from_query(&query);
    let data = build_reports_data(&state, tr, &filter).await?;
    let today_str = format_date_it(Local::now().date_naive());
    let filename = format!("reports_teachers_{today_str}.csv");

    let mut csv = String::from("\u{FEFF}");
    if tr.is_it() {
        csv.push_str("Docente,Ruolo,Tipo Contratto,Ore Pianificate,Lezioni,Corsi,Materie,Dettaglio Corsi\r\n");
    } else {
        csv.push_str("Employee,Role,Employment Type,Scheduled Hours,Lessons,Courses Count,Subjects Count,Courses Breakdown\r\n");
    }

    for t in &data.teachers {
        let detail = t
            .breakdown
            .iter()
            .map(|b| format!("{} - {} ({:.2}h)", b.course_name, b.subject_name, b.scheduled_hours))
            .collect::<Vec<_>>()
            .join("; ");
        let fields = [
            csv_escape(&t.full_name),
            csv_escape(&t.role_function),
            csv_escape(&t.employment_type),
            format!("{:.2}", t.total_scheduled_hours),
            t.total_lessons.to_string(),
            t.courses_count.to_string(),
            t.subjects_count.to_string(),
            csv_escape(&detail),
        ];
        csv.push_str(&fields.join(","));
        csv.push_str("\r\n");
    }

    let disposition = format!("attachment; filename=\"{filename}\"");
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        csv,
    ))
}
