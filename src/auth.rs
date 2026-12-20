use std::env;

use argon2::{
    password_hash::{
        rand_core::{OsRng, RngCore},
        PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
    },
    Argon2,
};
use askama::Template;
use axum::{
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post},
    Extension, Form, Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgPool};

use crate::{errors::AppError, i18n::I18n, AppState};

pub const SESSION_COOKIE_NAME: &str = "cs_session";
const SESSION_TTL_DAYS: i64 = 7;

#[derive(Debug, Clone, FromRow)]
pub struct AuthUser {
    pub id: i64,
    pub username: String,
    pub full_name: Option<String>,
    pub role: String,
}

impl AuthUser {
    pub fn is_admin(&self) -> bool {
        self.role.eq_ignore_ascii_case("ADMIN")
    }

    pub fn display_name(&self) -> &str {
        self.full_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.username)
    }
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct UserRow {
    pub id: i64,
    pub username: String,
    pub full_name: Option<String>,
    pub role: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct UserAuthRow {
    id: i64,
    password_hash: String,
}

#[derive(Debug, Deserialize)]
struct LoginForm {
    username: String,
    password: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub password: String,
    pub full_name: Option<String>,
    pub role: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ResetPasswordRequest {
    pub password: String,
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPageTemplate {
    tr: I18n,
    error: String,
    username: String,
}

#[derive(Template)]
#[template(path = "users.html")]
struct UsersPageTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    users: Vec<UserViewRow>,
}

struct UserViewRow {
    id: i64,
    username: String,
    full_name: String,
    role: String,
    created_at_str: String,
    is_self: bool,
}

// --- Public auth routes (/login, /logout) ---

pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/login", get(login_page).post(login_submit))
        .route("/logout", post(logout_submit))
}

// --- Protected admin user management routes ---

pub fn protected_router() -> Router<AppState> {
    Router::new()
        .route("/users", get(users_page))
        .route("/api/users", get(list_users).post(create_user))
        .route("/api/users/{id}", delete(delete_user))
        .route(
            "/api/users/{id}/reset-password",
            post(reset_user_password),
        )
}

// --- Crypto & Cookie Helpers ---

pub fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::Internal(format!("Password hashing failed: {e}")))
}

pub fn verify_password(password: &str, password_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(password_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn generate_random_password(len: usize) -> String {
    const CHARSET: &[u8] =
        b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#$%-_";
    let mut out = String::with_capacity(len);
    let mut buf = [0u8; 1];
    let limit = (256 / CHARSET.len()) * CHARSET.len();
    while out.len() < len {
        OsRng.fill_bytes(&mut buf);
        let v = buf[0] as usize;
        if v < limit {
            out.push(CHARSET[v % CHARSET.len()] as char);
        }
    }
    out
}

fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for val in headers.get_all(header::COOKIE) {
        let Ok(cookie_str) = val.to_str() else {
            continue;
        };
        for pair in cookie_str.split(';') {
            let trimmed = pair.trim();
            if let Some((name, value)) = trimmed.split_once('=') {
                if name.trim() == SESSION_COOKIE_NAME {
                    let token = value.trim();
                    if !token.is_empty() {
                        return Some(token.to_string());
                    }
                }
            }
        }
    }
    None
}

fn build_session_cookie(token: &str, secure: bool, max_age_secs: i64) -> String {
    let mut cookie = format!(
        "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}"
    );
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn build_clear_cookie(secure: bool) -> String {
    build_session_cookie("", secure, 0)
}

async fn lookup_session_user(pool: &PgPool, token: &str) -> Result<Option<AuthUser>, sqlx::Error> {
    sqlx::query_as::<_, AuthUser>(
        "SELECT u.id, u.username, u.full_name, u.role
         FROM sessions s
         JOIN users u ON u.id = s.user_id
         WHERE s.id = $1 AND s.expires_at > NOW()",
    )
    .bind(token)
    .fetch_optional(pool)
    .await
}

// --- Startup Bootstrap ---

pub async fn bootstrap_admin_if_empty(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
    // Purge expired sessions on startup
    let _ = sqlx::query("DELETE FROM sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await;

    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await?;

    if user_count > 0 {
        return Ok(());
    }

    let username = env::var("ADMIN_USERNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "admin".to_string());

    let (password, generated) = match env::var("ADMIN_PASSWORD")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        Some(p) => (p, false),
        None => (generate_random_password(20), true),
    };

    let password_hash = hash_password(&password)
        .map_err(|_| std::io::Error::other("Failed to hash bootstrap admin password"))?;

    sqlx::query(
        "INSERT INTO users (username, password_hash, full_name, role)
         VALUES ($1, $2, 'Administrator', 'ADMIN')
         ON CONFLICT (username) DO NOTHING",
    )
    .bind(&username)
    .bind(&password_hash)
    .execute(pool)
    .await?;

    if generated {
        tracing::warn!(
            "========================================================================"
        );
        tracing::warn!(
            "Bootstrapped initial ADMIN account (ADMIN_PASSWORD was not set in env):"
        );
        tracing::warn!("  Username: {}", username);
        tracing::warn!("  Password: {}", password);
        tracing::warn!(
            "Save this password now or reset it from /users — it will not be printed again."
        );
        tracing::warn!(
            "========================================================================"
        );
    } else {
        tracing::info!(
            "Bootstrapped initial ADMIN account '{}' from environment configuration.",
            username
        );
    }

    Ok(())
}

// --- Auth Middleware ---

pub async fn require_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Some(token) = extract_session_cookie(req.headers()) {
        match lookup_session_user(&state.pool, &token).await {
            Ok(Some(user)) => {
                req.extensions_mut().insert(user);
                return next.run(req).await;
            }
            Ok(None) => {}
            Err(err) => {
                tracing::error!("Session lookup failed: {}", err);
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "Authentication check failed." })),
                )
                    .into_response();
            }
        }
    }

    let path = req.uri().path();
    if path.starts_with("/api/") {
        return AppError::Unauthorized("Authentication required.".to_string()).into_response();
    }

    // For HTMX partial requests, instruct HTMX to perform a full-page redirect to /login
    if req.headers().contains_key("hx-request") {
        let mut resp = StatusCode::UNAUTHORIZED.into_response();
        resp.headers_mut()
            .insert("hx-redirect", HeaderValue::from_static("/login"));
        return resp;
    }

    Redirect::to("/login").into_response()
}

