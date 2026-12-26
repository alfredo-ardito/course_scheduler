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
    extract::{Path, Query, Request, State},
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

use crate::{audit, email, errors::AppError, i18n::I18n, AppState};

pub const SESSION_COOKIE_NAME: &str = "cs_session";
const SESSION_TTL_DAYS: i64 = 7;

#[derive(Debug, Clone, FromRow)]
pub struct AuthUser {
    pub id: i64,
    pub username: String,
    pub full_name: Option<String>,
    pub role: String,
    #[allow(dead_code)]
    pub is_active: bool,
    pub is_hidden: bool,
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
    pub email: Option<String>,
    pub phone: Option<String>,
    pub role: String,
    pub is_active: bool,
    pub is_hidden: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct UserAuthRow {
    id: i64,
    password_hash: String,
    is_active: bool,
    is_hidden: bool,
}

#[derive(Debug, Deserialize)]
struct LoginQuery {
    reset: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoginForm {
    username: String,
    password: String,
}

#[derive(Debug, Deserialize)]
struct ForgotPasswordForm {
    identifier: String,
}

#[derive(Debug, Deserialize)]
struct ResetPasswordQuery {
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResetPasswordSubmitForm {
    token: String,
    new_password: String,
    confirm_password: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub password: String,
    pub full_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub role: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateUserRequest {
    pub username: String,
    pub full_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub role: String,
    pub password: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ResetPasswordRequest {
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct SetUserStatusRequest {
    pub is_active: bool,
}

#[derive(Debug, Deserialize)]
struct ChangePasswordForm {
    current_password: String,
    new_password: String,
    confirm_password: String,
}

#[derive(Template)]
#[template(path = "change_password.html")]
struct ChangePasswordTemplate {
    active_nav: &'static str,
    current_user: AuthUser,
    tr: I18n,
    error: String,
    success: String,
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPageTemplate {
    tr: I18n,
    error: String,
    success: String,
    username: String,
}

#[derive(Template)]
#[template(path = "forgot_password.html")]
struct ForgotPasswordTemplate {
    tr: I18n,
    identifier: String,
    error: String,
    success: String,
}

#[derive(Template)]
#[template(path = "reset_password.html")]
struct ResetPasswordTemplate {
    tr: I18n,
    token: String,
    token_valid: bool,
    error: String,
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
    email: String,
    phone: String,
    role: String,
    is_active: bool,
    is_hidden: bool,
    created_at_str: String,
    is_self: bool,
}

// --- Public auth routes (/login, /logout, /forgot-password, /reset-password) ---

pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/login", get(login_page).post(login_submit))
        .route("/logout", post(logout_submit))
        .route(
            "/forgot-password",
            get(forgot_password_page).post(forgot_password_submit),
        )
        .route(
            "/reset-password",
            get(reset_password_page).post(reset_password_submit),
        )
}

// --- Protected admin user management routes ---

pub fn protected_router() -> Router<AppState> {
    Router::new()
        .route(
            "/account/password",
            get(change_password_page).post(change_password_submit),
        )
        .route("/users", get(users_page))
        .route("/users/{id}/edit", post(edit_user))
        .route("/api/users", get(list_users).post(create_user))
        .route("/api/users/{id}", delete(delete_user).put(edit_user))
        .route("/api/users/{id}/edit", post(edit_user))
        .route(
            "/api/users/{id}/reset-password",
            post(reset_user_password),
        )
        .route(
            "/api/users/{id}/status",
            post(set_user_status).patch(set_user_status),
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

/// Pure-Rust FIPS 180-4 SHA-256 returning lowercase 64-char hex digest (zero extra crates).
pub fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(input.len() + 72);
    msg.extend_from_slice(input);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0x00);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let j = i * 4;
            *word = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{word:08x}");
    }
    hex
}

fn sanitize_optional_email(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.chars().any(char::is_whitespace) {
        return Err(AppError::BadRequest(
            "Invalid email address format.".to_string(),
        ));
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return Err(AppError::BadRequest(
            "Invalid email address format.".to_string(),
        ));
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return Err(AppError::BadRequest(
            "Invalid email address format.".to_string(),
        ));
    }
    Ok(Some(trimmed.to_string()))
}

fn resolve_app_base_url(headers: &HeaderMap, cookie_secure: bool) -> String {
    if let Ok(raw) = env::var("APP_BASE_URL") {
        let trimmed = raw.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| *s == "http" || *s == "https")
        .unwrap_or(if cookie_secure { "https" } else { "http" });

    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1:3000");

    format!("{proto}://{host}")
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
        "SELECT u.id, u.username, u.full_name, u.role, u.is_active, u.is_hidden
         FROM sessions s
         JOIN users u ON u.id = s.user_id
         WHERE s.id = $1 AND s.expires_at > NOW() AND u.is_active = TRUE",
    )
    .bind(token)
    .fetch_optional(pool)
    .await
}

// --- Startup Bootstrap ---

pub async fn bootstrap_admin_if_empty(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
    // Ensure user status/protection & contact columns exist on existing or restored databases
    sqlx::query("ALTER TABLE users ADD COLUMN IF NOT EXISTS is_active BOOLEAN NOT NULL DEFAULT TRUE")
        .execute(pool)
        .await?;
    sqlx::query("ALTER TABLE users ADD COLUMN IF NOT EXISTS is_hidden BOOLEAN NOT NULL DEFAULT FALSE")
        .execute(pool)
        .await?;
    sqlx::query("ALTER TABLE users ADD COLUMN IF NOT EXISTS email TEXT NULL")
        .execute(pool)
        .await?;
    sqlx::query("ALTER TABLE users ADD COLUMN IF NOT EXISTS phone TEXT NULL")
        .execute(pool)
        .await?;
    sqlx::query(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_users_email_unique
         ON users (LOWER(BTRIM(email)))
         WHERE email IS NOT NULL AND BTRIM(email) <> ''",
    )
    .execute(pool)
    .await?;
    sqlx::query("UPDATE users SET is_hidden = TRUE WHERE username = 'alfredo.ardito'")
        .execute(pool)
        .await?;

    // Ensure password_reset_tokens table exists
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS password_reset_tokens (
            id BIGSERIAL PRIMARY KEY,
            user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            token_hash TEXT NOT NULL UNIQUE,
            expires_at TIMESTAMPTZ NOT NULL,
            used_at TIMESTAMPTZ NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_password_reset_tokens_user_id
         ON password_reset_tokens (user_id)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_password_reset_tokens_expires_at
         ON password_reset_tokens (expires_at)",
    )
    .execute(pool)
    .await?;

    // Purge expired sessions and expired reset tokens on startup
    let _ = sqlx::query("DELETE FROM sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await;
    let _ = sqlx::query("DELETE FROM password_reset_tokens WHERE expires_at <= NOW()")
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
    Query(query): Query<LoginQuery>,
    headers: HeaderMap,
) -> Response {
    if let Some(token) = extract_session_cookie(&headers) {
        if let Ok(Some(_)) = lookup_session_user(&state.pool, &token).await {
            return Redirect::to("/").into_response();
        }
    }

    let success = if query.reset.as_deref() == Some("1") {
        tr.t("login.reset_success")
    } else {
        ""
    };
    render_login(StatusCode::OK, tr, "", success, "")
}

fn render_login(
    status: StatusCode,
    tr: I18n,
    error: &str,
    success: &str,
    username: &str,
) -> Response {
    let tpl = LoginPageTemplate {
        tr,
        error: error.to_string(),
        success: success.to_string(),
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
            "",
            username,
        );
    }

    let user_row = match sqlx::query_as::<_, UserAuthRow>(
        "SELECT id, password_hash, is_active, is_hidden FROM users WHERE username = $1",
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
                "",
                username,
            );
        }
    };

