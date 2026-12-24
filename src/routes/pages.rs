use std::collections::{HashMap, HashSet};

use askama::Template;
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Extension, Router,
};
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime};
use rust_decimal::{prelude::ToPrimitive, Decimal};
use serde::Deserialize;
use sqlx::{FromRow, PgPool};

use crate::{
    auth::AuthUser,
    errors::AppError,
    i18n::I18n,
    models::{
        Classroom, CourseHostCompanyView, CourseSubjectProgress, CourseWithProgress, Employee,
        Holiday, HostCompany, ScheduleEntryView, SchoolSettings, SessionType, Student, Subject,
    },
    routes::courses::calculate_projected_end_date,
    AppState,
};

pub struct HtmlTemplate<T>(pub T);

impl<T: Template> IntoResponse for HtmlTemplate<T> {
    fn into_response(self) -> Response {
        match self.0.render() {
            Ok(html) => Html(html).into_response(),
            Err(err) => {
                tracing::error!("Template rendering error: {}", err);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Failed to render template: {err}"),
                )
                    .into_response()
            }
        }
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(dashboard_page))
        .route("/courses", get(dashboard_page))
        .route("/courses/{id}", get(course_calendar_page))
        .route("/courses/{id}/print", get(course_print_page))
        .route("/courses/{id}/partials/header", get(course_header_partial))
        .route(
            "/courses/{id}/partials/calendar",
            get(course_calendar_partial),
        )
        .route(
            "/courses/{id}/partials/subjects",
            get(course_subjects_partial),
        )
        .route(
            "/courses/{id}/partials/enrollments",
            get(course_enrollments_partial),
        )
        .route(
            "/courses/{id}/partials/host-companies",
            get(course_host_companies_partial),
        )
        .route("/school", get(school_page))
        .route("/calendar", get(master_calendar_page))
        .route("/calendar/print", get(master_calendar_print_page))
        .route("/calendar/partials/grid", get(master_calendar_grid_partial))
        .route("/staffing", get(staffing_page))
        .route("/employees", get(employees_page))
        .route("/employees/hours", get(employee_hours_page))
        .route("/employees/hours/export.csv", get(employee_hours_export_csv))
        .route("/subjects", get(subjects_page))
        .route("/classrooms", get(classrooms_page))
        .route("/students", get(students_page))
        .route("/holidays", get(holidays_page))
        .route("/help", get(help_page))
}

// --- View Models ---

pub struct CourseCardView {
    pub id: i32,
    pub name: String,
    pub description: String,
    pub session_label: &'static str,
    pub session_type_value: &'static str,
    pub daily_start_time: String,
    pub daily_hours: Decimal,
    pub classroom_id_str: String,
    pub classroom_name: String,
    pub start_date: String,
    pub projected_end_date: String,
    pub weekdays_label: String,
    pub active_weekdays_csv: String,
    pub scheduled_hours: Decimal,
    pub total_hours: Decimal,
    pub classroom_hours_str: String,
    pub classroom_hours_display: String,
    pub stage_hours: Decimal,
    pub remaining_hours: Decimal,
    pub progress_pct: i32,
    pub parent_course_id_str: String,
    pub color_code: String,
    pub track_tag: &'static str,
    pub missing_teachers_count: usize,
    pub is_over_scheduled: bool,
    pub over_hours_display: String,
}

pub struct CourseProjectGroup {
    pub title: String,
    pub color_code: String,
    pub tracks_count: usize,
    pub group_total_hours: Decimal,
    pub cards: Vec<CourseCardView>,
}

pub struct CourseHeaderView {
    pub id: i32,
    pub name: String,
    pub description: String,
    pub session_label: &'static str,
    pub session_type_value: &'static str,
    pub start_date: String,
    pub daily_start_time: String,
    pub default_end_time: String,
    pub daily_hours: Decimal,
    pub classroom_id: Option<i32>,
    pub classroom_id_str: String,
    pub classroom_name: String,
    pub weekdays_label: String,
    pub active_weekdays_csv: String,
    pub total_hours: Decimal,
    pub classroom_hours_str: String,
    pub classroom_hours_display: String,
    pub stage_hours: Decimal,
    pub scheduled_hours: Decimal,
    pub remaining_hours: Decimal,
    pub remaining_is_zero: bool,
    pub remaining_is_negative: bool,
    pub progress_pct: i32,
    pub projected_end_date: String,
    pub total_lesson_days: i32,
    pub holidays_skipped: i32,
    pub subjects_required_hours: Decimal,
    pub subjects_hours_match: bool,
    pub can_auto_distribute: bool,
    pub auto_distribute_disabled_reason: String,
    pub scheduled_entries_count: i64,
    pub parent_course_id_str: String,
    pub color_code: String,
    pub course_warnings: Vec<String>,
    pub missing_teachers_count: usize,
    pub missing_teachers_unplaced_hours: Decimal,
    pub is_over_scheduled: bool,
    pub oversched_items: Vec<String>,
    pub default_shift_from_date: String,
    pub has_stage_entries: bool,
}

pub struct CalendarEntryChip {
    pub id: i32,
    pub subject_id: i32,
    pub subject_name: String,
    pub employee_id: i32,
    pub employee_name: String,
    pub employee_color: String,
    pub classroom_name: String,
    pub lesson_date: String,
    pub time_window: String,
}

pub struct CalendarDayView {
    pub iso_date: String,
    pub day_number: u32,
    pub in_current_month: bool,
    pub is_active_weekday: bool,
    pub is_today: bool,
    pub is_start_date: bool,
    pub holiday_name: String,
    pub entries: Vec<CalendarEntryChip>,
}

#[derive(Clone)]
pub struct YearOption {
    pub value: i32,
    pub selected: bool,
}

pub struct CalendarMonthView {
    pub year: i32,
    pub month: u32,
    pub month_label: String,
    pub prev_year: i32,
    pub prev_month: u32,
    pub next_year: i32,
    pub next_month: u32,
    pub year_options: Vec<YearOption>,
    pub days: Vec<CalendarDayView>,
}

pub struct HolidayRowView {
    pub id: i64,
    pub name: String,
    pub day: i32,
    pub month: i32,
    pub date_label: String,
    pub year_str: String,
    pub end_day_str: String,
    pub end_month_str: String,
    pub end_year_str: String,
    pub is_recurring: bool,
    pub recurrence_label: String,
}

pub struct ModalSubjectOption {
    pub id: i64,
    pub name: String,
    pub category: String,
}

pub struct EmployeeSubjectBadge {
    pub name: String,
}

pub struct EmployeeRowView {
    pub employee: Employee,
    pub linked_subjects: Vec<EmployeeSubjectBadge>,
    pub subject_ids_csv: String,
}

// --- Askama Templates ---

#[derive(Template)]
#[template(path = "index.html")]
struct DashboardTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    today: String,
    total_courses_count: usize,
    morning_courses_count: usize,
    afternoon_courses_count: usize,
    project_groups: Vec<CourseProjectGroup>,
    standalone_courses: Vec<CourseCardView>,
    parent_course_options: Vec<CourseOption>,
    classrooms: Vec<Classroom>,
}

pub struct BulkEmployeeOption {
    pub id: i32,
    pub full_name: String,
    pub role_function: String,
    pub subject_ids_csv: String,
}

#[derive(Template)]
#[template(path = "course_calendar.html")]
struct CourseCalendarTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    course_id: i32,
    header: CourseHeaderView,
    cal: CalendarMonthView,
    modal_subjects: Vec<ModalSubjectOption>,
    bulk_employees: Vec<BulkEmployeeOption>,
    linked_subjects: Vec<CourseSubjectProgress>,
    available_subjects: Vec<Subject>,
    classrooms: Vec<Classroom>,
    parent_course_options: Vec<CourseOption>,
    enrolled_students: Vec<Student>,
    available_students: Vec<Student>,
    linked_host_companies: Vec<CourseHostCompanyView>,
    available_host_companies: Vec<HostCompany>,
}

#[derive(Template)]
#[template(path = "partials/course_header.html")]
struct CourseHeaderPartialTemplate {
    tr: I18n,
    header: CourseHeaderView,
}

#[derive(Template)]
#[template(path = "partials/course_calendar_grid.html")]
struct CourseCalendarGridPartialTemplate {
    tr: I18n,
    course_id: i32,
    cal: CalendarMonthView,
}

#[derive(Template)]
#[template(path = "partials/course_subjects.html")]
struct CourseSubjectsPartialTemplate {
    tr: I18n,
    course_id: i32,
    linked_subjects: Vec<CourseSubjectProgress>,
    available_subjects: Vec<Subject>,
}

#[derive(Template)]
#[template(path = "partials/course_enrollments.html")]
struct CourseEnrollmentsPartialTemplate {
    tr: I18n,
    course_id: i32,
    enrolled_students: Vec<Student>,
    available_students: Vec<Student>,
}

#[derive(Template)]
#[template(path = "partials/course_host_companies.html")]
struct CourseHostCompaniesPartialTemplate {
    tr: I18n,
    course_id: i32,
    linked_host_companies: Vec<CourseHostCompanyView>,
    available_host_companies: Vec<HostCompany>,
}

#[derive(Template)]
#[template(path = "school.html")]
struct SchoolPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    school: SchoolSettings,
    host_companies: Vec<HostCompany>,
}

#[derive(Template)]
#[template(path = "employees.html")]
struct EmployeesPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    employees: Vec<EmployeeRowView>,
    all_subjects: Vec<Subject>,
}

#[derive(Template)]
#[template(path = "subjects.html")]
struct SubjectsPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    subjects: Vec<Subject>,
}

#[derive(Template)]
#[template(path = "classrooms.html")]
struct ClassroomsPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    classrooms: Vec<Classroom>,
}

#[derive(Template)]
#[template(path = "students.html")]
struct StudentsPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    students: Vec<Student>,
}

#[derive(Template)]
#[template(path = "holidays.html")]
struct HolidaysPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    current_year: i32,
    holidays: Vec<HolidayRowView>,
}

#[derive(Clone)]
pub struct MasterEntryChip {
    pub course_id: i32,
    pub course_name: String,
    pub course_short: String,
    pub course_color: String,
    pub subject_name: String,
    pub classroom_name: String,
    pub employee_name: String,
    pub employee_color: String,
    pub start_time: String,
    pub end_time: String,
    pub hours_count: Decimal,
}

#[derive(Clone)]
pub struct MasterCalendarDayView {
    pub day_number: u32,
    pub weekday_short: &'static str,
    pub in_current_month: bool,
    pub is_weekend: bool,
    pub is_sunday: bool,
    pub is_today: bool,
    pub holiday_name: String,
    pub entries: Vec<MasterEntryChip>,
}

pub struct MasterCalendarMonthView {
    pub year: i32,
    pub month: u32,
    pub month_ym: String,
    pub prev_ym: String,
    pub next_ym: String,
    pub month_label: String,
    pub total_lessons: usize,
    pub total_hours: Decimal,
    pub active_days: usize,
    pub year_options: Vec<YearOption>,
    pub days: Vec<MasterCalendarDayView>,
    pub holland_left: Vec<MasterCalendarDayView>,
    pub holland_right: Vec<MasterCalendarDayView>,
    pub layout: &'static str,
    pub entry_order: &'static str,
    pub is_single_course: bool,
}

#[derive(Debug, FromRow)]
struct CourseOption {
    id: i32,
    name: String,
}

#[derive(Template)]
#[template(path = "master_calendar.html")]
struct MasterCalendarPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    cal: MasterCalendarMonthView,
    courses: Vec<CourseOption>,
    classrooms: Vec<Classroom>,
    employees: Vec<Employee>,
    selected_course_id: i32,
    selected_classroom_id: i32,
    selected_employee_id: i32,
    selected_session: String,
    selected_layout: &'static str,
    selected_entry_order: &'static str,
}

#[derive(Template)]
#[template(path = "partials/master_calendar_grid.html")]
struct MasterCalendarGridPartialTemplate {
    tr: I18n,
    cal: MasterCalendarMonthView,
}

#[derive(Clone)]
pub struct PrintLessonRow {
    pub index: usize,
    pub date: String,
    pub day_num: String,
    pub weekday: &'static str,
    pub time_window: String,
    pub hours: Decimal,
    pub subject_name: String,
    pub category: String,
    pub employee_name: String,
    pub classroom_name: String,
}

pub struct PrintMonthGroup {
    pub month_label: String,
    pub lesson_count: usize,
    pub subtotal_hours: Decimal,
    pub lessons: Vec<PrintLessonRow>,
}

pub struct PrintFilterOption {
    pub id: i32,
    pub name: String,
}

#[derive(Debug, Deserialize)]
struct CoursePrintQuery {
    group: Option<String>,
    from_month: Option<String>,
    from_year: Option<String>,
    to_month: Option<String>,
    to_year: Option<String>,
    subject_id: Option<String>,
    staff_id: Option<String>,
}

#[derive(Template)]
#[template(path = "course_print.html")]
struct CoursePrintTemplate {
    tr: I18n,
    school: SchoolSettings,
    school_full_address: String,
    header: CourseHeaderView,
    group_mode: &'static str,
    selected_from_month: String,
    use_from_all: bool,
    from_year_options: Vec<YearOption>,
    selected_to_month: String,
    use_last_course_month: bool,
    to_year_options: Vec<YearOption>,
    subject_options: Vec<PrintFilterOption>,
    staff_options: Vec<PrintFilterOption>,
    selected_subject_id: i32,
    selected_staff_id: i32,
    has_active_filters: bool,
    lessons: Vec<PrintLessonRow>,
    month_groups: Vec<PrintMonthGroup>,
    filtered_scheduled_hours: Decimal,
    csv_download_url: String,
    subjects_summary: Vec<CourseSubjectProgress>,
    total_required_hours: Decimal,
    total_subject_scheduled_hours: Decimal,
    total_subject_remaining_hours: Decimal,
    generated_at: String,
}

#[derive(Clone)]
pub struct StaffingTeacherBadge {
    pub id: i64,
    pub full_name: String,
    pub role_function: String,
    pub color_code: String,
}

#[derive(Debug, FromRow)]
pub struct StaffingEmployeeOption {
    pub id: i64,
    pub full_name: String,
    pub role_function: String,
}

pub struct StaffingSubjectRow {
    pub subject_name: String,
    pub category: String,
    pub required_hours: Decimal,
    pub scheduled_hours: Decimal,
    pub teachers: Vec<StaffingTeacherBadge>,
    pub missing_teacher: bool,
    pub is_stage: bool,
}

pub struct StaffingCourseCard {
    pub id: i32,
    pub name: String,
    pub session_label: &'static str,
    pub color_code: String,
    pub track_tag: &'static str,
    pub total_subjects: usize,
    pub staffed_subjects: usize,
    pub missing_count: usize,
    pub total_required_hours: String,
    pub total_scheduled_hours: String,
    pub hours_complete: bool,
    pub classroom_required_hours: String,
    pub stage_required_hours: String,
    pub has_stage_breakdown: bool,
    pub subjects: Vec<StaffingSubjectRow>,
}

pub struct StaffingProjectGroup {
    pub title: String,
    pub color_code: String,
    pub missing_count: usize,
    pub courses: Vec<StaffingCourseCard>,
}

#[derive(Template)]
#[template(path = "staffing.html")]
struct StaffingPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    total_courses: usize,
    courses_with_missing: usize,
    total_missing_subjects: usize,
    courses_options: Vec<CourseOption>,
    employees_options: Vec<StaffingEmployeeOption>,
    selected_course_id: i32,
    selected_employee_id: i64,
    missing_only: bool,
    has_active_filters: bool,
    project_groups: Vec<StaffingProjectGroup>,
    standalone_courses: Vec<StaffingCourseCard>,
}