// --- Login / Logout Handlers ---

async fn login_page(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
) -> Response {
    if let Some(token) = extract_session_cookie(&headers) {
        if let Ok(Some(_)) = lookup_session_user(&state.pool, &token).await {
            return Redirect::to("/").into_response();
        }
    }

    render_login(StatusCode::OK, tr, "", "")
}

fn render_login(status: StatusCode, tr: I18n, error: &str, username: &str) -> Response {
    let tpl = LoginPageTemplate {
        tr,
        error: error.to_string(),
        username: username.to_string(),
    };
    match tpl.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to render login page: {err}"),
        )
            .into_response(),
    }
}

async fn login_submit(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Form(form): Form<LoginForm>,
) -> Response {
    let username = form.username.trim();
    if username.is_empty() || form.password.is_empty() {
        return render_login(
            StatusCode::UNAUTHORIZED,
            tr,
            tr.t("login.err_empty"),
            username,
        );
    }

    let user_row = match sqlx::query_as::<_, UserAuthRow>(
        "SELECT id, password_hash FROM users WHERE username = $1",
    )
    .bind(username)
    .fetch_optional(&state.pool)
    .await
    {
        Ok(r) => r,
        Err(err) => {
            tracing::error!("Login query error: {}", err);
            return render_login(
                StatusCode::INTERNAL_SERVER_ERROR,
                tr,
                tr.t("login.err_internal"),
                username,
            );
        }
    };

    let Some(user) = user_row else {
        return render_login(
            StatusCode::UNAUTHORIZED,
            tr,
            tr.t("login.err_invalid"),
            username,
        );
    };

    if !verify_password(&form.password, &user.password_hash) {
        return render_login(
            StatusCode::UNAUTHORIZED,
            tr,
            tr.t("login.err_invalid"),
            username,
        );
    }

    let token = generate_session_token();
    let expires_at = Utc::now() + Duration::days(SESSION_TTL_DAYS);

    if let Err(err) = sqlx::query(
        "INSERT INTO sessions (id, user_id, expires_at) VALUES ($1, $2, $3)",
    )
    .bind(&token)
    .bind(user.id)
    .bind(expires_at)
    .execute(&state.pool)
    .await
    {
        tracing::error!("Session insert error: {}", err);
        return render_login(
            StatusCode::INTERNAL_SERVER_ERROR,
            tr,
            tr.t("login.err_internal"),
            username,
        );
    }

    let cookie_val = build_session_cookie(&token, state.cookie_secure, SESSION_TTL_DAYS * 86_400);
    let mut resp = Redirect::to("/").into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie_val) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