    let Some(user) = user_row else {
        let _ = audit::log_login_failed(
            &state.pool,
            None,
            username,
            &format!("Failed login attempt for unknown username '{username}'"),
            false,
        )
        .await;
        return render_login(
            StatusCode::UNAUTHORIZED,
            tr,
            tr.t("login.err_invalid"),
            "",
            username,
        );
    };

    if !verify_password(&form.password, &user.password_hash) {
        let _ = audit::log_login_failed(
            &state.pool,
            Some(user.id),
            username,
            &format!("Failed login attempt (invalid password) for user '{username}'"),
            user.is_hidden,
        )
        .await;
        return render_login(
            StatusCode::UNAUTHORIZED,
            tr,
            tr.t("login.err_invalid"),
            "",
            username,
        );
    }

    if !user.is_active {
        let _ = audit::log_login_failed(
            &state.pool,
            Some(user.id),
            username,
            &format!("Blocked login attempt for disabled user '{username}'"),
            user.is_hidden,
        )
        .await;
        return render_login(
            StatusCode::FORBIDDEN,
            tr,
            tr.t("login.err_disabled"),
            "",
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
            "",
            username,
        );
    }

    let actor = AuthUser {
        id: user.id,
        username: username.to_string(),
        full_name: None,
        role: String::new(),
        is_active: user.is_active,
        is_hidden: user.is_hidden,
    };
    let _ = audit::log_event(
        &state.pool,
        Some(&actor),
        "LOGIN",
        "user",
        Some(&actor.id.to_string()),
        "User logged in",
        None,
        None,
        actor.is_hidden,
    )
    .await;