#[derive(Debug, Deserialize)]
struct StaffingQuery {
    course_id: Option<String>,
    employee_id: Option<String>,
    missing_only: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CalendarQuery {
    year: Option<i32>,
    month: Option<String>,
}

impl CalendarQuery {
    fn resolve(&self, fallback: NaiveDate) -> (i32, u32) {
        if let Some((y, m)) = parse_year_month(self.month.as_deref()) {
            return (y, m);
        }
        let m = self
            .month
            .as_deref()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|m| (1..=12).contains(m))
            .unwrap_or_else(|| fallback.month());
        let y = self
            .year
            .filter(|y| (1970..=2200).contains(y))
            .unwrap_or_else(|| fallback.year());
        (y, m)
    }
}

#[derive(Debug, Deserialize)]
struct MasterCalendarQuery {
    month: Option<String>,
    jump_year: Option<i32>,
    jump_month: Option<u32>,
    course_id: Option<String>,
    classroom_id: Option<String>,
    employee_id: Option<String>,
    session: Option<String>,
    layout: Option<String>,
    entry_order: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MasterCalendarPrintQuery {
    month: Option<String>,
    course_id: Option<String>,
    classroom_id: Option<String>,
    employee_id: Option<String>,
    session: Option<String>,
    orientation: Option<String>,
    layout: Option<String>,
    entry_order: Option<String>,
    compact: Option<String>,
    page_per_course: Option<String>,
}

pub struct PosterLegendItem {
    pub name: String,
    pub color_code: String,
}

struct PosterSheetView {
    scope_title: String,
    cal: MasterCalendarMonthView,
    legend_courses: Vec<PosterLegendItem>,
}

#[derive(Template)]
#[template(path = "master_calendar_print.html")]
struct MasterCalendarPrintTemplate {
    tr: I18n,
    school: SchoolSettings,
    school_full_address: String,
    year: i32,
    month: u32,
    month_ym: String,
    prev_ym: String,
    next_ym: String,
    month_label: String,
    year_options: Vec<YearOption>,
    layout: &'static str,
    entry_order: &'static str,
    week_rows: usize,
    courses: Vec<CourseOption>,
    classrooms: Vec<Classroom>,
    employees: Vec<Employee>,
    selected_course_id: i32,
    selected_classroom_id: i32,
    selected_employee_id: i32,
    selected_session: String,
    orientation: &'static str,
    compact: bool,
    page_per_course: bool,
    is_all_courses: bool,
    scope_title: String,
    filter_subtitle: String,
    sheets: Vec<PosterSheetView>,
    back_url: String,
    generated_at: String,
}

// --- Helpers ---

fn session_type_value(st: SessionType) -> &'static str {
    match st {
        SessionType::Morning => "MORNING",
        SessionType::Afternoon => "AFTERNOON",
    }
}

fn format_weekdays_csv(weekdays: &[i32]) -> String {
    weekdays
        .iter()
        .map(|d| d.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn compute_progress_pct(scheduled: Decimal, total: Decimal) -> i32 {
    if total <= Decimal::ZERO {
        return 0;
    }
    let ratio = (scheduled * Decimal::from(100)) / total;
    ratio.round().to_i32().unwrap_or(0).clamp(0, 100)
}

fn compute_default_end_time(start_time: NaiveTime, daily_hours: Decimal) -> String {
    let mins = (daily_hours * Decimal::from(60))
        .round()
        .to_i64()
        .unwrap_or(60)
        .max(15);
    let (end, _) = start_time.overflowing_add_signed(Duration::minutes(mins));
    end.format("%H:%M").to_string()
}

fn format_classroom_hours(classroom_hours: Option<Decimal>) -> (String, String) {
    match classroom_hours {
        Some(h) => (h.to_string(), format!("{h}h")),
        None => (String::new(), "—".to_string()),
    }
}

async fn fetch_course_row(pool: &PgPool, id: i32) -> Result<CourseWithProgress, AppError> {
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

#[derive(Debug, FromRow)]
struct CourseSubjectWarningRow {
    subject_name: String,
    subject_category: String,
    required_hours: Decimal,
    scheduled_hours: Decimal,
    qualified_count: i64,
}

async fn build_course_header(
    pool: &PgPool,
    course: &CourseWithProgress,
    tr: I18n,
) -> Result<CourseHeaderView, AppError> {
    let classroom_name = match course.classroom_id {
        Some(cid) => sqlx::query_scalar::<_, String>("SELECT name FROM classrooms WHERE id = $1")
            .bind(cid)
            .fetch_optional(pool)
            .await?
            .unwrap_or_else(|| tr.t("common.unassigned").to_string()),
        None => tr.t("common.unassigned").to_string(),
    };

    let projection = calculate_projected_end_date(
        pool,
        course.start_date,
        course.total_hours,
        course.daily_hours,
        &course.active_weekdays,
    )
    .await?;

    let progress_pct = compute_progress_pct(course.scheduled_hours, course.total_hours);
    let (classroom_hours_str, classroom_hours_display) =
        format_classroom_hours(course.classroom_hours);

    let subjects_required_hours: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(required_hours), 0) FROM course_subjects WHERE course_id = $1",
    )
    .bind(i64::from(course.id))
    .fetch_one(pool)
    .await?;

    let scheduled_entries_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM schedule_entries WHERE course_id = $1")
            .bind(course.id)
            .fetch_one(pool)
            .await?;

    let warning_rows = sqlx::query_as::<_, CourseSubjectWarningRow>(
        "SELECT
             s.name AS subject_name,
             s.category AS subject_category,
             cs.required_hours,
             COALESCE(se_agg.scheduled_hours, 0) AS scheduled_hours,
             COALESCE(es_agg.emp_count, 0) AS qualified_count
         FROM course_subjects cs
         JOIN subjects s ON s.id = cs.subject_id
         LEFT JOIN (
             SELECT subject_id, SUM(hours_count) AS scheduled_hours
             FROM schedule_entries
             WHERE course_id = $1
             GROUP BY subject_id
         ) se_agg ON se_agg.subject_id = cs.subject_id
         LEFT JOIN (
             SELECT subject_id, COUNT(*) AS emp_count
             FROM employee_subjects
             GROUP BY subject_id
         ) es_agg ON es_agg.subject_id = cs.subject_id
         WHERE cs.course_id = $2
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
    .bind(course.id)
    .bind(i64::from(course.id))
    .fetch_all(pool)
    .await?;

    let mut course_warnings: Vec<String> = Vec::new();
    let mut missing_teachers_count: usize = 0;
    let mut missing_teachers_unplaced_hours = Decimal::ZERO;
    let mut total_subjects_remaining = Decimal::ZERO;
    let mut oversched_items: Vec<String> = Vec::new();

    if course.scheduled_hours > course.total_hours {
        let course_over = course.scheduled_hours - course.total_hours;
        oversched_items.push(tr.oversched_course_total_line(
            course.scheduled_hours,
            course.total_hours,
            course_over,
        ));
    }

    for row in warning_rows {
        if row.scheduled_hours > row.required_hours {
            let subj_over = row.scheduled_hours - row.required_hours;
            oversched_items.push(tr.oversched_subject_line(
                &row.subject_name,
                row.scheduled_hours,
                row.required_hours,
                subj_over,
            ));
        }
        let remaining = (row.required_hours - row.scheduled_hours).max(Decimal::ZERO);
        total_subjects_remaining += remaining;
        if !row.subject_category.eq_ignore_ascii_case("STAGE") && row.qualified_count == 0 {
            missing_teachers_count += 1;
            if remaining > Decimal::ZERO {
                missing_teachers_unplaced_hours += remaining;
                course_warnings.push(tr.missing_teacher_warning(&row.subject_name, remaining));
            }
        }
    }

    let is_over_scheduled = !oversched_items.is_empty();

    let subjects_hours_match = subjects_required_hours == course.total_hours;
    let has_remaining = total_subjects_remaining > Decimal::ZERO;
    let has_classroom = course.classroom_id.is_some();
    let can_auto_distribute = subjects_hours_match && has_remaining && has_classroom;
    let auto_distribute_disabled_reason = tr.auto_distribute_reason(
        subjects_hours_match,
        has_remaining,
        has_classroom,
        subjects_required_hours,
        course.total_hours,
    );

    let first_stage_date: Option<NaiveDate> = sqlx::query_scalar(
        "SELECT MIN(se.lesson_date)
         FROM schedule_entries se
         JOIN subjects s ON s.id = se.subject_id
         WHERE se.course_id = $1
           AND UPPER(s.category) = 'STAGE'",
    )
    .bind(course.id)
    .fetch_one(pool)
    .await?;

    let has_stage_entries = first_stage_date.is_some();

    let default_shift_from_date = if let Some(d) = first_stage_date {
        d.format("%Y-%m-%d").to_string()
    } else {
        let scheduled_dates: Vec<NaiveDate> = sqlx::query_scalar(
            "SELECT DISTINCT lesson_date
             FROM schedule_entries
             WHERE course_id = $1
               AND lesson_date >= $2
             ORDER BY lesson_date ASC",
        )
        .bind(course.id)
        .bind(course.start_date)
        .fetch_all(pool)
        .await?;

        let scheduled_set: HashSet<NaiveDate> = scheduled_dates.into_iter().collect();
        let active_set: HashSet<i32> = course.active_weekdays.iter().copied().collect();
        let holidays = sqlx::query_as::<_, Holiday>(
            "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring
             FROM holidays",
        )
        .fetch_all(pool)
        .await?;

        let mut candidate = course.start_date;
        let mut chosen = course.start_date;
        for _ in 0..730 {
            let iso_wd = candidate.weekday().number_from_monday() as i32;
            let is_active = active_set.contains(&iso_wd)
                && !holidays.iter().any(|h| h.matches_date(candidate));
            if is_active && !scheduled_set.contains(&candidate) {
                chosen = candidate;
                break;
            }
            candidate += Duration::days(1);
        }
        chosen.format("%Y-%m-%d").to_string()
    };

    Ok(CourseHeaderView {
        id: course.id,
        name: course.name.clone(),
        description: course.description.clone().unwrap_or_default(),
        session_label: tr.session_label(course.session_type),
        session_type_value: session_type_value(course.session_type),
        start_date: course.start_date.format("%Y-%m-%d").to_string(),
        daily_start_time: course.daily_start_time.format("%H:%M").to_string(),
        default_end_time: compute_default_end_time(course.daily_start_time, course.daily_hours),
        daily_hours: course.daily_hours,
        classroom_id: course.classroom_id,
        classroom_id_str: course
            .classroom_id
            .map(|id| id.to_string())
            .unwrap_or_default(),
        classroom_name,
        weekdays_label: tr.format_weekdays(&course.active_weekdays),
        active_weekdays_csv: format_weekdays_csv(&course.active_weekdays),
        total_hours: course.total_hours,
        classroom_hours_str,
        classroom_hours_display,
        stage_hours: course.stage_hours,
        scheduled_hours: course.scheduled_hours,
        remaining_hours: course.remaining_hours,
        remaining_is_zero: course.remaining_hours == Decimal::ZERO,
        remaining_is_negative: course.remaining_hours < Decimal::ZERO,
        progress_pct,
        projected_end_date: projection.projected_end_date.format("%Y-%m-%d").to_string(),
        total_lesson_days: projection.total_lesson_days,
        holidays_skipped: projection.holidays_skipped,
        subjects_required_hours,
        subjects_hours_match,
        can_auto_distribute,
        auto_distribute_disabled_reason,
        scheduled_entries_count,
        parent_course_id_str: course
            .parent_course_id
            .map(|id| id.to_string())
            .unwrap_or_default(),
        color_code: resolve_course_color(course.color_code.as_deref(), course.session_type),
        course_warnings,
        missing_teachers_count,
        missing_teachers_unplaced_hours,
        is_over_scheduled,
        oversched_items,
        default_shift_from_date,
        has_stage_entries,
    })
}

fn resolve_course_color(raw: Option<&str>, session: SessionType) -> String {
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

async fn build_calendar_month(
    pool: &PgPool,
    course: &CourseWithProgress,
    year: i32,
    month: u32,
    tr: I18n,
) -> Result<CalendarMonthView, AppError> {
    let (year, month) = if (1..=12).contains(&month) {
        (year, month)
    } else {
        (course.start_date.year(), course.start_date.month())
    };

    let first_of_month = NaiveDate::from_ymd_opt(year, month, 1)
        .ok_or_else(|| AppError::BadRequest("Invalid calendar month.".to_string()))?;

    let (prev_year, prev_month) = if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    };
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };

    let first_of_next = NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .ok_or_else(|| AppError::Internal("Failed to compute next month.".to_string()))?;
    let last_of_month = first_of_next - Duration::days(1);

    let start_offset = first_of_month.weekday().num_days_from_monday() as i64;
    let end_offset = 6 - (last_of_month.weekday().num_days_from_monday() as i64);
    let grid_start = first_of_month - Duration::days(start_offset);
    let grid_end = last_of_month + Duration::days(end_offset);

    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring
         FROM holidays
         WHERE is_recurring = TRUE
            OR (year <= $2 AND COALESCE(end_year, year) >= $1)
         ORDER BY is_recurring DESC, id ASC",
    )
    .bind(grid_start.year())
    .bind(grid_end.year())
    .fetch_all(pool)
    .await?;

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
           AND se.lesson_date >= $2
           AND se.lesson_date <= $3
         ORDER BY se.lesson_date, se.start_time, se.id",
    )
    .bind(course.id)
    .bind(grid_start)
    .bind(grid_end)
    .fetch_all(pool)
    .await?;

    let mut entries_by_date: HashMap<NaiveDate, Vec<CalendarEntryChip>> = HashMap::new();
    for e in entries {
        entries_by_date
            .entry(e.lesson_date)
            .or_default()
            .push(CalendarEntryChip {
                id: e.id,
                subject_id: e.subject_id,
                subject_name: e.subject_name,
                employee_id: e.employee_id,
                employee_name: e.employee_name,
                employee_color: e.employee_color,
                classroom_name: e.classroom_name,
                lesson_date: e.lesson_date.format("%Y-%m-%d").to_string(),
                time_window: format!(
                    "{}–{}",
                    e.start_time.format("%H:%M"),
                    e.end_time.format("%H:%M")
                ),
            });
    }

    let active_set: HashSet<i32> = course.active_weekdays.iter().copied().collect();
    let today = Local::now().date_naive();

    let mut days = Vec::new();
    let mut cur = grid_start;
    while cur <= grid_end {
        let iso_weekday = cur.weekday().number_from_monday() as i32;
        let matching_holidays: Vec<&str> = holidays
            .iter()
            .filter(|h| h.matches_date(cur))
            .map(|h| h.name.as_str())
            .collect();
        let holiday_name = matching_holidays.join(" / ");

        days.push(CalendarDayView {
            iso_date: cur.format("%Y-%m-%d").to_string(),
            day_number: cur.day(),
            in_current_month: cur.month() == month && cur.year() == year,
            is_active_weekday: active_set.contains(&iso_weekday),
            is_today: cur == today,
            is_start_date: cur == course.start_date,
            holiday_name,
            entries: entries_by_date.remove(&cur).unwrap_or_default(),
        });
        cur += Duration::days(1);
    }

    let min_year = (today.year() - 2).min(year - 1);
    let max_year = (today.year() + 4).max(year + 2);
    let year_options: Vec<YearOption> = (min_year..=max_year)
        .map(|value| YearOption {
            value,
            selected: value == year,
        })
        .collect();

    Ok(CalendarMonthView {
        year,
        month,
        month_label: format!("{} {}", tr.month_name(month), year),
        prev_year,
        prev_month,
        next_year,
        next_month,
        year_options,
        days,
    })
}

