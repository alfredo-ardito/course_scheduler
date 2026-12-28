use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;

use crate::{
    audit,
    auth::AuthUser,
    email,
    errors::AppError,
    i18n::I18n,
    models::{
        CreateHostCompany, HostCompany, SchoolSettings, UpdateHostCompany, UpsertSchoolSettings,
    },
    routes::course_students,
    AppState,
};

pub async fn ensure_host_company_contact_columns(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("ALTER TABLE host_companies ADD COLUMN IF NOT EXISTS email TEXT NULL")
        .execute(pool)
        .await?;
    sqlx::query("ALTER TABLE host_companies ADD COLUMN IF NOT EXISTS phone TEXT NULL")
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn ensure_school_settings_columns(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "ALTER TABLE school_settings
         ADD COLUMN IF NOT EXISTS after_lesson_save TEXT NOT NULL DEFAULT 'close_modal'",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "ALTER TABLE school_settings
         DROP CONSTRAINT IF EXISTS school_settings_after_lesson_save_check",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "ALTER TABLE school_settings
         ADD CONSTRAINT school_settings_after_lesson_save_check
         CHECK (after_lesson_save IN ('close_modal', 'advance_time', 'keep_open'))",
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/school",
            get(get_school_settings)
                .post(create_school_settings)
                .put(update_default_school_settings)
                .patch(update_default_school_settings),
        )
        .route(
            "/api/school/{id}",
            get(get_school_settings_by_id)
                .put(update_school_settings_by_id)
                .patch(update_school_settings_by_id)
                .delete(delete_school_settings),
        )
        .route(
            "/api/host-companies",
            get(list_host_companies).post(create_host_company),
        )
        .route(
            "/api/host-companies/{id}",
            get(get_host_company)
                .put(update_host_company)
                .patch(update_host_company)
                .delete(delete_host_company),
        )
        .route("/api/host-companies/{id}/edit", post(update_host_company))
        .route("/api/host-companies/{id}/email", post(email_host_company))
}

fn trim_opt(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn normalize_default_language(opt: &Option<String>) -> Result<&'static str, AppError> {
    match opt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("it") => Ok("it"),
        Some("en") => Ok("en"),
        Some(_) => Err(AppError::BadRequest(
            "default_language must be 'it' or 'en'.".to_string(),
        )),
    }
}

fn normalize_after_lesson_save(opt: &Option<String>) -> Result<&'static str, AppError> {
    match opt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("close_modal") => Ok("close_modal"),
        Some("advance_time") => Ok("advance_time"),
        Some("keep_open") => Ok("keep_open"),
        Some(_) => Err(AppError::BadRequest(
            "after_lesson_save must be 'close_modal', 'advance_time', or 'keep_open'.".to_string(),
        )),
    }
}

async fn get_school_settings(
    State(state): State<AppState>,
) -> Result<Json<SchoolSettings>, AppError> {
    let settings = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language,
                after_lesson_save
         FROM school_settings
         ORDER BY id ASC
         LIMIT 1",
    )
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(settings))
}

async fn get_school_settings_by_id(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<SchoolSettings>, AppError> {
    let settings = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language,
                after_lesson_save
         FROM school_settings
         WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(settings))
}

async fn create_school_settings(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<UpsertSchoolSettings>,
) -> Result<(StatusCode, Json<SchoolSettings>), AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("School name is required.".to_string()));
    }
    let default_language = normalize_default_language(&payload.default_language)?;
    let after_lesson_save = normalize_after_lesson_save(&payload.after_lesson_save)?;

    let mut tx = state.pool.begin().await?;

    let settings = sqlx::query_as::<_, SchoolSettings>(
        "INSERT INTO school_settings (
             name, legal_representative, accreditation_code, accreditation_details,
             address, postal_code, city, province, phone, fax, email, default_language,
             after_lesson_save
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                   address, postal_code, city, province, phone, fax, email, default_language,
                   after_lesson_save",
    )
    .bind(name)
    .bind(trim_opt(&payload.legal_representative))
    .bind(trim_opt(&payload.accreditation_code))
    .bind(trim_opt(&payload.accreditation_details))
    .bind(trim_opt(&payload.address))
    .bind(trim_opt(&payload.postal_code))
    .bind(trim_opt(&payload.city))
    .bind(trim_opt(&payload.province))
    .bind(trim_opt(&payload.phone))
    .bind(trim_opt(&payload.fax))
    .bind(trim_opt(&payload.email))
    .bind(default_language)
    .bind(after_lesson_save)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "school_settings",
        Some(&settings.id.to_string()),
        &format!("Created school settings '{}'", settings.name),
        None,
        serde_json::to_value(&settings).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(settings)))
}