    let cookie_val = build_session_cookie(&token, state.cookie_secure, SESSION_TTL_DAYS * 86_400);
    let mut resp = Redirect::to("/").into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie_val) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

async fn logout_submit(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = extract_session_cookie(&headers) {
        let session_user = lookup_session_user(&state.pool, &token)
            .await
            .ok()
            .flatten();

        let _ = sqlx::query("DELETE FROM sessions WHERE id = $1")
            .bind(&token)
            .execute(&state.pool)
            .await;

        if let Some(actor) = session_user {
            let _ = audit::log_event(
                &state.pool,
                Some(&actor),
                "LOGOUT",
                "user",
                Some(&actor.id.to_string()),
                "User logged out",
                None,
                None,
                actor.is_hidden,
            )
            .await;
        }
    }

    let clear_val = build_clear_cookie(state.cookie_secure);
    let mut resp = Redirect::to("/login").into_response();
    if let Ok(hv) = HeaderValue::from_str(&clear_val) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

// --- Forgot Password / Reset Password Flow ---

fn render_forgot_password(
    status: StatusCode,
    tr: I18n,
    identifier: &str,
    error: &str,
    success: &str,
) -> Response {
    let tpl = ForgotPasswordTemplate {
        tr,
        identifier: identifier.to_string(),
        error: error.to_string(),
        success: success.to_string(),
    };
    match tpl.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to render forgot password page: {err}"),
        )
            .into_response(),
    }
}

fn render_reset_password(
    status: StatusCode,
    tr: I18n,
    token: &str,
    token_valid: bool,
    error: &str,
) -> Response {
    let tpl = ResetPasswordTemplate {
        tr,
        token: token.to_string(),
        token_valid,
        error: error.to_string(),
    };
    match tpl.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to render reset password page: {err}"),
        )
            .into_response(),
    }
}

async fn forgot_password_page(Extension(tr): Extension<I18n>) -> Response {
    render_forgot_password(StatusCode::OK, tr, "", "", "")
}

#[derive(Debug, FromRow)]
struct ForgotLookupUser {
    id: i64,
    username: String,
    email: Option<String>,
    is_active: bool,
}

async fn forgot_password_submit(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    headers: HeaderMap,
    Form(form): Form<ForgotPasswordForm>,
) -> Response {
    let identifier = form.identifier.trim();
    let generic_ok = tr.t("forgot.generic_sent");
    if identifier.is_empty() {
        return render_forgot_password(StatusCode::OK, tr, "", "", generic_ok);
    }

    let lookup = sqlx::query_as::<_, ForgotLookupUser>(
        "SELECT id, username, NULLIF(BTRIM(email), '') AS email, is_active
         FROM users
         WHERE is_active = TRUE
           AND (
               LOWER(username) = LOWER($1)
               OR (email IS NOT NULL AND LOWER(BTRIM(email)) = LOWER($1))
           )
         LIMIT 1",
    )
    .bind(identifier)
    .fetch_optional(&state.pool)
    .await;

    if let Ok(Some(user)) = lookup {
        if user.is_active {
            if let Some(to_email) = user.email.as_deref().map(str::trim).filter(|s| !s.is_empty() && s.contains('@')) {
                let raw_token = generate_session_token();
                let token_hash = sha256_hex(raw_token.as_bytes());
                let expires_at = Utc::now() + Duration::minutes(30);

                if let Ok(mut tx) = state.pool.begin().await {
                    let _ = sqlx::query(
                        "UPDATE password_reset_tokens
                         SET used_at = NOW()
                         WHERE user_id = $1 AND used_at IS NULL",
                    )
                    .bind(user.id)
                    .execute(&mut *tx)
                    .await;

                    let inserted = sqlx::query(
                        "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at)
                         VALUES ($1, $2, $3)",
                    )
                    .bind(user.id)
                    .bind(&token_hash)
                    .bind(expires_at)
                    .execute(&mut *tx)
                    .await;

                    if inserted.is_ok() && tx.commit().await.is_ok() {
                        let base_url = resolve_app_base_url(&headers, state.cookie_secure);
                        let reset_link = format!("{base_url}/reset-password?token={raw_token}");
                        let subject = tr.t("forgot.email_subject");
                        let body = format!(
                            "{}\n\n{}\n\n{}",
                            tr.t("forgot.email_body_intro"),
                            reset_link,
                            tr.t("forgot.email_body_outro")
                        );

                        if let Some(smtp_cfg) = &state.smtp {
                            match email::send_plain_email(smtp_cfg, to_email, subject, &body).await {
                                Ok(()) => {
                                    email::record_email_log(
                                        &state.pool,
                                        to_email,
                                        "password_reset",
                                        None,
                                        None,
                                        subject,
                                        "sent",
                                        None,
                                    )
                                    .await;
                                }
                                Err(err) => {
                                    tracing::warn!(
                                        "Password reset email failed for user '{}': {}",
                                        user.username,
                                        err
                                    );
                                    email::record_email_log(
                                        &state.pool,
                                        to_email,
                                        "password_reset",
                                        None,
                                        None,
                                        subject,
                                        "failed",
                                        Some(&err),
                                    )
                                    .await;
                                }
                            }
                        } else {
                            tracing::warn!(
                                "Password reset requested for '{}' but SMTP is not configured",
                                user.username
                            );
                            email::record_email_log(
                                &state.pool,
                                to_email,
                                "password_reset",
                                None,
                                None,
                                subject,
                                "failed",
                                Some("SMTP is not configured"),
                            )
                            .await;
                        }
                    }
                }
            }
        }
    }

    render_forgot_password(StatusCode::OK, tr, "", "", generic_ok)
}

