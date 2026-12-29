use std::{env, time::Duration};

use askama::Template;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Extension, Form, Router,
};
use lettre::{
    message::{header::ContentType, Attachment, Mailbox, MultiPart, SinglePart},
    transport::smtp::authentication::Credentials,
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use serde::Deserialize;
use sqlx::{FromRow, PgPool};

use crate::{auth::AuthUser, errors::AppError, i18n::I18n, AppState};

#[derive(Clone, Debug)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub pass: Option<String>,
    pub from: String,
}

impl SmtpConfig {
    pub fn from_env() -> Option<Self> {
        let host = env::var("SMTP_HOST")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;

        let from = env::var("SMTP_FROM")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;

        let port = env::var("SMTP_PORT")
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(587);

        let user = env::var("SMTP_USER")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let pass = env::var("SMTP_PASS")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Some(Self {
            host,
            port,
            user,
            pass,
            from,
        })
    }
}

pub async fn ensure_schema(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS course_students (
            id BIGSERIAL PRIMARY KEY,
            course_id BIGINT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
            full_name TEXT NOT NULL,
            email TEXT,
            phone TEXT,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_course_students_course_id ON course_students (course_id)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS email_logs (
            id BIGSERIAL PRIMARY KEY,
            recipient TEXT NOT NULL,
            recipient_type TEXT NOT NULL CHECK (recipient_type IN ('test', 'staff', 'student', 'password_reset', 'host_company', 'smtp_test', 'staff_ical', 'student_ical', 'course_ical')),
            course_id BIGINT NULL REFERENCES courses(id) ON DELETE SET NULL,
            staff_id BIGINT NULL REFERENCES employees(id) ON DELETE SET NULL,
            subject TEXT NOT NULL,
            status TEXT NOT NULL CHECK (status IN ('sent', 'failed')),
            error_message TEXT NULL,
            sent_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
    )
    .execute(pool)
    .await?;

    // Widen recipient_type constraint on existing databases to support password_reset, host_company, smtp_test & ical emails
    sqlx::query("ALTER TABLE email_logs DROP CONSTRAINT IF EXISTS email_logs_recipient_type_check")
        .execute(pool)
        .await?;
    sqlx::query(
        "ALTER TABLE email_logs ADD CONSTRAINT email_logs_recipient_type_check
         CHECK (recipient_type IN ('test', 'staff', 'student', 'password_reset', 'host_company', 'smtp_test', 'staff_ical', 'student_ical', 'course_ical'))",
    )
    .execute(pool)
    .await?;

    sqlx::query("CREATE INDEX IF NOT EXISTS idx_email_logs_sent_at ON email_logs (sent_at DESC)")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_email_logs_type ON email_logs (recipient_type)")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_email_logs_status ON email_logs (status)")
        .execute(pool)
        .await?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn record_email_log(
    pool: &PgPool,
    recipient: &str,
    recipient_type: &str,
    course_id: Option<i64>,
    staff_id: Option<i64>,
    subject: &str,
    status: &str,
    error_message: Option<&str>,
) {
    if let Err(err) = sqlx::query(
        "INSERT INTO email_logs (
             recipient, recipient_type, course_id, staff_id, subject, status, error_message
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(recipient)
    .bind(recipient_type)
    .bind(course_id)
    .bind(staff_id)
    .bind(subject)
    .bind(status)
    .bind(error_message)
    .execute(pool)
    .await
    {
        tracing::error!("Failed to write email_logs row: {}", err);
    }
}

fn build_smtp_mailer(cfg: &SmtpConfig) -> Result<AsyncSmtpTransport<Tokio1Executor>, String> {
    let mut builder = if cfg.port == 465 {
        AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.host)
            .map_err(|err| format!("Failed to configure SMTPS relay '{}': {err}", cfg.host))?
            .port(cfg.port)
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host)
            .map_err(|err| format!("Failed to configure SMTP STARTTLS relay '{}': {err}", cfg.host))?
            .port(cfg.port)
    };

    if let (Some(user), Some(pass)) = (&cfg.user, &cfg.pass) {
        builder = builder.credentials(Credentials::new(user.clone(), pass.clone()));
    }

    Ok(builder.timeout(Some(Duration::from_secs(20))).build())
}

pub async fn send_plain_email(
    cfg: &SmtpConfig,
    to_email: &str,
    subject: &str,
    body_text: &str,
) -> Result<(), String> {
    let from_mailbox: Mailbox = cfg
        .from
        .parse()
        .map_err(|err| format!("Invalid SMTP_FROM address '{}': {err}", cfg.from))?;

    let to_mailbox: Mailbox = to_email
        .trim()
        .parse()
        .map_err(|err| format!("Invalid recipient email '{}': {err}", to_email.trim()))?;

    let email = Message::builder()
        .from(from_mailbox)
        .to(to_mailbox)
        .subject(subject)
        .singlepart(SinglePart::plain(body_text.to_string()))
        .map_err(|err| format!("Failed to build email message: {err}"))?;

    let mailer = build_smtp_mailer(cfg)?;
    mailer
        .send(email)
        .await
        .map_err(|err| format!("SMTP delivery failed: {err}"))?;

    Ok(())
}