async fn update_default_school_settings(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<UpsertSchoolSettings>,
) -> Result<Json<SchoolSettings>, AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("School name is required.".to_string()));
    }
    let default_language = normalize_default_language(&payload.default_language)?;
    let after_lesson_save = normalize_after_lesson_save(&payload.after_lesson_save)?;

    let mut tx = state.pool.begin().await?;

    let existing = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language,
                after_lesson_save
         FROM school_settings
         ORDER BY id ASC
         LIMIT 1
         FOR UPDATE",
    )
    .fetch_optional(&mut *tx)
    .await?;

    let (action, old_snapshot, settings) = match existing {
        Some(old_s) => {
            let id = old_s.id;
            let updated = sqlx::query_as::<_, SchoolSettings>(
                "UPDATE school_settings
                 SET name                  = $1,
                     legal_representative  = $2,
                     accreditation_code    = $3,
                     accreditation_details = $4,
                     address               = $5,
                     postal_code           = $6,
                     city                  = $7,
                     province              = $8,
                     phone                 = $9,
                     fax                   = $10,
                     email                 = $11,
                     default_language      = COALESCE($12, default_language),
                     after_lesson_save     = COALESCE($13, after_lesson_save)
                 WHERE id = $14
                 RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                           address, postal_code, city, province, phone, fax, email, default_language,
                           after_lesson_save",
            )
            .bind(name)
            .bind(trim_opt(&payload.legal_representative))
            .bind(trim_opt(&payload.accreditation_code))
            .bind(trim_opt(&payload.accreditation_details))
            .bind(trim_opt(&payload.address))
            .bind(trim_opt(&payload.postal_code))
            .bind(trim_opt(&payload.city))
            .bind(trim_opt(&payload.province))
            .bind(trim_opt(&payload.phone))
            .bind(trim_opt(&payload.fax))
            .bind(trim_opt(&payload.email))
            .bind(payload.default_language.as_ref().map(|_| default_language))
            .bind(payload.after_lesson_save.as_ref().map(|_| after_lesson_save))
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            ("UPDATE", serde_json::to_value(&old_s).ok(), updated)
        }
        None => {
            let inserted = sqlx::query_as::<_, SchoolSettings>(
                "INSERT INTO school_settings (
                     name, legal_representative, accreditation_code, accreditation_details,
                     address, postal_code, city, province, phone, fax, email, default_language,
                     after_lesson_save
                 )
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                 RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                           address, postal_code, city, province, phone, fax, email, default_language,
                           after_lesson_save",
            )
            .bind(name)
            .bind(trim_opt(&payload.legal_representative))
            .bind(trim_opt(&payload.accreditation_code))
            .bind(trim_opt(&payload.accreditation_details))
            .bind(trim_opt(&payload.address))
            .bind(trim_opt(&payload.postal_code))
            .bind(trim_opt(&payload.city))
            .bind(trim_opt(&payload.province))
            .bind(trim_opt(&payload.phone))
            .bind(trim_opt(&payload.fax))
            .bind(trim_opt(&payload.email))
            .bind(default_language)
            .bind(after_lesson_save)
            .fetch_one(&mut *tx)
            .await?;
            ("CREATE", None, inserted)
        }
    };

    audit::log_event(
        &mut *tx,
        Some(&user),
        action,
        "school_settings",
        Some(&settings.id.to_string()),
        &format!("Updated school settings '{}'", settings.name),
        old_snapshot,
        serde_json::to_value(&settings).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(settings))
}