#[derive(Debug, FromRow)]
struct ResetTokenLookup {
    token_id: i64,
    user_id: i64,
    username: String,
    is_hidden: bool,
}

async fn reset_password_page(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Query(query): Query<ResetPasswordQuery>,
) -> Response {
    let raw_token = query.token.as_deref().map(str::trim).unwrap_or("");
    if raw_token.is_empty() {
        return render_reset_password(
            StatusCode::BAD_REQUEST,
            tr,
            "",
            false,
            tr.t("reset.err_invalid_token"),
        );
    }

    let token_hash = sha256_hex(raw_token.as_bytes());
    let valid: Option<i64> = sqlx::query_scalar(
        "SELECT prt.id
         FROM password_reset_tokens prt
         JOIN users u ON u.id = prt.user_id
         WHERE prt.token_hash = $1
           AND prt.used_at IS NULL
           AND prt.expires_at > NOW()
           AND u.is_active = TRUE",
    )
    .bind(&token_hash)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();

    if valid.is_none() {
        return render_reset_password(
            StatusCode::BAD_REQUEST,
            tr,
            "",
            false,
            tr.t("reset.err_invalid_token"),
        );
    }

    render_reset_password(StatusCode::OK, tr, raw_token, true, "")
}

async fn reset_password_submit(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Form(form): Form<ResetPasswordSubmitForm>,
) -> Response {
    let raw_token = form.token.trim();
    if raw_token.is_empty() {
        return render_reset_password(
            StatusCode::BAD_REQUEST,
            tr,
            "",
            false,
            tr.t("reset.err_invalid_token"),
        );
    }
    if form.new_password.len() < 8 {
        return render_reset_password(
            StatusCode::BAD_REQUEST,
            tr,
            raw_token,
            true,
            tr.t("pw_change.err_too_short"),
        );
    }
    if form.new_password != form.confirm_password {
        return render_reset_password(
            StatusCode::BAD_REQUEST,
            tr,
            raw_token,
            true,
            tr.t("pw_change.err_mismatch"),
        );
    }

    let token_hash = sha256_hex(raw_token.as_bytes());
    let Ok(mut tx) = state.pool.begin().await else {
        return render_reset_password(
            StatusCode::INTERNAL_SERVER_ERROR,
            tr,
            raw_token,
            true,
            tr.t("login.err_internal"),
        );
    };

    let row = match sqlx::query_as::<_, ResetTokenLookup>(
        "SELECT prt.id AS token_id, u.id AS user_id, u.username, u.is_hidden
         FROM password_reset_tokens prt
         JOIN users u ON u.id = prt.user_id
         WHERE prt.token_hash = $1
           AND prt.used_at IS NULL
           AND prt.expires_at > NOW()
           AND u.is_active = TRUE
         FOR UPDATE OF prt",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(err) => {
            tracing::error!("Reset password lookup error: {}", err);
            return render_reset_password(
                StatusCode::INTERNAL_SERVER_ERROR,
                tr,
                raw_token,
                true,
                tr.t("login.err_internal"),
            );
        }
    };

    let Some(target) = row else {
        return render_reset_password(
            StatusCode::BAD_REQUEST,
            tr,
            "",
            false,
            tr.t("reset.err_invalid_token"),
        );
    };

    let new_hash = match hash_password(&form.new_password) {
        Ok(h) => h,
        Err(err) => {
            tracing::error!("Reset password hash error: {:?}", err);
            return render_reset_password(
                StatusCode::INTERNAL_SERVER_ERROR,
                tr,
                raw_token,
                true,
                tr.t("login.err_internal"),
            );
        }
    };

    if let Err(err) = sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(&new_hash)
        .bind(target.user_id)
        .execute(&mut *tx)
        .await
    {
        tracing::error!("Reset password user update error: {}", err);
        return render_reset_password(
            StatusCode::INTERNAL_SERVER_ERROR,
            tr,
            raw_token,
            true,
            tr.t("login.err_internal"),
        );
    }

    let _ = sqlx::query(
        "UPDATE password_reset_tokens
         SET used_at = NOW()
         WHERE id = $1 OR (user_id = $2 AND used_at IS NULL)",
    )
    .bind(target.token_id)
    .bind(target.user_id)
    .execute(&mut *tx)
    .await;

    let _ = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(target.user_id)
        .execute(&mut *tx)
        .await;

    let actor = AuthUser {
        id: target.user_id,
        username: target.username.clone(),
        full_name: None,
        role: String::new(),
        is_active: true,
        is_hidden: target.is_hidden,
    };
    let uid_str = target.user_id.to_string();
    let _ = audit::log_event(
        &mut *tx,
        Some(&actor),
        "PASSWORD_CHANGE",
        "user",
        Some(uid_str.as_str()),
        &format!("User '{}' reset password via email recovery link", target.username),
        None,
        None,
        target.is_hidden,
    )
    .await;

    if let Err(err) = tx.commit().await {
        tracing::error!("Reset password commit error: {}", err);
        return render_reset_password(
            StatusCode::INTERNAL_SERVER_ERROR,
            tr,
            raw_token,
            true,
            tr.t("login.err_internal"),
        );
    }

    Redirect::to("/login?reset=1").into_response()
}

