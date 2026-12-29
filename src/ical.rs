use std::env;

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
    Extension, Form, Router,
};
use chrono::{Duration, NaiveDate, NaiveTime, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use sqlx::{FromRow, PgPool};

use crate::{
    audit,
    auth::AuthUser,
    email::{self, EmailAttachment},
    errors::AppError,
    i18n::I18n,
    AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/courses/{id}/export.ics", get(export_course_ics))
        .route("/staff/{id}/export.ics", get(export_staff_ics))
        .route("/students/{id}/export.ics", get(export_student_ics))
        .route("/schedule/export.ics", get(export_schedule_ics))
        .route("/courses/{id}/email-ical", post(email_course_ical))
        .route("/staff/{id}/email-ical", post(email_staff_ical))
        .route("/students/{id}/email-ical", post(email_student_ical))
}

#[derive(Debug, Deserialize)]
pub struct ScheduleIcsQuery {
    pub course_id: Option<String>,
    pub employee_id: Option<String>,
    pub classroom_id: Option<String>,
    pub session: Option<String>,
    pub month: Option<String>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

#[derive(Debug, Clone, FromRow)]
struct IcalLessonRow {
    id: i32,
    course_name: String,
    subject_name: String,
    employee_name: String,
    classroom_name: String,
    lesson_date: NaiveDate,
    start_time: NaiveTime,
    end_time: NaiveTime,
    hours_count: Decimal,
    notes: Option<String>,
}

/// Escape RFC 5545 TEXT property values (`\`, `;`, `,`, and newlines).
pub fn escape_ics_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out
}

/// Fold a single content line at <= 75 UTF-8 octets per RFC 5545 Section 3.1,
/// inserting `\r\n ` between folded segments and terminating with `\r\n`.
pub fn push_folded_ics_line(buf: &mut String, line: &str) {
    const MAX_OCTETS: usize = 75;
    if line.len() <= MAX_OCTETS {
        buf.push_str(line);
        buf.push_str("\r\n");
        return;
    }

    let mut current_bytes = 0usize;
    let mut limit = MAX_OCTETS;
    for ch in line.chars() {
        let ch_len = ch.len_utf8();
        if current_bytes + ch_len > limit && current_bytes > 0 {
            buf.push_str("\r\n ");
            current_bytes = 1; // leading space octet counts toward the 75-octet limit
            limit = MAX_OCTETS;
        }
        buf.push(ch);
        current_bytes += ch_len;
    }
    buf.push_str("\r\n");
}

fn sanitize_filename_slug(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_underscore = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(60).collect()
    }
}

pub fn resolve_uid_host(headers: &HeaderMap) -> String {
    if let Ok(base) = env::var("APP_BASE_URL") {
        let trimmed = base.trim();
        let without_scheme = trimmed
            .strip_prefix("https://")
            .or_else(|| trimmed.strip_prefix("http://"))
            .unwrap_or(trimmed);
        if let Some(host_port) = without_scheme.split('/').next() {
            let host = host_port.split(':').next().unwrap_or("").trim();
            if !host.is_empty() {
                return host.to_ascii_lowercase();
            }
        }
    }
    if let Some(h) = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
    {
        let host = h.split(',').next().unwrap_or("").split(':').next().unwrap_or("").trim();
        if !host.is_empty() {
            return host.to_ascii_lowercase();
        }
    }
    "course-scheduler.local".to_string()
}