async fn fetch_course_subjects_split(
    pool: &PgPool,
    course_id: i32,
) -> Result<(Vec<CourseSubjectProgress>, Vec<Subject>, Vec<Subject>), AppError> {
    let linked = sqlx::query_as::<_, CourseSubjectProgress>(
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
    .fetch_all(pool)
    .await?;

    let linked_ids: HashSet<i64> = linked.iter().map(|s| s.subject_id).collect();

    let all_subjects = sqlx::query_as::<_, Subject>(
        "SELECT id, name, description, default_hours, category
         FROM subjects
         ORDER BY
           CASE category
             WHEN 'CLASSROOM' THEN 1
             WHEN 'STAGE' THEN 2
             WHEN 'ORIENTAMENTO' THEN 3
             WHEN 'STARTUP' THEN 4
             ELSE 5
           END,
           name ASC",
    )
    .fetch_all(pool)
    .await?;

    let available = all_subjects
        .iter()
        .filter(|s| !linked_ids.contains(&i64::from(s.id)))
        .cloned()
        .collect();

    Ok((linked, available, all_subjects))
}

async fn fetch_enrollments_split(
    pool: &PgPool,
    course_id: i32,
) -> Result<(Vec<Student>, Vec<Student>), AppError> {
    let enrolled = sqlx::query_as::<_, Student>(
        "SELECT s.id, s.first_name, s.last_name, s.email, s.phone
         FROM students s
         JOIN enrollments e ON e.student_id = s.id
         WHERE e.course_id = $1
         ORDER BY s.last_name, s.first_name, s.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let enrolled_ids: HashSet<i32> = enrolled.iter().map(|s| s.id).collect();

    let all_students = sqlx::query_as::<_, Student>(
        "SELECT id, first_name, last_name, email, phone
         FROM students
         ORDER BY last_name, first_name, id",
    )
    .fetch_all(pool)
    .await?;

    let available = all_students
        .into_iter()
        .filter(|s| !enrolled_ids.contains(&s.id))
        .collect();

    Ok((enrolled, available))
}

async fn fetch_host_companies_split(
    pool: &PgPool,
    course_id: i32,
) -> Result<(Vec<CourseHostCompanyView>, Vec<HostCompany>), AppError> {
    let linked = sqlx::query_as::<_, CourseHostCompanyView>(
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
    .fetch_all(pool)
    .await?;

    let linked_ids: HashSet<i64> = linked.iter().map(|c| c.host_company_id).collect();

    let all_companies = sqlx::query_as::<_, HostCompany>(
        "SELECT id, name, description
         FROM host_companies
         ORDER BY name ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;

    let available = all_companies
        .into_iter()
        .filter(|c| !linked_ids.contains(&c.id))
        .collect();

    Ok((linked, available))
}

// --- Route Handlers ---

async fn dashboard_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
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
         ORDER BY c.id ASC",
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

    let classroom_names: HashMap<i32, String> = classrooms
        .iter()
        .map(|c| (c.id, c.name.clone()))
        .collect();

    let missing_rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT cs.course_id, COUNT(*) AS missing_count
         FROM course_subjects cs
         JOIN subjects s ON s.id = cs.subject_id
         LEFT JOIN (
             SELECT subject_id, COUNT(*) AS emp_count
             FROM employee_subjects
             GROUP BY subject_id
         ) es ON es.subject_id = cs.subject_id
         WHERE UPPER(s.category) <> 'STAGE'
           AND COALESCE(es.emp_count, 0) = 0
         GROUP BY cs.course_id",
    )
    .fetch_all(&state.pool)
    .await?;

    let missing_by_course: HashMap<i32, usize> = missing_rows
        .into_iter()
        .map(|(cid, cnt)| (cid as i32, cnt as usize))
        .collect();

    let subject_over_rows: Vec<(i32, Decimal)> = sqlx::query_as(
        "SELECT
             cs.course_id::INT AS course_id,
             COALESCE(
                 SUM(GREATEST(COALESCE(se_agg.scheduled_hours, 0) - cs.required_hours, 0)),
                 0
             ) AS subject_over_hours
         FROM course_subjects cs
         LEFT JOIN (
             SELECT course_id, subject_id, SUM(hours_count) AS scheduled_hours
             FROM schedule_entries
             GROUP BY course_id, subject_id
         ) se_agg ON se_agg.course_id = cs.course_id AND se_agg.subject_id = cs.subject_id
         GROUP BY cs.course_id",
    )
    .fetch_all(&state.pool)
    .await?;

    let subject_over_by_course: HashMap<i32, Decimal> = subject_over_rows.into_iter().collect();

    let total_courses_count = courses.len();
    let mut morning_courses_count = 0_usize;
    let mut afternoon_courses_count = 0_usize;

    let mut parent_course_options: Vec<CourseOption> = Vec::new();
    let mut top_level_cards: Vec<(i32, CourseCardView)> = Vec::new();
    let mut children_by_parent: HashMap<i64, Vec<CourseCardView>> = HashMap::new();

    for c in courses {
        match c.session_type {
            SessionType::Morning => morning_courses_count += 1,
            SessionType::Afternoon => afternoon_courses_count += 1,
        }

        if c.parent_course_id.is_none() {
            parent_course_options.push(CourseOption {
                id: c.id,
                name: c.name.clone(),
            });
        }

        let projection = calculate_projected_end_date(
            &state.pool,
            c.start_date,
            c.total_hours,
            c.daily_hours,
            &c.active_weekdays,
        )
        .await?;

        let classroom_name = c
            .classroom_id
            .and_then(|id| classroom_names.get(&id).cloned())
            .unwrap_or_else(|| tr.t("common.unassigned").to_string());

        let progress_pct = compute_progress_pct(c.scheduled_hours, c.total_hours);
        let (classroom_hours_str, classroom_hours_display) =
            format_classroom_hours(c.classroom_hours);
        let track_tag = tr.track_tag(&c.name, c.parent_course_id, c.session_type);
        let color_code = resolve_course_color(c.color_code.as_deref(), c.session_type);

        let course_over = (c.scheduled_hours - c.total_hours).max(Decimal::ZERO);
        let subject_over = subject_over_by_course
            .get(&c.id)
            .copied()
            .unwrap_or(Decimal::ZERO);
        let is_over_scheduled = course_over > Decimal::ZERO || subject_over > Decimal::ZERO;
        let over_hours_display = format_hours_2dp(course_over.max(subject_over));

        let card = CourseCardView {
            id: c.id,
            name: c.name,
            description: c.description.unwrap_or_default(),
            session_label: tr.session_label(c.session_type),
            session_type_value: session_type_value(c.session_type),
            daily_start_time: c.daily_start_time.format("%H:%M").to_string(),
            daily_hours: c.daily_hours,
            classroom_id_str: c.classroom_id.map(|id| id.to_string()).unwrap_or_default(),
            classroom_name,
            start_date: c.start_date.format("%Y-%m-%d").to_string(),
            projected_end_date: projection.projected_end_date.format("%Y-%m-%d").to_string(),
            weekdays_label: tr.format_weekdays(&c.active_weekdays),
            active_weekdays_csv: format_weekdays_csv(&c.active_weekdays),
            scheduled_hours: c.scheduled_hours,
            total_hours: c.total_hours,
            classroom_hours_str,
            classroom_hours_display,
            stage_hours: c.stage_hours,
            remaining_hours: c.remaining_hours,
            progress_pct,
            parent_course_id_str: c
                .parent_course_id
                .map(|pid| pid.to_string())
                .unwrap_or_default(),
            color_code,
            track_tag,
            missing_teachers_count: missing_by_course.get(&c.id).copied().unwrap_or(0),
            is_over_scheduled,
            over_hours_display,
        };

        if let Some(pid) = c.parent_course_id {
            children_by_parent.entry(pid).or_default().push(card);
        } else {
            top_level_cards.push((c.id, card));
        }
    }

    let mut project_groups: Vec<CourseProjectGroup> = Vec::new();
    let mut standalone_courses: Vec<CourseCardView> = Vec::new();

    for (main_id, main_card) in top_level_cards {
        if let Some(mut tracks) = children_by_parent.remove(&i64::from(main_id)) {
            let group_total_hours = main_card.total_hours
                + tracks.iter().map(|t| t.total_hours).sum::<Decimal>();
            let title = main_card.name.clone();
            let color_code = main_card.color_code.clone();
            let tracks_count = tracks.len();
            let mut cards = Vec::with_capacity(1 + tracks_count);
            cards.push(main_card);
            cards.append(&mut tracks);
            project_groups.push(CourseProjectGroup {
                title,
                color_code,
                tracks_count,
                group_total_hours,
                cards,
            });
        } else {
            standalone_courses.push(main_card);
        }
    }

    for (_, mut orphans) in children_by_parent {
        standalone_courses.append(&mut orphans);
    }

    let today = Local::now().date_naive().format("%Y-%m-%d").to_string();

    Ok(HtmlTemplate(DashboardTemplate {
        active_nav: "courses",
        current_user,
        tr,
        today,
        total_courses_count,
        morning_courses_count,
        afternoon_courses_count,
        project_groups,
        standalone_courses,
        parent_course_options,
        classrooms,
    }))
}

async fn course_calendar_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
    Query(query): Query<CalendarQuery>,
) -> Result<impl IntoResponse, AppError> {
    let course = fetch_course_row(&state.pool, course_id).await?;
    let header = build_course_header(&state.pool, &course, tr).await?;

    let (year, month) = query.resolve(course.start_date);
    let cal = build_calendar_month(&state.pool, &course, year, month, tr).await?;

    let (linked_subjects, available_subjects, all_subjects) =
        fetch_course_subjects_split(&state.pool, course_id).await?;

    let modal_subjects: Vec<ModalSubjectOption> = if !linked_subjects.is_empty() {
        linked_subjects
            .iter()
            .map(|s| ModalSubjectOption {
                id: s.subject_id,
                name: s.subject_name.clone(),
                category: s.category.clone(),
            })
            .collect()
    } else {
        all_subjects
            .iter()
            .map(|s| ModalSubjectOption {
                id: i64::from(s.id),
                name: s.name.clone(),
                category: s.category.clone(),
            })
            .collect()
    };

    let classrooms = sqlx::query_as::<_, Classroom>(
        "SELECT id, name, capacity, location
         FROM classrooms
         ORDER BY name, id",
    )
    .fetch_all(&state.pool)
    .await?;

    let parent_course_options = sqlx::query_as::<_, CourseOption>(
        "SELECT id, name FROM courses WHERE parent_course_id IS NULL ORDER BY id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let employees_raw = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         ORDER BY last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let emp_subj_links: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT employee_id, subject_id FROM employee_subjects ORDER BY subject_id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut emp_subj_map: HashMap<i64, Vec<String>> = HashMap::new();
    for (eid, sid) in emp_subj_links {
        emp_subj_map.entry(eid).or_default().push(sid.to_string());
    }

    let bulk_employees: Vec<BulkEmployeeOption> = employees_raw
        .into_iter()
        .map(|e| {
            let subject_ids_csv = emp_subj_map
                .remove(&i64::from(e.id))
                .map(|v| v.join(","))
                .unwrap_or_default();
            BulkEmployeeOption {
                id: e.id,
                full_name: format!("{} {}", e.first_name, e.last_name),
                role_function: e.role_function,
                subject_ids_csv,
            }
        })
        .collect();

    let (enrolled_students, available_students) =
        fetch_enrollments_split(&state.pool, course_id).await?;
    let (linked_host_companies, available_host_companies) =
        fetch_host_companies_split(&state.pool, course_id).await?;

    Ok(HtmlTemplate(CourseCalendarTemplate {
        active_nav: "courses",
        current_user,
        tr,
        course_id,
        header,
        cal,
        modal_subjects,
        bulk_employees,
        linked_subjects,
        available_subjects,
        classrooms,
        parent_course_options,
        enrolled_students,
        available_students,
        linked_host_companies,
        available_host_companies,
    }))
}

async fn course_header_partial(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
) -> Result<impl IntoResponse, AppError> {
    let course = fetch_course_row(&state.pool, course_id).await?;
    let header = build_course_header(&state.pool, &course, tr).await?;
    Ok(HtmlTemplate(CourseHeaderPartialTemplate { tr, header }))
}

async fn course_calendar_partial(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
    Query(query): Query<CalendarQuery>,
) -> Result<impl IntoResponse, AppError> {
    let course = fetch_course_row(&state.pool, course_id).await?;
    let (year, month) = query.resolve(course.start_date);
    let cal = build_calendar_month(&state.pool, &course, year, month, tr).await?;
    Ok(HtmlTemplate(CourseCalendarGridPartialTemplate {
        tr,
        course_id,
        cal,
    }))
}

async fn course_subjects_partial(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
) -> Result<impl IntoResponse, AppError> {
    let _course = fetch_course_row(&state.pool, course_id).await?;
    let (linked_subjects, available_subjects, _) =
        fetch_course_subjects_split(&state.pool, course_id).await?;
    Ok(HtmlTemplate(CourseSubjectsPartialTemplate {
        tr,
        course_id,
        linked_subjects,
        available_subjects,
    }))
}

async fn course_enrollments_partial(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
) -> Result<impl IntoResponse, AppError> {
    let _course = fetch_course_row(&state.pool, course_id).await?;
    let (enrolled_students, available_students) =
        fetch_enrollments_split(&state.pool, course_id).await?;
    Ok(HtmlTemplate(CourseEnrollmentsPartialTemplate {
        tr,
        course_id,
        enrolled_students,
        available_students,
    }))
}

async fn course_host_companies_partial(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
) -> Result<impl IntoResponse, AppError> {
    let _course = fetch_course_row(&state.pool, course_id).await?;
    let (linked_host_companies, available_host_companies) =
        fetch_host_companies_split(&state.pool, course_id).await?;
    Ok(HtmlTemplate(CourseHostCompaniesPartialTemplate {
        tr,
        course_id,
        linked_host_companies,
        available_host_companies,
    }))
}

async fn school_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
    let school = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language
         FROM school_settings
         ORDER BY id ASC
         LIMIT 1",
    )
    .fetch_optional(&state.pool)
    .await?
    .unwrap_or(SchoolSettings {
        id: 0,
        name: String::new(),
        legal_representative: None,
        accreditation_code: None,
        accreditation_details: None,
        address: None,
        postal_code: None,
        city: None,
        province: None,
        phone: None,
        fax: None,
        email: None,
        default_language: "it".to_string(),
    });

    let host_companies = sqlx::query_as::<_, HostCompany>(
        "SELECT id, name, description
         FROM host_companies
         ORDER BY name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(HtmlTemplate(SchoolPageTemplate {
        active_nav: "school",
        current_user,
        tr,
        school,
        host_companies,
    }))
}

#[derive(Debug, FromRow)]
struct EmployeeSubjectJoinRow {
    employee_id: i64,
    subject_id: i64,
    subject_name: String,
}

async fn employees_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
    let employees_raw = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         ORDER BY employment_type ASC, last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let all_subjects = sqlx::query_as::<_, Subject>(
        "SELECT id, name, description, default_hours, category
         FROM subjects
         ORDER BY
           CASE category
             WHEN 'CLASSROOM' THEN 1
             WHEN 'STAGE' THEN 2
             WHEN 'ORIENTAMENTO' THEN 3
             WHEN 'STARTUP' THEN 4
             ELSE 5
           END,
           name ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let links = sqlx::query_as::<_, EmployeeSubjectJoinRow>(
        "SELECT es.employee_id, es.subject_id, s.name AS subject_name
         FROM employee_subjects es
         JOIN subjects s ON s.id = es.subject_id
         ORDER BY s.name ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut subjects_by_emp: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    for l in links {
        subjects_by_emp
            .entry(l.employee_id)
            .or_default()
            .push((l.subject_id, l.subject_name));
    }

    let employees = employees_raw
        .into_iter()
        .map(|employee| {
            let list = subjects_by_emp
                .remove(&i64::from(employee.id))
                .unwrap_or_default();
            let subject_ids_csv = list
                .iter()
                .map(|(sid, _)| sid.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let linked_subjects = list
                .into_iter()
                .map(|(_, name)| EmployeeSubjectBadge { name })
                .collect();
            EmployeeRowView {
                employee,
                linked_subjects,
                subject_ids_csv,
            }
        })
        .collect();

    Ok(HtmlTemplate(EmployeesPageTemplate {
        active_nav: "employees",
        current_user,
        tr,
        employees,
        all_subjects,
    }))
}

async fn subjects_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
    let subjects = sqlx::query_as::<_, Subject>(
        "SELECT id, name, description, default_hours, category
         FROM subjects
         ORDER BY
           CASE category
             WHEN 'CLASSROOM' THEN 1
             WHEN 'STAGE' THEN 2
             WHEN 'ORIENTAMENTO' THEN 3
             WHEN 'STARTUP' THEN 4
             ELSE 5
           END,
           id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(HtmlTemplate(SubjectsPageTemplate {
        active_nav: "subjects",
        current_user,
        tr,
        subjects,
    }))
}

async fn classrooms_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
    let classrooms = sqlx::query_as::<_, Classroom>(
        "SELECT id, name, capacity, location
         FROM classrooms
         ORDER BY name, id",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(HtmlTemplate(ClassroomsPageTemplate {
        active_nav: "classrooms",
        current_user,
        tr,
        classrooms,
    }))
}