pub struct EmailAttachment {
    pub filename: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub async fn send_email_with_attachments(
    cfg: &SmtpConfig,
    to_email: &str,
    subject: &str,
    body_text: &str,
    attachments: Vec<EmailAttachment>,
) -> Result<(), String> {
    if attachments.is_empty() {
        return send_plain_email(cfg, to_email, subject, body_text).await;
    }

    let from_mailbox: Mailbox = cfg
        .from
        .parse()
        .map_err(|err| format!("Invalid SMTP_FROM address '{}': {err}", cfg.from))?;

    let to_mailbox: Mailbox = to_email
        .trim()
        .parse()
        .map_err(|err| format!("Invalid recipient email '{}': {err}", to_email.trim()))?;

    let mut multipart = MultiPart::mixed().singlepart(SinglePart::plain(body_text.to_string()));
    for att in attachments {
        let ct = ContentType::parse(&att.content_type)
            .map_err(|err| format!("Invalid attachment content type '{}': {err}", att.content_type))?;
        let part = Attachment::new(att.filename).body(att.body, ct);
        multipart = multipart.singlepart(part);
    }

    let email = Message::builder()
        .from(from_mailbox)
        .to(to_mailbox)
        .subject(subject)
        .multipart(multipart)
        .map_err(|err| format!("Failed to build email message: {err}"))?;

    let mailer = build_smtp_mailer(cfg)?;

    mailer
        .send(email)
        .await
        .map_err(|err| format!("SMTP delivery failed: {err}"))?;

    Ok(())
}

pub async fn send_html_email_with_attachments(
    cfg: &SmtpConfig,
    to_email: &str,
    subject: &str,
    body_text: &str,
    body_html: &str,
    attachments: Vec<EmailAttachment>,
) -> Result<(), String> {
    let from_mailbox: Mailbox = cfg
        .from
        .parse()
        .map_err(|err| format!("Invalid SMTP_FROM address '{}': {err}", cfg.from))?;

    let to_mailbox: Mailbox = to_email
        .trim()
        .parse()
        .map_err(|err| format!("Invalid recipient email '{}': {err}", to_email.trim()))?;

    let alt = MultiPart::alternative_plain_html(body_text.to_string(), body_html.to_string());
    let mut multipart = MultiPart::mixed().multipart(alt);
    for att in attachments {
        let ct = ContentType::parse(&att.content_type)
            .map_err(|err| format!("Invalid attachment content type '{}': {err}", att.content_type))?;
        let part = Attachment::new(att.filename).body(att.body, ct);
        multipart = multipart.singlepart(part);
    }

    let email = Message::builder()
        .from(from_mailbox)
        .to(to_mailbox)
        .subject(subject)
        .multipart(multipart)
        .map_err(|err| format!("Failed to build email message: {err}"))?;

    let mailer = build_smtp_mailer(cfg)?;
    mailer
        .send(email)
        .await
        .map_err(|err| format!("SMTP delivery failed: {err}"))?;

    Ok(())
}

pub async fn send_pdf_email(
    cfg: &SmtpConfig,
    to_email: &str,
    subject: &str,
    body_text: &str,
    pdf_filename: &str,
    pdf_bytes: Vec<u8>,
) -> Result<(), String> {
    send_email_with_attachments(
        cfg,
        to_email,
        subject,
        body_text,
        vec![EmailAttachment {
            filename: pdf_filename.to_string(),
            content_type: "application/pdf".to_string(),
            body: pdf_bytes,
        }],
    )
    .await
}

// --- Admin Email Logs & SMTP Health Check (/settings/email-logs, /settings/smtp-test) ---

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/settings/email-logs", get(email_logs_page))
        .route("/admin/email-logs", get(email_logs_page))
        .route("/settings/smtp-test", post(send_smtp_test_email))
}

