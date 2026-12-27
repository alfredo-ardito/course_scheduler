use askama::Template;
use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Extension, Router,
};
use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::Value;
use sqlx::{Executor, FromRow, PgPool, Postgres};

use crate::{
    auth::AuthUser,
    errors::AppError,
    i18n::{format_date_it, I18n},
    AppState,
};

const PAGE_SIZE: i64 = 200;
const MAX_CSV_EXPORT_ROWS: i64 = 50_000;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/settings/audit-logs", get(audit_log_page))
        .route("/settings/audit-logs/export.csv", get(export_audit_log_csv))
        .route("/admin/audit-log", get(audit_log_page))
        .route("/admin/audit-log/export.csv", get(export_audit_log_csv))
}

pub async fn ensure_schema(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS audit_logs (
             id BIGSERIAL PRIMARY KEY,
             created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
             user_id BIGINT NULL REFERENCES users(id) ON DELETE SET NULL,
             username TEXT NOT NULL,
             is_hidden_actor BOOLEAN NOT NULL DEFAULT FALSE,
             action TEXT NOT NULL,
             entity_type TEXT NOT NULL,
             entity_id TEXT NULL,
             summary TEXT NOT NULL,
             old_data JSONB NULL,
             new_data JSONB NULL
         )",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_audit_logs_created_at ON audit_logs (created_at DESC)",
    )
    .execute(pool)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_audit_logs_user_id ON audit_logs (user_id)")
        .execute(pool)
        .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_audit_logs_entity_type ON audit_logs (entity_type)",
    )
    .execute(pool)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_audit_logs_action ON audit_logs (action)")
        .execute(pool)
        .await?;

    Ok(())
}

/// Defense-in-depth sanitizer ensuring password fields, hashes, or session tokens
/// can never be persisted in audit JSON snapshots.
fn sanitize_json_value(val: &mut Value) {
    match val {
        Value::Object(map) => {
            map.retain(|k, _| {
                let lower = k.to_ascii_lowercase();
                !lower.contains("password") && !lower.contains("secret") && !lower.contains("token")
            });
            for v in map.values_mut() {
                sanitize_json_value(v);
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                sanitize_json_value(item);
            }
        }
        _ => {}
    }
}

fn sanitize_opt_json(opt: Option<Value>) -> Option<Value> {
    opt.map(|mut v| {
        sanitize_json_value(&mut v);
        v
    })
}

/// Record an audit event atomically on either `&PgPool` or `&mut Transaction<'_, Postgres>`.
#[allow(clippy::too_many_arguments)]
pub async fn log_event<'e, E>(
    executor: E,
    user_opt: Option<&AuthUser>,
    action: &str,
    entity_type: &str,
    entity_id: Option<&str>,
    summary: &str,
    old_data: Option<Value>,
    new_data: Option<Value>,
    is_hidden_actor: bool,
) -> Result<(), sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    let user_id = user_opt.map(|u| u.id);
    let username = user_opt.map(|u| u.username.as_str()).unwrap_or("system");
    let hidden = is_hidden_actor || user_opt.map(|u| u.is_hidden).unwrap_or(false);
    let safe_old = sanitize_opt_json(old_data);
    let safe_new = sanitize_opt_json(new_data);

    sqlx::query(
        "INSERT INTO audit_logs (
             user_id, username, is_hidden_actor, action, entity_type, entity_id,
             summary, old_data, new_data
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(user_id)
    .bind(username)
    .bind(hidden)
    .bind(action)
    .bind(entity_type)
    .bind(entity_id)
    .bind(summary)
    .bind(safe_old)
    .bind(safe_new)
    .execute(executor)
    .await?;

    Ok(())
}

/// Record a failed login attempt (where no authenticated `AuthUser` exists yet).
pub async fn log_login_failed<'e, E>(
    executor: E,
    target_user_id: Option<i64>,
    attempted_username: &str,
    summary: &str,
    is_hidden_target: bool,
) -> Result<(), sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    let clean_name = attempted_username.trim();
    let username = if clean_name.is_empty() {
        "(empty)"
    } else {
        clean_name
    };
    let entity_id = target_user_id.map(|id| id.to_string());

    sqlx::query(
        "INSERT INTO audit_logs (
             user_id, username, is_hidden_actor, action, entity_type, entity_id, summary
         )
         VALUES ($1, $2, $3, 'LOGIN_FAILED', 'user', $4, $5)",
    )
    .bind(target_user_id)
    .bind(username)
    .bind(is_hidden_target)
    .bind(entity_id.as_deref())
    .bind(summary)
    .execute(executor)
    .await?;

    Ok(())
}