fn render_ics_calendar(
    cal_name: &str,
    uid_host: &str,
    lessons: &[IcalLessonRow],
    dtstamp_utc: &str,
    tr: I18n,
) -> String {
    let mut out = String::with_capacity(1024 + lessons.len() * 320);

    push_folded_ics_line(&mut out, "BEGIN:VCALENDAR");
    push_folded_ics_line(&mut out, "VERSION:2.0");
    push_folded_ics_line(&mut out, "PRODID:-//Course Scheduler//DidatticaWeb//EN");
    push_folded_ics_line(&mut out, "CALSCALE:GREGORIAN");
    push_folded_ics_line(&mut out, "METHOD:PUBLISH");
    push_folded_ics_line(&mut out, &format!("X-WR-CALNAME:{}", escape_ics_text(cal_name)));
    push_folded_ics_line(&mut out, "X-WR-TIMEZONE:Europe/Rome");

    // RFC 5545 VTIMEZONE definition for Europe/Rome (CET/CEST)
    for tz_line in [
        "BEGIN:VTIMEZONE",
        "TZID:Europe/Rome",
        "X-LIC-LOCATION:Europe/Rome",
        "BEGIN:DAYLIGHT",
        "TZOFFSETFROM:+0100",
        "TZOFFSETTO:+0200",
        "TZNAME:CEST",
        "DTSTART:19700329T020000",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU",
        "END:DAYLIGHT",
        "BEGIN:STANDARD",
        "TZOFFSETFROM:+0200",
        "TZOFFSETTO:+0100",
        "TZNAME:CET",
        "DTSTART:19701025T030000",
        "RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU",
        "END:STANDARD",
        "END:VTIMEZONE",
    ] {
        push_folded_ics_line(&mut out, tz_line);
    }

    for l in lessons {
        let dt_start = format!(
            "{}T{}",
            l.lesson_date.format("%Y%m%d"),
            l.start_time.format("%H%M%S")
        );
        let dt_end = format!(
            "{}T{}",
            l.lesson_date.format("%Y%m%d"),
            l.end_time.format("%H%M%S")
        );
        let summary = format!("{} — {}", l.subject_name, l.course_name);

        let mut desc_lines = vec![
            format!("{}: {}", tr.t("ical.desc_course"), l.course_name),
            format!("{}: {}", tr.t("ical.desc_instructor"), l.employee_name),
            format!("{}: {}h", tr.t("ical.desc_hours"), l.hours_count.normalize()),
        ];
        if let Some(notes) = l.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            desc_lines.push(format!("{}: {}", tr.t("ical.desc_notes"), notes));
        }
        let description = desc_lines.join("\n");

        push_folded_ics_line(&mut out, "BEGIN:VEVENT");
        push_folded_ics_line(&mut out, &format!("UID:lesson-{}@{}", l.id, uid_host));
        push_folded_ics_line(&mut out, &format!("DTSTAMP:{dtstamp_utc}"));
        push_folded_ics_line(&mut out, &format!("DTSTART;TZID=Europe/Rome:{dt_start}"));
        push_folded_ics_line(&mut out, &format!("DTEND;TZID=Europe/Rome:{dt_end}"));
        push_folded_ics_line(&mut out, &format!("SUMMARY:{}", escape_ics_text(&summary)));
        if !l.classroom_name.trim().is_empty() {
            push_folded_ics_line(
                &mut out,
                &format!("LOCATION:{}", escape_ics_text(l.classroom_name.trim())),
            );
        }
        push_folded_ics_line(
            &mut out,
            &format!("DESCRIPTION:{}", escape_ics_text(&description)),
        );
        push_folded_ics_line(&mut out, "END:VEVENT");
    }

    push_folded_ics_line(&mut out, "END:VCALENDAR");
    out
}

fn build_ics_response(filename: &str, body: String) -> Response {
    let disposition = format!("attachment; filename=\"{filename}\"");
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "text/calendar; charset=utf-8".to_string(),
            ),
            (header::CONTENT_DISPOSITION, disposition),
            (
                header::CACHE_CONTROL,
                "no-store, no-cache, must-revalidate".to_string(),
            ),
        ],
        body,
    )
        .into_response()
}

