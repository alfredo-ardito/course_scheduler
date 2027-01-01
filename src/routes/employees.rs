use std::collections::HashSet;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get, post},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    audit,
    auth::AuthUser,
    errors::AppError,
    i18n::I18n,
    models::{
        CreateEmployee, Employee, EmployeeSubject, LinkEmployeeSubjectRequest, Subject,
        UpdateEmployee,
    },
    AppState,
};

use sqlx::PgPool;

pub async fn ensure_contact_columns(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("ALTER TABLE employees ADD COLUMN IF NOT EXISTS email VARCHAR(255)")
        .execute(pool)
        .await?;
    sqlx::query("ALTER TABLE employees ADD COLUMN IF NOT EXISTS phone VARCHAR(50)")
        .execute(pool)
        .await?;
    Ok(())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/employees", get(list_employees).post(create_employee))
        .route("/api/employees/quick-create", post(quick_create_employee))
        .route("/api/teachers/quick-create", post(quick_create_employee))
        .route("/staff/import", post(import_staff_bulk))
        .route(
            "/api/employees/{id}",
            get(get_employee)
                .put(update_employee)
                .patch(update_employee)
                .delete(delete_employee),
        )
        .route(
            "/api/employees/{id}/subjects",
            get(list_employee_subjects).post(link_employee_subject),
        )
        .route(
            "/api/employees/{id}/subjects/{subject_id}",
            delete(unlink_employee_subject),
        )
}

fn validate_employment_type(value: &str) -> Result<String, AppError> {
    let upper = value.trim().to_uppercase();
    match upper.as_str() {
        "INTERNO" | "ESTERNO" => Ok(upper),
        _ => Err(AppError::BadRequest(
            "employment_type must be 'INTERNO' or 'ESTERNO'.".to_string(),
        )),
    }
}

fn trim_opt(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

#[derive(Debug, Serialize)]
struct QuickCreateEmployeeResponse {
    id: i32,
    first_name: String,
    last_name: String,
    display_name: String,
    email: Option<String>,
    phone: Option<String>,
    color_code: String,
    employment_type: String,
    role_function: String,
    qualified_subject_ids: Vec<i64>,
}

async fn insert_employee_with_subjects(
    pool: &PgPool,
    user: &AuthUser,
    tr: &I18n,
    payload: CreateEmployee,
    audit_prefix: &str,
) -> Result<(Employee, Vec<i64>), AppError> {
    let first_name = payload.first_name.trim();
    let last_name = payload.last_name.trim();
    if first_name.is_empty() || last_name.is_empty() {
        return Err(AppError::BadRequest(
            tr.t("qc.teacher_name_required").to_string(),
        ));
    }

    let email = trim_opt(&payload.email);
    let phone = trim_opt(&payload.phone);
    let color_code = payload
        .color_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("#3B82F6")
        .to_string();

    let employment_type = match payload
        .employment_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(et) => validate_employment_type(et)?,
        None => "ESTERNO".to_string(),
    };

    let role_function = payload
        .role_function
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Docente")
        .to_string();

    let mut tx = pool.begin().await?;

    if let Some(ref em) = email {
        let email_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM employees WHERE email IS NOT NULL AND LOWER(BTRIM(email)) = LOWER($1))",
        )
        .bind(em)
        .fetch_one(&mut *tx)
        .await?;
        if email_exists {
            return Err(AppError::Conflict(
                tr.t("qc.teacher_email_duplicate").replace("{email}", em),
            ));
        }
    }

    let name_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM employees
             WHERE LOWER(BTRIM(first_name)) = LOWER($1)
               AND LOWER(BTRIM(last_name)) = LOWER($2)
         )",
    )
    .bind(first_name)
    .bind(last_name)
    .fetch_one(&mut *tx)
    .await?;

    if name_exists {
        let full_name = format!("{first_name} {last_name}");
        return Err(AppError::Conflict(
            tr.t("qc.teacher_duplicate").replace("{name}", &full_name),
        ));
    }

    let employee = sqlx::query_as::<_, Employee>(
        "INSERT INTO employees (
             first_name, last_name, email, phone, color_code,
             employment_type, role_function, contract_role,
             holds_corporate_office, profile_description, assigned_units
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         RETURNING id, first_name, last_name, email, phone, color_code,
                   employment_type, role_function, contract_role,
                   holds_corporate_office, profile_description, assigned_units",
    )
    .bind(first_name)
    .bind(last_name)
    .bind(&email)
    .bind(&phone)
    .bind(&color_code)
    .bind(&employment_type)
    .bind(&role_function)
    .bind(trim_opt(&payload.contract_role))
    .bind(payload.holds_corporate_office)
    .bind(trim_opt(&payload.profile_description))
    .bind(trim_opt(&payload.assigned_units))
    .fetch_one(&mut *tx)
    .await?;

    let mut linked_subject_ids: Vec<i64> = Vec::new();
    let mut seen_subject_ids: HashSet<i64> = HashSet::new();
    for sid in payload.subject_ids {
        if sid > 0 && seen_subject_ids.insert(sid) {
            sqlx::query(
                "INSERT INTO employee_subjects (employee_id, subject_id)
                 VALUES ($1, $2)
                 ON CONFLICT DO NOTHING",
            )
            .bind(i64::from(employee.id))
            .bind(sid)
            .execute(&mut *tx)
            .await?;
            linked_subject_ids.push(sid);
        }
    }

    let mut audit_after = serde_json::to_value(&employee).ok();
    if !linked_subject_ids.is_empty() {
        if let Some(serde_json::Value::Object(ref mut map)) = audit_after {
            map.insert("subject_ids".to_string(), json!(linked_subject_ids));
        }
    }

    audit::log_event(
        &mut *tx,
        Some(user),
        "CREATE",
        "employee",
        Some(&employee.id.to_string()),
        &format!(
            "{} '{} {}' ({})",
            audit_prefix, employee.first_name, employee.last_name, employee.role_function
        ),
        None,
        audit_after,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((employee, linked_subject_ids))
}

