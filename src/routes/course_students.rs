use std::collections::HashSet;

use askama::Template;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgPool};

use crate::{audit, auth::AuthUser, errors::AppError, i18n::I18n, models::Student, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/courses/{id}/students", get(course_students_page))
        .route(
            "/api/courses/{id}/students",
            get(list_course_students).post(create_course_student),
        )
        .route(
            "/api/courses/{id}/students/import-csv",
            post(import_course_students_csv),
        )
        .route(
            "/api/courses/{id}/students/{student_id}",
            put(update_course_student).delete(delete_course_student),
        )
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct CourseStudentRow {
    pub id: i64,
    pub course_id: i64,
    pub source: String,
    pub first_name: String,
    pub last_name: String,
    pub full_name: String,
    pub email: Option<String>,
    pub has_email: bool,
    pub phone: Option<String>,
    pub created_at_it: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
struct CourseStudentDbRow {
    id: i64,
    course_id: i64,
    full_name: String,
    email: Option<String>,
    phone: Option<String>,
    created_at_it: String,
}

#[derive(Debug, Clone, FromRow)]
struct EnrolledStudentDbRow {
    id: i32,
    first_name: String,
    last_name: String,
    email: Option<String>,
    phone: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CourseStudentEmailSummary {
    pub total_count: usize,
    pub with_email_count: usize,
    pub missing_email_count: usize,
}

#[derive(Debug, Deserialize)]
struct UpsertCourseStudentRequest {
    full_name: String,
    email: Option<String>,
    phone: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ImportStudentsCsvRequest {
    csv_text: String,
}

#[derive(Template)]
#[template(path = "course_students.html")]
struct CourseStudentsTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    course_id: i32,
    course_name: String,
    smtp_configured: bool,
    total_count: usize,
    with_email_count: usize,
    missing_email_count: usize,
    students: Vec<CourseStudentRow>,
    available_directory_students: Vec<Student>,
}

fn trim_opt(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub fn normalize_valid_email(opt: &Option<String>) -> Option<String> {
    let trimmed = opt.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
    if trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let (local, domain) = trimmed.split_once('@')?;
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return None;
    }
    Some(trimmed.to_string())
}

/// Fetch all students belonging to a course from BOTH:
/// 1) Global directory enrollments (`enrollments JOIN students`, source = "enrolled")
/// 2) Per-course roster entries (`course_students`, source = "course")
pub async fn fetch_unified_course_students(
    pool: &PgPool,
    course_id: i32,
) -> Result<Vec<CourseStudentRow>, AppError> {
    let enrolled_rows = sqlx::query_as::<_, EnrolledStudentDbRow>(
        "SELECT
             s.id,
             s.first_name,
             s.last_name,
             NULLIF(BTRIM(s.email), '') AS email,
             NULLIF(BTRIM(s.phone), '') AS phone
         FROM enrollments e
         JOIN students s ON s.id = e.student_id
         WHERE e.course_id = $1
         ORDER BY LOWER(s.first_name || ' ' || s.last_name) ASC, s.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let direct_rows = sqlx::query_as::<_, CourseStudentDbRow>(
        "SELECT
             id,
             course_id,
             BTRIM(full_name) AS full_name,
             NULLIF(BTRIM(email), '') AS email,
             NULLIF(BTRIM(phone), '') AS phone,
             to_char(created_at AT TIME ZONE 'Europe/Rome', 'DD-MM-YYYY') AS created_at_it
         FROM course_students
         WHERE course_id = $1
         ORDER BY LOWER(full_name) ASC, id ASC",
    )
    .bind(i64::from(course_id))
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(enrolled_rows.len() + direct_rows.len());

    for r in enrolled_rows {
        let first = r.first_name.trim().to_string();
        let last = r.last_name.trim().to_string();
        let full_name = format!("{first} {last}").trim().to_string();
        let email = trim_opt(&r.email);
        let has_email = normalize_valid_email(&email).is_some();
        out.push(CourseStudentRow {
            id: i64::from(r.id),
            course_id: i64::from(course_id),
            source: "enrolled".to_string(),
            first_name: first,
            last_name: last,
            full_name,
            email,
            has_email,
            phone: trim_opt(&r.phone),
            created_at_it: "—".to_string(),
        });
    }

    for r in direct_rows {
        let email = trim_opt(&r.email);
        let has_email = normalize_valid_email(&email).is_some();
        out.push(CourseStudentRow {
            id: r.id,
            course_id: r.course_id,
            source: "course".to_string(),
            first_name: String::new(),
            last_name: String::new(),
            full_name: r.full_name,
            email,
            has_email,
            phone: trim_opt(&r.phone),
            created_at_it: r.created_at_it,
        });
    }

    out.sort_by(|a, b| {
        a.full_name
            .to_lowercase()
            .cmp(&b.full_name.to_lowercase())
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(out)
}

/// Deduplicate recipient email addresses across enrolled directory students and per-course roster rows
/// so counts and bulk email sends are always consistent and never email the same address twice.
pub fn summarize_course_students(rows: &[CourseStudentRow]) -> CourseStudentEmailSummary {
    let mut seen_emails: HashSet<String> = HashSet::new();
    let mut missing_email_count: usize = 0;

    for row in rows {
        if let Some(em) = normalize_valid_email(&row.email) {
            seen_emails.insert(em.to_ascii_lowercase());
        } else {
            missing_email_count += 1;
        }
    }

    let with_email_count = seen_emails.len();
    let total_count = with_email_count + missing_email_count;

    CourseStudentEmailSummary {
        total_count,
        with_email_count,
        missing_email_count,
    }
}

async fn course_students_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(course_id): Path<i32>,
) -> Result<Response, AppError> {
    let course_name: Option<String> = sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&state.pool)
        .await?;

    let Some(course_name) = course_name else {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    };

    let students = fetch_unified_course_students(&state.pool, course_id).await?;
    let summary = summarize_course_students(&students);

    let available_directory_students = sqlx::query_as::<_, Student>(
        "SELECT s.id, s.first_name, s.last_name, s.email, s.phone
         FROM students s
         WHERE NOT EXISTS (
             SELECT 1 FROM enrollments e
             WHERE e.course_id = $1 AND e.student_id = s.id
         )
         ORDER BY s.last_name ASC, s.first_name ASC, s.id ASC",
    )
    .bind(course_id)
    .fetch_all(&state.pool)
    .await?;

    let tpl = CourseStudentsTemplate {
        active_nav: "courses",
        current_user,
        tr,
        course_id,
        course_name,
        smtp_configured: state.smtp.is_some(),
        total_count: summary.total_count,
        with_email_count: summary.with_email_count,
        missing_email_count: summary.missing_email_count,
        students,
        available_directory_students,
    };

    match tpl.render() {
        Ok(html) => Ok((StatusCode::OK, Html(html)).into_response()),
        Err(err) => Err(AppError::Internal(format!(
            "Failed to render course students page: {err}"
        ))),
    }
}

async fn list_course_students(
    State(state): State<AppState>,
    Path(course_id): Path<i32>,
) -> Result<Json<Vec<CourseStudentRow>>, AppError> {
    let students = fetch_unified_course_students(&state.pool, course_id).await?;
    Ok(Json(students))
}

async fn create_course_student(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(course_id): Path<i32>,
    Json(payload): Json<UpsertCourseStudentRequest>,
) -> Result<(StatusCode, Json<CourseStudentRow>), AppError> {
    let full_name = payload.full_name.trim();
    if full_name.is_empty() {
        return Err(AppError::BadRequest("Full name is required.".to_string()));
    }

    let email = trim_opt(&payload.email);
    let phone = trim_opt(&payload.phone);

    let mut tx = state.pool.begin().await?;

    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    let db_row = sqlx::query_as::<_, CourseStudentDbRow>(
        "INSERT INTO course_students (course_id, full_name, email, phone)
         VALUES ($1, $2, $3, $4)
         RETURNING
             id,
             course_id,
             full_name,
             email,
             phone,
             to_char(created_at AT TIME ZONE 'Europe/Rome', 'DD-MM-YYYY') AS created_at_it",
    )
    .bind(i64::from(course_id))
    .bind(full_name)
    .bind(&email)
    .bind(&phone)
    .fetch_one(&mut *tx)
    .await?;

    let has_email = normalize_valid_email(&db_row.email).is_some();
    let row = CourseStudentRow {
        id: db_row.id,
        course_id: db_row.course_id,
        source: "course".to_string(),
        first_name: String::new(),
        last_name: String::new(),
        full_name: db_row.full_name,
        email: db_row.email,
        has_email,
        phone: db_row.phone,
        created_at_it: db_row.created_at_it,
    };

    let row_id = row.id.to_string();
    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "course_student",
        Some(row_id.as_str()),
        &format!("Added student '{}' to course #{}", row.full_name, course_id),
        None,
        serde_json::to_value(&row).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(row)))
}

async fn update_course_student(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((course_id, student_id)): Path<(i32, i64)>,
    Json(payload): Json<UpsertCourseStudentRequest>,
) -> Result<Json<CourseStudentRow>, AppError> {
    let full_name = payload.full_name.trim();
    if full_name.is_empty() {
        return Err(AppError::BadRequest("Full name is required.".to_string()));
    }

    let email = trim_opt(&payload.email);
    let phone = trim_opt(&payload.phone);

    let mut tx = state.pool.begin().await?;

    let old_row = sqlx::query_as::<_, CourseStudentDbRow>(
        "SELECT
             id,
             course_id,
             full_name,
             email,
             phone,
             to_char(created_at AT TIME ZONE 'Europe/Rome', 'DD-MM-YYYY') AS created_at_it
         FROM course_students
         WHERE id = $1 AND course_id = $2
         FOR UPDATE",
    )
    .bind(student_id)
    .bind(i64::from(course_id))
    .fetch_optional(&mut *tx)
    .await?;

    let Some(old_row) = old_row else {
        return Err(AppError::NotFound("Course student not found.".to_string()));
    };

    let updated_db = sqlx::query_as::<_, CourseStudentDbRow>(
        "UPDATE course_students
         SET full_name = $1,
             email = $2,
             phone = $3
         WHERE id = $4 AND course_id = $5
         RETURNING
             id,
             course_id,
             full_name,
             email,
             phone,
             to_char(created_at AT TIME ZONE 'Europe/Rome', 'DD-MM-YYYY') AS created_at_it",
    )
    .bind(full_name)
    .bind(&email)
    .bind(&phone)
    .bind(student_id)
    .bind(i64::from(course_id))
    .fetch_one(&mut *tx)
    .await?;

    let has_email = normalize_valid_email(&updated_db.email).is_some();
    let updated = CourseStudentRow {
        id: updated_db.id,
        course_id: updated_db.course_id,
        source: "course".to_string(),
        first_name: String::new(),
        last_name: String::new(),
        full_name: updated_db.full_name,
        email: updated_db.email,
        has_email,
        phone: updated_db.phone,
        created_at_it: updated_db.created_at_it,
    };

    let row_id = updated.id.to_string();
    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "course_student",
        Some(row_id.as_str()),
        &format!(
            "Updated student '{}' in course #{}",
            updated.full_name, course_id
        ),
        serde_json::to_value(&old_row).ok(),
        serde_json::to_value(&updated).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(updated))
}

async fn delete_course_student(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((course_id, student_id)): Path<(i32, i64)>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let old_row = sqlx::query_as::<_, CourseStudentDbRow>(
        "DELETE FROM course_students
         WHERE id = $1 AND course_id = $2
         RETURNING
             id,
             course_id,
             full_name,
             email,
             phone,
             to_char(created_at AT TIME ZONE 'Europe/Rome', 'DD-MM-YYYY') AS created_at_it",
    )
    .bind(student_id)
    .bind(i64::from(course_id))
    .fetch_optional(&mut *tx)
    .await?;

    let Some(old_row) = old_row else {
        return Err(AppError::NotFound("Course student not found.".to_string()));
    };

    let row_id = old_row.id.to_string();
    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "course_student",
        Some(row_id.as_str()),
        &format!(
            "Removed student '{}' from course #{}",
            old_row.full_name, course_id
        ),
        serde_json::to_value(&old_row).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Split a single CSV line supporting `,` or `;` delimiter and double-quoted fields.
fn parse_csv_line(line: &str, delim: char) -> Vec<String> {
    let mut cols = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(ch);
            }
        } else if ch == '"' && cur.trim().is_empty() {
            cur.clear();
            in_quotes = true;
        } else if ch == delim {
            cols.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    cols.push(cur.trim().to_string());
    cols
}

fn parse_students_csv(csv_text: &str) -> Vec<(String, Option<String>, Option<String>)> {
    let stripped = csv_text.trim_start_matches('\u{FEFF}');
    let mut out = Vec::new();
    let mut saw_first_non_empty = false;

    for raw_line in stripped.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        // Auto-detect semicolon vs comma per line (common in Italian Excel CSVs)
        let delim = if line.contains(';') && !line.contains(',') {
            ';'
        } else {
            ','
        };
        let cols = parse_csv_line(line, delim);
        if cols.is_empty() {
            continue;
        }
        let c0 = cols.first().map(|s| s.trim()).unwrap_or("");
        let c1 = cols.get(1).map(|s| s.trim()).unwrap_or("");
        let c2 = cols.get(2).map(|s| s.trim()).unwrap_or("");

        if !saw_first_non_empty {
            saw_first_non_empty = true;
            let low0 = c0.to_ascii_lowercase();
            let low1 = c1.to_ascii_lowercase();
            if (low0 == "full_name" || low0 == "name" || low0 == "nome" || low0 == "nominativo" || low0 == "studente")
                && (low1.is_empty() || low1 == "email" || low1 == "e-mail" || low1 == "mail")
            {
                continue;
            }
        }

        if c0.is_empty() {
            continue;
        }
        let email = if c1.is_empty() {
            None
        } else {
            Some(c1.to_string())
        };
        let phone = if c2.is_empty() {
            None
        } else {
            Some(c2.to_string())
        };
        out.push((c0.to_string(), email, phone));
    }

    out
}