// --- Self-Service Change Password (/account/password) ---

fn render_change_password(
    status: StatusCode,
    current_user: AuthUser,
    tr: I18n,
    error: &str,
    success: &str,
) -> Response {
    let tpl = ChangePasswordTemplate {
        active_nav: "account_password",
        current_user,
        tr,
        error: error.to_string(),
        success: success.to_string(),
    };
    match tpl.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to render change password page: {err}"),
        )
            .into_response(),
    }
}

async fn change_password_page(
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
) -> Response {
    render_change_password(StatusCode::OK, current_user, tr, "", "")
}

async fn change_password_submit(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Form(form): Form<ChangePasswordForm>,
) -> Response {
    if form.current_password.is_empty() {
        return render_change_password(
            StatusCode::BAD_REQUEST,
            current_user,
            tr,
            tr.t("pw_change.err_current_empty"),
            "",
        );
    }
    if form.new_password.len() < 8 {
        return render_change_password(
            StatusCode::BAD_REQUEST,
            current_user,
            tr,
            tr.t("pw_change.err_too_short"),
            "",
        );
    }
    if form.new_password != form.confirm_password {
        return render_change_password(
            StatusCode::BAD_REQUEST,
            current_user,
            tr,
            tr.t("pw_change.err_mismatch"),
            "",
        );
    }

    let stored_hash: Option<String> =
        match sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
            .bind(current_user.id)
            .fetch_optional(&state.pool)
            .await
        {
            Ok(h) => h,
            Err(err) => {
                tracing::error!("Change password query error: {}", err);
                return render_change_password(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    current_user,
                    tr,
                    tr.t("login.err_internal"),
                    "",
                );
            }
        };

    let Some(stored_hash) = stored_hash else {
        return render_change_password(
            StatusCode::UNAUTHORIZED,
            current_user,
            tr,
            tr.t("pw_change.err_current_wrong"),
            "",
        );
    };

    if !verify_password(&form.current_password, &stored_hash) {
        return render_change_password(
            StatusCode::BAD_REQUEST,
            current_user,
            tr,
            tr.t("pw_change.err_current_wrong"),
            "",
        );
    }

    let new_hash = match hash_password(&form.new_password) {
        Ok(h) => h,
        Err(err) => {
            tracing::error!("Password hashing error: {:?}", err);
            return render_change_password(
                StatusCode::INTERNAL_SERVER_ERROR,
                current_user,
                tr,
                tr.t("login.err_internal"),
                "",
            );
        }
    };

    if let Err(err) = sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(&new_hash)
        .bind(current_user.id)
        .execute(&state.pool)
        .await
    {
        tracing::error!("Password update error: {}", err);
        return render_change_password(
            StatusCode::INTERNAL_SERVER_ERROR,
            current_user,
            tr,
            tr.t("login.err_internal"),
            "",
        );
    }

    let _ = audit::log_event(
        &state.pool,
        Some(&current_user),
        "PASSWORD_CHANGE",
        "user",
        Some(&current_user.id.to_string()),
        &format!("User '{}' changed their own password", current_user.username),
        None,
        None,
        current_user.is_hidden,
    )
    .await;

    tracing::info!("User '{}' updated their own password", current_user.username);
    render_change_password(
        StatusCode::OK,
        current_user,
        tr,
        "",
        tr.t("pw_change.success"),
    )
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
        "SELECT id, username, full_name, email, phone, role, is_active, is_hidden, created_at
         FROM users
         WHERE ($1::BOOL OR is_hidden = FALSE)
         ORDER BY is_active DESC, role ASC, username ASC, id ASC",
    )
    .bind(current_user.is_hidden)
    .fetch_all(&state.pool)
    .await?;

    let users = rows
        .into_iter()
        .map(|u| UserViewRow {
            is_self: u.id == current_user.id,
            id: u.id,
            username: u.username,
            full_name: u.full_name.unwrap_or_default(),
            email: u.email.unwrap_or_default(),
            phone: u.phone.unwrap_or_default(),
            role: u.role,
            is_active: u.is_active,
            is_hidden: u.is_hidden,
            created_at_str: u.created_at.format("%d-%m-%Y %H:%M UTC").to_string(),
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
        "SELECT id, username, full_name, email, phone, role, is_active, is_hidden, created_at
         FROM users
         WHERE ($1::BOOL OR is_hidden = FALSE)
         ORDER BY is_active DESC, role ASC, username ASC, id ASC",
    )
    .bind(current_user.is_hidden)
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
    let email = sanitize_optional_email(req.email.as_deref())?;
    let phone = req
        .phone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let password_hash = hash_password(&req.password)?;

    let mut tx = state.pool.begin().await?;

    let user = sqlx::query_as::<_, UserRow>(
        "INSERT INTO users (username, password_hash, full_name, email, phone, role)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id, username, full_name, email, phone, role, is_active, is_hidden, created_at",
    )
    .bind(username)
    .bind(&password_hash)
    .bind(&full_name)
    .bind(&email)
    .bind(&phone)
    .bind(&role)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&current_user),
        "CREATE",
        "user",
        Some(&user.id.to_string()),
        &format!("Created user '{}' ({})", user.username, user.role),
        None,
        Some(json!({
            "id": user.id,
            "username": user.username,
            "full_name": user.full_name,
            "email": user.email,
            "phone": user.phone,
            "role": user.role,
            "is_active": user.is_active
        })),
        user.is_hidden,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(user)))
}