// --- Query / Filter Helpers ---

#[derive(Debug, Deserialize, Default)]
pub struct AuditLogQuery {
    pub from_date: Option<String>,
    pub to_date: Option<String>,
    pub username: Option<String>,
    pub action: Option<String>,
    pub entity_type: Option<String>,
    pub q: Option<String>,
    pub page: Option<i64>,
}

fn parse_flexible_date(raw: Option<&str>) -> Option<NaiveDate> {
    let s = raw.map(str::trim).filter(|s| !s.is_empty())?;
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%d-%m-%Y") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%d/%m/%Y") {
        return Some(d);
    }
    None
}

fn trim_non_empty(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

struct ResolvedFilters {
    from_date: Option<NaiveDate>,
    to_date: Option<NaiveDate>,
    to_date_exclusive: Option<NaiveDate>,
    username: Option<String>,
    action: Option<String>,
    entity_type: Option<String>,
    search: Option<String>,
    search_like: Option<String>,
}

impl ResolvedFilters {
    fn from_query(q: &AuditLogQuery) -> Self {
        let from_date = parse_flexible_date(q.from_date.as_deref());
        let to_date = parse_flexible_date(q.to_date.as_deref());
        let to_date_exclusive = to_date.map(|d| d + Duration::days(1));
        let username = trim_non_empty(&q.username);
        let action = trim_non_empty(&q.action).map(|s| s.to_uppercase());
        let entity_type = trim_non_empty(&q.entity_type).map(|s| s.to_lowercase());
        let search = trim_non_empty(&q.q);
        let search_like = search.as_ref().map(|s| format!("%{s}%"));

        Self {
            from_date,
            to_date,
            to_date_exclusive,
            username,
            action,
            entity_type,
            search,
            search_like,
        }
    }

    fn build_query_params(&self, page: Option<i64>) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(d) = self.from_date {
            parts.push(format!("from_date={}", d.format("%Y-%m-%d")));
        }
        if let Some(d) = self.to_date {
            parts.push(format!("to_date={}", d.format("%Y-%m-%d")));
        }
        if let Some(ref u) = self.username {
            parts.push(format!("username={}", url_encode_component(u)));
        }
        if let Some(ref a) = self.action {
            parts.push(format!("action={}", url_encode_component(a)));
        }
        if let Some(ref e) = self.entity_type {
            parts.push(format!("entity_type={}", url_encode_component(e)));
        }
        if let Some(ref s) = self.search {
            parts.push(format!("q={}", url_encode_component(s)));
        }
        if let Some(p) = page {
            parts.push(format!("page={p}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("?{}", parts.join("&"))
        }
    }

    fn has_any(&self) -> bool {
        self.from_date.is_some()
            || self.to_date.is_some()
            || self.username.is_some()
            || self.action.is_some()
            || self.entity_type.is_some()
            || self.search.is_some()
    }
}

#[derive(Debug, FromRow)]
struct AuditLogRow {
    id: i64,
    created_at: DateTime<Utc>,
    username: String,
    action: String,
    entity_type: String,
    entity_id: Option<String>,
    summary: String,
    old_data: Option<Value>,
    new_data: Option<Value>,
}

struct AuditLogView {
    id: i64,
    timestamp_display: String,
    username: String,
    action: String,
    action_label: String,
    action_badge_class: &'static str,
    entity_label: String,
    entity_id: String,
    summary: String,
    has_details: bool,
    old_data_pretty: String,
    new_data_pretty: String,
}

#[derive(Template)]
#[template(path = "admin_audit_log.html")]
struct AuditLogTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    entries: Vec<AuditLogView>,
    total_count: i64,
    page: i64,
    total_pages: i64,
    showing_from: i64,
    showing_to: i64,
    prev_url: String,
    next_url: String,
    csv_url: String,
    has_filters: bool,
    filter_from_iso: String,
    filter_from_it: String,
    filter_to_iso: String,
    filter_to_it: String,
    filter_username: String,
    filter_action: String,
    filter_entity_type: String,
    filter_q: String,
    available_usernames: Vec<String>,
    available_actions: Vec<(String, String)>,
    available_entity_types: Vec<(String, String)>,
}

fn action_badge_class(action: &str) -> &'static str {
    match action {
        "CREATE" | "CLONE" | "IMPORT" | "EMAIL_ICAL" | "USER_ENABLE" | "LOGIN" | "2FA_ENABLE" => {
            "badge-audit-create"
        }
        "DELETE" | "DELETE_RANGE" | "CLEAR_SCHEDULE" | "USER_DISABLE" | "LOGIN_FAILED"
        | "2FA_DISABLE" | "2FA_RESET" => "badge-audit-delete",
        "BACKUP" | "RESTORE" => "badge-audit-system",
        "AUTO_DISTRIBUTE" | "BULK_FILL" | "BULK_SHIFT" | "SHIFT_START" | "SWAP" | "RIPPLE_SHIFT"
        | "UPDATE_TIMES" | "REPLACE_STAFF" | "2FA_RECOVERY_USED" | "2FA_RECOVERY_REGEN" => {
            "badge-audit-schedule"
        }
        "LOGOUT" => "badge-audit-update",
        _ => "badge-audit-update",
    }
}