#[derive(Debug, Deserialize)]
struct EmailLogsQuery {
    recipient_type: Option<String>,
    status: Option<String>,
    smtp_ok: Option<String>,
    smtp_to: Option<String>,
    smtp_err: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SmtpTestForm {
    recipient: String,
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[derive(Debug, FromRow)]
struct EmailLogDbRow {
    sent_at_cet: String,
    recipient: String,
    recipient_type: String,
    course_name: Option<String>,
    staff_name: Option<String>,
    subject: String,
    status: String,
    error_message: Option<String>,
}

struct EmailLogRowView {
    sent_at: String,
    recipient: String,
    recipient_type: String,
    context_label: String,
    subject: String,
    status: String,
    error_message: String,
}

#[derive(Template)]
#[template(path = "admin_email_logs.html")]
struct AdminEmailLogsTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    smtp_configured: bool,
    smtp_summary: String,
    default_test_email: String,
    smtp_success: String,
    smtp_error: String,
    selected_type: String,
    selected_status: String,
    total_sent: usize,
    total_failed: usize,
    rows: Vec<EmailLogRowView>,
}

async fn email_logs_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<EmailLogsQuery>,
) -> Result<Response, AppError> {
    if !current_user.is_admin() {
        return Err(AppError::Forbidden(
            "Administrator privileges required.".to_string(),
        ));
    }

    let selected_type = match query
        .recipient_type
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("test") => "test".to_string(),
        Some("smtp_test") => "smtp_test".to_string(),
        Some("staff_ical") => "staff_ical".to_string(),
        Some("student_ical") => "student_ical".to_string(),
        Some("course_ical") => "course_ical".to_string(),
        Some("staff") => "staff".to_string(),
        Some("student") => "student".to_string(),
        Some("host_company") => "host_company".to_string(),
        Some("password_reset") => "password_reset".to_string(),
        _ => String::new(),
    };

    let selected_status = match query
        .status
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("sent") => "sent".to_string(),
        Some("failed") => "failed".to_string(),
        _ => String::new(),
    };

    let type_filter: Option<&str> = if selected_type.is_empty() {
        None
    } else {
        Some(selected_type.as_str())
    };
    let status_filter: Option<&str> = if selected_status.is_empty() {
        None
    } else {
        Some(selected_status.as_str())
    };

    let db_rows = sqlx::query_as::<_, EmailLogDbRow>(
        "SELECT
             to_char(el.sent_at AT TIME ZONE 'Europe/Rome', 'DD-MM-YYYY HH24:MI') AS sent_at_cet,
             el.recipient,
             el.recipient_type,
             c.name AS course_name,
             CASE WHEN e.id IS NOT NULL THEN e.first_name || ' ' || e.last_name ELSE NULL END AS staff_name,
             el.subject,
             el.status,
             el.error_message
         FROM email_logs el
         LEFT JOIN courses c ON c.id = el.course_id
         LEFT JOIN employees e ON e.id = el.staff_id
         WHERE ($1::TEXT IS NULL OR el.recipient_type = $1)
           AND ($2::TEXT IS NULL OR el.status = $2)
         ORDER BY el.sent_at DESC, el.id DESC
         LIMIT 100",
    )
    .bind(type_filter)
    .bind(status_filter)
    .fetch_all(&state.pool)
    .await?;

    let mut total_sent = 0usize;
    let mut total_failed = 0usize;
    let rows: Vec<EmailLogRowView> = db_rows
        .into_iter()
        .map(|r| {
            if r.status == "sent" {
                total_sent += 1;
            } else {
                total_failed += 1;
            }
            let context_label = match (r.course_name, r.staff_name) {
                (Some(c), Some(s)) => format!("{c} · {s}"),
                (Some(c), None) => c,
                (None, Some(s)) => s,
                (None, None) => "—".to_string(),
            };
            EmailLogRowView {
                sent_at: r.sent_at_cet,
                recipient: r.recipient,
                recipient_type: r.recipient_type,
                context_label,
                subject: r.subject,
                status: r.status,
                error_message: r.error_message.unwrap_or_default(),
            }
        })
        .collect();

    let admin_email: Option<String> =
        sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
            .bind(current_user.id)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten()
            .flatten();

    let default_test_email = query
        .smtp_to
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            admin_email
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_default();

    let smtp_success = if query.smtp_ok.as_deref() == Some("1") {
        if default_test_email.is_empty() {
            tr.t("smtp_test.ok_prefix").to_string()
        } else {
            format!("{} {}.", tr.t("smtp_test.ok_prefix"), default_test_email)
        }
    } else {
        String::new()
    };

    let smtp_error = query
        .smtp_err
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_default();

    let (smtp_configured, smtp_summary) = match &state.smtp {
        Some(cfg) => (
            true,
            format!("{}:{} ({})", cfg.host, cfg.port, cfg.from),
        ),
        None => (false, String::new()),
    };

    let tpl = AdminEmailLogsTemplate {
        active_nav: "email_logs",
        current_user,
        tr,
        smtp_configured,
        smtp_summary,
        default_test_email,
        smtp_success,
        smtp_error,
        selected_type,
        selected_status,
        total_sent,
        total_failed,
        rows,
    };

    match tpl.render() {
        Ok(html) => Ok((StatusCode::OK, Html(html)).into_response()),
        Err(err) => Err(AppError::Internal(format!(
            "Failed to render email logs page: {err}"
        ))),
    }
}

