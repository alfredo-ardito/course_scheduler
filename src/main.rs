mod auth;
mod errors;
mod i18n;
mod models;
mod routes;

use std::env;

use axum::{extract::State, http::StatusCode, middleware, routing::get, Router};
use sqlx::{postgres::PgPoolOptions, PgPool};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use crate::errors::AppError;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub cookie_secure: bool,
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

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&database_url)
        .await?;

    auth::bootstrap_admin_if_empty(&pool).await?;

    let cookie_secure = parse_cookie_secure();
    tracing::info!("Session cookie Secure flag: {}", cookie_secure);

    let state = AppState {
        pool,
        cookie_secure,
    };

    let protected = Router::new()
        .merge(routes::pages::router())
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
        .merge(app_routes)
        .with_state(state);

    let addr = env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:3000".to_string());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("Server listening on http://{}", addr);

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn health_check(State(state): State<AppState>) -> Result<(StatusCode, &'static str), AppError> {
    sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await?;
    Ok((StatusCode::OK, "OK"))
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
