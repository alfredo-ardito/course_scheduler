use std::collections::{HashMap, HashSet};

use chrono::{Datelike, NaiveDate, NaiveTime};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};

use crate::{
    errors::AppError,
    i18n::{format_date_it, I18n},
    models::Holiday,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConflictBadge {
    /// "instructor_clash" | "room_clash" | "group_clash" | "holiday" | "near_cap" | "overload"
    pub kind: String,
    /// "danger" (red) | "warning" (amber/yellow)
    pub severity: String,
    /// Short localized label for the pill badge
    pub label: String,
    /// Detailed localized explanation for tooltip and inline modal banner
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoursCapStatus {
    Normal,
    NearCap,
    Complete,
    Overload,
}

impl HoursCapStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            HoursCapStatus::Normal => "",
            HoursCapStatus::NearCap => "near_cap",
            HoursCapStatus::Complete => "complete",
            HoursCapStatus::Overload => "overload",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ConflictCheckResponse {
    pub has_conflicts: bool,
    pub has_danger: bool,
    pub warnings: Vec<ConflictBadge>,
}

#[derive(Debug, Clone)]
pub struct CandidateLesson {
    pub course_id: i32,
    pub employee_id: i32,
    pub subject_id: i32,
    pub classroom_id: i32,
    pub lesson_date: NaiveDate,
    pub start_time: NaiveTime,
    pub end_time: NaiveTime,
    pub hours_count: Decimal,
    pub exclude_entry_id: Option<i32>,
}

/// Drop legacy hard DB exclusion constraints on `schedule_entries` so schedulers
/// stay in control and overlapping lessons can be saved with prominent visual
/// conflict badges instead of failing silently/rigidly.
pub async fn ensure_soft_conflict_schema(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("ALTER TABLE schedule_entries DROP CONSTRAINT IF EXISTS no_employee_overlap")
        .execute(pool)
        .await?;
    sqlx::query("ALTER TABLE schedule_entries DROP CONSTRAINT IF EXISTS no_classroom_overlap")
        .execute(pool)
        .await?;
    Ok(())
}

/// Evaluate planned-hours cap status:
/// - `> 100%` -> `Overload` (red)
/// - `== 100%` -> `Complete` (green/neutral on tables, clean on calendar chips)
/// - `>= 90%` and `< 100%` -> `NearCap` (amber/yellow)
/// - `< 90%` (or planned <= 0) -> `Normal` (clean)
pub fn compute_hours_cap_status(scheduled: Decimal, planned: Decimal) -> HoursCapStatus {
    if planned <= Decimal::ZERO {
        return HoursCapStatus::Normal;
    }
    if scheduled > planned {
        return HoursCapStatus::Overload;
    }
    if scheduled == planned {
        return HoursCapStatus::Complete;
    }
    // Check scheduled / planned >= 0.90 without floating-point rounding drift:
    // scheduled * 10 >= planned * 9
    if scheduled * Decimal::from(10) >= planned * Decimal::from(9) {
        return HoursCapStatus::NearCap;
    }
    HoursCapStatus::Normal
}

pub fn compute_hours_cap_pct(scheduled: Decimal, planned: Decimal) -> i32 {
    if planned <= Decimal::ZERO {
        return 0;
    }
    let ratio = (scheduled * Decimal::from(100)) / planned;
    ratio.round().to_string().parse::<i32>().unwrap_or(0).max(0)
}

pub fn times_overlap(
    a_start: NaiveTime,
    a_end: NaiveTime,
    b_start: NaiveTime,
    b_end: NaiveTime,
) -> bool {
    a_start < b_end && a_end > b_start
}

#[derive(Debug, Clone, FromRow)]
struct RangeEntryRow {
    id: i32,
    course_id: i32,
    course_name: String,
    employee_id: i32,
    employee_name: String,
    subject_id: i32,
    subject_name: String,
    classroom_id: i32,
    classroom_name: String,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
}

#[derive(Debug, FromRow)]
struct CourseSubjectCapRow {
    course_id: i32,
    subject_id: i32,
    planned_hours: Decimal,
    scheduled_hours: Decimal,
}

#[derive(Debug, FromRow)]
struct CourseTotalCapRow {
    course_id: i32,
    total_hours: Decimal,
    scheduled_hours: Decimal,
}

fn push_unique_badge(badges: &mut Vec<ConflictBadge>, badge: ConflictBadge) {
    if let Some(existing) = badges.iter_mut().find(|b| b.kind == badge.kind) {
        if !existing.detail.contains(&badge.detail) {
            existing.detail.push_str(" • ");
            existing.detail.push_str(&badge.detail);
        }
        return;
    }
    badges.push(badge);
}

fn fmt_hours(h: Decimal) -> String {
    let norm = h.normalize();
    norm.to_string()
}

fn fmt_window(start: NaiveTime, end: NaiveTime) -> String {
    format!("{}–{}", start.format("%H:%M"), end.format("%H:%M"))
}

/// Pure core analyzer used by both production DB loaders and unit tests.
#[allow(clippy::too_many_arguments)]
fn analyze_entries_in_memory(
    entries: &[RangeEntryRow],
    holidays: &[Holiday],
    subject_caps: &HashMap<(i32, i32), (Decimal, Decimal)>, // (course_id, subject_id) -> (scheduled, planned)
    course_caps: &HashMap<i32, (Decimal, Decimal)>,        // course_id -> (scheduled, total_hours)
    tr: I18n,
) -> HashMap<i32, Vec<ConflictBadge>> {
    let mut by_date: HashMap<NaiveDate, Vec<usize>> = HashMap::new();
    for (idx, e) in entries.iter().enumerate() {
        by_date.entry(e.lesson_date).or_default().push(idx);
    }

    let mut result: HashMap<i32, Vec<ConflictBadge>> = HashMap::new();

    for (idx, e) in entries.iter().enumerate() {
        let mut badges: Vec<ConflictBadge> = Vec::new();
        let date_str = format_date_it(e.lesson_date);

        // 1. Check same-day overlaps across all courses
        if let Some(same_day_indices) = by_date.get(&e.lesson_date) {
            for &other_idx in same_day_indices {
                if other_idx == idx {
                    continue;
                }
                let other = &entries[other_idx];
                if !times_overlap(e.start_time, e.end_time, other.start_time, other.end_time) {
                    continue;
                }
                let other_win = fmt_window(other.start_time, other.end_time);

                // Instructor double-booking across any course
                if e.employee_id == other.employee_id {
                    push_unique_badge(
                        &mut badges,
                        ConflictBadge {
                            kind: "instructor_clash".to_string(),
                            severity: "danger".to_string(),
                            label: tr.t("conflict.badge_instructor").to_string(),
                            detail: tr.conflict_instructor_detail(
                                &e.employee_name,
                                &date_str,
                                &other_win,
                                &other.course_name,
                            ),
                        },
                    );
                }

                // Classroom / lab double-booking across any course
                if e.classroom_id == other.classroom_id {
                    push_unique_badge(
                        &mut badges,
                        ConflictBadge {
                            kind: "room_clash".to_string(),
                            severity: "danger".to_string(),
                            label: tr.t("conflict.badge_room").to_string(),
                            detail: tr.conflict_room_detail(
                                &e.classroom_name,
                                &date_str,
                                &other_win,
                                &other.course_name,
                            ),
                        },
                    );
                }

                // Same course / student group overlap
                if e.course_id == other.course_id {
                    push_unique_badge(
                        &mut badges,
                        ConflictBadge {
                            kind: "group_clash".to_string(),
                            severity: "danger".to_string(),
                            label: tr.t("conflict.badge_group").to_string(),
                            detail: tr.conflict_group_detail(
                                &e.course_name,
                                &date_str,
                                &other_win,
                                &other.subject_name,
                            ),
                        },
                    );
                }
            }
        }

        // 2. Configured holiday / closure warning
        let holiday_names: Vec<&str> = holidays
            .iter()
            .filter(|h| h.matches_date(e.lesson_date))
            .map(|h| h.name.as_str())
            .collect();
        if !holiday_names.is_empty() {
            let h_joined = holiday_names.join(" / ");
            push_unique_badge(
                &mut badges,
                ConflictBadge {
                    kind: "holiday".to_string(),
                    severity: "warning".to_string(),
                    label: tr.t("conflict.badge_holiday").to_string(),
                    detail: tr.conflict_holiday_detail(&h_joined, &date_str),
                },
            );
        }

        // 3. Subject/module hours cap & overload
        if let Some(&(scheduled, planned)) = subject_caps.get(&(e.course_id, e.subject_id)) {
            match compute_hours_cap_status(scheduled, planned) {
                HoursCapStatus::Overload => {
                    let over = scheduled - planned;
                    push_unique_badge(
                        &mut badges,
                        ConflictBadge {
                            kind: "overload".to_string(),
                            severity: "danger".to_string(),
                            label: tr.t("conflict.badge_overload").to_string(),
                            detail: tr.conflict_subject_overload_detail(
                                &e.subject_name,
                                &fmt_hours(scheduled),
                                &fmt_hours(planned),
                                &fmt_hours(over),
                            ),
                        },
                    );
                }
                HoursCapStatus::NearCap => {
                    let pct = compute_hours_cap_pct(scheduled, planned);
                    push_unique_badge(
                        &mut badges,
                        ConflictBadge {
                            kind: "near_cap".to_string(),
                            severity: "warning".to_string(),
                            label: tr.t("conflict.badge_near_cap").to_string(),
                            detail: tr.conflict_subject_near_cap_detail(
                                &e.subject_name,
                                &fmt_hours(scheduled),
                                &fmt_hours(planned),
                                pct,
                            ),
                        },
                    );
                }
                HoursCapStatus::Normal | HoursCapStatus::Complete => {}
            }
        }

        // 4. Course total hours overload
        if let Some(&(scheduled, total)) = course_caps.get(&e.course_id) {
            if compute_hours_cap_status(scheduled, total) == HoursCapStatus::Overload {
                let over = scheduled - total;
                push_unique_badge(
                    &mut badges,
                    ConflictBadge {
                        kind: "overload".to_string(),
                        severity: "danger".to_string(),
                        label: tr.t("conflict.badge_overload").to_string(),
                        detail: tr.conflict_course_overload_detail(
                            &e.course_name,
                            &fmt_hours(scheduled),
                            &fmt_hours(total),
                            &fmt_hours(over),
                        ),
                    },
                );
            }
        }

        if !badges.is_empty() {
            // Sort danger badges before warning badges for consistent visual scanning
            badges.sort_by_key(|b| if b.severity == "danger" { 0 } else { 1 });
            result.insert(e.id, badges);
        }
    }

    result
}

/// Detect all conflicts and hours-cap alerts for every schedule entry occurring
/// in `[from, to]` (inclusive), comparing against ALL courses in the database.
pub async fn detect_conflicts_for_range(
    pool: &PgPool,
    from: NaiveDate,
    to: NaiveDate,
    tr: I18n,
) -> Result<HashMap<i32, Vec<ConflictBadge>>, AppError> {
    let entries = sqlx::query_as::<_, RangeEntryRow>(
        "SELECT
             se.id,
             se.course_id,
             c.name AS course_name,
             se.employee_id,
             e.first_name || ' ' || e.last_name AS employee_name,
             se.subject_id,
             s.name AS subject_name,
             se.classroom_id,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN employees e ON e.id = se.employee_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.lesson_date >= $1
           AND se.lesson_date <= $2
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await?;

    if entries.is_empty() {
        return Ok(HashMap::new());
    }

    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays
         WHERE is_recurring = TRUE
            OR rule IS NOT NULL
            OR (year <= $2 AND COALESCE(end_year, year) >= $1)
         ORDER BY is_recurring DESC, id ASC",
    )
    .bind(from.year())
    .bind(to.year())
    .fetch_all(pool)
    .await?;

    let course_ids: Vec<i32> = entries
        .iter()
        .map(|e| e.course_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let subj_rows = sqlx::query_as::<_, CourseSubjectCapRow>(
        "SELECT
             se.course_id,
             se.subject_id,
             COALESCE(cs.required_hours, NULLIF(s.default_hours, 0), 0) AS planned_hours,
             COALESCE(SUM(se.hours_count), 0) AS scheduled_hours
         FROM schedule_entries se
         JOIN subjects s ON s.id = se.subject_id
         LEFT JOIN course_subjects cs
           ON cs.course_id = se.course_id AND cs.subject_id = se.subject_id
         WHERE se.course_id = ANY($1)
         GROUP BY se.course_id, se.subject_id, cs.required_hours, s.default_hours",
    )
    .bind(&course_ids)
    .fetch_all(pool)
    .await?;

    let mut subject_caps: HashMap<(i32, i32), (Decimal, Decimal)> = HashMap::new();
    for r in subj_rows {
        subject_caps.insert((r.course_id, r.subject_id), (r.scheduled_hours, r.planned_hours));
    }

    let course_rows = sqlx::query_as::<_, CourseTotalCapRow>(
        "SELECT
             c.id AS course_id,
             c.total_hours,
             COALESCE(SUM(se.hours_count), 0) AS scheduled_hours
         FROM courses c
         LEFT JOIN schedule_entries se ON se.course_id = c.id
         WHERE c.id = ANY($1)
         GROUP BY c.id, c.total_hours",
    )
    .bind(&course_ids)
    .fetch_all(pool)
    .await?;

    let mut course_caps: HashMap<i32, (Decimal, Decimal)> = HashMap::new();
    for r in course_rows {
        course_caps.insert(r.course_id, (r.scheduled_hours, r.total_hours));
    }

    Ok(analyze_entries_in_memory(
        &entries,
        &holidays,
        &subject_caps,
        &course_caps,
        tr,
    ))
}

#[derive(Debug, FromRow)]
struct CandidateOverlapRow {
    course_id: i32,
    course_name: String,
    employee_id: i32,
    subject_name: String,
    classroom_id: i32,
    start_time: NaiveTime,
    end_time: NaiveTime,
}

#[derive(Debug, FromRow)]
struct CandidateMetaRow {
    course_name: String,
    course_total_hours: Decimal,
    employee_name: String,
    subject_name: String,
    classroom_name: String,
    subject_planned_hours: Decimal,
}

/// Evaluate a candidate lesson (before or immediately after save) for real-time
/// inline modal warnings and API response payloads.
pub async fn check_candidate_lesson_conflicts(
    pool: &PgPool,
    cand: &CandidateLesson,
    tr: I18n,
) -> Result<ConflictCheckResponse, AppError> {
    if cand.end_time <= cand.start_time {
        return Ok(ConflictCheckResponse {
            has_conflicts: false,
            has_danger: false,
            warnings: Vec::new(),
        });
    }

    let meta = sqlx::query_as::<_, CandidateMetaRow>(
        "SELECT
             c.name AS course_name,
             c.total_hours AS course_total_hours,
             e.first_name || ' ' || e.last_name AS employee_name,
             s.name AS subject_name,
             cl.name AS classroom_name,
             COALESCE(cs.required_hours, NULLIF(s.default_hours, 0), 0) AS subject_planned_hours
         FROM courses c
         JOIN employees e ON e.id = $2
         JOIN subjects s ON s.id = $3
         JOIN classrooms cl ON cl.id = $4
         LEFT JOIN course_subjects cs
           ON cs.course_id = c.id AND cs.subject_id = s.id
         WHERE c.id = $1",
    )
    .bind(cand.course_id)
    .bind(cand.employee_id)
    .bind(cand.subject_id)
    .bind(cand.classroom_id)
    .fetch_optional(pool)
    .await?;

    let Some(meta) = meta else {
        return Ok(ConflictCheckResponse {
            has_conflicts: false,
            has_danger: false,
            warnings: Vec::new(),
        });
    };

    let mut warnings: Vec<ConflictBadge> = Vec::new();
    let date_str = format_date_it(cand.lesson_date);

    // 1. Overlapping lessons on the same date across any course
    let overlaps = sqlx::query_as::<_, CandidateOverlapRow>(
        "SELECT
             se.course_id,
             c.name AS course_name,
             se.employee_id,
             s.name AS subject_name,
             se.classroom_id,
             se.start_time,
             se.end_time
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         WHERE se.lesson_date = $1
           AND se.start_time < $3
           AND se.end_time > $2
           AND ($4::INT IS NULL OR se.id <> $4)
           AND (
               se.employee_id = $5
               OR se.classroom_id = $6
               OR se.course_id = $7
           )
         ORDER BY se.start_time ASC, se.id ASC",
    )
    .bind(cand.lesson_date)
    .bind(cand.start_time)
    .bind(cand.end_time)
    .bind(cand.exclude_entry_id)
    .bind(cand.employee_id)
    .bind(cand.classroom_id)
    .bind(cand.course_id)
    .fetch_all(pool)
    .await?;

    for ov in overlaps {
        let win = fmt_window(ov.start_time, ov.end_time);
        if ov.employee_id == cand.employee_id {
            push_unique_badge(
                &mut warnings,
                ConflictBadge {
                    kind: "instructor_clash".to_string(),
                    severity: "danger".to_string(),
                    label: tr.t("conflict.badge_instructor").to_string(),
                    detail: tr.conflict_instructor_detail(
                        &meta.employee_name,
                        &date_str,
                        &win,
                        &ov.course_name,
                    ),
                },
            );
        }
        if ov.classroom_id == cand.classroom_id {
            push_unique_badge(
                &mut warnings,
                ConflictBadge {
                    kind: "room_clash".to_string(),
                    severity: "danger".to_string(),
                    label: tr.t("conflict.badge_room").to_string(),
                    detail: tr.conflict_room_detail(
                        &meta.classroom_name,
                        &date_str,
                        &win,
                        &ov.course_name,
                    ),
                },
            );
        }
        if ov.course_id == cand.course_id {
            push_unique_badge(
                &mut warnings,
                ConflictBadge {
                    kind: "group_clash".to_string(),
                    severity: "danger".to_string(),
                    label: tr.t("conflict.badge_group").to_string(),
                    detail: tr.conflict_group_detail(
                        &meta.course_name,
                        &date_str,
                        &win,
                        &ov.subject_name,
                    ),
                },
            );
        }
    }

    // 2. Configured holiday / closure on candidate date
    let holidays = sqlx::query_as::<_, Holiday>(
        "SELECT id, name, day, month, year, end_day, end_month, end_year, is_recurring, rule
         FROM holidays
         WHERE is_recurring = TRUE
            OR rule IS NOT NULL
            OR (year <= $1 AND COALESCE(end_year, year) >= $1)
         ORDER BY is_recurring DESC, id ASC",
    )
    .bind(cand.lesson_date.year())
    .fetch_all(pool)
    .await?;

    let holiday_names: Vec<&str> = holidays
        .iter()
        .filter(|h| h.matches_date(cand.lesson_date))
        .map(|h| h.name.as_str())
        .collect();
    if !holiday_names.is_empty() {
        let joined = holiday_names.join(" / ");
        push_unique_badge(
            &mut warnings,
            ConflictBadge {
                kind: "holiday".to_string(),
                severity: "warning".to_string(),
                label: tr.t("conflict.badge_holiday").to_string(),
                detail: tr.conflict_holiday_detail(&joined, &date_str),
            },
        );
    }

    // 3. Projected subject & course hours (excluding the entry being edited, plus candidate hours)
    let existing_subject_hours: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(hours_count), 0)
         FROM schedule_entries
         WHERE course_id = $1
           AND subject_id = $2
           AND ($3::INT IS NULL OR id <> $3)",
    )
    .bind(cand.course_id)
    .bind(cand.subject_id)
    .bind(cand.exclude_entry_id)
    .fetch_one(pool)
    .await?;

    let projected_subject = existing_subject_hours + cand.hours_count;
    match compute_hours_cap_status(projected_subject, meta.subject_planned_hours) {
        HoursCapStatus::Overload => {
            let over = projected_subject - meta.subject_planned_hours;
            push_unique_badge(
                &mut warnings,
                ConflictBadge {
                    kind: "overload".to_string(),
                    severity: "danger".to_string(),
                    label: tr.t("conflict.badge_overload").to_string(),
                    detail: tr.conflict_subject_overload_detail(
                        &meta.subject_name,
                        &fmt_hours(projected_subject),
                        &fmt_hours(meta.subject_planned_hours),
                        &fmt_hours(over),
                    ),
                },
            );
        }
        HoursCapStatus::NearCap => {
            let pct = compute_hours_cap_pct(projected_subject, meta.subject_planned_hours);
            push_unique_badge(
                &mut warnings,
                ConflictBadge {
                    kind: "near_cap".to_string(),
                    severity: "warning".to_string(),
                    label: tr.t("conflict.badge_near_cap").to_string(),
                    detail: tr.conflict_subject_near_cap_detail(
                        &meta.subject_name,
                        &fmt_hours(projected_subject),
                        &fmt_hours(meta.subject_planned_hours),
                        pct,
                    ),
                },
            );
        }
        HoursCapStatus::Normal | HoursCapStatus::Complete => {}
    }

    let existing_course_hours: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(hours_count), 0)
         FROM schedule_entries
         WHERE course_id = $1
           AND ($2::INT IS NULL OR id <> $2)",
    )
    .bind(cand.course_id)
    .bind(cand.exclude_entry_id)
    .fetch_one(pool)
    .await?;

    let projected_course = existing_course_hours + cand.hours_count;
    if compute_hours_cap_status(projected_course, meta.course_total_hours) == HoursCapStatus::Overload {
        let over = projected_course - meta.course_total_hours;
        push_unique_badge(
            &mut warnings,
            ConflictBadge {
                kind: "overload".to_string(),
                severity: "danger".to_string(),
                label: tr.t("conflict.badge_overload").to_string(),
                detail: tr.conflict_course_overload_detail(
                    &meta.course_name,
                    &fmt_hours(projected_course),
                    &fmt_hours(meta.course_total_hours),
                    &fmt_hours(over),
                ),
            },
        );
    }

    warnings.sort_by_key(|b| if b.severity == "danger" { 0 } else { 1 });
    let has_danger = warnings.iter().any(|w| w.severity == "danger");
    let has_conflicts = !warnings.is_empty();

    Ok(ConflictCheckResponse {
        has_conflicts,
        has_danger,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    fn make_entry(
        id: i32,
        course_id: i32,
        course_name: &str,
        employee_id: i32,
        employee_name: &str,
        subject_id: i32,
        subject_name: &str,
        classroom_id: i32,
        classroom_name: &str,
        date: (i32, u32, u32),
        start: (u32, u32),
        end: (u32, u32),
    ) -> RangeEntryRow {
        RangeEntryRow {
            id,
            course_id,
            course_name: course_name.to_string(),
            employee_id,
            employee_name: employee_name.to_string(),
            subject_id,
            subject_name: subject_name.to_string(),
            classroom_id,
            classroom_name: classroom_name.to_string(),
            lesson_date: NaiveDate::from_ymd_opt(date.0, date.1, date.2).unwrap(),
            start_time: NaiveTime::from_hms_opt(start.0, start.1, 0).unwrap(),
            end_time: NaiveTime::from_hms_opt(end.0, end.1, 0).unwrap(),
        }
    }

    #[test]
    fn hours_cap_status_handles_normal_near_cap_complete_and_overload() {
        assert_eq!(
            compute_hours_cap_status(Decimal::from(89), Decimal::from(100)),
            HoursCapStatus::Normal
        );
        assert_eq!(
            compute_hours_cap_status(Decimal::from(90), Decimal::from(100)),
            HoursCapStatus::NearCap
        );
        assert_eq!(
            compute_hours_cap_status(Decimal::from(100), Decimal::from(100)),
            HoursCapStatus::Complete
        );
        assert_eq!(
            compute_hours_cap_status(Decimal::from(101), Decimal::from(100)),
            HoursCapStatus::Overload
        );
        assert_eq!(
            compute_hours_cap_status(Decimal::from(10), Decimal::ZERO),
            HoursCapStatus::Normal
        );
    }

    #[test]
    fn detects_instructor_room_group_holiday_and_overload_while_clean_stays_empty() {
        let entries = vec![
            // Entry 1 & 2: same instructor (10) & same classroom (20) across different courses -> instructor_clash + room_clash
            make_entry(1, 1, "Course A", 10, "Mario Rossi", 100, "Math", 20, "Lab 1", (2026, 12, 10), (9, 0), (13, 0)),
            make_entry(2, 2, "Course B", 10, "Mario Rossi", 101, "Law", 20, "Lab 1", (2026, 12, 10), (11, 0), (15, 0)),
            // Entry 3 & 4: same course (3) overlapping -> group_clash
            make_entry(3, 3, "Course C", 11, "Anna Verdi", 102, "IT", 21, "Room 2", (2026, 12, 11), (9, 0), (12, 0)),
            make_entry(4, 3, "Course C", 12, "Luca Neri", 103, "English", 22, "Room 3", (2026, 12, 11), (10, 0), (13, 0)),
            // Entry 5: on Christmas holiday -> holiday
            make_entry(5, 4, "Course D", 13, "Sara Blu", 104, "Safety", 23, "Room 4", (2026, 12, 25), (9, 0), (12, 0)),
            // Entry 6: completely clean normal lesson -> NO badges
            make_entry(6, 5, "Course E", 14, "Paolo Gialli", 105, "Design", 24, "Room 5", (2026, 12, 14), (9, 0), (12, 0)),
        ];

        let holidays = vec![
            Holiday {
                id: 1,
                name: "Christmas".to_string(),
                day: 25,
                month: 12,
                year: None,
                end_day: None,
                end_month: None,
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

        let mut subject_caps = HashMap::new();
        subject_caps.insert((1, 100), (Decimal::from(44), Decimal::from(40))); // Overload
        subject_caps.insert((5, 105), (Decimal::from(20), Decimal::from(40))); // Normal (50%)

        let mut course_caps = HashMap::new();
        course_caps.insert(1, (Decimal::from(44), Decimal::from(100)));
        course_caps.insert(5, (Decimal::from(20), Decimal::from(100)));

        let map = analyze_entries_in_memory(
            &entries,
            &holidays,
            &subject_caps,
            &course_caps,
            I18n::new(Lang::En),
        );

        let b1 = map.get(&1).expect("entry 1 must have conflicts");
        assert!(b1.iter().any(|b| b.kind == "instructor_clash" && b.severity == "danger"));
        assert!(b1.iter().any(|b| b.kind == "room_clash" && b.severity == "danger"));
        assert!(b1.iter().any(|b| b.kind == "overload" && b.severity == "danger"));

        let b3 = map.get(&3).expect("entry 3 must have group clash");
        assert!(b3.iter().any(|b| b.kind == "group_clash" && b.severity == "danger"));

        let b5 = map.get(&5).expect("entry 5 must have holiday warning");
        assert!(b5.iter().any(|b| b.kind == "holiday" && b.severity == "warning"));

        assert!(!map.contains_key(&6), "clean lesson 6 must have zero badges");
    }

    #[test]
    fn movable_holidays_trigger_holiday_warning_badge() {
        let entries = vec![
            // Lesson on Pasquetta 2026 (2026-04-06)
            make_entry(10, 1, "Course A", 10, "Mario Rossi", 100, "Excel", 20, "Room 1", (2026, 4, 6), (9, 0), (12, 0)),
            // Lesson on Festa Patronale Corato 2027 (3rd Sunday of Aug = 2027-08-15)
            make_entry(11, 1, "Course A", 10, "Mario Rossi", 100, "Excel", 20, "Room 1", (2027, 8, 15), (9, 0), (12, 0)),
        ];
        let holidays = vec![
            Holiday {
                id: 2,
                name: "Pasquetta".to_string(),
                day: 1,
                month: 1,
                year: None,
                end_day: None,
                end_month: None,
                end_year: None,
                is_recurring: true,
                rule: Some("easter:+1".to_string()),
            },
            Holiday {
                id: 3,
                name: "Festa Patronale Corato".to_string(),
                day: 1,
                month: 1,
                year: None,
                end_day: None,
                end_month: None,
                end_year: None,
                is_recurring: true,
                rule: Some("nth_weekday:3:sun:8".to_string()),
            },
        ];
        let map = analyze_entries_in_memory(
            &entries,
            &holidays,
            &HashMap::new(),
            &HashMap::new(),
            I18n::new(Lang::En),
        );
        assert!(map.get(&10).unwrap().iter().any(|b| b.kind == "holiday" && b.detail.contains("Pasquetta")));
        assert!(map.get(&11).unwrap().iter().any(|b| b.kind == "holiday" && b.detail.contains("Festa Patronale Corato")));
    }
}