async fn students_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
    let students = sqlx::query_as::<_, Student>(
        "SELECT id, first_name, last_name, email, phone
         FROM students
         ORDER BY last_name, first_name, id",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(HtmlTemplate(StudentsPageTemplate {
        active_nav: "students",
        current_user,
        tr,
        students,
    }))
}

async fn holidays_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
    let rows = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring
         FROM holidays
         ORDER BY is_recurring DESC, year ASC NULLS FIRST, month ASC, day ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let holidays = rows
        .into_iter()
        .map(|h| {
            let date_label = if h.is_recurring {
                match (h.end_day, h.end_month) {
                    (Some(ed), Some(em)) => {
                        format!("{:02}-{:02} – {:02}-{:02}", h.day, h.month, ed, em)
                    }
                    _ => format!("{:02}-{:02}", h.day, h.month),
                }
            } else {
                let sy = h.year.unwrap_or(0);
                match (h.end_day, h.end_month) {
                    (Some(ed), Some(em)) => {
                        let ey = h.end_year.unwrap_or(sy);
                        format!("{:02}-{:02}-{:04} – {:02}-{:02}-{:04}", h.day, h.month, sy, ed, em, ey)
                    }
                    _ => format!("{:02}-{:02}-{:04}", h.day, h.month, sy),
                }
            };
            let year_str = h.year.map(|y| y.to_string()).unwrap_or_default();
            let end_day_str = h.end_day.map(|v| v.to_string()).unwrap_or_default();
            let end_month_str = h.end_month.map(|v| v.to_string()).unwrap_or_default();
            let end_year_str = h.end_year.map(|v| v.to_string()).unwrap_or_default();

            let recurrence_label = if h.is_recurring {
                tr.t("common.every_year").to_string()
            } else {
                match (h.year, h.end_year) {
                    (Some(sy), Some(ey)) if ey != sy => format!("{sy}–{ey}"),
                    (Some(sy), _) => sy.to_string(),
                    _ => String::new(),
                }
            };

            HolidayRowView {
                id: h.id,
                name: h.name,
                day: h.day,
                month: h.month,
                date_label,
                year_str,
                end_day_str,
                end_month_str,
                end_year_str,
                is_recurring: h.is_recurring,
                recurrence_label,
            }
        })
        .collect();

    let current_year = Local::now().date_naive().year();

    Ok(HtmlTemplate(HolidaysPageTemplate {
        active_nav: "holidays",
        current_user,
        tr,
        current_year,
        holidays,
    }))
}

fn parse_opt_i32(val: &Option<String>) -> Option<i32> {
    val.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i32>().ok())
}

fn parse_year_month(val: Option<&str>) -> Option<(i32, u32)> {
    let s = val?.trim();
    let (y_str, m_str) = s.split_once('-')?;
    let year: i32 = y_str.parse().ok()?;
    let month: u32 = m_str.parse().ok()?;
    if (1..=12).contains(&month) && (1970..=2200).contains(&year) {
        Some((year, month))
    } else {
        None
    }
}

fn normalize_session_filter(val: &Option<String>) -> (&'static str, Option<&'static str>) {
    match val.as_deref().map(str::trim).map(str::to_uppercase).as_deref() {
        Some("MORNING") => ("MORNING", Some("MORNING")),
        Some("AFTERNOON") => ("AFTERNOON", Some("AFTERNOON")),
        _ => ("ALL", None),
    }
}

async fn resolve_master_month(
    pool: &PgPool,
    month_param: Option<&str>,
) -> Result<(i32, u32), AppError> {
    if let Some(ym) = parse_year_month(month_param) {
        return Ok(ym);
    }

    let today = Local::now().date_naive();
    let cur_first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)
        .ok_or_else(|| AppError::Internal("Failed to resolve current month.".to_string()))?;
    let (ny, nm) = if today.month() == 12 {
        (today.year() + 1, 1)
    } else {
        (today.year(), today.month() + 1)
    };
    let cur_last = NaiveDate::from_ymd_opt(ny, nm, 1)
        .ok_or_else(|| AppError::Internal("Failed to resolve next month.".to_string()))?
        - Duration::days(1);

    let has_current: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM schedule_entries WHERE lesson_date >= $1 AND lesson_date <= $2)",
    )
    .bind(cur_first)
    .bind(cur_last)
    .fetch_one(pool)
    .await?;

    if has_current {
        return Ok((today.year(), today.month()));
    }

    let earliest: Option<NaiveDate> =
        sqlx::query_scalar("SELECT MIN(lesson_date) FROM schedule_entries")
            .fetch_one(pool)
            .await?;

    match earliest {
        Some(d) => Ok((d.year(), d.month())),
        None => Ok((today.year(), today.month())),
    }
}

#[derive(Debug, FromRow)]
struct MasterScheduleRow {
    course_id: i32,
    course_name: String,
    course_color: Option<String>,
    course_session_type: SessionType,
    employee_name: String,
    employee_color: String,
    subject_name: String,
    classroom_name: String,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
}

async fn build_master_calendar(
    pool: &PgPool,
    query: &MasterCalendarQuery,
    tr: I18n,
) -> Result<MasterCalendarMonthView, AppError> {
    let (year, month) = if let (Some(jy), Some(jm)) = (query.jump_year, query.jump_month) {
        if (1..=12).contains(&jm) && (1970..=2200).contains(&jy) {
            (jy, jm)
        } else {
            resolve_master_month(pool, query.month.as_deref()).await?
        }
    } else {
        resolve_master_month(pool, query.month.as_deref()).await?
    };
    let course_id = parse_opt_i32(&query.course_id);
    let classroom_id = parse_opt_i32(&query.classroom_id);
    let employee_id = parse_opt_i32(&query.employee_id);
    let (_, session_sql) = normalize_session_filter(&query.session);

    let first_of_month = NaiveDate::from_ymd_opt(year, month, 1)
        .ok_or_else(|| AppError::BadRequest("Invalid calendar month.".to_string()))?;

    let (prev_year, prev_month) = if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    };
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };

    let first_of_next = NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .ok_or_else(|| AppError::Internal("Failed to compute next month.".to_string()))?;
    let last_of_month = first_of_next - Duration::days(1);

    let start_offset = first_of_month.weekday().num_days_from_monday() as i64;
    let end_offset = 6 - (last_of_month.weekday().num_days_from_monday() as i64);
    let grid_start = first_of_month - Duration::days(start_offset);
    let grid_end = last_of_month + Duration::days(end_offset);

    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring
         FROM holidays
         WHERE is_recurring = TRUE
            OR (year <= $2 AND COALESCE(end_year, year) >= $1)
         ORDER BY is_recurring DESC, id ASC",
    )
    .bind(grid_start.year())
    .bind(grid_end.year())
    .fetch_all(pool)
    .await?;

    let rows = sqlx::query_as::<_, MasterScheduleRow>(
        "SELECT
             se.course_id,
             c.name AS course_name,
             c.color_code AS course_color,
             c.session_type AS course_session_type,
             e.first_name || ' ' || e.last_name AS employee_name,
             e.color_code AS employee_color,
             s.name AS subject_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN employees e ON e.id = se.employee_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.lesson_date >= $1
           AND se.lesson_date <= $2
           AND ($3::INT IS NULL OR se.course_id = $3)
           AND ($4::INT IS NULL OR se.classroom_id = $4)
           AND ($5::INT IS NULL OR se.employee_id = $5)
           AND ($6::TEXT IS NULL OR c.session_type::TEXT = $6)
         ORDER BY se.lesson_date ASC, se.start_time ASC, cl.name ASC, se.id ASC",
    )
    .bind(grid_start)
    .bind(grid_end)
    .bind(course_id)
    .bind(classroom_id)
    .bind(employee_id)
    .bind(session_sql)
    .fetch_all(pool)
    .await?;

    let mut total_lessons: usize = 0;
    let mut total_hours = Decimal::ZERO;
    let mut active_day_set: HashSet<NaiveDate> = HashSet::new();
    let mut entries_by_date: HashMap<NaiveDate, Vec<MasterEntryChip>> = HashMap::new();

    for r in rows {
        if r.lesson_date.year() == year && r.lesson_date.month() == month {
            total_lessons += 1;
            total_hours += r.hours_count;
            active_day_set.insert(r.lesson_date);
        }
        let course_short = abbreviate_course_name(&r.course_name);
        let course_color =
            resolve_course_color(r.course_color.as_deref(), r.course_session_type);
        entries_by_date
            .entry(r.lesson_date)
            .or_default()
            .push(MasterEntryChip {
                course_id: r.course_id,
                course_name: r.course_name,
                course_short,
                course_color,
                subject_name: r.subject_name,
                classroom_name: r.classroom_name,
                employee_name: r.employee_name,
                employee_color: r.employee_color,
                start_time: r.start_time.format("%H:%M").to_string(),
                end_time: r.end_time.format("%H:%M").to_string(),
                hours_count: r.hours_count,
            });
    }

    let today = Local::now().date_naive();
    let mut days = Vec::new();
    let mut holland_left = Vec::new();
    let mut holland_right = Vec::new();
    let mut cur = grid_start;
    while cur <= grid_end {
        let iso_weekday = cur.weekday().number_from_monday();
        let matching_holidays: Vec<&str> = holidays
            .iter()
            .filter(|h| h.matches_date(cur))
            .map(|h| h.name.as_str())
            .collect();

        let in_current_month = cur.year() == year && cur.month() == month;
        let day_view = MasterCalendarDayView {
            day_number: cur.day(),
            weekday_short: tr.weekday_short(cur.weekday()),
            in_current_month,
            is_weekend: iso_weekday >= 6,
            is_sunday: iso_weekday == 7,
            is_today: cur == today,
            holiday_name: matching_holidays.join(" / "),
            entries: entries_by_date.remove(&cur).unwrap_or_default(),
        };
        if in_current_month {
            if day_view.day_number <= 16 {
                holland_left.push(day_view.clone());
            } else {
                holland_right.push(day_view.clone());
            }
        }
        days.push(day_view);
        cur += Duration::days(1);
    }

    let min_year = (today.year() - 2).min(year - 1);
    let max_year = (today.year() + 4).max(year + 2);
    let year_options: Vec<YearOption> = (min_year..=max_year)
        .map(|value| YearOption {
            value,
            selected: value == year,
        })
        .collect();

    let layout = normalize_master_layout(query.layout.as_deref());
    let entry_order = normalize_entry_order(query.entry_order.as_deref());

    Ok(MasterCalendarMonthView {
        year,
        month,
        month_ym: format!("{year:04}-{month:02}"),
        prev_ym: format!("{prev_year:04}-{prev_month:02}"),
        next_ym: format!("{next_year:04}-{next_month:02}"),
        month_label: format!("{} {}", tr.month_name(month), year),
        total_lessons,
        total_hours,
        active_days: active_day_set.len(),
        year_options,
        days,
        holland_left,
        holland_right,
        layout,
        entry_order,
        is_single_course: course_id.is_some(),
    })
}

fn normalize_master_layout(val: Option<&str>) -> &'static str {
    match val.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("holland") => "holland",
        _ => "grid",
    }
}

fn normalize_entry_order(val: Option<&str>) -> &'static str {
    match val.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("staff_first") => "staff_first",
        _ => "subject_first",
    }
}