async fn edit_user(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(user_id): Path<i64>,
    Json(req): Json<UpdateUserRequest>,
) -> Result<Json<UserRow>, AppError> {
    ensure_admin(&current_user)?;

    let username = req.username.trim();
    if username.is_empty() || username.len() > 64 || username.chars().any(char::is_whitespace) {
        return Err(AppError::BadRequest(
            "Username must be 1–64 characters with no spaces.".to_string(),
        ));
    }

    let role = req.role.trim().to_uppercase();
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
    let email = sanitize_optional_email(req.email.as_deref())?;
    let phone = req
        .phone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let new_password_hash = match req.password.as_deref() {
        Some(pw) if !pw.is_empty() => {
            if pw.len() < 8 {
                return Err(AppError::BadRequest(
                    "New password must be at least 8 characters long.".to_string(),
                ));
            }
            Some(hash_password(pw)?)
        }
        _ => None,
    };

    let mut tx = state.pool.begin().await?;

    let old_user = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, full_name, email, phone, role, is_active, is_hidden, created_at
         FROM users
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User {user_id} not found.")))?;

    if old_user.is_hidden && old_user.id != current_user.id {
        return Err(AppError::Forbidden(tr.t("users.err_protected").to_string()));
    }

    if old_user.role.eq_ignore_ascii_case("ADMIN") && role != "ADMIN" {
        let active_admins: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM users WHERE role = 'ADMIN' AND is_active = TRUE",
        )
        .fetch_one(&mut *tx)
        .await?;
        if active_admins <= 1 {
            return Err(AppError::BadRequest(
                "Cannot demote the last remaining active ADMIN account.".to_string(),
            ));
        }
    }

    let updated = if let Some(ref pw_hash) = new_password_hash {
        sqlx::query_as::<_, UserRow>(
            "UPDATE users
             SET username = $1,
                 full_name = $2,
                 email = $3,
                 phone = $4,
                 role = $5,
                 password_hash = $6
             WHERE id = $7
             RETURNING id, username, full_name, email, phone, role, is_active, is_hidden, created_at",
        )
        .bind(username)
        .bind(&full_name)
        .bind(&email)
        .bind(&phone)
        .bind(&role)
        .bind(pw_hash)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, UserRow>(
            "UPDATE users
             SET username = $1,
                 full_name = $2,
                 email = $3,
                 phone = $4,
                 role = $5
             WHERE id = $6
             RETURNING id, username, full_name, email, phone, role, is_active, is_hidden, created_at",
        )
        .bind(username)
        .bind(&full_name)
        .bind(&email)
        .bind(&phone)
        .bind(&role)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?
    };

    if new_password_hash.is_some() && user_id != current_user.id {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
    }

    audit::log_event(
        &mut *tx,
        Some(&current_user),
        "UPDATE",
        "user",
        Some(&updated.id.to_string()),
        &format!(
            "Updated user '{}' ({}{})",
            updated.username,
            updated.role,
            if new_password_hash.is_some() {
                ", password updated"
            } else {
                ""
            }
        ),
        Some(json!({
            "username": old_user.username,
            "full_name": old_user.full_name,
            "email": old_user.email,
            "phone": old_user.phone,
            "role": old_user.role
        })),
        Some(json!({
            "username": updated.username,
            "full_name": updated.full_name,
            "email": updated.email,
            "phone": updated.phone,
            "role": updated.role,
            "password_changed": new_password_hash.is_some()
        })),
        old_user.is_hidden,
    )
    .await?;

    tx.commit().await?;
    Ok(Json(updated))
}