async fn update_school_settings_by_id(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(payload): Json<UpsertSchoolSettings>,
) -> Result<Json<SchoolSettings>, AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("School name is required.".to_string()));
    }
    let default_language = normalize_default_language(&payload.default_language)?;
    let after_lesson_save = normalize_after_lesson_save(&payload.after_lesson_save)?;

    let mut tx = state.pool.begin().await?;

    let old_s = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language,
                after_lesson_save
         FROM school_settings
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let settings = sqlx::query_as::<_, SchoolSettings>(
        "UPDATE school_settings
         SET name                  = $1,
             legal_representative  = $2,
             accreditation_code    = $3,
             accreditation_details = $4,
             address               = $5,
             postal_code           = $6,
             city                  = $7,
             province              = $8,
             phone                 = $9,
             fax                   = $10,
             email                 = $11,
             default_language      = COALESCE($12, default_language),
             after_lesson_save     = COALESCE($13, after_lesson_save)
         WHERE id = $14
         RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                   address, postal_code, city, province, phone, fax, email, default_language,
                   after_lesson_save",
    )
    .bind(name)
    .bind(trim_opt(&payload.legal_representative))
    .bind(trim_opt(&payload.accreditation_code))
    .bind(trim_opt(&payload.accreditation_details))
    .bind(trim_opt(&payload.address))
    .bind(trim_opt(&payload.postal_code))
    .bind(trim_opt(&payload.city))
    .bind(trim_opt(&payload.province))
    .bind(trim_opt(&payload.phone))
    .bind(trim_opt(&payload.fax))
    .bind(trim_opt(&payload.email))
    .bind(payload.default_language.as_ref().map(|_| default_language))
    .bind(payload.after_lesson_save.as_ref().map(|_| after_lesson_save))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "school_settings",
        Some(&settings.id.to_string()),
        &format!("Updated school settings '{}'", settings.name),
        serde_json::to_value(&old_s).ok(),
        serde_json::to_value(&settings).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(settings))
}

async fn delete_school_settings(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, SchoolSettings>(
        "DELETE FROM school_settings
         WHERE id = $1
         RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                   address, postal_code, city, province, phone, fax, email, default_language,
                   after_lesson_save",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("School settings {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "school_settings",
        Some(&deleted.id.to_string()),
        &format!("Deleted school settings '{}'", deleted.name),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

// --- Host Companies CRUD ---

fn sanitize_optional_email(opt: &Option<String>) -> Result<Option<String>, AppError> {
    let Some(cleaned) = trim_opt(opt) else {
        return Ok(None);
    };
    if !cleaned.contains('@') || cleaned.starts_with('@') || cleaned.ends_with('@') || cleaned.contains(char::is_whitespace) {
        return Err(AppError::BadRequest(
            "Please enter a valid email address.".to_string(),
        ));
    }
    Ok(Some(cleaned))
}

async fn list_host_companies(
    State(state): State<AppState>,
) -> Result<Json<Vec<HostCompany>>, AppError> {
    let companies = sqlx::query_as::<_, HostCompany>(
        "SELECT id, name, email, phone, description
         FROM host_companies
         ORDER BY name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(companies))
}

async fn get_host_company(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<HostCompany>, AppError> {
    let company = sqlx::query_as::<_, HostCompany>(
        "SELECT id, name, email, phone, description
         FROM host_companies
         WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(company))
}

async fn create_host_company(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Json(payload): Json<CreateHostCompany>,
) -> Result<(StatusCode, Json<HostCompany>), AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            "Host company name is required.".to_string(),
        ));
    }
    let email = sanitize_optional_email(&payload.email)?;
    let phone = trim_opt(&payload.phone);

    let mut tx = state.pool.begin().await?;

    let company = sqlx::query_as::<_, HostCompany>(
        "INSERT INTO host_companies (name, email, phone, description)
         VALUES ($1, $2, $3, $4)
         RETURNING id, name, email, phone, description",
    )
    .bind(name)
    .bind(&email)
    .bind(&phone)
    .bind(trim_opt(&payload.description))
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "CREATE",
        "host_company",
        Some(&company.id.to_string()),
        &format!("Created host company '{}'", company.name),
        None,
        serde_json::to_value(&company).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(company)))
}