async fn master_calendar_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<MasterCalendarQuery>,
) -> Result<impl IntoResponse, AppError> {
    let cal = build_master_calendar(&state.pool, &query, tr).await?;

    let courses = sqlx::query_as::<_, CourseOption>(
        "SELECT id, name FROM courses ORDER BY session_type ASC, name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let classrooms = sqlx::query_as::<_, Classroom>(
        "SELECT id, name, capacity, location FROM classrooms ORDER BY name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let employees = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         ORDER BY last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let (selected_session, _) = normalize_session_filter(&query.session);
    let selected_layout = cal.layout;
    let selected_entry_order = cal.entry_order;

    Ok(HtmlTemplate(MasterCalendarPageTemplate {
        active_nav: "calendar",
        current_user,
        tr,
        cal,
        courses,
        classrooms,
        employees,
        selected_course_id: parse_opt_i32(&query.course_id).unwrap_or(0),
        selected_classroom_id: parse_opt_i32(&query.classroom_id).unwrap_or(0),
        selected_employee_id: parse_opt_i32(&query.employee_id).unwrap_or(0),
        selected_session: selected_session.to_string(),
        selected_layout,
        selected_entry_order,
    }))
}

async fn master_calendar_grid_partial(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<MasterCalendarQuery>,
) -> Result<impl IntoResponse, AppError> {
    let cal = build_master_calendar(&state.pool, &query, tr).await?;
    Ok(HtmlTemplate(MasterCalendarGridPartialTemplate { tr, cal }))
}

fn abbreviate_course_name(name: &str) -> String {
    let compact = name
        .replace("Sportello Orientamento - ", "Orient. - ")
        .replace("Laboratorio Start-Up Aziendale - ", "Start-Up - ");
    let chars: Vec<char> = compact.chars().collect();
    if chars.len() > 16 {
        let truncated: String = chars[..15].iter().collect();
        format!(
            "{}.",
            truncated.trim_end_matches(|c: char| c.is_whitespace() || c == '.' || c == '-')
        )
    } else {
        compact
    }
}

fn filter_master_calendar_for_course(
    base: &MasterCalendarMonthView,
    course_id: i32,
) -> MasterCalendarMonthView {
    let mut total_lessons: usize = 0;
    let mut total_hours = Decimal::ZERO;
    let mut active_days: usize = 0;

    let filter_day = |d: &MasterCalendarDayView| -> MasterCalendarDayView {
        let entries: Vec<MasterEntryChip> = d
            .entries
            .iter()
            .filter(|e| e.course_id == course_id)
            .cloned()
            .collect();
        MasterCalendarDayView {
            day_number: d.day_number,
            weekday_short: d.weekday_short,
            in_current_month: d.in_current_month,
            is_weekend: d.is_weekend,
            is_sunday: d.is_sunday,
            is_today: d.is_today,
            holiday_name: d.holiday_name.clone(),
            entries,
        }
    };

    let days: Vec<MasterCalendarDayView> = base
        .days
        .iter()
        .map(|d| {
            let fd = filter_day(d);
            if fd.in_current_month && !fd.entries.is_empty() {
                active_days += 1;
                for e in &fd.entries {
                    total_lessons += 1;
                    total_hours += e.hours_count;
                }
            }
            fd
        })
        .collect();

    let holland_left: Vec<MasterCalendarDayView> =
        base.holland_left.iter().map(filter_day).collect();
    let holland_right: Vec<MasterCalendarDayView> =
        base.holland_right.iter().map(filter_day).collect();

    MasterCalendarMonthView {
        year: base.year,
        month: base.month,
        month_ym: base.month_ym.clone(),
        prev_ym: base.prev_ym.clone(),
        next_ym: base.next_ym.clone(),
        month_label: base.month_label.clone(),
        total_lessons,
        total_hours,
        active_days,
        year_options: Vec::new(),
        days,
        holland_left,
        holland_right,
        layout: base.layout,
        entry_order: base.entry_order,
        is_single_course: true,
    }
}

fn normalize_orientation(val: Option<&str>, default_portrait: bool) -> &'static str {
    match val.map(str::trim).map(str::to_lowercase).as_deref() {
        Some("portrait") => "portrait",
        Some("landscape") => "landscape",
        _ if default_portrait => "portrait",
        _ => "landscape",
    }
}

#[derive(Debug, FromRow)]
struct CourseLegendRow {
    id: i32,
    name: String,
    session_type: SessionType,
    color_code: Option<String>,
}

async fn master_calendar_print_page(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<MasterCalendarPrintQuery>,
) -> Result<impl IntoResponse, AppError> {
    let layout = normalize_master_layout(query.layout.as_deref());
    let entry_order = normalize_entry_order(query.entry_order.as_deref());

    let mc_query = MasterCalendarQuery {
        month: query.month.clone(),
        jump_year: None,
        jump_month: None,
        course_id: query.course_id.clone(),
        classroom_id: query.classroom_id.clone(),
        employee_id: query.employee_id.clone(),
        session: query.session.clone(),
        layout: Some(layout.to_string()),
        entry_order: Some(entry_order.to_string()),
    };

    let cal = build_master_calendar(&state.pool, &mc_query, tr).await?;
    let week_rows = (cal.days.len() / 7).max(1);

    let is_holland = layout == "holland";
    let orientation = normalize_orientation(query.orientation.as_deref(), is_holland);
    let compact = parse_bool_flag(&query.compact);
    let page_per_course_requested = parse_bool_flag(&query.page_per_course);

    let school = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language
         FROM school_settings
         ORDER BY id ASC
         LIMIT 1",
    )
    .fetch_optional(&state.pool)
    .await?
    .unwrap_or(SchoolSettings {
        id: 0,
        name: String::new(),
        legal_representative: None,
        accreditation_code: None,
        accreditation_details: None,
        address: None,
        postal_code: None,
        city: None,
        province: None,
        phone: None,
        fax: None,
        email: None,
        default_language: "it".to_string(),
    });
    let school_full_address = format_school_address(&school);

    let course_rows = sqlx::query_as::<_, CourseLegendRow>(
        "SELECT id, name, session_type, color_code
         FROM courses
         ORDER BY COALESCE(parent_course_id, id) ASC, parent_course_id NULLS FIRST, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let courses: Vec<CourseOption> = course_rows
        .iter()
        .map(|c| CourseOption {
            id: c.id,
            name: c.name.clone(),
        })
        .collect();

    let classrooms = sqlx::query_as::<_, Classroom>(
        "SELECT id, name, capacity, location FROM classrooms ORDER BY name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let employees = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         ORDER BY last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let selected_course_id = parse_opt_i32(&query.course_id).unwrap_or(0);
    let selected_classroom_id = parse_opt_i32(&query.classroom_id).unwrap_or(0);
    let selected_employee_id = parse_opt_i32(&query.employee_id).unwrap_or(0);
    let (selected_session, _) = normalize_session_filter(&query.session);

    let is_single_course = selected_course_id > 0;
    let is_all_courses = !is_single_course;
    let page_per_course = is_all_courses && page_per_course_requested;
    let scope_title = if is_single_course {
        course_rows
            .iter()
            .find(|c| c.id == selected_course_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| tr.t("master.course").to_string())
    } else {
        tr.t("master.all_courses").to_string()
    };

    let mut sub_parts: Vec<String> = Vec::new();
    if selected_session != "ALL" {
        let sess_label = if selected_session == "MORNING" {
            tr.t("common.morning")
        } else {
            tr.t("common.afternoon")
        };
        sub_parts.push(format!("{}: {sess_label}", tr.t("master.session")));
    }
    if selected_classroom_id > 0 {
        if let Some(r) = classrooms.iter().find(|r| r.id == selected_classroom_id) {
            sub_parts.push(format!("{}: {}", tr.t("common.classroom"), r.name));
        }
    }
    if selected_employee_id > 0 {
        if let Some(e) = employees.iter().find(|e| e.id == selected_employee_id) {
            sub_parts.push(format!(
                "{}: {} {}",
                tr.t("emp.col_person"),
                e.first_name,
                e.last_name
            ));
        }
    }
    let filter_subtitle = sub_parts.join(" · ");

    // Build course legend for courses actually present on this poster (falling back to filtered courses if empty)
    let active_course_ids: HashSet<i32> = cal
        .days
        .iter()
        .flat_map(|d| d.entries.iter().map(|e| e.course_id))
        .collect();

    let mut legend_courses: Vec<PosterLegendItem> = course_rows
        .iter()
        .filter(|c| {
            if !active_course_ids.is_empty() {
                active_course_ids.contains(&c.id)
            } else if is_single_course {
                c.id == selected_course_id
            } else if selected_session == "MORNING" {
                c.session_type == SessionType::Morning
            } else if selected_session == "AFTERNOON" {
                c.session_type == SessionType::Afternoon
            } else {
                true
            }
        })
        .map(|c| PosterLegendItem {
            name: c.name.clone(),
            color_code: resolve_course_color(c.color_code.as_deref(), c.session_type),
        })
        .collect();

    if legend_courses.is_empty() && is_single_course {
        if let Some(c) = course_rows.iter().find(|c| c.id == selected_course_id) {
            legend_courses.push(PosterLegendItem {
                name: c.name.clone(),
                color_code: resolve_course_color(c.color_code.as_deref(), c.session_type),
            });
        }
    }

    let mut back_params = vec![format!("month={}", cal.month_ym)];
    if selected_course_id > 0 {
        back_params.push(format!("course_id={selected_course_id}"));
    }
    if selected_classroom_id > 0 {
        back_params.push(format!("classroom_id={selected_classroom_id}"));
    }
    if selected_employee_id > 0 {
        back_params.push(format!("employee_id={selected_employee_id}"));
    }
    if selected_session != "ALL" {
        back_params.push(format!("session={selected_session}"));
    }
    if layout != "grid" {
        back_params.push(format!("layout={layout}"));
    }
    if entry_order != "subject_first" {
        back_params.push(format!("entry_order={entry_order}"));
    }
    let back_url = format!("/calendar?{}", back_params.join("&"));

    let generated_at = Local::now().format("%d-%m-%Y %H:%M").to_string();

    let year = cal.year;
    let month = cal.month;
    let month_ym = cal.month_ym.clone();
    let prev_ym = cal.prev_ym.clone();
    let next_ym = cal.next_ym.clone();
    let month_label = cal.month_label.clone();
    let year_options = cal.year_options.clone();

    let sheets: Vec<PosterSheetView> = if page_per_course && !active_course_ids.is_empty() {
        course_rows
            .iter()
            .filter(|c| active_course_ids.contains(&c.id))
            .map(|c| {
                let color_code =
                    resolve_course_color(c.color_code.as_deref(), c.session_type);
                PosterSheetView {
                    scope_title: c.name.clone(),
                    cal: filter_master_calendar_for_course(&cal, c.id),
                    legend_courses: vec![PosterLegendItem {
                        name: c.name.clone(),
                        color_code,
                    }],
                }
            })
            .collect()
    } else {
        vec![PosterSheetView {
            scope_title: scope_title.clone(),
            cal,
            legend_courses,
        }]
    };

    Ok(HtmlTemplate(MasterCalendarPrintTemplate {
        tr,
        school,
        school_full_address,
        year,
        month,
        month_ym,
        prev_ym,
        next_ym,
        month_label,
        year_options,
        layout,
        entry_order,
        week_rows,
        courses,
        classrooms,
        employees,
        selected_course_id,
        selected_classroom_id,
        selected_employee_id,
        selected_session: selected_session.to_string(),
        orientation,
        compact,
        page_per_course,
        is_all_courses,
        scope_title,
        filter_subtitle,
        sheets,
        back_url,
        generated_at,
    }))
}

#[derive(Debug, FromRow)]
struct PrintScheduleDbRow {
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
    subject_id: i32,
    subject_name: String,
    subject_category: String,
    employee_id: i32,
    employee_name: String,
    classroom_name: String,
}

fn format_school_address(school: &SchoolSettings) -> String {
    let addr = school
        .address
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cap = school
        .postal_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let city = school
        .city
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let prov = school
        .province
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut locality = String::new();
    if let Some(c) = cap {
        locality.push_str(c);
    }
    if let Some(ci) = city {
        if !locality.is_empty() {
            locality.push(' ');
        }
        locality.push_str(ci);
    }
    if let Some(p) = prov {
        if !locality.is_empty() {
            locality.push(' ');
        }
        locality.push('(');
        locality.push_str(p);
        locality.push(')');
    }

    match (addr, locality.is_empty()) {
        (Some(a), false) => format!("{a} — {locality}"),
        (Some(a), true) => a.to_string(),
        (None, false) => locality,
        (None, true) => String::new(),
    }
}

fn normalize_course_print_group(raw: Option<&str>) -> &'static str {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("month") => "month",
        _ => "all",
    }
}