fn localize_action(tr: I18n, action: &str) -> String {
    let key = format!("audit.act_{}", action.to_ascii_lowercase());
    let translated = tr.t(&key);
    if translated.is_empty() {
        action.to_string()
    } else {
        translated.to_string()
    }
}

fn localize_entity(tr: I18n, entity_type: &str) -> String {
    let key = format!("audit.ent_{}", entity_type.to_ascii_lowercase());
    let translated = tr.t(&key);
    if translated.is_empty() {
        entity_type.to_string()
    } else {
        translated.to_string()
    }
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let escaped = field.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        field.to_string()
    }
}

async fn audit_log_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<AuditLogQuery>,
) -> Result<Response, AppError> {
    if !current_user.is_admin() {
        return Err(AppError::Forbidden(tr.t("audit.forbidden").to_string()));
    }

    let filters = ResolvedFilters::from_query(&query);
    let can_see_hidden = current_user.is_hidden;

    let total_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM audit_logs
         WHERE ($1::BOOL OR is_hidden_actor = FALSE)
           AND ($2::DATE IS NULL OR created_at >= $2::DATE)
           AND ($3::DATE IS NULL OR created_at < $3::DATE)
           AND ($4::TEXT IS NULL OR username = $4)
           AND ($5::TEXT IS NULL OR action = $5)
           AND ($6::TEXT IS NULL OR entity_type = $6)
           AND ($7::TEXT IS NULL OR summary ILIKE $7 OR COALESCE(entity_id, '') ILIKE $7)",
    )
    .bind(can_see_hidden)
    .bind(filters.from_date)
    .bind(filters.to_date_exclusive)
    .bind(&filters.username)
    .bind(&filters.action)
    .bind(&filters.entity_type)
    .bind(&filters.search_like)
    .fetch_one(&state.pool)
    .await?;

    let total_pages = ((total_count + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
    let page = query.page.unwrap_or(1).clamp(1, total_pages);
    let offset = (page - 1) * PAGE_SIZE;

    let rows = sqlx::query_as::<_, AuditLogRow>(
        "SELECT id, created_at, username, action, entity_type, entity_id,
                summary, old_data, new_data
         FROM audit_logs
         WHERE ($1::BOOL OR is_hidden_actor = FALSE)
           AND ($2::DATE IS NULL OR created_at >= $2::DATE)
           AND ($3::DATE IS NULL OR created_at < $3::DATE)
           AND ($4::TEXT IS NULL OR username = $4)
           AND ($5::TEXT IS NULL OR action = $5)
           AND ($6::TEXT IS NULL OR entity_type = $6)
           AND ($7::TEXT IS NULL OR summary ILIKE $7 OR COALESCE(entity_id, '') ILIKE $7)
         ORDER BY created_at DESC, id DESC
         LIMIT $8 OFFSET $9",
    )
    .bind(can_see_hidden)
    .bind(filters.from_date)
    .bind(filters.to_date_exclusive)
    .bind(&filters.username)
    .bind(&filters.action)
    .bind(&filters.entity_type)
    .bind(&filters.search_like)
    .bind(PAGE_SIZE)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;

    // Dropdown choices: only real accounts from `users` (strictly excluding hidden users for non-hidden admins)
    let available_usernames: Vec<String> = sqlx::query_scalar(
        "SELECT username
         FROM users
         WHERE ($1::BOOL OR is_hidden = FALSE)
         ORDER BY username ASC",
    )
    .bind(can_see_hidden)
    .fetch_all(&state.pool)
    .await?;

    let mut raw_actions: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT action
         FROM audit_logs
         WHERE ($1::BOOL OR is_hidden_actor = FALSE)
         ORDER BY action ASC",
    )
    .bind(can_see_hidden)
    .fetch_all(&state.pool)
    .await?;

    for builtin in ["LOGIN", "LOGOUT"] {
        if !raw_actions.iter().any(|a| a == builtin) {
            raw_actions.push(builtin.to_string());
        }
    }
    raw_actions.sort();

    let raw_entities: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT entity_type
         FROM audit_logs
         WHERE ($1::BOOL OR is_hidden_actor = FALSE)
         ORDER BY entity_type ASC",
    )
    .bind(can_see_hidden)
    .fetch_all(&state.pool)
    .await?;

    let available_actions: Vec<(String, String)> = raw_actions
        .into_iter()
        .map(|a| {
            let label = localize_action(tr, &a);
            (a, label)
        })
        .collect();

    let available_entity_types: Vec<(String, String)> = raw_entities
        .into_iter()
        .map(|e| {
            let label = localize_entity(tr, &e);
            (e, label)
        })
        .collect();

    let entries: Vec<AuditLogView> = rows
        .into_iter()
        .map(|r| {
            let old_data_pretty = r
                .old_data
                .as_ref()
                .and_then(|v| serde_json::to_string_pretty(v).ok())
                .unwrap_or_default();
            let new_data_pretty = r
                .new_data
                .as_ref()
                .and_then(|v| serde_json::to_string_pretty(v).ok())
                .unwrap_or_default();
            let has_details = !old_data_pretty.is_empty() || !new_data_pretty.is_empty();
            let ts = r
                .created_at
                .with_timezone(&Local)
                .format("%d-%m-%Y %H:%M:%S")
                .to_string();

            AuditLogView {
                id: r.id,
                timestamp_display: ts,
                username: r.username,
                action_badge_class: action_badge_class(&r.action),
                action_label: localize_action(tr, &r.action),
                action: r.action,
                entity_label: localize_entity(tr, &r.entity_type),
                entity_id: r.entity_id.unwrap_or_default(),
                summary: r.summary,
                has_details,
                old_data_pretty,
                new_data_pretty,
            }
        })
        .collect();

    let showing_from = if total_count == 0 { 0 } else { offset + 1 };
    let showing_to = (offset + entries.len() as i64).min(total_count);

    let prev_url = if page > 1 {
        format!(
            "/settings/audit-logs{}",
            filters.build_query_params(Some(page - 1))
        )
    } else {
        String::new()
    };
    let next_url = if page < total_pages {
        format!(
            "/settings/audit-logs{}",
            filters.build_query_params(Some(page + 1))
        )
    } else {
        String::new()
    };
    let csv_url = format!(
        "/settings/audit-logs/export.csv{}",
        filters.build_query_params(None)
    );

    let tpl = AuditLogTemplate {
        active_nav: "audit_log",
        current_user,
        tr,
        entries,
        total_count,
        page,
        total_pages,
        showing_from,
        showing_to,
        prev_url,
        next_url,
        csv_url,
        has_filters: filters.has_any(),
        filter_from_iso: filters
            .from_date
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default(),
        filter_from_it: filters.from_date.map(format_date_it).unwrap_or_default(),
        filter_to_iso: filters
            .to_date
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default(),
        filter_to_it: filters.to_date.map(format_date_it).unwrap_or_default(),
        filter_username: filters.username.unwrap_or_default(),
        filter_action: filters.action.unwrap_or_default(),
        filter_entity_type: filters.entity_type.unwrap_or_default(),
        filter_q: filters.search.unwrap_or_default(),
        available_usernames,
        available_actions,
        available_entity_types,
    };

    match tpl.render() {
        Ok(html) => Ok(Html(html).into_response()),
        Err(err) => Err(AppError::Internal(format!(
            "Failed to render audit log page: {err}"
        ))),
    }
}