async fn send_smtp_test_email(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Form(form): Form<SmtpTestForm>,
) -> Result<Response, AppError> {
    if !current_user.is_admin() {
        return Err(AppError::Forbidden(
            "Administrator privileges required.".to_string(),
        ));
    }

    let recipient = form.recipient.trim();
    let valid_email = !recipient.is_empty()
        && recipient.contains('@')
        && !recipient.starts_with('@')
        && !recipient.ends_with('@')
        && !recipient.chars().any(char::is_whitespace);

    if !valid_email {
        let url = format!(
            "/settings/email-logs?smtp_err={}",
            percent_encode_query(tr.t("smtp_test.err_invalid_email"))
        );
        return Ok(Redirect::to(&url).into_response());
    }

    let subject = tr.t("smtp_test.subject");
    let now_str = chrono::Local::now().format("%d-%m-%Y %H:%M:%S").to_string();
    let body = format!(
        "{}\n\nTimestamp: {}\nTriggered by: {}",
        tr.t("smtp_test.body"),
        now_str,
        current_user.username
    );

    let Some(smtp_cfg) = &state.smtp else {
        let err_msg = tr.t("print.email_smtp_not_configured");
        record_email_log(
            &state.pool,
            recipient,
            "smtp_test",
            None,
            None,
            subject,
            "failed",
            Some(err_msg),
        )
        .await;
        let url = format!(
            "/settings/email-logs?smtp_to={}&smtp_err={}",
            percent_encode_query(recipient),
            percent_encode_query(err_msg)
        );
        return Ok(Redirect::to(&url).into_response());
    };

    match send_plain_email(smtp_cfg, recipient, subject, &body).await {
        Ok(()) => {
            record_email_log(
                &state.pool,
                recipient,
                "smtp_test",
                None,
                None,
                subject,
                "sent",
                None,
            )
            .await;
            let url = format!(
                "/settings/email-logs?smtp_ok=1&smtp_to={}",
                percent_encode_query(recipient)
            );
            Ok(Redirect::to(&url).into_response())
        }
        Err(err) => {
            record_email_log(
                &state.pool,
                recipient,
                "smtp_test",
                None,
                None,
                subject,
                "failed",
                Some(&err),
            )
            .await;
            let url = format!(
                "/settings/email-logs?smtp_to={}&smtp_err={}",
                percent_encode_query(recipient),
                percent_encode_query(&err)
            );
            Ok(Redirect::to(&url).into_response())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    #[test]
    fn email_logs_template_renders_filters_search_and_columns() {
        let html = AdminEmailLogsTemplate {
            active_nav: "email_logs",
            current_user: AuthUser {
                id: 1,
                username: "admin".to_string(),
                full_name: Some("Admin".to_string()),
                role: "ADMIN".to_string(),
                is_active: true,
                is_hidden: false,
            },
            tr: I18n::new(Lang::En),
            smtp_configured: true,
            smtp_summary: "smtp.example.com:587 (segreteria@example.it)".to_string(),
            default_test_email: "admin@example.it".to_string(),
            smtp_success: "Test email sent successfully to admin@example.it.".to_string(),
            smtp_error: String::new(),
            selected_type: String::new(),
            selected_status: String::new(),
            total_sent: 1,
            total_failed: 1,
            rows: vec![
                EmailLogRowView {
                    sent_at: "27-12-2026 09:30".to_string(),
                    recipient: "admin@example.it".to_string(),
                    recipient_type: "smtp_test".to_string(),
                    context_label: "—".to_string(),
                    subject: "SMTP Test Email".to_string(),
                    status: "sent".to_string(),
                    error_message: String::new(),
                },
                EmailLogRowView {
                    sent_at: "27-12-2026 09:20".to_string(),
                    recipient: "bad@example.invalid".to_string(),
                    recipient_type: "student".to_string(),
                    context_label: "Course A".to_string(),
                    subject: "Timetable".to_string(),
                    status: "failed".to_string(),
                    error_message: "SMTP timeout".to_string(),
                },
            ],
        }
        .render()
        .unwrap();

        assert!(html.contains("action=\"/settings/smtp-test\""));
        assert!(html.contains("Send Test Email"));
        assert!(html.contains("class=\"alert-dismiss-btn\""));
        assert!(html.contains("admin@example.it"));
        assert!(html.contains("SMTP Test"));
        assert!(html.contains("action=\"/settings/email-logs\""));
        assert!(html.contains("id=\"email-logs-table\""));
        assert!(html.contains("data-dir-toolbar=\"email-logs-table\""));
        assert!(html.contains("SMTP timeout"));
        assert!(html.contains("Sent At"));
    }
}