async fn course_print_page(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
    Query(query): Query<CoursePrintQuery>,
) -> Result<impl IntoResponse, AppError> {
    let course = fetch_course_row(&state.pool, course_id).await?;
    let header = build_course_header(&state.pool, &course, tr).await?;

    let school = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language
         FROM school_settings
         ORDER BY id ASC
         LIMIT 1",
    )
    .fetch_optional(&state.pool)
    .await?
    .unwrap_or(SchoolSettings {
        id: 0,
        name: String::new(),
        legal_representative: None,
        accreditation_code: None,
        accreditation_details: None,
        address: None,
        postal_code: None,
        city: None,
        province: None,
        phone: None,
        fax: None,
        email: None,
        default_language: "it".to_string(),
    });

    let school_full_address = format_school_address(&school);

    let all_rows = sqlx::query_as::<_, PrintScheduleDbRow>(
        "SELECT
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             se.subject_id,
             s.name AS subject_name,
             s.category AS subject_category,
             se.employee_id,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name
         FROM schedule_entries se
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.course_id = $1
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .fetch_all(&state.pool)
    .await?;

    let (subjects_summary, _, _) = fetch_course_subjects_split(&state.pool, course_id).await?;

    // Collect course active years (from scheduled lessons + course start/projected end)
    let mut active_years_set: std::collections::BTreeSet<i32> = all_rows
        .iter()
        .map(|r| r.lesson_date.year())
        .collect();
    if active_years_set.is_empty() {
        active_years_set.insert(course.start_date.year());
        if let Ok(end_d) = NaiveDate::parse_from_str(&header.projected_end_date, "%Y-%m-%d") {
            active_years_set.insert(end_d.year());
        }
    }

    // Collect all subjects assigned to this course (course_subjects UNION scheduled subjects)
    let mut subject_map: HashMap<i32, String> = HashMap::new();
    for s in &subjects_summary {
        subject_map.insert(s.subject_id as i32, s.subject_name.clone());
    }
    for r in &all_rows {
        subject_map
            .entry(r.subject_id)
            .or_insert_with(|| r.subject_name.clone());
    }
    let mut subject_options: Vec<PrintFilterOption> = subject_map
        .into_iter()
        .map(|(id, name)| PrintFilterOption { id, name })
        .collect();
    subject_options.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));

    // Collect all staff assigned to this course (scheduled staff UNION qualified staff for course subjects)
    let qualified_staff: Vec<(i32, String)> = sqlx::query_as(
        "SELECT DISTINCT e.id, e.first_name || ' ' || e.last_name AS full_name
         FROM employees e
         JOIN employee_subjects es ON es.employee_id = e.id
         JOIN course_subjects cs ON cs.subject_id = es.subject_id
         WHERE cs.course_id = $1
         ORDER BY full_name ASC, e.id ASC",
    )
    .bind(course_id)
    .fetch_all(&state.pool)
    .await?;

    let mut staff_map: HashMap<i32, String> = HashMap::new();
    for (id, name) in qualified_staff {
        staff_map.insert(id, name);
    }
    for r in &all_rows {
        staff_map
            .entry(r.employee_id)
            .or_insert_with(|| r.employee_name.clone());
    }
    let mut staff_options: Vec<PrintFilterOption> = staff_map
        .into_iter()
        .map(|(id, name)| PrintFilterOption { id, name })
        .collect();
    staff_options.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));

    // Parse filters
    let group_mode = normalize_course_print_group(query.group.as_deref());
    let selected_subject_id = parse_opt_i32(&query.subject_id).unwrap_or(0);
    let selected_staff_id = parse_opt_i32(&query.staff_id).unwrap_or(0);

    // Resolve course first & last scheduled (year, month)
    let first_course_ym: (i32, u32) = all_rows
        .first()
        .map(|r| (r.lesson_date.year(), r.lesson_date.month()))
        .unwrap_or((course.start_date.year(), course.start_date.month()));

    let last_course_ym: (i32, u32) = all_rows
        .last()
        .map(|r| (r.lesson_date.year(), r.lesson_date.month()))
        .or_else(|| {
            NaiveDate::parse_from_str(&header.projected_end_date, "%Y-%m-%d")
                .ok()
                .map(|d| (d.year(), d.month()))
        })
        .unwrap_or((course.start_date.year(), course.start_date.month()));

    // Parse From month & year (default: "all" + course start year)
    let from_month_raw = query.from_month.as_deref().map(str::trim).unwrap_or("");
    let parsed_from_month: Option<u32> = from_month_raw
        .parse::<u32>()
        .ok()
        .filter(|m| (1..=12).contains(m));
    let use_from_all = parsed_from_month.is_none();
    let selected_from_month = parsed_from_month
        .map(|m| m.to_string())
        .unwrap_or_else(|| "all".to_string());
    let selected_from_year = parse_opt_i32(&query.from_year)
        .filter(|y| (1970..=2200).contains(y))
        .unwrap_or(first_course_ym.0);

    // Parse To month & year (default: "last_course_month" + course last year)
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
    let use_last_course_month = parsed_to_month.is_none();
    let selected_to_month = parsed_to_month
        .map(|m| m.to_string())
        .unwrap_or_else(|| "last_course_month".to_string());
    let selected_to_year = parse_opt_i32(&query.to_year)
        .filter(|y| (1970..=2200).contains(y))
        .unwrap_or(last_course_ym.0);

    active_years_set.insert(selected_from_year);
    active_years_set.insert(selected_to_year);

    let from_year_options: Vec<YearOption> = active_years_set
        .iter()
        .copied()
        .map(|y| YearOption {
            value: y,
            selected: y == selected_from_year,
        })
        .collect();
    let to_year_options: Vec<YearOption> = active_years_set
        .iter()
        .copied()
        .map(|y| YearOption {
            value: y,
            selected: y == selected_to_year,
        })
        .collect();

    let from_bound: Option<(i32, u32)> = parsed_from_month.map(|m| (selected_from_year, m));
    let to_bound: Option<(i32, u32)> = parsed_to_month.map(|m| (selected_to_year, m));

    let has_active_filters = !use_from_all
        || !use_last_course_month
        || selected_subject_id > 0
        || selected_staff_id > 0;

    let filtered_rows: Vec<&PrintScheduleDbRow> = all_rows
        .iter()
        .filter(|r| {
            if selected_subject_id > 0 && r.subject_id != selected_subject_id {
                return false;
            }
            if selected_staff_id > 0 && r.employee_id != selected_staff_id {
                return false;
            }
            let ym = (r.lesson_date.year(), r.lesson_date.month());
            if let Some(fb) = from_bound {
                if ym < fb {
                    return false;
                }
            }
            if let Some(tb) = to_bound {
                if ym > tb {
                    return false;
                }
            }
            true
        })
        .collect();

    let mut filtered_scheduled_hours = Decimal::ZERO;
    let mut lessons: Vec<PrintLessonRow> = Vec::with_capacity(filtered_rows.len());
    let mut month_groups: Vec<PrintMonthGroup> = Vec::new();
    let mut cur_ym: Option<(i32, u32)> = None;

    for (i, row) in filtered_rows.iter().enumerate() {
        let hrs = row.hours_count.normalize();
        filtered_scheduled_hours += row.hours_count;
        let item = PrintLessonRow {
            index: i + 1,
            date: row.lesson_date.format("%d-%m-%Y").to_string(),
            day_num: row.lesson_date.format("%d").to_string(),
            weekday: tr.weekday_short(row.lesson_date.weekday()),
            time_window: format!(
                "{}–{}",
                row.start_time.format("%H:%M"),
                row.end_time.format("%H:%M")
            ),
            hours: hrs,
            subject_name: row.subject_name.clone(),
            category: row.subject_category.clone(),
            employee_name: row.employee_name.clone(),
            classroom_name: row.classroom_name.clone(),
        };

        if group_mode == "month" {
            let ym = (row.lesson_date.year(), row.lesson_date.month());
            if cur_ym != Some(ym) {
                cur_ym = Some(ym);
                month_groups.push(PrintMonthGroup {
                    month_label: format!("{} {}", tr.month_name(ym.1), ym.0),
                    lesson_count: 0,
                    subtotal_hours: Decimal::ZERO,
                    lessons: Vec::new(),
                });
            }
            if let Some(grp) = month_groups.last_mut() {
                grp.lesson_count += 1;
                grp.subtotal_hours += row.hours_count;
                grp.lessons.push(item.clone());
            }
        }
        lessons.push(item);
    }
    for grp in &mut month_groups {
        grp.subtotal_hours = grp.subtotal_hours.normalize();
    }

    let mut csv_params: Vec<String> = Vec::new();
    if let Some(fm) = parsed_from_month {
        csv_params.push(format!("from_month={fm}"));
        csv_params.push(format!("from_year={selected_from_year}"));
    }
    if let Some(tm) = parsed_to_month {
        csv_params.push(format!("to_month={tm}"));
        csv_params.push(format!("to_year={selected_to_year}"));
    }
    if selected_subject_id > 0 {
        csv_params.push(format!("subject_id={selected_subject_id}"));
    }
    if selected_staff_id > 0 {
        csv_params.push(format!("staff_id={selected_staff_id}"));
    }
    let csv_download_url = if csv_params.is_empty() {
        format!("/api/courses/{course_id}/export/csv")
    } else {
        format!("/api/courses/{course_id}/export/csv?{}", csv_params.join("&"))
    };

    let mut total_required_hours = Decimal::ZERO;
    let mut total_subject_scheduled_hours = Decimal::ZERO;
    let mut total_subject_remaining_hours = Decimal::ZERO;

    for s in &subjects_summary {
        total_required_hours += s.required_hours;
        total_subject_scheduled_hours += s.scheduled_hours;
        total_subject_remaining_hours += s.remaining_hours;
    }

    let generated_at = Local::now().format("%d-%m-%Y %H:%M").to_string();

    Ok(HtmlTemplate(CoursePrintTemplate {
        tr,
        school,
        school_full_address,
        header,
        group_mode,
        selected_from_month,
        use_from_all,
        from_year_options,
        selected_to_month,
        use_last_course_month,
        to_year_options,
        subject_options,
        staff_options,
        selected_subject_id,
        selected_staff_id,
        has_active_filters,
        lessons,
        month_groups,
        filtered_scheduled_hours: filtered_scheduled_hours.normalize(),
        csv_download_url,
        subjects_summary,
        total_required_hours: total_required_hours.normalize(),
        total_subject_scheduled_hours: total_subject_scheduled_hours.normalize(),
        total_subject_remaining_hours: total_subject_remaining_hours.normalize(),
        generated_at,
    }))
}

#[derive(Debug, FromRow)]
struct StaffingCourseDbRow {
    id: i32,
    name: String,
    session_type: SessionType,
    parent_course_id: Option<i64>,
    color_code: Option<String>,
}

#[derive(Debug, FromRow)]
struct StaffingSubjectDbRow {
    course_id: i64,
    subject_id: i64,
    subject_name: String,
    category: String,
    required_hours: Decimal,
    scheduled_hours: Decimal,
}

#[derive(Debug, FromRow)]
struct StaffingTeacherDbRow {
    subject_id: i64,
    employee_id: i32,
    full_name: String,
    role_function: String,
    color_code: String,
}

fn parse_opt_i64(val: &Option<String>) -> Option<i64> {
    val.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok())
}

fn parse_bool_flag(val: &Option<String>) -> bool {
    matches!(
        val.as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("1" | "true" | "on" | "yes")
    )
}

async fn staffing_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<StaffingQuery>,
) -> Result<impl IntoResponse, AppError> {
    let selected_course_id = parse_opt_i32(&query.course_id).unwrap_or(0);
    let selected_employee_id = parse_opt_i64(&query.employee_id).unwrap_or(0);
    let missing_only = parse_bool_flag(&query.missing_only);
    let has_active_filters = selected_course_id > 0 || selected_employee_id > 0 || missing_only;

    let courses = sqlx::query_as::<_, StaffingCourseDbRow>(
        "SELECT id, name, session_type, parent_course_id, color_code
         FROM courses
         ORDER BY COALESCE(parent_course_id, id) ASC, parent_course_id NULLS FIRST, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let courses_options: Vec<CourseOption> = courses
        .iter()
        .map(|c| CourseOption {
            id: c.id,
            name: c.name.clone(),
        })
        .collect();

    let employees_options = sqlx::query_as::<_, StaffingEmployeeOption>(
        "SELECT id::BIGINT AS id,
                first_name || ' ' || last_name AS full_name,
                role_function
         FROM employees
         ORDER BY last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let subject_rows = sqlx::query_as::<_, StaffingSubjectDbRow>(
        "SELECT
             cs.course_id,
             cs.subject_id,
             s.name AS subject_name,
             s.category,
             cs.required_hours,
             COALESCE(se_agg.scheduled_hours, 0) AS scheduled_hours
         FROM course_subjects cs
         JOIN subjects s ON s.id = cs.subject_id
         LEFT JOIN (
             SELECT course_id, subject_id, SUM(hours_count) AS scheduled_hours
             FROM schedule_entries
             GROUP BY course_id, subject_id
         ) se_agg ON se_agg.course_id = cs.course_id AND se_agg.subject_id = cs.subject_id
         ORDER BY
           cs.course_id ASC,
           CASE s.category
             WHEN 'CLASSROOM' THEN 1
             WHEN 'STAGE' THEN 2
             WHEN 'ORIENTAMENTO' THEN 3
             WHEN 'STARTUP' THEN 4
             ELSE 5
           END,
           s.name ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let teacher_rows = sqlx::query_as::<_, StaffingTeacherDbRow>(
        "SELECT
             es.subject_id,
             e.id AS employee_id,
             e.first_name || ' ' || e.last_name AS full_name,
             e.role_function,
             e.color_code
         FROM employee_subjects es
         JOIN employees e ON e.id = es.employee_id
         ORDER BY e.last_name ASC, e.first_name ASC, e.id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut teachers_by_subject: HashMap<i64, Vec<StaffingTeacherBadge>> = HashMap::new();
    for tr_row in teacher_rows {
        teachers_by_subject
            .entry(tr_row.subject_id)
            .or_default()
            .push(StaffingTeacherBadge {
                id: i64::from(tr_row.employee_id),
                full_name: tr_row.full_name,
                role_function: tr_row.role_function,
                color_code: tr_row.color_code,
            });
    }

    let mut subjects_by_course: HashMap<i64, Vec<StaffingSubjectRow>> = HashMap::new();
    for sr in subject_rows {
        let is_stage = sr.category.eq_ignore_ascii_case("STAGE");
        let teachers = teachers_by_subject
            .get(&sr.subject_id)
            .cloned()
            .unwrap_or_default();
        let missing_teacher = !is_stage && teachers.is_empty();

        subjects_by_course
            .entry(sr.course_id)
            .or_default()
            .push(StaffingSubjectRow {
                subject_name: sr.subject_name,
                category: sr.category,
                required_hours: sr.required_hours,
                scheduled_hours: sr.scheduled_hours,
                teachers,
                missing_teacher,
                is_stage,
            });
    }

    // Identify parent project groups across the full catalog so single-course / single-employee filters keep project headings
    let parents_with_children: HashSet<i64> = courses
        .iter()
        .filter_map(|c| c.parent_course_id)
        .collect();
    let mut group_order: Vec<i64> = Vec::new();
    let mut group_meta: HashMap<i64, (String, String)> = HashMap::new();
    for c in &courses {
        if c.parent_course_id.is_none() && parents_with_children.contains(&i64::from(c.id)) {
            let gid = i64::from(c.id);
            group_order.push(gid);
            group_meta.insert(
                gid,
                (
                    c.name.clone(),
                    resolve_course_color(c.color_code.as_deref(), c.session_type),
                ),
            );
        }
    }

    // Apply course_id and employee_id filters first
    let mut filtered_cards: Vec<(Option<i64>, StaffingCourseCard)> = Vec::new();
    for c in courses {
        if selected_course_id > 0 && c.id != selected_course_id {
            continue;
        }

        let mut subjects = subjects_by_course
            .remove(&i64::from(c.id))
            .unwrap_or_default();

        if selected_employee_id > 0 {
            subjects.retain(|s| s.teachers.iter().any(|t| t.id == selected_employee_id));
            if subjects.is_empty() {
                continue;
            }
        }

        let total_subjects = subjects.len();
        let missing_count = subjects.iter().filter(|s| s.missing_teacher).count();
        let staffed_subjects = total_subjects.saturating_sub(missing_count);

        let mut total_req = Decimal::ZERO;
        let mut total_sched = Decimal::ZERO;
        let mut classroom_req = Decimal::ZERO;
        let mut stage_req = Decimal::ZERO;
        for s in &subjects {
            total_req += s.required_hours;
            total_sched += s.scheduled_hours;
            if s.is_stage {
                stage_req += s.required_hours;
            } else {
                classroom_req += s.required_hours;
            }
        }
        let hours_complete = total_req > Decimal::ZERO && total_sched >= total_req;
        let has_stage_breakdown = classroom_req > Decimal::ZERO && stage_req > Decimal::ZERO;

        let card = StaffingCourseCard {
            id: c.id,
            name: c.name.clone(),
            session_label: tr.session_label(c.session_type),
            color_code: resolve_course_color(c.color_code.as_deref(), c.session_type),
            track_tag: tr.track_tag(&c.name, c.parent_course_id, c.session_type),
            total_subjects,
            staffed_subjects,
            missing_count,
            total_required_hours: format_hours_2dp(total_req),
            total_scheduled_hours: format_hours_2dp(total_sched),
            hours_complete,
            classroom_required_hours: format_hours_2dp(classroom_req),
            stage_required_hours: format_hours_2dp(stage_req),
            has_stage_breakdown,
            subjects,
        };

        filtered_cards.push((c.parent_course_id, card));
    }

    // Counts for the toggle pills reflect the active course/employee selection
    let total_courses = filtered_cards.len();
    let courses_with_missing = filtered_cards
        .iter()
        .filter(|(_, c)| c.missing_count > 0)
        .count();

    // Apply missing_only toggle
    if missing_only {
        filtered_cards.retain(|(_, c)| c.missing_count > 0);
    }

    let total_missing_subjects: usize = filtered_cards.iter().map(|(_, c)| c.missing_count).sum();

    let mut grouped_map: HashMap<i64, Vec<StaffingCourseCard>> = HashMap::new();
    let mut standalone_courses: Vec<StaffingCourseCard> = Vec::new();

    for (parent_id, card) in filtered_cards {
        let bucket_id = parent_id.unwrap_or_else(|| i64::from(card.id));
        if group_meta.contains_key(&bucket_id) {
            grouped_map.entry(bucket_id).or_default().push(card);
        } else {
            standalone_courses.push(card);
        }
    }

    let mut project_groups: Vec<StaffingProjectGroup> = Vec::new();
    for gid in group_order {
        if let Some(group_courses) = grouped_map.remove(&gid) {
            if let Some((title, color_code)) = group_meta.get(&gid) {
                let group_missing: usize = group_courses.iter().map(|c| c.missing_count).sum();
                project_groups.push(StaffingProjectGroup {
                    title: title.clone(),
                    color_code: color_code.clone(),
                    missing_count: group_missing,
                    courses: group_courses,
                });
            }
        }
    }

    Ok(HtmlTemplate(StaffingPageTemplate {
        active_nav: "staffing",
        current_user,
        tr,
        total_courses,
        courses_with_missing,
        total_missing_subjects,
        courses_options,
        employees_options,
        selected_course_id,
        selected_employee_id,
        missing_only,
        has_active_filters,
        project_groups,
        standalone_courses,
    }))
}

// --- Employee Hours Summary (/employees/hours & CSV) ---

#[derive(Debug, Deserialize)]
struct EmployeeHoursQuery {
    employee_id: Option<String>,
    course_id: Option<String>,
    role: Option<String>,
}

pub struct EmployeeHoursBreakdownRow {
    pub course_id: i32,
    pub course_name: String,
    pub subject_name: String,
    pub subject_category: String,
    pub assigned_hours: String,
    pub used_hours: String,
    pub remaining_hours: String,
    pub remaining_status: &'static str,
    pub shared_count: usize,
}

pub struct EmployeeHoursRowView {
    pub id: i32,
    pub full_name: String,
    pub role_function: String,
    pub employment_type: String,
    pub color_code: String,
    pub assigned_hours: String,
    pub used_hours: String,
    pub remaining_hours: String,
    pub remaining_status: &'static str,
    pub utilization_label: String,
    pub utilization_pct: i32,
    pub utilization_bar_pct: i32,
    pub is_over_allocated: bool,
    pub has_shared_subjects: bool,
    pub breakdown: Vec<EmployeeHoursBreakdownRow>,
}

#[derive(Debug, FromRow)]
struct EhCourseSubjectRow {
    course_id: i32,
    course_name: String,
    subject_id: i32,
    subject_name: String,
    subject_category: String,
    required_hours: Decimal,
}

#[derive(Debug, FromRow)]
struct EhScheduledRow {
    employee_id: i32,
    course_id: i32,
    course_name: String,
    subject_id: i32,
    subject_name: String,
    subject_category: String,
    used_hours: Decimal,
}

pub struct EmployeeFilterOption {
    pub id: i32,
    pub full_name: String,
    pub role_function: String,
}

#[derive(Template)]
#[template(path = "employee_hours.html")]
struct EmployeeHoursPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    school_name: String,
    generated_at: String,
    kpi_employees: usize,
    kpi_assigned_hours: String,
    kpi_used_hours: String,
    kpi_remaining_hours: String,
    kpi_remaining_status: &'static str,
    any_shared_subjects: bool,
    rows: Vec<EmployeeHoursRowView>,
    courses_options: Vec<CourseOption>,
    employees_options: Vec<EmployeeFilterOption>,
    selected_employee_id: i32,
    selected_course_id: i32,
    selected_role: String,
    has_active_filters: bool,
    csv_export_url: String,
}

fn normalize_role_filter(raw: &Option<String>) -> &'static str {
    match raw.as_deref().map(str::trim).map(str::to_lowercase).as_deref() {
        Some("teacher") => "teacher",
        Some("tutor") => "tutor",
        Some("cooperator") => "cooperator",
        _ => "all",
    }
}

fn matches_role_filter(role_function: &str, filter: &str) -> bool {
    let rf = role_function.to_lowercase();
    let is_teacher = rf.contains("docente") || rf.contains("teacher");
    let is_tutor = rf.contains("tutor");
    match filter {
        "teacher" => is_teacher,
        "tutor" => is_tutor,
        "cooperator" => !is_teacher && !is_tutor,
        _ => true,
    }
}

fn format_hours_2dp(val: Decimal) -> String {
    format!("{:.2}", val.round_dp(2))
}

fn remaining_status_code(assigned: Decimal, used: Decimal, remaining: Decimal) -> &'static str {
    if remaining < Decimal::ZERO {
        "negative"
    } else if remaining == Decimal::ZERO {
        if assigned > Decimal::ZERO || used > Decimal::ZERO {
            "zero"
        } else {
            "none"
        }
    } else {
        "positive"
    }
}

fn csv_escape_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let escaped = field.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        field.to_string()
    }
}