async fn quick_create_employee(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<CreateEmployee>,
) -> Result<(StatusCode, Json<QuickCreateEmployeeResponse>), AppError> {
    let (employee, qualified_subject_ids) = insert_employee_with_subjects(
        &state.pool,
        &user,
        &tr,
        payload,
        "Quick-created employee",
    )
    .await?;

    let display_name = format!("{} {}", employee.first_name, employee.last_name);

    Ok((
        StatusCode::CREATED,
        Json(QuickCreateEmployeeResponse {
            id: employee.id,
            first_name: employee.first_name,
            last_name: employee.last_name,
            display_name,
            email: employee.email,
            phone: employee.phone,
            color_code: employee.color_code,
            employment_type: employee.employment_type,
            role_function: employee.role_function,
            qualified_subject_ids,
        }),
    ))
}

async fn list_employees(State(state): State<AppState>) -> Result<Json<Vec<Employee>>, AppError> {
    let employees = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         ORDER BY employment_type ASC, last_name ASC, first_name ASC, id ASC",
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(employees))
}

async fn get_employee(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Employee>, AppError> {
    let employee = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(employee))
}

async fn create_employee(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<CreateEmployee>,
) -> Result<(StatusCode, Json<Employee>), AppError> {
    let (employee, _) =
        insert_employee_with_subjects(&state.pool, &user, &tr, payload, "Created employee").await?;
    Ok((StatusCode::CREATED, Json(employee)))
}

