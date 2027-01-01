use chrono::{Datelike, NaiveDate, NaiveTime};
use rust_decimal::Decimal;
use serde::{de, Deserialize, Deserializer, Serialize};
use sqlx::FromRow;

pub fn parse_flexible_time(s: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(s, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M"))
        .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M:%S%.f"))
        .map_err(|_| format!("Invalid time '{s}': expected HH:MM or HH:MM:SS"))
}

pub fn deserialize_flexible_time<'de, D>(deserializer: D) -> Result<NaiveTime, D::Error>
where
    D: Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    parse_flexible_time(&s).map_err(de::Error::custom)
}

pub fn deserialize_opt_flexible_time<'de, D>(
    deserializer: D,
) -> Result<Option<NaiveTime>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<String>::deserialize(deserializer)?;
    match opt {
        Some(s) => parse_flexible_time(&s).map(Some).map_err(de::Error::custom),
        None => Ok(None),
    }
}

pub fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "session_type", rename_all = "SCREAMING_SNAKE_CASE")]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SessionType {
    Morning,
    Afternoon,
}

// --- School Settings ---

fn default_after_lesson_save() -> String {
    "close_modal".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct SchoolSettings {
    pub id: i64,
    pub name: String,
    pub legal_representative: Option<String>,
    pub accreditation_code: Option<String>,
    pub accreditation_details: Option<String>,
    pub address: Option<String>,
    pub postal_code: Option<String>,
    pub city: Option<String>,
    pub province: Option<String>,
    pub phone: Option<String>,
    pub fax: Option<String>,
    pub email: Option<String>,
    pub default_language: String,
    #[serde(default = "default_after_lesson_save")]
    pub after_lesson_save: String,
}

#[derive(Debug, Deserialize)]
pub struct UpsertSchoolSettings {
    pub name: String,
    pub legal_representative: Option<String>,
    pub accreditation_code: Option<String>,
    pub accreditation_details: Option<String>,
    pub address: Option<String>,
    pub postal_code: Option<String>,
    pub city: Option<String>,
    pub province: Option<String>,
    pub phone: Option<String>,
    pub fax: Option<String>,
    pub email: Option<String>,
    pub default_language: Option<String>,
    #[serde(default)]
    pub after_lesson_save: Option<String>,
}

// --- Host Companies ---

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct HostCompany {
    pub id: i64,
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateHostCompany {
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateHostCompany {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub email: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub phone: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub description: Option<Option<String>>,
}

// --- Employees (formerly Teachers) ---

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Employee {
    pub id: i32,
    pub first_name: String,
    pub last_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub color_code: String,
    pub employment_type: String,
    pub role_function: String,
    pub contract_role: Option<String>,
    pub holds_corporate_office: bool,
    pub profile_description: Option<String>,
    pub assigned_units: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateEmployee {
    pub first_name: String,
    pub last_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub color_code: Option<String>,
    pub employment_type: Option<String>,
    #[serde(default, alias = "role")]
    pub role_function: Option<String>,
    pub contract_role: Option<String>,
    #[serde(default)]
    pub holds_corporate_office: bool,
    pub profile_description: Option<String>,
    pub assigned_units: Option<String>,
    #[serde(default, alias = "qualified_subject_ids")]
    pub subject_ids: Vec<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateEmployee {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub email: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub phone: Option<Option<String>>,
    pub color_code: Option<String>,
    pub employment_type: Option<String>,
    pub role_function: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub contract_role: Option<Option<String>>,
    pub holds_corporate_office: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub profile_description: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub assigned_units: Option<Option<String>>,
}

// --- Subjects ---

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Subject {
    pub id: i32,
    pub name: String,
    pub description: Option<String>,
    pub default_hours: Decimal,
    pub category: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateSubject {
    pub name: String,
    pub description: Option<String>,
    pub default_hours: Option<Decimal>,
    pub category: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSubject {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub description: Option<Option<String>>,
    pub default_hours: Option<Decimal>,
    pub category: Option<String>,
}

// --- Classrooms ---

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Classroom {
    pub id: i32,
    pub name: String,
    pub capacity: Option<i32>,
    pub location: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateClassroom {
    pub name: String,
    pub capacity: Option<i32>,
    pub location: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateClassroom {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub capacity: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub location: Option<Option<String>>,
}

// --- Students ---

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Student {
    pub id: i32,
    pub first_name: String,
    pub last_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateStudent {
    pub first_name: String,
    pub last_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateStudent {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
}

// --- Holidays ---

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Holiday {
    pub id: i64,
    pub name: String,
    pub day: i32,
    pub month: i32,
    pub year: Option<i32>,
    pub end_day: Option<i32>,
    pub end_month: Option<i32>,
    pub end_year: Option<i32>,
    pub is_recurring: bool,
    #[serde(default)]
    pub rule: Option<String>,
}

impl Holiday {
    pub fn matches_date(&self, d: NaiveDate) -> bool {
        if let Some(ref rule) = self.rule {
            if !rule.trim().is_empty() {
                return crate::holiday_rules::matches_rule(rule, d);
            }
        }

        let start_md = (self.month as u32, self.day as u32);
        let cur_md = (d.month(), d.day());

        match (self.end_month, self.end_day) {
            (None, None) => {
                if self.is_recurring {
                    cur_md == start_md
                } else {
                    self.year == Some(d.year()) && cur_md == start_md
                }
            }
            (Some(em), Some(ed)) => {
                let end_md = (em as u32, ed as u32);
                if self.is_recurring {
                    if start_md <= end_md {
                        cur_md >= start_md && cur_md <= end_md
                    } else {
                        // Wrap-around across year boundary (e.g. Dec 20 – Jan 6)
                        cur_md >= start_md || cur_md <= end_md
                    }
                } else if let (Some(sy), Some(ey)) = (self.year, self.end_year) {
                    if let (Some(start_date), Some(end_date)) = (
                        NaiveDate::from_ymd_opt(sy, self.month as u32, self.day as u32),
                        NaiveDate::from_ymd_opt(ey, em as u32, ed as u32),
                    ) {
                        d >= start_date && d <= end_date
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateHoliday {
    pub name: String,
    #[serde(default)]
    pub day: Option<i32>,
    #[serde(default)]
    pub month: Option<i32>,
    pub year: Option<i32>,
    pub end_day: Option<i32>,
    pub end_month: Option<i32>,
    pub end_year: Option<i32>,
    #[serde(default)]
    pub is_recurring: bool,
    #[serde(default)]
    pub rule: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateHoliday {
    pub name: Option<String>,
    pub day: Option<i32>,
    pub month: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub year: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub end_day: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub end_month: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub end_year: Option<Option<i32>>,
    pub is_recurring: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub rule: Option<Option<String>>,
}

// --- Courses & Enrollments ---

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Course {
    pub id: i32,
    pub name: String,
    pub description: Option<String>,
    pub total_hours: Decimal,
    pub classroom_hours: Option<Decimal>,
    pub stage_hours: Decimal,
    pub start_date: NaiveDate,
    pub session_type: SessionType,
    pub daily_start_time: NaiveTime,
    pub daily_hours: Decimal,
    pub classroom_id: Option<i32>,
    pub active_weekdays: Vec<i32>,
    pub parent_course_id: Option<i64>,
    pub color_code: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CourseProgress {
    pub course_id: i32,
    pub course_name: String,
    pub total_hours: Decimal,
    pub classroom_hours: Option<Decimal>,
    pub stage_hours: Decimal,
    pub scheduled_hours: Decimal,
    pub remaining_hours: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CourseWithProgress {
    pub id: i32,
    pub name: String,
    pub description: Option<String>,
    pub total_hours: Decimal,
    pub classroom_hours: Option<Decimal>,
    pub stage_hours: Decimal,
    pub start_date: NaiveDate,
    pub session_type: SessionType,
    pub daily_start_time: NaiveTime,
    pub daily_hours: Decimal,
    pub classroom_id: Option<i32>,
    pub active_weekdays: Vec<i32>,
    pub parent_course_id: Option<i64>,
    pub color_code: Option<String>,
    pub scheduled_hours: Decimal,
    pub remaining_hours: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectedEndDate {
    pub start_date: NaiveDate,
    pub projected_end_date: NaiveDate,
    pub total_lesson_days: i32,
    pub holidays_skipped: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CourseDetail {
    #[serde(flatten)]
    pub course: CourseWithProgress,
    pub projected_end_date: NaiveDate,
    pub total_lesson_days: i32,
    pub holidays_skipped: i32,
}

#[derive(Debug, Deserialize)]
pub struct CourseSubjectAssignment {
    pub subject_id: i64,
    pub target_hours: Decimal,
}

#[derive(Debug, Deserialize)]
pub struct CreateCourse {
    pub name: String,
    pub description: Option<String>,
    pub total_hours: Decimal,
    pub classroom_hours: Option<Decimal>,
    pub stage_hours: Option<Decimal>,
    pub start_date: NaiveDate,
    pub session_type: SessionType,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub daily_start_time: NaiveTime,
    pub daily_hours: Decimal,
    pub classroom_id: Option<i32>,
    pub active_weekdays: Option<Vec<i32>>,
    pub parent_course_id: Option<i64>,
    pub color_code: Option<String>,
    #[serde(default)]
    pub subject_ids: Vec<i64>,
    #[serde(default)]
    pub subjects: Vec<CourseSubjectAssignment>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateCourse {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub description: Option<Option<String>>,
    pub total_hours: Option<Decimal>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub classroom_hours: Option<Option<Decimal>>,
    pub stage_hours: Option<Decimal>,
    pub start_date: Option<NaiveDate>,
    pub session_type: Option<SessionType>,
    #[serde(default, deserialize_with = "deserialize_opt_flexible_time")]
    pub daily_start_time: Option<NaiveTime>,
    pub daily_hours: Option<Decimal>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub classroom_id: Option<Option<i32>>,
    pub active_weekdays: Option<Vec<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub parent_course_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub color_code: Option<Option<String>>,
    #[serde(default)]
    pub subject_ids: Option<Vec<i64>>,
    #[serde(default)]
    pub subjects: Option<Vec<CourseSubjectAssignment>>,
}

#[derive(Debug, Deserialize)]
pub struct EnrollStudentRequest {
    pub student_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Enrollment {
    pub course_id: i32,
    pub student_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CourseHostCompany {
    pub course_id: i64,
    pub host_company_id: i64,
    pub max_slots: Option<i32>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CourseHostCompanyView {
    pub course_id: i64,
    pub host_company_id: i64,
    pub company_name: String,
    pub company_description: Option<String>,
    pub max_slots: Option<i32>,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LinkHostCompanyRequest {
    pub host_company_id: i64,
    pub max_slots: Option<i32>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CourseSubject {
    pub course_id: i64,
    pub subject_id: i64,
    pub required_hours: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CourseSubjectProgress {
    pub course_id: i64,
    pub subject_id: i64,
    pub subject_name: String,
    pub category: String,
    pub required_hours: Decimal,
    pub scheduled_hours: Decimal,
    pub remaining_hours: Decimal,
}

impl CourseSubjectProgress {
    pub fn cap_status(&self) -> &'static str {
        crate::conflicts::compute_hours_cap_status(self.scheduled_hours, self.required_hours)
            .as_str()
    }

    pub fn cap_pct(&self) -> i32 {
        crate::conflicts::compute_hours_cap_pct(self.scheduled_hours, self.required_hours)
    }
}

#[derive(Debug, Deserialize)]
pub struct LinkCourseSubjectRequest {
    pub subject_id: i64,
    pub required_hours: Decimal,
}

#[derive(Debug, Deserialize)]
pub struct UpdateCourseSubjectRequest {
    pub required_hours: Decimal,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutoDistributeResponse {
    pub created_entries: usize,
    pub total_hours_placed: Decimal,
    pub unplaced_hours: Decimal,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClearScheduleResponse {
    pub deleted_entries: u64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct BulkScheduleRequest {
    pub start_date: NaiveDate,
    pub end_date: NaiveDate,
    pub weekdays: Vec<i32>,
    #[serde(default, deserialize_with = "deserialize_opt_flexible_time")]
    pub start_time: Option<NaiveTime>,
    pub duration_hours: Option<Decimal>,
    pub subject_id: i64,
    pub employee_id: Option<i64>,
    pub classroom_id: i64,
    #[serde(default = "default_true")]
    pub skip_conflicts: bool,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BulkScheduleResponse {
    pub created_entries: usize,
    pub total_hours_added: Decimal,
    pub skipped_holidays: usize,
    pub skipped_conflicts: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct EmployeeSubject {
    pub employee_id: i64,
    pub subject_id: i64,
}

#[derive(Debug, Deserialize)]
pub struct LinkEmployeeSubjectRequest {
    pub subject_id: i64,
}

// --- Schedule & Availability ---

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ScheduleEntry {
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

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ScheduleEntryView {
    pub id: i32,
    pub course_id: i32,
    pub course_name: String,
    pub employee_id: i32,
    pub employee_name: String,
    pub employee_color: String,
    pub subject_id: i32,
    pub subject_name: String,
    pub classroom_id: i32,
    pub classroom_name: String,
    pub lesson_date: NaiveDate,
    pub start_time: NaiveTime,
    pub end_time: NaiveTime,
    pub hours_count: Decimal,
    pub notes: Option<String>,
    #[sqlx(skip)]
    #[serde(default)]
    pub conflicts: Vec<crate::conflicts::ConflictBadge>,
}

#[derive(Debug, Deserialize)]
pub struct CreateScheduleEntry {
    pub course_id: i32,
    pub employee_id: i32,
    pub subject_id: i32,
    pub classroom_id: i32,
    pub lesson_date: NaiveDate,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub start_time: NaiveTime,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub end_time: NaiveTime,
    pub hours_count: Option<Decimal>,
    pub notes: Option<String>,
    #[serde(default)]
    pub collision_mode: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateScheduleEntry {
    pub employee_id: i32,
    pub subject_id: i32,
    pub classroom_id: i32,
    pub lesson_date: NaiveDate,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub start_time: NaiveTime,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub end_time: NaiveTime,
    pub hours_count: Option<Decimal>,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CheckConflictsQuery {
    pub course_id: i32,
    pub lesson_date: NaiveDate,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub start_time: NaiveTime,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub end_time: NaiveTime,
    pub subject_id: i32,
    pub employee_id: i32,
    pub classroom_id: i32,
    #[serde(default)]
    pub exclude_entry_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateScheduleOutcome {
    #[serde(flatten)]
    pub entry: ScheduleEntry,
    pub replaced_count: usize,
    pub shifted_count: usize,
    #[serde(default)]
    pub warnings: Vec<crate::conflicts::ConflictBadge>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OccupyingLessonInfo {
    pub id: i32,
    pub time_window: String,
    pub subject_name: String,
    pub employee_name: String,
    pub employee_color: String,
    pub classroom_name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CollisionOverwritePreview {
    pub can_proceed: bool,
    pub replaced_count: usize,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CollisionShiftItem {
    pub entry_id: i32,
    pub subject_name: String,
    pub employee_name: String,
    pub employee_color: String,
    pub before_date: NaiveDate,
    pub after_date: NaiveDate,
    pub time_window: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CollisionShiftPreview {
    pub can_proceed: bool,
    pub shifted_count: usize,
    pub old_start: Option<NaiveDate>,
    pub old_end: Option<NaiveDate>,
    pub new_start: Option<NaiveDate>,
    pub new_end: Option<NaiveDate>,
    pub preview_items: Vec<CollisionShiftItem>,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SlotCollisionResponse {
    pub collision: bool,
    pub error: String,
    pub lesson_date: NaiveDate,
    pub time_window: String,
    pub occupying_entries: Vec<OccupyingLessonInfo>,
    pub overwrite: CollisionOverwritePreview,
    pub shift: CollisionShiftPreview,
}

#[derive(Debug, Deserialize)]
pub struct ScheduleQuery {
    pub course_id: Option<i32>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

#[derive(Debug, Deserialize)]
pub struct AvailabilityQuery {
    pub date: NaiveDate,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub start_time: NaiveTime,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub end_time: NaiveTime,
    pub subject_id: Option<i32>,
    pub course_id: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EmployeeAvailability {
    #[serde(flatten)]
    pub employee: Employee,
    pub available: bool,
    pub conflict_info: Option<String>,
    pub same_course_occupied: bool,
    pub teaches_subject: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClassroomAvailability {
    #[serde(flatten)]
    pub classroom: Classroom,
    pub available: bool,
    pub conflict_info: Option<String>,
    pub same_course_occupied: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AvailabilityResponse {
    pub date: NaiveDate,
    pub start_time: NaiveTime,
    pub end_time: NaiveTime,
    pub employees: Vec<EmployeeAvailability>,
    pub classrooms: Vec<ClassroomAvailability>,
}

#[derive(Debug, Deserialize)]
pub struct SwapScheduleRequest {
    pub entry_a_id: i64,
    pub entry_b_id: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwapScheduleResponse {
    pub ok: bool,
    pub entry_a: ScheduleEntryView,
    pub entry_b: ScheduleEntryView,
}

#[derive(Debug, Deserialize)]
pub struct ShiftScheduleRequest {
    pub source_entry_id: i64,
    pub target_entry_id: i64,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShiftChangeItem {
    pub entry_id: i32,
    pub subject_name: String,
    pub employee_name: String,
    pub employee_color: String,
    pub before_date: NaiveDate,
    pub before_time: String,
    pub before_classroom: String,
    pub after_date: NaiveDate,
    pub after_time: String,
    pub after_classroom: String,
    pub is_source: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShiftScheduleResponse {
    pub ok: bool,
    pub dry_run: bool,
    pub moved_count: usize,
    pub changes: Vec<ShiftChangeItem>,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct ShiftBlockRequest {
    pub from_date: NaiveDate,
    pub shift_days: i32,
    pub subject_id: Option<i64>,
    #[serde(default)]
    pub only_stage: bool,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShiftBlockResponse {
    pub ok: bool,
    pub dry_run: bool,
    pub affected_count: usize,
    pub moved_count: usize,
    pub old_start: Option<NaiveDate>,
    pub old_end: Option<NaiveDate>,
    pub new_start: Option<NaiveDate>,
    pub new_end: Option<NaiveDate>,
    pub gap_start: Option<NaiveDate>,
    pub gap_end: Option<NaiveDate>,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeleteRangeRequest {
    pub from_date: Option<NaiveDate>,
    pub to_date: Option<NaiveDate>,
    pub subject_id: Option<i64>,
    #[serde(default)]
    pub only_stage: bool,
    pub employee_id: Option<i64>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeleteRangeSubjectSummary {
    pub subject_id: i32,
    pub subject_name: String,
    pub count: usize,
    pub hours: Decimal,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeleteRangeResponse {
    pub ok: bool,
    pub dry_run: bool,
    pub matched_count: usize,
    pub total_hours: Decimal,
    pub deleted_count: usize,
    pub deleted_hours: Decimal,
    pub first_date: Option<NaiveDate>,
    pub last_date: Option<NaiveDate>,
    pub subjects_summary: Vec<DeleteRangeSubjectSummary>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTimesRequest {
    pub from_date: NaiveDate,
    pub to_date: Option<NaiveDate>,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub new_start_time: NaiveTime,
    #[serde(deserialize_with = "deserialize_flexible_time")]
    pub new_end_time: NaiveTime,
    pub subject_id: Option<i64>,
    #[serde(default)]
    pub only_stage: bool,
    pub employee_id: Option<i64>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateTimesResponse {
    pub ok: bool,
    pub dry_run: bool,
    pub matched_count: usize,
    pub updated_count: usize,
    pub first_date: Option<NaiveDate>,
    pub last_date: Option<NaiveDate>,
    pub old_total_hours: Decimal,
    pub new_total_hours: Decimal,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CourseScheduledEmployeeOption {
    pub employee_id: i32,
    pub full_name: String,
    pub role_function: String,
    pub lesson_count: i64,
    pub total_hours: Decimal,
    pub subject_ids: Vec<i32>,
}

#[derive(Debug, Deserialize)]
pub struct ReplaceEmployeeRequest {
    pub from_employee_id: i64,
    pub to_employee_id: i64,
    pub from_date: Option<NaiveDate>,
    pub to_date: Option<NaiveDate>,
    pub subject_id: Option<i64>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReplaceEmployeeResponse {
    pub ok: bool,
    pub dry_run: bool,
    pub matched_count: usize,
    pub updated_count: usize,
    pub total_hours: Decimal,
    pub first_date: Option<NaiveDate>,
    pub last_date: Option<NaiveDate>,
    pub conflicts: Vec<String>,
    pub to_employee_name: String,
    pub unqualified_subjects: Vec<String>,
    pub unqualified_lesson_count: usize,
}

#[derive(Debug, Deserialize)]
pub struct ShiftCourseStartRequest {
    pub new_start_date: NaiveDate,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShiftCourseStartResponse {
    pub ok: bool,
    pub dry_run: bool,
    pub current_start_date: NaiveDate,
    pub new_start_date: NaiveDate,
    pub effective_new_start_date: NaiveDate,
    pub start_date_note: Option<String>,
    pub affected_count: usize,
    pub moved_count: usize,
    pub total_hours: Decimal,
    pub active_days_offset: i32,
    pub holidays_skipped: i32,
    pub old_first_lesson: Option<NaiveDate>,
    pub new_first_lesson: Option<NaiveDate>,
    pub old_last_lesson: Option<NaiveDate>,
    pub new_last_lesson: Option<NaiveDate>,
    pub new_projected_end_date: NaiveDate,
    pub conflicts: Vec<String>,
}