async fn logout_submit(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = extract_session_cookie(&headers) {
        let _ = sqlx::query("DELETE FROM sessions WHERE id = $1")
            .bind(&token)
            .execute(&state.pool)
            .await;
    }

    let clear_val = build_clear_cookie(state.cookie_secure);
    let mut resp = Redirect::to("/login").into_response();
    if let Ok(hv) = HeaderValue::from_str(&clear_val) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

// --- Admin Users Management ---

fn ensure_admin(user: &AuthUser) -> Result<(), AppError> {
    if user.is_admin() {
        Ok(())
    } else {
        Err(AppError::Forbidden(
            "Administrator privileges required.".to_string(),
        ))
    }
}

async fn users_page(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Result<Response, AppError> {
    ensure_admin(&current_user)?;

    let rows = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, full_name, role, created_at
         FROM users
         ORDER BY role ASC, username ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    let users = rows
        .into_iter()
        .map(|u| UserViewRow {
            is_self: u.id == current_user.id,
            id: u.id,
            username: u.username,
            full_name: u.full_name.unwrap_or_default(),
            role: u.role,
            created_at_str: u.created_at.format("%Y-%m-%d %H:%M UTC").to_string(),
        })
        .collect();

    let tpl = UsersPageTemplate {
        active_nav: "users",
        current_user,
        tr,
        users,
    };

    match tpl.render() {
        Ok(html) => Ok(Html(html).into_response()),
        Err(err) => Err(AppError::Internal(format!(
            "Failed to render users page: {err}"
        ))),
    }
}

async fn list_users(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
) -> Result<Json<Vec<UserRow>>, AppError> {
    ensure_admin(&current_user)?;

    let rows = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, full_name, role, created_at
         FROM users
         ORDER BY role ASC, username ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(rows))
}

async fn create_user(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Json(req): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<UserRow>), AppError> {
    ensure_admin(&current_user)?;

    let username = req.username.trim();
    if username.is_empty() || username.len() > 64 || username.chars().any(char::is_whitespace) {
        return Err(AppError::BadRequest(
            "Username must be 1–64 characters with no spaces.".to_string(),
        ));
    }

    if req.password.len() < 8 {
        return Err(AppError::BadRequest(
            "Password must be at least 8 characters long.".to_string(),
        ));
    }

    let role = req
        .role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("STAFF")
        .to_uppercase();

    if role != "ADMIN" && role != "STAFF" {
        return Err(AppError::BadRequest(
            "Role must be either 'ADMIN' or 'STAFF'.".to_string(),
        ));
    }

    let full_name = req
        .full_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let password_hash = hash_password(&req.password)?;

    let user = sqlx::query_as::<_, UserRow>(
        "INSERT INTO users (username, password_hash, full_name, role)
         VALUES ($1, $2, $3, $4)
         RETURNING id, username, full_name, role, created_at",
    )
    .bind(username)
    .bind(&password_hash)
    .bind(&full_name)
    .bind(&role)
    .fetch_one(&state.pool)
    .await?;

    Ok((StatusCode::CREATED, Json(user)))
}

async fn reset_user_password(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Path(user_id): Path<i64>,
    Json(req): Json<ResetPasswordRequest>,
) -> Result<StatusCode, AppError> {
    ensure_admin(&current_user)?;

    if req.password.len() < 8 {
        return Err(AppError::BadRequest(
            "New password must be at least 8 characters long.".to_string(),
        ));
    }

    let password_hash = hash_password(&req.password)?;

    let mut tx = state.pool.begin().await?;

    let updated = sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(&password_hash)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("User {user_id} not found.")));
    }

    // Revoke existing sessions for the user whose password was reset (unless resetting own account, still safe to re-login or keep? Revoking other users' sessions is great security; if resetting other users, revoke all their sessions)
    if user_id != current_user.id {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_user(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Path(user_id): Path<i64>,
) -> Result<StatusCode, AppError> {
    ensure_admin(&current_user)?;

    if user_id == current_user.id {
        return Err(AppError::BadRequest(
            "You cannot delete your own account while signed in.".to_string(),
        ));
    }

    let mut tx = state.pool.begin().await?;

    let target_role: Option<String> = sqlx::query_scalar("SELECT role FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;

    let Some(target_role) = target_role else {
        return Err(AppError::NotFound(format!("User {user_id} not found.")));
    };

    if target_role.eq_ignore_ascii_case("ADMIN") {
        let admin_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE role = 'ADMIN'")
                .fetch_one(&mut *tx)
                .await?;
        if admin_count <= 1 {
            return Err(AppError::BadRequest(
                "Cannot delete the last remaining ADMIN account.".to_string(),
            ));
        }
    }

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
