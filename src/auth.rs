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

use crate::{audit, errors::AppError, i18n::I18n, AppState};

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
    is_active: bool,
    is_hidden: bool,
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
        .route(
            "/account/password",
            get(change_password_page).post(change_password_submit),
        )
        .route("/users", get(users_page))
        .route("/api/users", get(list_users).post(create_user))
        .route("/api/users/{id}", delete(delete_user))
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
    // Ensure user status/protection columns exist on existing or restored databases
    sqlx::query("ALTER TABLE users ADD COLUMN IF NOT EXISTS is_active BOOLEAN NOT NULL DEFAULT TRUE")
        .execute(pool)
        .await?;
    sqlx::query("ALTER TABLE users ADD COLUMN IF NOT EXISTS is_hidden BOOLEAN NOT NULL DEFAULT FALSE")
        .execute(pool)
        .await?;
    sqlx::query("UPDATE users SET is_hidden = TRUE WHERE username = 'alfredo.ardito'")
        .execute(pool)
        .await?;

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
        "SELECT id, username, full_name, role, is_active, is_hidden, created_at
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
        "SELECT id, username, full_name, role, is_active, is_hidden, created_at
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

    let password_hash = hash_password(&req.password)?;

    let mut tx = state.pool.begin().await?;

    let user = sqlx::query_as::<_, UserRow>(
        "INSERT INTO users (username, password_hash, full_name, role)
         VALUES ($1, $2, $3, $4)
         RETURNING id, username, full_name, role, is_active, is_hidden, created_at",
    )
    .bind(username)
    .bind(&password_hash)
    .bind(&full_name)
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
            "role": user.role,
            "is_active": user.is_active
        })),
        user.is_hidden,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(user)))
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
         RETURNING id, username, full_name, role, is_active, is_hidden, created_at",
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