/// Generate a course's `.ics` file in memory (`(course_name, filename, ics_body)`).
pub async fn generate_course_ics(
    pool: &PgPool,
    course_id: i32,
    uid_host: &str,
    tr: I18n,
) -> Result<(String, String, String), AppError> {
    let course_name: String = sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Course {course_id} not found.")))?;

    let lessons = sqlx::query_as::<_, IcalLessonRow>(
        "SELECT
             se.id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             se.notes
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.course_id = $1
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let dtstamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let ics = render_ics_calendar(&course_name, uid_host, &lessons, &dtstamp, tr);
    let slug = sanitize_filename_slug(&course_name, &format!("course_{course_id}"));
    Ok((course_name, format!("course_{slug}.ics"), ics))
}

async fn export_course_ics(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Path(course_id): Path<i32>,
) -> Result<Response, AppError> {
    let host = resolve_uid_host(&headers);
    let (_, filename, ics) = generate_course_ics(&state.pool, course_id, &host, tr).await?;
    Ok(build_ics_response(&filename, ics))
}

#[derive(Debug, Deserialize)]
struct CourseIcalEmailForm {
    recipient_email: String,
}

async fn email_course_ical(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Path(course_id): Path<i32>,
    Form(form): Form<CourseIcalEmailForm>,
) -> Result<Response, AppError> {
    let fallback = format!("/courses/{course_id}");
    let back = sanitize_redirect_back(&headers, &fallback);

    let Some(smtp_cfg) = &state.smtp else {
        let msg = url_encode_param(tr.t("print.email_smtp_not_configured"));
        return Ok(Redirect::to(&format!("{back}?ical_err={msg}")).into_response());
    };

    let to_email = form.recipient_email.trim().to_string();
    if to_email.is_empty()
        || to_email.chars().any(char::is_whitespace)
        || !to_email.contains('@')
        || !to_email.split('@').nth(1).is_some_and(|d| d.contains('.'))
    {
        let msg = url_encode_param(tr.t("ical.email_invalid"));
        return Ok(Redirect::to(&format!("{back}?ical_err={msg}")).into_response());
    }

    let host = resolve_uid_host(&headers);
    let (course_name, filename, ics) =
        generate_course_ics(&state.pool, course_id, &host, tr).await?;
    let subject = format!("{} — {}", tr.t("ical.email_subject"), course_name);
    let body = tr
        .t("ical.course_email_body")
        .replace("{course}", &course_name);

    match email::send_email_with_attachments(
        smtp_cfg,
        &to_email,
        &subject,
        &body,
        vec![EmailAttachment {
            filename: filename.clone(),
            content_type: "text/calendar; charset=utf-8".to_string(),
            body: ics.into_bytes(),
        }],
    )
    .await
    {
        Ok(()) => {
            email::record_email_log(
                &state.pool,
                &to_email,
                "course_ical",
                Some(i64::from(course_id)),
                None,
                &subject,
                "sent",
                None,
            )
            .await;
            let _ = audit::log_event(
                &state.pool,
                Some(&user),
                "EMAIL_ICAL",
                "course",
                Some(&course_id.to_string()),
                &format!("Emailed course iCal ({filename}) for '{course_name}' to <{to_email}>"),
                None,
                Some(json!({ "recipient": to_email, "filename": filename })),
                false,
            )
            .await;
            let to_enc = url_encode_param(&to_email);
            Ok(Redirect::to(&format!("{back}?ical_ok=1&ical_to={to_enc}")).into_response())
        }
        Err(err) => {
            email::record_email_log(
                &state.pool,
                &to_email,
                "course_ical",
                Some(i64::from(course_id)),
                None,
                &subject,
                "failed",
                Some(&err),
            )
            .await;
            let err_enc = url_encode_param(&err);
            Ok(Redirect::to(&format!("{back}?ical_err={err_enc}")).into_response())
        }
    }
}

/// Generate a staff member's `.ics` file in memory (`(full_name, filename, ics_body)`).
pub async fn generate_staff_ics(
    pool: &PgPool,
    employee_id: i32,
    uid_host: &str,
    tr: I18n,
) -> Result<(String, String, String), AppError> {
    let staff_name: String = sqlx::query_scalar(
        "SELECT first_name || ' ' || last_name FROM employees WHERE id = $1",
    )
    .bind(employee_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Staff member {employee_id} not found.")))?;

    let lessons = sqlx::query_as::<_, IcalLessonRow>(
        "SELECT
             se.id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             se.notes
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE se.employee_id = $1
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(employee_id)
    .fetch_all(pool)
    .await?;

    let dtstamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let ics = render_ics_calendar(&staff_name, uid_host, &lessons, &dtstamp, tr);
    let slug = sanitize_filename_slug(&staff_name, &format!("staff_{employee_id}"));
    Ok((staff_name, format!("schedule_{slug}.ics"), ics))
}

/// Generate a student's `.ics` file across all courses they are enrolled in (`(full_name, filename, ics_body)`).
pub async fn generate_student_ics(
    pool: &PgPool,
    student_id: i32,
    uid_host: &str,
    tr: I18n,
) -> Result<(String, String, String), AppError> {
    let student_name: String = sqlx::query_scalar(
        "SELECT first_name || ' ' || last_name FROM students WHERE id = $1",
    )
    .bind(student_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Student {student_id} not found.")))?;

    let lessons = sqlx::query_as::<_, IcalLessonRow>(
        "SELECT
             se.id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             se.notes
         FROM schedule_entries se
         JOIN enrollments en ON en.course_id = se.course_id AND en.student_id = $1
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(student_id)
    .fetch_all(pool)
    .await?;

    let dtstamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let ics = render_ics_calendar(&student_name, uid_host, &lessons, &dtstamp, tr);
    let slug = sanitize_filename_slug(&student_name, &format!("student_{student_id}"));
    Ok((student_name, format!("schedule_{slug}.ics"), ics))
}

/// Generate a filtered `.ics` attachment for batch PDF course/staff emails.
#[allow(clippy::too_many_arguments)]
pub async fn generate_filtered_ics(
    pool: &PgPool,
    cal_name: &str,
    filename_hint: &str,
    course_id: Option<i32>,
    employee_id: Option<i32>,
    subject_id: Option<i32>,
    classroom_id: Option<i32>,
    session_sql: Option<&str>,
    from_date: Option<NaiveDate>,
    to_date: Option<NaiveDate>,
    uid_host: &str,
    tr: I18n,
) -> Result<(String, String), AppError> {
    let lessons = sqlx::query_as::<_, IcalLessonRow>(
        "SELECT
             se.id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             se.notes
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE ($1::INT IS NULL OR se.course_id = $1)
           AND ($2::INT IS NULL OR se.employee_id = $2)
           AND ($3::INT IS NULL OR se.subject_id = $3)
           AND ($4::INT IS NULL OR se.classroom_id = $4)
           AND ($5::TEXT IS NULL OR c.session_type::TEXT = $5)
           AND ($6::DATE IS NULL OR se.lesson_date >= $6)
           AND ($7::DATE IS NULL OR se.lesson_date <= $7)
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .bind(employee_id)
    .bind(subject_id)
    .bind(classroom_id)
    .bind(session_sql)
    .bind(from_date)
    .bind(to_date)
    .fetch_all(pool)
    .await?;

    let dtstamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let ics = render_ics_calendar(cal_name, uid_host, &lessons, &dtstamp, tr);
    let slug = sanitize_filename_slug(filename_hint, "schedule");
    Ok((format!("schedule_{slug}.ics"), ics))
}

async fn export_staff_ics(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Path(employee_id): Path<i32>,
) -> Result<Response, AppError> {
    let host = resolve_uid_host(&headers);
    let (_, filename, ics) = generate_staff_ics(&state.pool, employee_id, &host, tr).await?;
    Ok(build_ics_response(&filename, ics))
}

async fn export_student_ics(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Path(student_id): Path<i32>,
) -> Result<Response, AppError> {
    let host = resolve_uid_host(&headers);
    let (_, filename, ics) = generate_student_ics(&state.pool, student_id, &host, tr).await?;
    Ok(build_ics_response(&filename, ics))
}

fn sanitize_redirect_back(headers: &HeaderMap, fallback: &str) -> String {
    let Some(raw) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) else {
        return fallback.to_string();
    };
    let path_and_q = if raw.starts_with('/') && !raw.starts_with("//") {
        raw
    } else if let Some(rest) = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"))
    {
        match rest.find('/') {
            Some(idx) => &rest[idx..],
            None => return fallback.to_string(),
        }
    } else {
        return fallback.to_string();
    };
    let base_path = path_and_q.split('?').next().unwrap_or(fallback);
    if base_path.starts_with('/') && !base_path.starts_with("//") {
        base_path.to_string()
    } else {
        fallback.to_string()
    }
}

fn url_encode_param(val: &str) -> String {
    let mut out = String::with_capacity(val.len() * 2);
    for b in val.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

async fn email_staff_ical(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Path(employee_id): Path<i32>,
) -> Result<Response, AppError> {
    if !user.is_admin() {
        return Err(AppError::Forbidden(tr.t("ical.email_forbidden").to_string()));
    }

    let back = sanitize_redirect_back(&headers, "/employees/hours");

    let Some(smtp_cfg) = &state.smtp else {
        let msg = url_encode_param(tr.t("print.email_smtp_not_configured"));
        return Ok(Redirect::to(&format!("{back}?ical_err={msg}")).into_response());
    };

    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT first_name || ' ' || last_name, NULLIF(BTRIM(email), '')
         FROM employees
         WHERE id = $1",
    )
    .bind(employee_id)
    .fetch_optional(&state.pool)
    .await?;

    let Some((staff_name, email_opt)) = row else {
        return Err(AppError::NotFound(format!(
            "Staff member {employee_id} not found."
        )));
    };

    let Some(to_email) = email_opt.filter(|e| e.contains('@')) else {
        let msg = url_encode_param(tr.t("ical.email_missing"));
        return Ok(Redirect::to(&format!("{back}?ical_err={msg}")).into_response());
    };

    let host = resolve_uid_host(&headers);
    let (_, filename, ics) = generate_staff_ics(&state.pool, employee_id, &host, tr).await?;
    let subject = format!("{} — {}", tr.t("ical.email_subject"), staff_name);
    let body = tr
        .t("ical.email_body")
        .replace("{name}", &staff_name);

    match email::send_email_with_attachments(
        smtp_cfg,
        &to_email,
        &subject,
        &body,
        vec![EmailAttachment {
            filename: filename.clone(),
            content_type: "text/calendar; charset=utf-8".to_string(),
            body: ics.into_bytes(),
        }],
    )
    .await
    {
        Ok(()) => {
            email::record_email_log(
                &state.pool,
                &to_email,
                "staff_ical",
                None,
                Some(i64::from(employee_id)),
                &subject,
                "sent",
                None,
            )
            .await;
            let _ = audit::log_event(
                &state.pool,
                Some(&user),
                "EMAIL_ICAL",
                "employee",
                Some(&employee_id.to_string()),
                &format!("Emailed iCal ({filename}) to staff '{staff_name}' <{to_email}>"),
                None,
                Some(json!({ "recipient": to_email, "filename": filename })),
                false,
            )
            .await;
            let to_enc = url_encode_param(&to_email);
            Ok(Redirect::to(&format!("{back}?ical_ok=1&ical_to={to_enc}")).into_response())
        }
        Err(err) => {
            email::record_email_log(
                &state.pool,
                &to_email,
                "staff_ical",
                None,
                Some(i64::from(employee_id)),
                &subject,
                "failed",
                Some(&err),
            )
            .await;
            let err_enc = url_encode_param(&err);
            Ok(Redirect::to(&format!("{back}?ical_err={err_enc}")).into_response())
        }
    }
}

async fn email_student_ical(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Path(student_id): Path<i32>,
) -> Result<Response, AppError> {
    if !user.is_admin() {
        return Err(AppError::Forbidden(tr.t("ical.email_forbidden").to_string()));
    }

    let back = sanitize_redirect_back(&headers, "/students");

    let Some(smtp_cfg) = &state.smtp else {
        let msg = url_encode_param(tr.t("print.email_smtp_not_configured"));
        return Ok(Redirect::to(&format!("{back}?ical_err={msg}")).into_response());
    };

    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT first_name || ' ' || last_name, NULLIF(BTRIM(email), '')
         FROM students
         WHERE id = $1",
    )
    .bind(student_id)
    .fetch_optional(&state.pool)
    .await?;

    let Some((student_name, email_opt)) = row else {
        return Err(AppError::NotFound(format!("Student {student_id} not found.")));
    };

    let Some(to_email) = email_opt.filter(|e| e.contains('@')) else {
        let msg = url_encode_param(tr.t("ical.email_missing"));
        return Ok(Redirect::to(&format!("{back}?ical_err={msg}")).into_response());
    };

    let host = resolve_uid_host(&headers);
    let (_, filename, ics) = generate_student_ics(&state.pool, student_id, &host, tr).await?;
    let subject = format!("{} — {}", tr.t("ical.email_subject"), student_name);
    let body = tr
        .t("ical.email_body")
        .replace("{name}", &student_name);

    match email::send_email_with_attachments(
        smtp_cfg,
        &to_email,
        &subject,
        &body,
        vec![EmailAttachment {
            filename: filename.clone(),
            content_type: "text/calendar; charset=utf-8".to_string(),
            body: ics.into_bytes(),
        }],
    )
    .await
    {
        Ok(()) => {
            email::record_email_log(
                &state.pool,
                &to_email,
                "student_ical",
                None,
                None,
                &subject,
                "sent",
                None,
            )
            .await;
            let _ = audit::log_event(
                &state.pool,
                Some(&user),
                "EMAIL_ICAL",
                "student",
                Some(&student_id.to_string()),
                &format!("Emailed iCal ({filename}) to student '{student_name}' <{to_email}>"),
                None,
                Some(json!({ "recipient": to_email, "filename": filename })),
                false,
            )
            .await;
            let to_enc = url_encode_param(&to_email);
            Ok(Redirect::to(&format!("{back}?ical_ok=1&ical_to={to_enc}")).into_response())
        }
        Err(err) => {
            email::record_email_log(
                &state.pool,
                &to_email,
                "student_ical",
                None,
                None,
                &subject,
                "failed",
                Some(&err),
            )
            .await;
            let err_enc = url_encode_param(&err);
            Ok(Redirect::to(&format!("{back}?ical_err={err_enc}")).into_response())
        }
    }
}

fn parse_opt_i32(raw: Option<&str>) -> Option<i32> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i32>().ok())
}

fn parse_month_bounds(raw: Option<&str>) -> Option<(NaiveDate, NaiveDate)> {
    let trimmed = raw?.trim();
    let (y_str, m_str) = trimmed.split_once('-')?;
    let y: i32 = y_str.parse().ok()?;
    let m: u32 = m_str.parse().ok()?;
    let first = NaiveDate::from_ymd_opt(y, m, 1)?;
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    let last = NaiveDate::from_ymd_opt(ny, nm, 1)? - Duration::days(1);
    Some((first, last))
}

async fn export_schedule_ics(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Query(q): Query<ScheduleIcsQuery>,
) -> Result<Response, AppError> {
    let course_id = parse_opt_i32(q.course_id.as_deref());
    let employee_id = parse_opt_i32(q.employee_id.as_deref());
    let classroom_id = parse_opt_i32(q.classroom_id.as_deref());
    let session_sql: Option<&str> = match q
        .session
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_uppercase)
        .as_deref()
    {
        Some("MORNING") => Some("MORNING"),
        Some("AFTERNOON") => Some("AFTERNOON"),
        _ => None,
    };

    let (from_date, to_date) = if q.from.is_some() || q.to.is_some() {
        (q.from, q.to)
    } else if let Some((m_start, m_end)) = parse_month_bounds(q.month.as_deref()) {
        (Some(m_start), Some(m_end))
    } else {
        (None, None)
    };

    let lessons = sqlx::query_as::<_, IcalLessonRow>(
        "SELECT
             se.id,
             c.name AS course_name,
             s.name AS subject_name,
             e.first_name || ' ' || e.last_name AS employee_name,
             cl.name AS classroom_name,
             se.lesson_date,
             se.start_time,
             se.end_time,
             se.hours_count,
             se.notes
         FROM schedule_entries se
         JOIN courses c ON c.id = se.course_id
         JOIN subjects s ON s.id = se.subject_id
         JOIN employees e ON e.id = se.employee_id
         JOIN classrooms cl ON cl.id = se.classroom_id
         WHERE ($1::INT IS NULL OR se.course_id = $1)
           AND ($2::INT IS NULL OR se.employee_id = $2)
           AND ($3::INT IS NULL OR se.classroom_id = $3)
           AND ($4::TEXT IS NULL OR c.session_type::TEXT = $4)
           AND ($5::DATE IS NULL OR se.lesson_date >= $5)
           AND ($6::DATE IS NULL OR se.lesson_date <= $6)
         ORDER BY se.lesson_date ASC, se.start_time ASC, se.id ASC",
    )
    .bind(course_id)
    .bind(employee_id)
    .bind(classroom_id)
    .bind(session_sql)
    .bind(from_date)
    .bind(to_date)
    .fetch_all(&state.pool)
    .await?;

    let cal_name = match q.month.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) => format!("{} ({m})", tr.t("nav.calendar")),
        None => tr.t("nav.calendar").to_string(),
    };
    let filename = match q.month.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) => format!("schedule_{}.ics", sanitize_filename_slug(m, "export")),
        None => "schedule.ics".to_string(),
    };

    let dtstamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let host = resolve_uid_host(&headers);
    let ics = render_ics_calendar(&cal_name, &host, &lessons, &dtstamp, tr);
    Ok(build_ics_response(&filename, ics))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    #[test]
    fn escapes_rfc5545_special_characters_and_newlines() {
        let raw = "Modulo 1, Part A; Lab\\2\r\nSeconda riga\nTerza";
        assert_eq!(
            escape_ics_text(raw),
            "Modulo 1\\, Part A\\; Lab\\\\2\\nSeconda riga\\nTerza"
        );
    }

    #[test]
    fn folds_long_utf8_lines_at_75_octets_with_crlf_space() {
        let mut buf = String::new();
        let long = "SUMMARY:Economia verde, sostenibilità e dematerializzazione dell'ufficio — Addetto Amministrativo";
        push_folded_ics_line(&mut buf, long);
        assert!(buf.ends_with("\r\n"));
        assert!(buf.contains("\r\n "));
        for seg in buf.trim_end_matches("\r\n").split("\r\n") {
            assert!(
                seg.len() <= 75,
                "segment exceeded 75 octets ({}): {:?}",
                seg.len(),
                seg
            );
        }
        // Unfolding must reproduce the exact original UTF-8 string
        let unfolded = buf.trim_end_matches("\r\n").replace("\r\n ", "");
        assert_eq!(unfolded, long);
    }

    #[test]
    fn renders_valid_rfc5545_calendar_with_crlf_and_vevent_fields() {
        let lessons = vec![IcalLessonRow {
            id: 42,
            course_name: "Addetto Amministrativo".to_string(),
            subject_name: "Contabilità, Bilancio; IVA".to_string(),
            employee_name: "Mario Rossi".to_string(),
            classroom_name: "Aula Magna".to_string(),
            lesson_date: NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
            start_time: NaiveTime::from_hms_opt(8, 30, 0).unwrap(),
            end_time: NaiveTime::from_hms_opt(13, 30, 0).unwrap(),
            hours_count: Decimal::from(5),
            notes: Some("Portare calcolatrice\nModulo 1".to_string()),
        }];

        let ics = render_ics_calendar(
            "Addetto Amministrativo",
            "didatticaweb.it",
            &lessons,
            "20261227T170000Z",
            I18n::new(Lang::It),
        );

        // Must use strict CRLF line endings (no bare LF)
        let stripped = ics.replace("\r\n", "");
        assert!(!stripped.contains('\n'));
        assert!(!stripped.contains('\r'));

        let unfolded = ics.replace("\r\n ", "");
        assert!(unfolded.contains("BEGIN:VCALENDAR\r\n"));
        assert!(unfolded.contains("BEGIN:VTIMEZONE\r\nTZID:Europe/Rome\r\n"));
        assert!(unfolded.contains("UID:lesson-42@didatticaweb.it\r\n"));
        assert!(unfolded.contains("DTSTAMP:20261227T170000Z\r\n"));
        assert!(unfolded.contains("DTSTART;TZID=Europe/Rome:20270115T083000\r\n"));
        assert!(unfolded.contains("DTEND;TZID=Europe/Rome:20270115T133000\r\n"));
        assert!(unfolded.contains("SUMMARY:Contabilità\\, Bilancio\\; IVA — Addetto Amministrativo\r\n"));
        assert!(unfolded.contains("LOCATION:Aula Magna\r\n"));
        assert!(unfolded.contains("DESCRIPTION:Corso: Addetto Amministrativo\\nDocente: Mario Rossi\\nOre: 5h\\nNote: Portare calcolatrice\\nModulo 1\r\n"));
        assert!(unfolded.ends_with("END:VCALENDAR\r\n"));
    }
}