struct EmployeeHoursComputed {
    rows: Vec<EmployeeHoursRowView>,
    kpi_employees: usize,
    kpi_assigned: Decimal,
    kpi_used: Decimal,
    kpi_remaining: Decimal,
    any_shared_subjects: bool,
    courses_options: Vec<CourseOption>,
    employees_options: Vec<EmployeeFilterOption>,
    selected_employee_id: i32,
    selected_course_id: i32,
    selected_role: &'static str,
    has_active_filters: bool,
}

async fn compute_employee_hours(
    pool: &PgPool,
    query: &EmployeeHoursQuery,
) -> Result<EmployeeHoursComputed, AppError> {
    let selected_employee_id = parse_opt_i32(&query.employee_id).unwrap_or(0);
    let selected_course_id = parse_opt_i32(&query.course_id).unwrap_or(0);
    let selected_role = normalize_role_filter(&query.role);
    let has_active_filters =
        selected_employee_id > 0 || selected_course_id > 0 || selected_role != "all";

    let all_employees = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         ORDER BY last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(pool)
    .await?;

    let employees_options: Vec<EmployeeFilterOption> = all_employees
        .iter()
        .map(|e| EmployeeFilterOption {
            id: e.id,
            full_name: format!("{} {}", e.first_name, e.last_name),
            role_function: e.role_function.clone(),
        })
        .collect();

    let courses_options = sqlx::query_as::<_, CourseOption>(
        "SELECT id, name FROM courses ORDER BY COALESCE(parent_course_id, id) ASC, parent_course_id NULLS FIRST, id ASC",
    )
    .fetch_all(pool)
    .await?;

    let course_filter = if selected_course_id > 0 {
        Some(selected_course_id)
    } else {
        None
    };

    // Fetch all course_subjects (optionally filtered to one course)
    let cs_rows = sqlx::query_as::<_, EhCourseSubjectRow>(
        "SELECT
             cs.course_id::INT AS course_id,
             c.name AS course_name,
             cs.subject_id::INT AS subject_id,
             s.name AS subject_name,
             s.category AS subject_category,
             cs.required_hours
         FROM course_subjects cs
         JOIN courses c ON c.id = cs.course_id
         JOIN subjects s ON s.id = cs.subject_id
         WHERE ($1::INT IS NULL OR cs.course_id = $1)
         ORDER BY c.name ASC, s.name ASC",
    )
    .bind(course_filter)
    .fetch_all(pool)
    .await?;

    // Fetch all employee_subjects links
    let es_links: Vec<(i64, i64)> =
        sqlx::query_as("SELECT employee_id, subject_id FROM employee_subjects")
            .fetch_all(pool)
            .await?;

    let mut emp_subjects: HashMap<i32, HashSet<i32>> = HashMap::new();
    let mut subject_emp_counts: HashMap<i32, usize> = HashMap::new();
    for (eid, sid) in es_links {
        let eid_i32 = eid as i32;
        let sid_i32 = sid as i32;
        if emp_subjects.entry(eid_i32).or_default().insert(sid_i32) {
            *subject_emp_counts.entry(sid_i32).or_insert(0) += 1;
        }
    }

    // Fetch scheduled (used) hours grouped by (employee_id, course_id, subject_id)
    let sched_rows = sqlx::query_as::<_, EhScheduledRow>(
        "SELECT
             se.employee_id,
             se.course_id,
             c.name AS course_name,
             se.subject_id,
             s.name AS subject_name,
             s.category AS subject_category,
             COALESCE(SUM(se.hours_count), 0) AS used_hours
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         WHERE ($1::INT IS NULL OR se.course_id = $1)
         GROUP BY se.employee_id, se.course_id, c.name, se.subject_id, s.name, s.category",
    )
    .bind(course_filter)
    .fetch_all(pool)
    .await?;

    let mut used_by_emp: HashMap<i32, HashMap<(i32, i32), EhScheduledRow>> = HashMap::new();
    for r in sched_rows {
        used_by_emp
            .entry(r.employee_id)
            .or_default()
            .insert((r.course_id, r.subject_id), r);
    }

    let mut rows_with_sort: Vec<(Decimal, Decimal, String, EmployeeHoursRowView)> = Vec::new();
    let mut dedup_assigned_pairs: HashMap<(i32, i32), Decimal> = HashMap::new();
    let mut kpi_used = Decimal::ZERO;
    let mut any_shared_subjects = false;

    for emp in all_employees {
        if selected_employee_id > 0 && emp.id != selected_employee_id {
            continue;
        }
        if !matches_role_filter(&emp.role_function, selected_role) {
            continue;
        }

        let linked_subjs = emp_subjects.get(&emp.id);
        let mut emp_used_map = used_by_emp.remove(&emp.id).unwrap_or_default();

        let mut assigned_total = Decimal::ZERO;
        let mut used_total = Decimal::ZERO;
        let mut has_shared = false;
        let mut breakdown: Vec<EmployeeHoursBreakdownRow> = Vec::new();

        // 1. Linked course_subjects for this employee
        if let Some(subjs) = linked_subjs {
            for cs in &cs_rows {
                if !subjs.contains(&cs.subject_id) {
                    continue;
                }
                let shared_count = *subject_emp_counts.get(&cs.subject_id).unwrap_or(&1);
                if shared_count > 1 {
                    has_shared = true;
                    any_shared_subjects = true;
                }
                let used = emp_used_map
                    .remove(&(cs.course_id, cs.subject_id))
                    .map(|r| r.used_hours)
                    .unwrap_or(Decimal::ZERO);
                let rem = cs.required_hours - used;

                assigned_total += cs.required_hours;
                used_total += used;
                dedup_assigned_pairs
                    .entry((cs.course_id, cs.subject_id))
                    .or_insert(cs.required_hours);

                breakdown.push(EmployeeHoursBreakdownRow {
                    course_id: cs.course_id,
                    course_name: cs.course_name.clone(),
                    subject_name: cs.subject_name.clone(),
                    subject_category: cs.subject_category.clone(),
                    assigned_hours: format_hours_2dp(cs.required_hours),
                    used_hours: format_hours_2dp(used),
                    remaining_hours: format_hours_2dp(rem),
                    remaining_status: remaining_status_code(cs.required_hours, used, rem),
                    shared_count,
                });
            }
        }

        // 2. Any scheduled lessons for subjects NOT explicitly linked in employee_subjects (e.g., Stage tutor fallback)
        let mut extra_used: Vec<EhScheduledRow> = emp_used_map.into_values().collect();
        extra_used.sort_by(|a, b| {
            a.course_name
                .cmp(&b.course_name)
                .then(a.subject_name.cmp(&b.subject_name))
        });
        for extra in extra_used {
            used_total += extra.used_hours;
            let rem = Decimal::ZERO - extra.used_hours;
            breakdown.push(EmployeeHoursBreakdownRow {
                course_id: extra.course_id,
                course_name: extra.course_name,
                subject_name: extra.subject_name,
                subject_category: extra.subject_category,
                assigned_hours: format_hours_2dp(Decimal::ZERO),
                used_hours: format_hours_2dp(extra.used_hours),
                remaining_hours: format_hours_2dp(rem),
                remaining_status: remaining_status_code(Decimal::ZERO, extra.used_hours, rem),
                shared_count: 1,
            });
        }

        // When filtering to a specific course, omit employees who have no link and no scheduled hours in that course
        if selected_course_id > 0
            && selected_employee_id == 0
            && assigned_total == Decimal::ZERO
            && used_total == Decimal::ZERO
        {
            continue;
        }

        let remaining_total = assigned_total - used_total;
        kpi_used += used_total;

        let (utilization_pct, utilization_bar_pct, utilization_label) =
            if assigned_total > Decimal::ZERO {
                let raw_pct = ((used_total * Decimal::from(100)) / assigned_total)
                    .round()
                    .to_i32()
                    .unwrap_or(0);
                (raw_pct, raw_pct.clamp(0, 100), format!("{raw_pct}%"))
            } else if used_total > Decimal::ZERO {
                (100, 100, "—".to_string())
            } else {
                (0, 0, "—".to_string())
            };

        let full_name = format!("{} {}", emp.first_name, emp.last_name);
        let sort_name = format!("{} {}", emp.last_name, emp.first_name);

        let view = EmployeeHoursRowView {
            id: emp.id,
            full_name,
            role_function: emp.role_function,
            employment_type: emp.employment_type,
            color_code: emp.color_code,
            assigned_hours: format_hours_2dp(assigned_total),
            used_hours: format_hours_2dp(used_total),
            remaining_hours: format_hours_2dp(remaining_total),
            remaining_status: remaining_status_code(assigned_total, used_total, remaining_total),
            utilization_label,
            utilization_pct,
            utilization_bar_pct,
            is_over_allocated: remaining_total < Decimal::ZERO,
            has_shared_subjects: has_shared,
            breakdown,
        };

        rows_with_sort.push((used_total, assigned_total, sort_name, view));
    }

    // Sort by used_hours DESC, assigned_hours DESC, then surname ASC
    rows_with_sort.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.cmp(&a.1))
            .then(a.2.cmp(&b.2))
    });

    let rows: Vec<EmployeeHoursRowView> = rows_with_sort.into_iter().map(|(_, _, _, v)| v).collect();
    let kpi_employees = rows.len();
    let kpi_assigned: Decimal = dedup_assigned_pairs.values().copied().sum();
    let kpi_remaining = kpi_assigned - kpi_used;

    Ok(EmployeeHoursComputed {
        rows,
        kpi_employees,
        kpi_assigned,
        kpi_used,
        kpi_remaining,
        any_shared_subjects,
        courses_options,
        employees_options,
        selected_employee_id,
        selected_course_id,
        selected_role,
        has_active_filters,
    })
}

async fn employee_hours_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<EmployeeHoursQuery>,
) -> Result<impl IntoResponse, AppError> {
    let data = compute_employee_hours(&state.pool, &query).await?;

    let school_name: String = sqlx::query_scalar(
        "SELECT name FROM school_settings ORDER BY id ASC LIMIT 1",
    )
    .fetch_optional(&state.pool)
    .await?
    .unwrap_or_else(|| tr.t("poster.org_fallback").to_string());

    let mut params: Vec<String> = Vec::new();
    if data.selected_employee_id > 0 {
        params.push(format!("employee_id={}", data.selected_employee_id));
    }
    if data.selected_course_id > 0 {
        params.push(format!("course_id={}", data.selected_course_id));
    }
    if data.selected_role != "all" {
        params.push(format!("role={}", data.selected_role));
    }
    let csv_export_url = if params.is_empty() {
        "/employees/hours/export.csv".to_string()
    } else {
        format!("/employees/hours/export.csv?{}", params.join("&"))
    };

    let generated_at = Local::now().format("%d-%m-%Y %H:%M").to_string();

    Ok(HtmlTemplate(EmployeeHoursPageTemplate {
        active_nav: "employees",
        current_user,
        tr,
        school_name,
        generated_at,
        kpi_employees: data.kpi_employees,
        kpi_assigned_hours: format_hours_2dp(data.kpi_assigned),
        kpi_used_hours: format_hours_2dp(data.kpi_used),
        kpi_remaining_hours: format_hours_2dp(data.kpi_remaining),
        kpi_remaining_status: remaining_status_code(
            data.kpi_assigned,
            data.kpi_used,
            data.kpi_remaining,
        ),
        any_shared_subjects: data.any_shared_subjects,
        rows: data.rows,
        courses_options: data.courses_options,
        employees_options: data.employees_options,
        selected_employee_id: data.selected_employee_id,
        selected_course_id: data.selected_course_id,
        selected_role: data.selected_role.to_string(),
        has_active_filters: data.has_active_filters,
        csv_export_url,
    }))
}

