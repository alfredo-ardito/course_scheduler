use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};

use crate::{
    errors::AppError,
    models::{
        CreateHostCompany, HostCompany, SchoolSettings, UpdateHostCompany, UpsertSchoolSettings,
    },
    AppState,
};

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

async fn get_school_settings(
    State(state): State<AppState>,
) -> Result<Json<SchoolSettings>, AppError> {
    let settings = sqlx::query_as::<_, SchoolSettings>(
        "SELECT id, name, legal_representative, accreditation_code, accreditation_details,
                address, postal_code, city, province, phone, fax, email, default_language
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
                address, postal_code, city, province, phone, fax, email, default_language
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
    Json(payload): Json<UpsertSchoolSettings>,
) -> Result<(StatusCode, Json<SchoolSettings>), AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("School name is required.".to_string()));
    }
    let default_language = normalize_default_language(&payload.default_language)?;

    let settings = sqlx::query_as::<_, SchoolSettings>(
        "INSERT INTO school_settings (
             name, legal_representative, accreditation_code, accreditation_details,
             address, postal_code, city, province, phone, fax, email, default_language
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
         RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                   address, postal_code, city, province, phone, fax, email, default_language",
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
    .fetch_one(&state.pool)
    .await?;

    Ok((StatusCode::CREATED, Json(settings)))
}

async fn update_default_school_settings(
    State(state): State<AppState>,
    Json(payload): Json<UpsertSchoolSettings>,
) -> Result<Json<SchoolSettings>, AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("School name is required.".to_string()));
    }
    let default_language = normalize_default_language(&payload.default_language)?;

    let existing_id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM school_settings ORDER BY id ASC LIMIT 1")
            .fetch_optional(&state.pool)
            .await?;

    let settings = match existing_id {
        Some(id) => {
            sqlx::query_as::<_, SchoolSettings>(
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
                     default_language      = COALESCE($12, default_language)
                 WHERE id = $13
                 RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                           address, postal_code, city, province, phone, fax, email, default_language",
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
            .bind(id)
            .fetch_one(&state.pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, SchoolSettings>(
                "INSERT INTO school_settings (
                     name, legal_representative, accreditation_code, accreditation_details,
                     address, postal_code, city, province, phone, fax, email, default_language
                 )
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                 RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                           address, postal_code, city, province, phone, fax, email, default_language",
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
            .fetch_one(&state.pool)
            .await?
        }
    };

    Ok(Json(settings))
}

async fn update_school_settings_by_id(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(payload): Json<UpsertSchoolSettings>,
) -> Result<Json<SchoolSettings>, AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("School name is required.".to_string()));
    }
    let default_language = normalize_default_language(&payload.default_language)?;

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
             default_language      = COALESCE($12, default_language)
         WHERE id = $13
         RETURNING id, name, legal_representative, accreditation_code, accreditation_details,
                   address, postal_code, city, province, phone, fax, email, default_language",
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
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(settings))
}

async fn delete_school_settings(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let result = sqlx::query("DELETE FROM school_settings WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("School settings {id} not found.")));
    }

    Ok(StatusCode::NO_CONTENT)
}

// --- Host Companies CRUD ---

async fn list_host_companies(
    State(state): State<AppState>,
) -> Result<Json<Vec<HostCompany>>, AppError> {
    let companies = sqlx::query_as::<_, HostCompany>(
        "SELECT id, name, description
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
        "SELECT id, name, description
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
    Json(payload): Json<CreateHostCompany>,
) -> Result<(StatusCode, Json<HostCompany>), AppError> {
    let name = payload.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            "Host company name is required.".to_string(),
        ));
    }

    let company = sqlx::query_as::<_, HostCompany>(
        "INSERT INTO host_companies (name, description)
         VALUES ($1, $2)
         RETURNING id, name, description",
    )
    .bind(name)
    .bind(trim_opt(&payload.description))
    .fetch_one(&state.pool)
    .await?;

    Ok((StatusCode::CREATED, Json(company)))
}

async fn update_host_company(
    State(state): State<AppState>,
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

    let (set_desc, desc_val) = match payload.description {
        Some(v) => (true, trim_opt(&v)),
        None => (false, None),
    };

    let company = sqlx::query_as::<_, HostCompany>(
        "UPDATE host_companies
         SET name        = COALESCE($1, name),
             description = CASE WHEN $2 THEN $3 ELSE description END
         WHERE id = $4
         RETURNING id, name, description",
    )
    .bind(&trimmed_name)
    .bind(set_desc)
    .bind(&desc_val)
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(company))
}

async fn delete_host_company(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let result = sqlx::query("DELETE FROM host_companies WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Host company {id} not found.")));
    }

    Ok(StatusCode::NO_CONTENT)
}