async fn update_employee(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateEmployee>,
) -> Result<Json<Employee>, AppError> {
    let first_name = match payload.first_name {
        Some(ref s) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(AppError::BadRequest("First name is required.".to_string()));
            }
            Some(t.to_string())
        }
        None => None,
    };
    let last_name = match payload.last_name {
        Some(ref s) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(AppError::BadRequest("Last name is required.".to_string()));
            }
            Some(t.to_string())
        }
        None => None,
    };
    let employment_type = match payload.employment_type {
        Some(ref et) => Some(validate_employment_type(et)?),
        None => None,
    };
    let role_function = payload
        .role_function
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let (set_email, email_val) = match payload.email {
        Some(v) => (true, trim_opt(&v)),
        None => (false, None),
    };
    let (set_phone, phone_val) = match payload.phone {
        Some(v) => (true, trim_opt(&v)),
        None => (false, None),
    };
    let (set_contract, contract_val) = match payload.contract_role {
        Some(v) => (true, trim_opt(&v)),
        None => (false, None),
    };
    let (set_profile, profile_val) = match payload.profile_description {
        Some(v) => (true, trim_opt(&v)),
        None => (false, None),
    };
    let (set_units, units_val) = match payload.assigned_units {
        Some(v) => (true, trim_opt(&v)),
        None => (false, None),
    };

    let mut tx = state.pool.begin().await?;

    let old_employee = sqlx::query_as::<_, Employee>(
        "SELECT id, first_name, last_name, email, phone, color_code,
                employment_type, role_function, contract_role,
                holds_corporate_office, profile_description, assigned_units
         FROM employees
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    let employee = sqlx::query_as::<_, Employee>(
        "UPDATE employees
         SET first_name             = COALESCE($1, first_name),
             last_name              = COALESCE($2, last_name),
             email                  = CASE WHEN $3 THEN $4 ELSE email END,
             phone                  = CASE WHEN $5 THEN $6 ELSE phone END,
             color_code             = COALESCE($7, color_code),
             employment_type        = COALESCE($8, employment_type),
             role_function          = COALESCE($9, role_function),
             contract_role          = CASE WHEN $10 THEN $11 ELSE contract_role END,
             holds_corporate_office = COALESCE($12, holds_corporate_office),
             profile_description    = CASE WHEN $13 THEN $14 ELSE profile_description END,
             assigned_units         = CASE WHEN $15 THEN $16 ELSE assigned_units END
         WHERE id = $17
         RETURNING id, first_name, last_name, email, phone, color_code,
                   employment_type, role_function, contract_role,
                   holds_corporate_office, profile_description, assigned_units",
    )
    .bind(&first_name)
    .bind(&last_name)
    .bind(set_email)
    .bind(&email_val)
    .bind(set_phone)
    .bind(&phone_val)
    .bind(&payload.color_code)
    .bind(&employment_type)
    .bind(&role_function)
    .bind(set_contract)
    .bind(&contract_val)
    .bind(payload.holds_corporate_office)
    .bind(set_profile)
    .bind(&profile_val)
    .bind(set_units)
    .bind(&units_val)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "employee",
        Some(&employee.id.to_string()),
        &format!("Updated employee '{} {}'", employee.first_name, employee.last_name),
        serde_json::to_value(&old_employee).ok(),
        serde_json::to_value(&employee).ok(),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(Json(employee))
}

async fn delete_employee(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Path(id): Path<i32>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM employees WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Employee {id} not found.")));
    }

    let lessons_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM schedule_entries WHERE employee_id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;

    if lessons_count > 0 {
        let msg = tr
            .t("emp.cannot_delete_tpl")
            .replace("{n}", &lessons_count.to_string());
        return Err(AppError::Conflict(msg));
    }

    let deleted = sqlx::query_as::<_, Employee>(
        "DELETE FROM employees
         WHERE id = $1
         RETURNING id, first_name, last_name, email, phone, color_code,
                   employment_type, role_function, contract_role,
                   holds_corporate_office, profile_description, assigned_units",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Employee {id} not found.")))?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "DELETE",
        "employee",
        Some(&deleted.id.to_string()),
        &format!("Deleted employee '{} {}'", deleted.first_name, deleted.last_name),
        serde_json::to_value(&deleted).ok(),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

async fn list_employee_subjects(
    State(state): State<AppState>,
    Path(employee_id): Path<i32>,
) -> Result<Json<Vec<Subject>>, AppError> {
    let exists: Option<i32> = sqlx::query_scalar("SELECT id FROM employees WHERE id = $1")
        .bind(employee_id)
        .fetch_optional(&state.pool)
        .await?;

    if exists.is_none() {
        return Err(AppError::NotFound(format!(
            "Employee {employee_id} not found."
        )));
    }

    let subjects = sqlx::query_as::<_, Subject>(
        "SELECT s.id, s.name, s.description, s.default_hours, s.category
         FROM employee_subjects es
         JOIN subjects s ON s.id = es.subject_id
         WHERE es.employee_id = $1
         ORDER BY s.name ASC, s.id ASC",
    )
    .bind(i64::from(employee_id))
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(subjects))
}

async fn link_employee_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path(employee_id): Path<i32>,
    Json(payload): Json<LinkEmployeeSubjectRequest>,
) -> Result<(StatusCode, Json<EmployeeSubject>), AppError> {
    let mut tx = state.pool.begin().await?;

    let link = sqlx::query_as::<_, EmployeeSubject>(
        "INSERT INTO employee_subjects (employee_id, subject_id)
         VALUES ($1, $2)
         RETURNING employee_id, subject_id",
    )
    .bind(i64::from(employee_id))
    .bind(payload.subject_id)
    .fetch_one(&mut *tx)
    .await?;

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "employee",
        Some(&employee_id.to_string()),
        &format!("Linked subject #{} to employee #{}", payload.subject_id, employee_id),
        None,
        Some(json!({ "employee_id": employee_id, "subject_id": payload.subject_id })),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(link)))
}