#[derive(Debug, FromRow)]
struct TargetUserMeta {
    id: i64,
    username: String,
    role: String,
    is_active: bool,
    is_hidden: bool,
}

async fn reset_user_password(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(user_id): Path<i64>,
    Json(req): Json<ResetPasswordRequest>,
) -> Result<StatusCode, AppError> {
    ensure_admin(&current_user)?;

    if req.password.len() < 8 {
        return Err(AppError::BadRequest(
            "New password must be at least 8 characters long.".to_string(),
        ));
    }

    let mut tx = state.pool.begin().await?;

    let target = sqlx::query_as::<_, TargetUserMeta>(
        "SELECT id, username, role, is_active, is_hidden FROM users WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User {user_id} not found.")))?;

    if target.is_hidden && target.id != current_user.id {
        return Err(AppError::Forbidden(tr.t("users.err_protected").to_string()));
    }

    let password_hash = hash_password(&req.password)?;

    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(&password_hash)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    if user_id != current_user.id {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
    }

    audit::log_event(
        &mut *tx,
        Some(&current_user),
        "PASSWORD_CHANGE",
        "user",
        Some(&target.id.to_string()),
        &format!("Reset password for user '{}'", target.username),
        None,
        None,
        target.is_hidden,
    )
    .await?;

    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_user_status(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(user_id): Path<i64>,
    Json(req): Json<SetUserStatusRequest>,
) -> Result<Json<UserRow>, AppError> {
    ensure_admin(&current_user)?;

    let mut tx = state.pool.begin().await?;

    let target = sqlx::query_as::<_, TargetUserMeta>(
        "SELECT id, username, role, is_active, is_hidden FROM users WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User {user_id} not found.")))?;

    if target.is_hidden {
        return Err(AppError::Forbidden(tr.t("users.err_protected").to_string()));
    }

    if target.id == current_user.id && !req.is_active {
        return Err(AppError::BadRequest(
            tr.t("users.err_self_disable").to_string(),
        ));
    }

    if !req.is_active && target.role.eq_ignore_ascii_case("ADMIN") {
        let active_admins: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM users WHERE role = 'ADMIN' AND is_active = TRUE",
        )
        .fetch_one(&mut *tx)
        .await?;
        if active_admins <= 1 {
            return Err(AppError::BadRequest(
                "Cannot disable the last remaining active ADMIN account.".to_string(),
            ));
        }
    }

    let updated = sqlx::query_as::<_, UserRow>(
        "UPDATE users
         SET is_active = $1
         WHERE id = $2
         RETURNING id, username, full_name, email, phone, role, is_active, is_hidden, created_at",
    )
    .bind(req.is_active)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;

    if !req.is_active {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
    }

    let action = if req.is_active {
        "USER_ENABLE"
    } else {
        "USER_DISABLE"
    };
    let summary = if req.is_active {
        format!("Enabled user '{}'", updated.username)
    } else {
        format!("Disabled user '{}'", updated.username)
    };
    audit::log_event(
        &mut *tx,
        Some(&current_user),
        action,
        "user",
        Some(&updated.id.to_string()),
        &summary,
        Some(json!({ "username": target.username, "is_active": target.is_active })),
        Some(json!({ "username": updated.username, "is_active": updated.is_active })),
        target.is_hidden,
    )
    .await?;

    tx.commit().await?;
    Ok(Json(updated))
}