async fn import_course_students_csv(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(course_id): Path<i32>,
    Json(payload): Json<ImportStudentsCsvRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let parsed = parse_students_csv(&payload.csv_text);
    if parsed.is_empty() {
        return Err(AppError::BadRequest(
            "No valid student rows found in CSV.".to_string(),
        ));
    }

    let mut tx = state.pool.begin().await?;

    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Course {course_id} not found.")));
    }

    let mut imported = 0usize;
    for (full_name, email, phone) in &parsed {
        sqlx::query(
            "INSERT INTO course_students (course_id, full_name, email, phone)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(i64::from(course_id))
        .bind(full_name)
        .bind(email)
        .bind(phone)
        .execute(&mut *tx)
        .await?;
        imported += 1;
    }

    let cid_str = course_id.to_string();
    audit::log_event(
        &mut *tx,
        Some(&user),
        "IMPORT_STUDENTS",
        "course",
        Some(cid_str.as_str()),
        &format!("Imported {} student(s) via CSV into course #{}", imported, course_id),
        None,
        Some(json!({ "course_id": course_id, "imported": imported })),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(json!({
        "ok": true,
        "imported": imported,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_csv_with_optional_header_and_semicolon_support() {
        let input = "\u{FEFF}full_name,email,phone\nMario Rossi,mario@example.it,+39 3331112222\n\"Bianchi, Anna\",,+39 3409998888\n\nLuigi Verdi;luigi@example.it;\n";
        let rows = parse_students_csv(input);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].0, "Mario Rossi");
        assert_eq!(rows[0].1.as_deref(), Some("mario@example.it"));
        assert_eq!(rows[0].2.as_deref(), Some("+39 3331112222"));
        assert_eq!(rows[1].0, "Bianchi, Anna");
        assert_eq!(rows[1].1, None);
        assert_eq!(rows[1].2.as_deref(), Some("+39 3409998888"));
        assert_eq!(rows[2].0, "Luigi Verdi");
        assert_eq!(rows[2].1.as_deref(), Some("luigi@example.it"));
        assert_eq!(rows[2].2, None);
    }

    #[test]
    fn summarizes_and_deduplicates_enrolled_and_course_students() {
        let rows = vec![
            CourseStudentRow {
                id: 1,
                course_id: 5,
                source: "enrolled".to_string(),
                first_name: "Mario".to_string(),
                last_name: "Rossi".to_string(),
                full_name: "Mario Rossi".to_string(),
                email: Some("  alfredo@ardito.it  ".to_string()),
                has_email: true,
                phone: Some("+393772006122".to_string()),
                created_at_it: "—".to_string(),
            },
            // Duplicate email (different casing) in course_students should be deduplicated
            CourseStudentRow {
                id: 10,
                course_id: 5,
                source: "course".to_string(),
                first_name: String::new(),
                last_name: String::new(),
                full_name: "Mario Rossi".to_string(),
                email: Some("ALFREDO@ARDITO.IT".to_string()),
                has_email: true,
                phone: None,
                created_at_it: "24-12-2026".to_string(),
            },
            CourseStudentRow {
                id: 11,
                course_id: 5,
                source: "course".to_string(),
                first_name: String::new(),
                last_name: String::new(),
                full_name: "Anna Bianchi".to_string(),
                email: Some("anna@example.it".to_string()),
                has_email: true,
                phone: None,
                created_at_it: "24-12-2026".to_string(),
            },
            CourseStudentRow {
                id: 12,
                course_id: 5,
                source: "course".to_string(),
                first_name: String::new(),
                last_name: String::new(),
                full_name: "No Mail".to_string(),
                email: Some("   ".to_string()),
                has_email: false,
                phone: None,
                created_at_it: "24-12-2026".to_string(),
            },
        ];

        let summary = summarize_course_students(&rows);
        assert_eq!(summary.with_email_count, 2);
        assert_eq!(summary.missing_email_count, 1);
        assert_eq!(summary.total_count, 3);
        assert!(normalize_valid_email(&Some("invalid-email".to_string())).is_none());
        assert!(normalize_valid_email(&Some("bad email@example.it".to_string())).is_none());
        assert_eq!(
            normalize_valid_email(&Some(" valid@example.it ".to_string())).as_deref(),
            Some("valid@example.it")
        );

        // Verify CourseStudentsTemplate renders full-width table, modals, and inline Email/Edit/Delete
        let html = CourseStudentsTemplate {
            active_nav: "courses",
            current_user: AuthUser {
                id: 1,
                username: "admin".to_string(),
                full_name: Some("Admin".to_string()),
                role: "ADMIN".to_string(),
                is_active: true,
                is_hidden: false,
            },
            tr: I18n::new(crate::i18n::Lang::En),
            course_id: 5,
            course_name: "ADDETTO AMMINISTRATIVO".to_string(),
            smtp_configured: true,
            total_count: 2,
            with_email_count: 1,
            missing_email_count: 1,
            students: vec![rows[0].clone(), rows[3].clone()],
            available_directory_students: vec![],
        }
        .render()
        .unwrap();

        assert!(!html.contains("class=\"split-layout\""));
        assert!(html.contains("id=\"open-add-cstud-btn\""));
        assert!(html.contains("id=\"open-import-csv-btn\""));
        assert!(html.contains("id=\"add-cstud-dialog\""));
        assert!(html.contains("id=\"import-csv-dialog\""));
        assert!(html.contains("id=\"email-cstud-dialog\""));
        assert!(html.contains("class=\"emp-table\""));
        assert!(html.contains("class=\"emp-actions-col\""));
        assert!(html.contains("class=\"emp-actions-row\""));
        assert!(html.contains("background:#0f766e;color:#fff;border-color:#0d9488;"));
    }
}