async fn unlink_employee_subject(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Path((employee_id, subject_id)): Path<(i32, i64)>,
) -> Result<StatusCode, AppError> {
    let mut tx = state.pool.begin().await?;

    let result = sqlx::query(
        "DELETE FROM employee_subjects WHERE employee_id = $1 AND subject_id = $2",
    )
    .bind(i64::from(employee_id))
    .bind(subject_id)
    .execute(&mut *tx)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Subject {subject_id} is not linked to employee {employee_id}."
        )));
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "UPDATE",
        "employee",
        Some(&employee_id.to_string()),
        &format!("Unlinked subject #{} from employee #{}", subject_id, employee_id),
        Some(json!({ "employee_id": employee_id, "subject_id": subject_id })),
        None,
        false,
    )
    .await?;

    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct BulkImportStaffRow {
    first_name: Option<String>,
    last_name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    employment_type: Option<String>,
    role_function: Option<String>,
    contract_role: Option<String>,
    notes: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BulkImportStaffRequest {
    rows: Vec<BulkImportStaffRow>,
}

#[derive(Debug, Serialize)]
struct BulkImportStaffSummary {
    imported: usize,
    skipped_duplicates: usize,
    skipped_invalid: usize,
}

async fn import_staff_bulk(
    State(state): State<AppState>,
    Extension(user): Extension<AuthUser>,
    Extension(tr): Extension<I18n>,
    Json(payload): Json<BulkImportStaffRequest>,
) -> Result<(StatusCode, Json<BulkImportStaffSummary>), AppError> {
    if !user.is_admin() {
        return Err(AppError::Forbidden(tr.t("import.forbidden").to_string()));
    }

    let mut tx = state.pool.begin().await?;

    let existing_emails: Vec<String> = sqlx::query_scalar(
        "SELECT LOWER(BTRIM(email))
         FROM employees
         WHERE email IS NOT NULL AND BTRIM(email) <> ''",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut seen_emails: HashSet<String> = existing_emails.into_iter().collect();
    let mut imported: usize = 0;
    let mut skipped_duplicates: usize = 0;
    let mut skipped_invalid: usize = 0;

    for row in payload.rows {
        let first_name = row.first_name.as_deref().map(str::trim).unwrap_or("");
        let last_name = row.last_name.as_deref().map(str::trim).unwrap_or("");
        if first_name.is_empty() || last_name.is_empty() {
            skipped_invalid += 1;
            continue;
        }

        let email = trim_opt(&row.email);
        let phone = trim_opt(&row.phone);

        if let Some(ref em) = email {
            let norm = em.to_ascii_lowercase();
            if !seen_emails.insert(norm) {
                skipped_duplicates += 1;
                continue;
            }
        }

        let employment_type = match row
            .employment_type
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_uppercase)
            .as_deref()
        {
            Some("INTERNO") | Some("INTERNAL") => "INTERNO",
            _ => "ESTERNO",
        };

        let role_function = trim_opt(&row.role_function).unwrap_or_else(|| "Docente".to_string());
        let contract_role = trim_opt(&row.contract_role);
        let profile_description = trim_opt(&row.notes);

        sqlx::query(
            "INSERT INTO employees (
                 first_name, last_name, email, phone, color_code,
                 employment_type, role_function, contract_role,
                 holds_corporate_office, profile_description, assigned_units
             )
             VALUES ($1, $2, $3, $4, '#3B82F6', $5, $6, $7, FALSE, $8, NULL)",
        )
        .bind(first_name)
        .bind(last_name)
        .bind(&email)
        .bind(&phone)
        .bind(employment_type)
        .bind(&role_function)
        .bind(&contract_role)
        .bind(&profile_description)
        .execute(&mut *tx)
        .await?;

        imported += 1;
    }

    audit::log_event(
        &mut *tx,
        Some(&user),
        "IMPORT",
        "employee",
        None,
        &format!(
            "Bulk CSV import: {} staff member(s) imported, {} duplicate(s) skipped, {} invalid skipped",
            imported, skipped_duplicates, skipped_invalid
        ),
        None,
        Some(json!({
            "imported": imported,
            "skipped_duplicates": skipped_duplicates,
            "skipped_invalid": skipped_invalid
        })),
        false,
    )
    .await?;

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(BulkImportStaffSummary {
            imported,
            skipped_duplicates,
            skipped_invalid,
        }),
    ))
}