async fn employee_hours_export_csv(
    State(state): State<AppState>,
    Query(query): Query<EmployeeHoursQuery>,
) -> Result<impl IntoResponse, AppError> {
    let data = compute_employee_hours(&state.pool, &query).await?;
    let today_it = Local::now().format("%d-%m-%Y").to_string();

    let mut csv = String::with_capacity(512 + data.rows.len() * 140);
    // UTF-8 BOM for Excel / LibreOffice Calc accented characters
    csv.push('\u{FEFF}');
    csv.push_str(&format!(
        "Report Date,{today_it}\r\nEmployee,Role,Employment Type,Assigned Hours,Used Hours,Remaining Hours,Utilization,Shared Subjects,Breakdown\r\n"
    ));

    for row in &data.rows {
        let breakdown_text = row
            .breakdown
            .iter()
            .map(|b| {
                format!(
                    "{} - {} (Assigned {}h / Used {}h / Remaining {}h)",
                    b.course_name, b.subject_name, b.assigned_hours, b.used_hours, b.remaining_hours
                )
            })
            .collect::<Vec<_>>()
            .join(" | ");

        let fields = [
            csv_escape_field(&row.full_name),
            csv_escape_field(&row.role_function),
            csv_escape_field(&row.employment_type),
            row.assigned_hours.clone(),
            row.used_hours.clone(),
            row.remaining_hours.clone(),
            csv_escape_field(&row.utilization_label),
            if row.has_shared_subjects {
                "Yes".to_string()
            } else {
                "No".to_string()
            },
            csv_escape_field(&breakdown_text),
        ];
        csv.push_str(&fields.join(","));
        csv.push_str("\r\n");
    }

    let content_disposition =
        format!("attachment; filename=\"employee_hours_{today_it}.csv\"");

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, content_disposition),
        ],
        csv,
    ))
}

// --- Built-in Bilingual User Manual (/help) ---

#[derive(Template)]
#[template(path = "help.html")]
struct HelpPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    school_name: String,
    generated_at: String,
}

async fn help_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<impl IntoResponse, AppError> {
    let school_name: String =
        sqlx::query_scalar("SELECT name FROM school_settings ORDER BY id ASC LIMIT 1")
            .fetch_optional(&state.pool)
            .await?
            .unwrap_or_else(|| tr.t("poster.org_fallback").to_string());

    let generated_at = Local::now().format("%d-%m-%Y").to_string();

    Ok(HtmlTemplate(HelpPageTemplate {
        active_nav: "help",
        current_user,
        tr,
        school_name,
        generated_at,
    }))
}

#[cfg(test)]
mod master_calendar_tests {
    use super::*;
    use crate::i18n::Lang;

    fn sample_month(
        lang: Lang,
        layout: &'static str,
        entry_order: &'static str,
        is_single_course: bool,
    ) -> MasterCalendarMonthView {
        let tr = I18n::new(lang);
        let mut days = Vec::new();
        let mut holland_left = Vec::new();
        let mut holland_right = Vec::new();

        for d in 1..=31u32 {
            let date = NaiveDate::from_ymd_opt(2027, 1, d).unwrap();
            let iso_wd = date.weekday().number_from_monday();
            let holiday_name = match d {
                1 => "Capodanno".to_string(),
                6 => "Epifania".to_string(),
                _ => String::new(),
            };
            let entries = if d == 11 {
                vec![MasterEntryChip {
                    course_id: 1,
                    course_name: "Addetto Amministrativo".to_string(),
                    course_short: abbreviate_course_name("Addetto Amministrativo"),
                    course_color: "#2563eb".to_string(),
                    subject_name: "Contabilità Generale".to_string(),
                    classroom_name: "Aula Magna".to_string(),
                    employee_name: "Maria Rossi".to_string(),
                    employee_color: "#16a34a".to_string(),
                    start_time: "08:30".to_string(),
                    end_time: "12:30".to_string(),
                    hours_count: Decimal::from(4),
                }]
            } else {
                Vec::new()
            };
            let day_view = MasterCalendarDayView {
                day_number: d,
                weekday_short: tr.weekday_short(date.weekday()),
                in_current_month: true,
                is_weekend: iso_wd >= 6,
                is_sunday: iso_wd == 7,
                is_today: false,
                holiday_name,
                entries,
            };
            if d <= 16 {
                holland_left.push(day_view.clone());
            } else {
                holland_right.push(day_view.clone());
            }
            days.push(day_view);
        }

        MasterCalendarMonthView {
            year: 2027,
            month: 1,
            month_ym: "2027-01".to_string(),
            prev_ym: "2026-12".to_string(),
            next_ym: "2027-02".to_string(),
            month_label: format!("{} 2027", tr.month_name(1)),
            total_lessons: 1,
            total_hours: Decimal::from(4),
            active_days: 1,
            year_options: vec![YearOption { value: 2027, selected: true }],
            days,
            holland_left,
            holland_right,
            layout,
            entry_order,
            is_single_course,
        }
    }

    #[test]
    fn normalizers_respect_defaults_and_options() {
        assert_eq!(normalize_master_layout(None), "grid");
        assert_eq!(normalize_master_layout(Some("holland")), "holland");
        assert_eq!(normalize_master_layout(Some("HOLLAND")), "holland");
        assert_eq!(normalize_master_layout(Some("invalid")), "grid");

        assert_eq!(normalize_entry_order(None), "subject_first");
        assert_eq!(normalize_entry_order(Some("staff_first")), "staff_first");
        assert_eq!(normalize_entry_order(Some("other")), "subject_first");

        assert_eq!(normalize_orientation(None, false), "landscape");
        assert_eq!(normalize_orientation(None, true), "portrait");
    }

    #[test]
    fn grid_and_holland_render_expected_order_columns_and_red_days() {
        // All Courses (3-row cards: Row 1 time + course, Row 2 subject/staff, Row 3 room + staff/subject)
        let grid_all_subj = MasterCalendarGridPartialTemplate {
            tr: I18n::new(Lang::En),
            cal: sample_month(Lang::En, "grid", "subject_first", false),
        }
        .render()
        .unwrap();
        assert!(grid_all_subj.contains("class=\"calendar-grid\""));
        assert!(!grid_all_subj.contains("class=\"holland-calendar\""));
        assert!(grid_all_subj.contains("<div class=\"lesson-chip-time\">08:30–12:30 · Addetto Amministrativo</div>"));
        assert!(grid_all_subj.contains("<div class=\"lesson-chip-subject\">Contabilità Generale</div>"));
        assert!(grid_all_subj.contains("<div class=\"lesson-chip-meta\">Aula Magna · Maria Rossi</div>"));

        let grid_all_staff = MasterCalendarGridPartialTemplate {
            tr: I18n::new(Lang::En),
            cal: sample_month(Lang::En, "grid", "staff_first", false),
        }
        .render()
        .unwrap();
        assert!(grid_all_staff.contains("<div class=\"lesson-chip-time\">08:30–12:30 · Addetto Amministrativo</div>"));
        assert!(grid_all_staff.contains("<div class=\"lesson-chip-subject\">Maria Rossi</div>"));
        assert!(grid_all_staff.contains("<div class=\"lesson-chip-meta\">Aula Magna · Contabilità Generale</div>"));

        // Single Course (compact 2-row cards: no course row repeated)
        let grid_single = MasterCalendarGridPartialTemplate {
            tr: I18n::new(Lang::En),
            cal: sample_month(Lang::En, "grid", "subject_first", true),
        }
        .render()
        .unwrap();
        assert!(!grid_single.contains("class=\"lesson-chip-time\""));
        assert!(grid_single.contains("<div class=\"lesson-chip-subject\">08:30–12:30 · Contabilità Generale</div>"));
        assert!(grid_single.contains("<div class=\"lesson-chip-meta\">Aula Magna · Maria Rossi</div>"));

        let holland_all_it = MasterCalendarGridPartialTemplate {
            tr: I18n::new(Lang::It),
            cal: sample_month(Lang::It, "holland", "staff_first", false),
        }
        .render()
        .unwrap();
        assert!(holland_all_it.contains("class=\"holland-calendar\""));
        assert!(!holland_all_it.contains("class=\"calendar-grid\""));
        assert!(holland_all_it.contains("<span class=\"holland-day-wd\">Dom</span>"));
        assert!(holland_all_it.contains("is-red-day"));
        let cols: Vec<&str> = holland_all_it.split("<div class=\"holland-col\">").collect();
        assert_eq!(cols.len(), 3);
        assert!(cols[1].contains("<span class=\"holland-day-num\">16</span>"));
        assert!(!cols[1].contains("<span class=\"holland-day-num\">17</span>"));
        assert!(cols[2].contains("<span class=\"holland-day-num\">17</span>"));
        assert!(cols[2].contains("<span class=\"holland-day-num\">31</span>"));
        assert!(cols[1].contains("class=\"holland-lesson-course\""));
        assert!(cols[1].contains("Addetto Amministrativo"));
        let row1_idx = cols[1].find("class=\"holland-lesson-row1\"").unwrap();
        let row_slice = &cols[1][row1_idx..];
        let h_staff = row_slice.find("Maria Rossi").unwrap();
        let h_subj = row_slice.find("Contabilità Generale").unwrap();
        assert!(h_staff < h_subj, "holland staff_first should render staff before subject");

        let holland_single = MasterCalendarGridPartialTemplate {
            tr: I18n::new(Lang::En),
            cal: sample_month(Lang::En, "holland", "subject_first", true),
        }
        .render()
        .unwrap();
        assert!(!holland_single.contains("class=\"holland-lesson-course\""));
    }

    #[test]
    fn print_template_defaults_and_holland_rendering() {
        let school = SchoolSettings {
            id: 1,
            name: "Test Academy".to_string(),
            legal_representative: None,
            accreditation_code: Some("ACC1".to_string()),
            accreditation_details: None,
            address: Some("Via Roma 1".to_string()),
            city: Some("Corato".to_string()),
            postal_code: Some("70033".to_string()),
            province: Some("BA".to_string()),
            phone: None,
            fax: None,
            email: None,
            default_language: "it".to_string(),
        };
        // All Courses print Holland (3-row chip with course name)
        let cal_all = sample_month(Lang::It, "holland", "staff_first", false);
        let html_all = MasterCalendarPrintTemplate {
            tr: I18n::new(Lang::It),
            school: school.clone(),
            school_full_address: "Via Roma 1".to_string(),
            year: 2027,
            month: 1,
            month_ym: "2027-01".to_string(),
            prev_ym: "2026-12".to_string(),
            next_ym: "2027-02".to_string(),
            month_label: "Gennaio 2027".to_string(),
            year_options: vec![YearOption { value: 2027, selected: true }],
            layout: "holland",
            entry_order: "staff_first",
            week_rows: 5,
            courses: vec![],
            classrooms: vec![],
            employees: vec![],
            selected_course_id: 0,
            selected_classroom_id: 0,
            selected_employee_id: 0,
            selected_session: "ALL".to_string(),
            orientation: "portrait",
            compact: false,
            page_per_course: false,
            is_all_courses: true,
            scope_title: "Tutti i corsi".to_string(),
            filter_subtitle: String::new(),
            sheets: vec![PosterSheetView {
                scope_title: "Tutti i corsi".to_string(),
                cal: cal_all,
                legend_courses: vec![],
            }],
            back_url: "/calendar?month=2027-01&layout=holland&entry_order=staff_first".to_string(),
            generated_at: "23-12-2026 19:00".to_string(),
        }
        .render()
        .unwrap();
        assert!(html_all.contains("size: A4 portrait;"));
        assert!(!html_all.contains("id=\"pt-paper\""));
        assert!(!html_all.contains("layout-holland single-course-boost"));
        assert!(html_all.contains("id=\"pt-compact\""));
        assert!(html_all.contains("id=\"pt-page-per-course\""));
        assert!(html_all.contains("layout-holland"));
        assert!(html_all.contains("class=\"poster-holland\""));
        assert!(html_all.contains("class=\"poster-holland-top\""));
        assert!(html_all.contains("Addetto Amministrativo"));
        assert!(html_all.contains("Calendario Olandese"));
        assert!(html_all.contains("Ora e Personale / Aula e Materia"));
        assert!(html_all.contains("toolbar-row-primary"));
        assert!(html_all.contains("toolbar-row-secondary"));
        assert!(html_all.contains("tb-field-course"));
        assert!(html_all.contains("tb-field-order"));
        assert!(html_all.contains("<label for=\"pt-employee\">Personale</label>"));

        // Compact mode + 1 page per course rendering check
        let cal_course_1 = filter_master_calendar_for_course(
            &sample_month(Lang::En, "grid", "subject_first", false),
            1,
        );
        assert_eq!(cal_course_1.total_lessons, 1);
        assert_eq!(cal_course_1.total_hours, Decimal::from(4));
        assert!(cal_course_1.is_single_course);

        let cal_compact_all = sample_month(Lang::En, "grid", "subject_first", false);
        let html_compact = MasterCalendarPrintTemplate {
            tr: I18n::new(Lang::En),
            school: school.clone(),
            school_full_address: "Via Roma 1".to_string(),
            year: 2027,
            month: 1,
            month_ym: "2027-01".to_string(),
            prev_ym: "2026-12".to_string(),
            next_ym: "2027-02".to_string(),
            month_label: "January 2027".to_string(),
            year_options: vec![YearOption { value: 2027, selected: true }],
            layout: "grid",
            entry_order: "subject_first",
            week_rows: 5,
            courses: vec![],
            classrooms: vec![],
            employees: vec![],
            selected_course_id: 0,
            selected_classroom_id: 0,
            selected_employee_id: 0,
            selected_session: "ALL".to_string(),
            orientation: "landscape",
            compact: true,
            page_per_course: false,
            is_all_courses: true,
            scope_title: "All Courses".to_string(),
            filter_subtitle: String::new(),
            sheets: vec![PosterSheetView {
                scope_title: "All Courses".to_string(),
                cal: cal_compact_all,
                legend_courses: vec![],
            }],
            back_url: "/calendar?month=2027-01".to_string(),
            generated_at: "23-12-2026 19:00".to_string(),
        }
        .render()
        .unwrap();
        assert!(html_compact.contains("layout-grid is-compact\""));
        assert!(!html_compact.contains("layout-grid single-course-boost"));
        assert!(html_compact.contains("class=\"poster-chip-compact\""));
        assert!(!html_compact.contains("class=\"poster-chip-top\""));

        // Single Course print Grid (compact 2-row chip without poster-chip-top, no page_per_course checkbox)
        let cal_single = sample_month(Lang::En, "grid", "subject_first", true);
        let html_single_grid = MasterCalendarPrintTemplate {
            tr: I18n::new(Lang::En),
            school,
            school_full_address: "Via Roma 1".to_string(),
            year: 2027,
            month: 1,
            month_ym: "2027-01".to_string(),
            prev_ym: "2026-12".to_string(),
            next_ym: "2027-02".to_string(),
            month_label: "January 2027".to_string(),
            year_options: vec![YearOption { value: 2027, selected: true }],
            layout: "grid",
            entry_order: "subject_first",
            week_rows: 5,
            courses: vec![],
            classrooms: vec![],
            employees: vec![],
            selected_course_id: 1,
            selected_classroom_id: 0,
            selected_employee_id: 0,
            selected_session: "ALL".to_string(),
            orientation: "landscape",
            compact: false,
            page_per_course: false,
            is_all_courses: false,
            scope_title: "Addetto Amministrativo".to_string(),
            filter_subtitle: String::new(),
            sheets: vec![PosterSheetView {
                scope_title: "Addetto Amministrativo".to_string(),
                cal: cal_single,
                legend_courses: vec![],
            }],
            back_url: "/calendar?month=2027-01&course_id=1".to_string(),
            generated_at: "23-12-2026 19:00".to_string(),
        }
        .render()
        .unwrap();
        assert!(html_single_grid.contains("size: A4 landscape;"));
        assert!(html_single_grid.contains("layout-grid single-course-boost\""));
        assert!(!html_single_grid.contains("class=\"poster-chip-top\""));
        assert!(!html_single_grid.contains("id=\"pt-page-per-course\""));
        assert!(html_single_grid.contains("Contabilità Generale"));
    }
}