async fn delete_user(
    State(state): State<AppState>,
    Extension(current_user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(user_id): Path<i64>,
) -> Result<StatusCode, AppError> {
    ensure_admin(&current_user)?;

    let mut tx = state.pool.begin().await?;

    let target = sqlx::query_as::<_, TargetUserMeta>(
        "SELECT id, username, role, is_active, is_hidden FROM users WHERE id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User {user_id} not found.")))?;

    if target.is_hidden {
        return Err(AppError::Forbidden(tr.t("users.err_protected").to_string()));
    }

    if user_id == current_user.id {
        return Err(AppError::BadRequest(
            "You cannot delete your own account while signed in.".to_string(),
        ));
    }

    if target.role.eq_ignore_ascii_case("ADMIN") {
        let admin_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM users WHERE role = 'ADMIN' AND is_active = TRUE",
        )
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

    audit::log_event(
        &mut *tx,
        Some(&current_user),
        "DELETE",
        "user",
        Some(&target.id.to_string()),
        &format!("Deleted user '{}' ({})", target.username, target.role),
        Some(json!({
            "id": target.id,
            "username": target.username,
            "role": target.role,
            "is_active": target.is_active
        })),
        None,
        target.is_hidden,
    )
    .await?;

    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn auth_and_users_templates_render_forgot_reset_and_edit_modal() {
        let login_html = LoginPageTemplate {
            tr: I18n::new(Lang::En),
            error: String::new(),
            success: "Password updated. You can now sign in.".to_string(),
            username: String::new(),
        }
        .render()
        .unwrap();
        assert!(login_html.contains("href=\"/forgot-password\""));
        assert!(login_html.contains("Forgot password?"));
        assert!(login_html.contains("Password updated. You can now sign in."));

        let forgot_html = ForgotPasswordTemplate {
            tr: I18n::new(Lang::It),
            identifier: String::new(),
            error: String::new(),
            success: "Se esiste un account".to_string(),
        }
        .render()
        .unwrap();
        assert!(forgot_html.contains("action=\"/forgot-password\""));
        assert!(forgot_html.contains("Se esiste un account"));

        let reset_invalid = ResetPasswordTemplate {
            tr: I18n::new(Lang::En),
            token: String::new(),
            token_valid: false,
            error: "Invalid link".to_string(),
        }
        .render()
        .unwrap();
        assert!(reset_invalid.contains("href=\"/forgot-password\""));
        assert!(!reset_invalid.contains("name=\"new_password\""));

        let users_html = UsersPageTemplate {
            active_nav: "users",
            current_user: AuthUser {
                id: 1,
                username: "admin".to_string(),
                full_name: Some("Admin".to_string()),
                role: "ADMIN".to_string(),
                is_active: true,
                is_hidden: false,
            },
            tr: I18n::new(Lang::En),
            users: vec![
                UserViewRow {
                    id: 1,
                    username: "admin".to_string(),
                    full_name: "Admin".to_string(),
                    email: "admin@example.it".to_string(),
                    phone: "+39 3331112222".to_string(),
                    role: "ADMIN".to_string(),
                    is_active: true,
                    is_hidden: false,
                    created_at_str: "24-12-2026 10:00 UTC".to_string(),
                    is_self: true,
                },
                UserViewRow {
                    id: 2,
                    username: "staff1".to_string(),
                    full_name: "Mario".to_string(),
                    email: String::new(),
                    phone: String::new(),
                    role: "STAFF".to_string(),
                    is_active: true,
                    is_hidden: false,
                    created_at_str: "24-12-2026 10:00 UTC".to_string(),
                    is_self: false,
                },
            ],
        }
        .render()
        .unwrap();
        assert!(users_html.contains("id=\"edit-user-dialog\""));
        assert!(users_html.contains("class=\"btn btn-secondary btn-sm edit-user-btn\""));
        assert!(users_html.contains("(no email)"));
        assert!(users_html.contains("admin@example.it"));
        assert!(users_html.contains("+39 3331112222"));
    }
}