async fn export_audit_log_csv(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<AuditLogQuery>,
) -> Result<impl IntoResponse, AppError> {
    if !current_user.is_admin() {
        return Err(AppError::Forbidden(tr.t("audit.forbidden").to_string()));
    }

    let filters = ResolvedFilters::from_query(&query);
    let can_see_hidden = current_user.is_hidden;

    let rows = sqlx::query_as::<_, AuditLogRow>(
        "SELECT id, created_at, username, action, entity_type, entity_id,
                summary, old_data, new_data
         FROM audit_logs
         WHERE ($1::BOOL OR is_hidden_actor = FALSE)
           AND ($2::DATE IS NULL OR created_at >= $2::DATE)
           AND ($3::DATE IS NULL OR created_at < $3::DATE)
           AND ($4::TEXT IS NULL OR username = $4)
           AND ($5::TEXT IS NULL OR action = $5)
           AND ($6::TEXT IS NULL OR entity_type = $6)
           AND ($7::TEXT IS NULL OR summary ILIKE $7 OR COALESCE(entity_id, '') ILIKE $7)
         ORDER BY created_at DESC, id DESC
         LIMIT $8",
    )
    .bind(can_see_hidden)
    .bind(filters.from_date)
    .bind(filters.to_date_exclusive)
    .bind(&filters.username)
    .bind(&filters.action)
    .bind(&filters.entity_type)
    .bind(&filters.search_like)
    .bind(MAX_CSV_EXPORT_ROWS)
    .fetch_all(&state.pool)
    .await?;

    let mut csv = String::with_capacity(256 + rows.len() * 140);
    // UTF-8 BOM for Excel / LibreOffice Calc compatibility with Italian characters
    csv.push('\u{FEFF}');
    csv.push_str(&format!(
        "{},{},{},{},{},{},{},{},{}\r\n",
        csv_escape("ID"),
        csv_escape(tr.t("audit.col_time")),
        csv_escape(tr.t("audit.col_user")),
        csv_escape(tr.t("audit.col_action")),
        csv_escape(tr.t("audit.col_entity")),
        csv_escape("Entity ID"),
        csv_escape(tr.t("audit.col_summary")),
        csv_escape(tr.t("audit.old_data")),
        csv_escape(tr.t("audit.new_data")),
    ));

    for r in rows {
        let ts = r
            .created_at
            .with_timezone(&Local)
            .format("%d-%m-%Y %H:%M:%S")
            .to_string();
        let old_str = r
            .old_data
            .as_ref()
            .and_then(|v| serde_json::to_string(v).ok())
            .unwrap_or_default();
        let new_str = r
            .new_data
            .as_ref()
            .and_then(|v| serde_json::to_string(v).ok())
            .unwrap_or_default();

        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{},{}\r\n",
            r.id,
            csv_escape(&ts),
            csv_escape(&r.username),
            csv_escape(&r.action),
            csv_escape(&r.entity_type),
            csv_escape(r.entity_id.as_deref().unwrap_or("")),
            csv_escape(&r.summary),
            csv_escape(&old_str),
            csv_escape(&new_str),
        ));
    }

    let today_iso = Local::now().date_naive().format("%Y-%m-%d");
    let filename = format!("audit_logs_{today_iso}.csv");
    let disposition = format!("attachment; filename=\"{filename}\"");

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, disposition),
            (
                header::CACHE_CONTROL,
                "no-store, no-cache, must-revalidate".to_string(),
            ),
        ],
        csv,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    #[test]
    fn audit_logs_template_renders_full_width_toolbar_and_columns() {
        let tpl = AuditLogTemplate {
            active_nav: "audit_log",
            current_user: AuthUser {
                id: 1,
                username: "admin".to_string(),
                full_name: Some("Admin User".to_string()),
                role: "ADMIN".to_string(),
                is_active: true,
                is_hidden: false,
            },
            tr: I18n::new(Lang::En),
            entries: vec![AuditLogView {
                id: 42,
                timestamp_display: "27-12-2026 16:45:00".to_string(),
                username: "admin".to_string(),
                action: "UPDATE".to_string(),
                action_label: "Update".to_string(),
                action_badge_class: "badge-audit-update",
                entity_label: "School Settings".to_string(),
                entity_id: "1".to_string(),
                summary: "Updated school settings".to_string(),
                has_details: true,
                old_data_pretty: "{\"enforce_admin_2fa\": false}".to_string(),
                new_data_pretty: "{\"enforce_admin_2fa\": true}".to_string(),
            }],
            total_count: 1,
            page: 1,
            total_pages: 1,
            showing_from: 1,
            showing_to: 1,
            prev_url: String::new(),
            next_url: String::new(),
            csv_url: "/settings/audit-logs/export.csv".to_string(),
            has_filters: false,
            filter_from_iso: String::new(),
            filter_from_it: String::new(),
            filter_to_iso: String::new(),
            filter_to_it: String::new(),
            filter_username: String::new(),
            filter_action: String::new(),
            filter_entity_type: String::new(),
            filter_q: String::new(),
            available_usernames: vec!["admin".to_string()],
            available_actions: vec![("UPDATE".to_string(), "Update".to_string())],
            available_entity_types: vec![(
                "school_settings".to_string(),
                "School Settings".to_string(),
            )],
        };

        let html = tpl.render().expect("audit logs template must render");
        assert!(html.contains("action=\"/settings/audit-logs\""));
        assert!(html.contains("id=\"audit-logs-table\""));
        assert!(html.contains("data-dir-toolbar=\"audit-logs-table\""));
        assert!(html.contains("data-dir-export=\"audit_logs\""));
        assert!(html.contains("data-dir-row=\"1\""));
        assert!(html.contains("27-12-2026 16:45:00"));
        assert!(html.contains("Updated school settings"));
    }
}