async fn update_host_company(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateHostCompany>,
) -> Result<Json<HostCompany>, AppError> {
    let trimmed_name = match payload.name {
        Some(n) => {
            let t = n.trim().to_string();
            if t.is_empty() {
                return Err(AppError::BadRequest(
                    "Host company name is required.".to_string(),
                ));
            }
            Some(t)
        }
        None => None,
    };

    let (set_email, email_val) = match payload.email {
        Some(v) => (true, sanitize_optional_email(&v)?),
        None => (false, None),
    };

    let (set_phone, phone_val) = match payload.phone {
        Some(v) => (true, trim_opt(&v)),
        None => (false, None),
    };

    let (set_desc, desc_val) = match payload.description {
        Some(v) => (true, trim_opt(&v)),
        None => (false, None),
    };

    let mut tx = state.pool.begin().await?;

    let old_company = sqlx::query_as::<_, HostCompany>(
        "SELECT id, name, email, phone, description
         FROM host_companies
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let company = sqlx::query_as::<_, HostCompany>(
        "UPDATE host_companies
         SET name        = COALESCE($1, name),
             email       = CASE WHEN $2 THEN $3 ELSE email END,
             phone       = CASE WHEN $4 THEN $5 ELSE phone END,
             description = CASE WHEN $6 THEN $7 ELSE description END
         WHERE id = $8
         RETURNING id, name, email, phone, description",
    )
    .bind(&trimmed_name)
    .bind(set_email)
    .bind(&email_val)
    .bind(set_phone)
    .bind(&phone_val)
    .bind(set_desc)
    .bind(&desc_val)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "host_company",
        Some(&company.id.to_string()),
        &format!("Updated host company '{}'", company.name),
        serde_json::to_value(&old_company).ok(),
        serde_json::to_value(&company).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(company))
}

async fn delete_host_company(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let deleted = sqlx::query_as::<_, HostCompany>(
        "DELETE FROM host_companies
         WHERE id = $1
         RETURNING id, name, email, phone, description",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Host company {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "host_company",
        Some(&deleted.id.to_string()),
        &format!("Deleted host company '{}'", deleted.name),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct HostCompanyEmailRequest {
    subject: String,
    body: String,
}

async fn email_host_company(
    State(state): State<AppState>,
    Extension(tr): Extension<I18n>,
    Path(id): Path<i64>,
    Json(req): Json<HostCompanyEmailRequest>,
) -> Response {
    let Some(smtp_cfg) = &state.smtp else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": tr.t("print.email_smtp_not_configured")
            })),
        )
            .into_response();
    };

    let company = match sqlx::query_as::<_, HostCompany>(
        "SELECT id, name, email, phone, description
         FROM host_companies
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    {
        Ok(Some(c)) => c,
        Ok(None) => {
            return AppError::NotFound(format!("Host company {id} not found.")).into_response()
        }
        Err(err) => return AppError::from(err).into_response(),
    };

    let Some(to_email) = course_students::normalize_valid_email(&company.email) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": tr.t("print.email_invalid_recipient")
            })),
        )
            .into_response();
    };

    let subject = req.subject.trim();
    let body = req.body.trim();
    if subject.is_empty() || body.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": tr.t("hc.email_subject_body_required")
            })),
        )
            .into_response();
    }

    match email::send_plain_email(smtp_cfg, &to_email, subject, body).await {
        Ok(()) => {
            email::record_email_log(
                &state.pool,
                &to_email,
                "host_company",
                None,
                None,
                subject,
                "sent",
                None,
            )
            .await;
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "message": format!("{} ({} <{}>)", tr.t("hc.email_sent_ok"), company.name, to_email)
                })),
            )
                .into_response()
        }
        Err(err) => {
            email::record_email_log(
                &state.pool,
                &to_email,
                "host_company",
                None,
                None,
                subject,
                "failed",
                Some(&err),
            )
            .await;
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "ok": false,
                    "error": err
                })),
            )
                .into_response()
        }
    }
}
