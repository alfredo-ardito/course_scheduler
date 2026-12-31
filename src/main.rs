mod audit;
mod auth;
mod conflicts;
mod email;
mod errors;
mod history;
mod holiday_rules;
mod i18n;
mod ical;
mod models;
mod pdf;
mod routes;
mod totp;

use std::{
    env,
    net::SocketAddr,
    path::{Component, PathBuf},
    str::FromStr,
};

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    middleware,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde_json::json;
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool,
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub cookie_secure: bool,
    pub smtp: Option<email::SmtpConfig>,
    pub rate_limiter: auth::AuthRateLimiter,
}

fn parse_cookie_secure() -> bool {
    match env::var("COOKIE_SECURE") {
        Ok(val) => {
            let v = val.trim().to_ascii_lowercase();
            !(v == "false" || v == "0" || v == "no")
        }
        Err(_) => true,
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "course_scheduler=debug,tower_http=debug".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let database_url =
        env::var("DATABASE_URL").expect("DATABASE_URL must be set in .env or environment");

    let connect_options = PgConnectOptions::from_str(&database_url)?
        .statement_cache_capacity(0);

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .test_before_acquire(true)
        .connect_with(connect_options)
        .await?;

    let rate_limiter = auth::AuthRateLimiter::new();

    auth::bootstrap_admin_if_empty(&pool).await?;
    audit::ensure_schema(&pool).await?;
    conflicts::ensure_soft_conflict_schema(&pool).await?;
    routes::employees::ensure_contact_columns(&pool).await?;
    routes::school::ensure_host_company_contact_columns(&pool).await?;
    routes::school::ensure_school_settings_columns(&pool).await?;
    routes::holidays::ensure_rule_schema(&pool).await?;
    routes::courses::ensure_course_subjects_schema(&pool).await?;
    email::ensure_schema(&pool).await?;
    history::ensure_schema(&pool).await?;
    auth::spawn_expired_token_cleanup_task(pool.clone(), rate_limiter.clone());

    let cookie_secure = parse_cookie_secure();
    tracing::info!("Session cookie Secure flag: {}", cookie_secure);

    let smtp = email::SmtpConfig::from_env();
    match &smtp {
        Some(cfg) => tracing::info!(
            "SMTP configured (host={}, port={}, from={})",
            cfg.host,
            cfg.port,
            cfg.from
        ),
        None => tracing::info!(
            "SMTP not configured (set SMTP_HOST and SMTP_FROM in .env to enable email delivery)"
        ),
    }

    let state = AppState {
        pool,
        cookie_secure,
        smtp,
        rate_limiter,
    };

    let protected = Router::new()
        .merge(routes::pages::router())
        .merge(routes::course_students::router())
        .merge(routes::matrix::router())
        .merge(routes::reports::router())
        .merge(routes::backup::router())
        .merge(audit::router())
        .merge(email::router())
        .merge(history::router())
        .merge(ical::router())
        .merge(routes::api_router())
        .merge(auth::protected_router())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ));

    let app_routes = Router::new()
        .merge(i18n::router())
        .merge(auth::public_router())
        .merge(protected)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            i18n::resolve_lang,
        ));

    let app = Router::new()
        .route("/health", get(health_check))
        .route("/static/{*path}", get(serve_static_file))
        .merge(app_routes)
        .with_state(state);

    let addr = env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:3000".to_string());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("Server listening on http://{}", addr);

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    Ok(())
}

async fn health_check(State(state): State<AppState>) -> impl IntoResponse {
    match sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await
    {
        Ok(_) => (
            StatusCode::OK,
            Json(json!({ "status": "ok", "db": "connected", "version": APP_VERSION })),
        ),
        Err(err) => {
            tracing::debug!("Health check database probe failed: {}", err);
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "status": "error", "db": "unreachable", "version": APP_VERSION })),
            )
        }
    }
}

async fn serve_static_file(Path(rel_path): Path<String>) -> impl IntoResponse {
    let mut safe_path = PathBuf::from("static");
    for comp in std::path::Path::new(&rel_path).components() {
        match comp {
            Component::Normal(part) => safe_path.push(part),
            _ => return (StatusCode::BAD_REQUEST, "Invalid static asset path").into_response(),
        }
    }

    let Ok(bytes) = tokio::fs::read(&safe_path).await else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };

    let content_type = match safe_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "application/javascript; charset=utf-8",
        _ => "application/octet-stream",
    };

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        bytes,
    )
        .into_response()
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("Shutdown signal received, stopping server...");
}
