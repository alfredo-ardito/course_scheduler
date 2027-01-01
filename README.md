# Course & Timetable Scheduler (`course-scheduler` v1.5.0)

A fast, self-hosted **Course & Timetable Scheduler** built with **Rust** (**Axum 0.8**, **SQLx 0.8**, **Askama 0.12**, **HTMX**, and **PostgreSQL 16**). Designed for training institutes and vocational academies managing courses, classroom & stage/internship hours, instructors, classrooms, students, and host companies.

---

## Key Features

- **Unified Course Calendar & Monthly Matrix Views:** Full monthly calendar and inline-editable monthly grid (`Group by: Teacher` / `Group by: Subject`) sharing the same course header, KPIs, toolbar, lesson modal, right-click context menu, and bottom accordions.
- **Bilingual Interface (`IT` / `EN`):** Instant language switcher with per-user saved language preference (`users.preferred_language`) and Italian `dd-mm-yyyy` user-facing date formatting.
- **Smart Scheduling & Conflict Detection:**
  - Real-time **Instructor**, **Classroom**, **Course/Group**, and **Holiday** conflict warnings plus hour-cap indicators (`Near Cap` / `Overload`) and exact-duplicate lesson prevention.
  - Course-scoped **Auto-Distribute** based on per-course assigned subject hours (`course_subjects.required_hours`), **Fill Date Range**, **Shift Course Start**, **Shift Block**, **Bulk Update Times**, **Replace Teacher / Tutor** (with subject qualification filter & soft warning), **Swap / Move Classroom** (free rooms or same-day swaps via responsive radio-card picker), **Swap Date** (with instant search filter), **Multi-Level Undo / Redo & History** (`course_history` snapshot stack with `Ctrl+Z` / `Ctrl+Y`), and **Course Cloning**.
  - Configurable **Movable Holiday Rules** (fixed annual, one-off/range, Easter/Easter offset, and local feast weekday/offset rules).
- **Exports, Printing & Email:**
  - One-click **iCal (`.ics`)** download or direct email attachment for courses, staff, and students.
  - **Print / PDF** views for Calendar, Matrix, Master Calendar, Directory tables (with active search & column selection), Holidays, and Reports (with selectable sections).
  - **CSV Export** and **CSV Import** (Students & Staff), plus **SMTP Email Delivery** (`lettre`) with PDF + `.ics` attachments and an admin **Email Delivery Log**.
- **Security, Auditing & Data Safeguards:**
  - Argon2 password hashing, optional **TOTP 2FA** with one-time recovery codes, self-service password recovery, and in-memory auth rate limiting.
  - Pre-delete usage checks (`409 Conflict`) preventing accidental deletion of in-use Subjects or Employees, plus styled confirmation modals across destructive actions.
  - Read-only **Audit Log** viewer and built-in **PostgreSQL Backup & Restore** (`pg_dump` / `psql` with automatic pre-restore safety snapshots).

---

## Prerequisites

### Option A — Docker & Docker Compose (Recommended)
- **Docker Engine** 24+ and **Docker Compose** v2 (`docker compose`)
- *(Production)* Reverse proxy for TLS termination (e.g., Nginx Proxy Manager or Nginx — see [docs/DEPLOY.md](docs/DEPLOY.md))

### Option B — Local Development
- **Rust toolchain** (`rustup`, `cargo`, `rustc` supporting `edition = "2021"`)
- **PostgreSQL 16** (either installed locally or started via `docker-compose.dev.yml`)
- *(Optional, for in-app DB backup/restore UI)* `pg_dump` and `psql` from `postgresql-client-16`

---

## Environment Configuration (`.env`)

Copy `.env.example` to `.env` and customize the values before starting the application:

```bash
cp .env.example .env
chmod 600 .env
```

> **Never commit `.env` or anything inside `./persist/`.** Both are listed in `.gitignore`.

### Required Variables

| Variable | Description | Example |
|---|---|---|
| `POSTGRES_USER` | PostgreSQL role used by Docker Compose | `scheduler_user` |
| `POSTGRES_PASSWORD` | Strong PostgreSQL password (Compose fails fast if unset) | `<change_me_strong_db_password>` |
| `POSTGRES_DB` | PostgreSQL database name | `course_scheduler` |
| `DATABASE_URL` | PostgreSQL connection URI read by the Rust binary | `postgres://scheduler_user:<password>@localhost:5432/course_scheduler` |

### Optional Variables

| Variable | Default | Description |
|---|---|---|
| `COMPOSE_FILE` | *(unset)* | Compose file selector (`docker-compose.dev.yml` or `docker-compose.prod.yml`) |
| `BIND_ADDR` | `0.0.0.0:3000` | HTTP listener bind address (`127.0.0.1:3000` for local dev, `0.0.0.0:3000` inside Docker) |
| `COOKIE_SECURE` | `true` | Sets the `Secure` flag on session cookies (`true` behind HTTPS; `false` only for local HTTP dev) |
| `ADMIN_USERNAME` | `admin` | Initial `ADMIN` username bootstrapped when the `users` table is empty |
| `ADMIN_PASSWORD` | *(auto-generated)* | Initial `ADMIN` password. If blank on first boot, a 20-char random password is generated and logged once |
| `SMTP_HOST` | *(unset)* | SMTP server hostname (app starts normally without email if unset) |
| `SMTP_PORT` | `587` | SMTP port (`lettre` STARTTLS) |
| `SMTP_USER` | *(unset)* | SMTP username |
| `SMTP_PASS` | *(unset)* | SMTP password |
| `SMTP_FROM` | *(unset)* | Sender address (e.g., `noreply@example.com`). Both `SMTP_HOST` and `SMTP_FROM` are required to enable email |
| `APP_BASE_URL` | *(derived from request)* | Public URL (e.g., `https://scheduler.example.com`) used in password-reset emails and iCal event UIDs |
| `RUST_LOG` | `course_scheduler=info` (Docker) / `debug` (local) | Tracing log filter |
| `RATE_LIMIT_LOGIN_MAX` | `10` | Max login / 2FA attempts per client IP per window |
| `RATE_LIMIT_LOGIN_WINDOW_SECS` | `300` | Sliding window duration in seconds for login / 2FA rate limiting |
| `RATE_LIMIT_FORGOT_MAX` | `5` | Max forgot-password requests per client IP / identifier per window |
| `RATE_LIMIT_FORGOT_WINDOW_SECS` | `900` | Sliding window duration in seconds for forgot-password rate limiting |
| `PRE_RESTORE_BACKUP_DIR` | `./persist/backups` | Directory for automatic pre-restore safety snapshots (falls back to OS temp dir) |

---

## Installation — Docker Compose (Production / Quickest)

1. **Clone the repository:**
   ```bash
   git clone git@github.com:alfredo-ardito/course_scheduler.git
   cd course_scheduler
   ```

2. **Create and configure `.env`:**
   ```bash
   cp .env.example .env
   chmod 600 .env
   ```
   Edit `.env` and set strong values for `POSTGRES_PASSWORD`, `DATABASE_URL` (pointing to `@scheduler_db:5432`), `COOKIE_SECURE=true`, and optionally `ADMIN_USERNAME`, `ADMIN_PASSWORD`, and SMTP settings.

3. **Create persistent data directories and start the stack:**
   ```bash
   mkdir -p ./persist/pgdata ./persist/backups
   docker compose -f docker-compose.prod.yml up -d --build
   ```
   *(If you set `COMPOSE_FILE=docker-compose.prod.yml` in `.env`, you can run `docker compose up -d --build` directly.)*

4. **Verify health:**
   ```bash
   docker compose -f docker-compose.prod.yml ps
   docker exec scheduler_app curl -fsS http://127.0.0.1:3000/health
   ```
   Expected response:
   ```json
   {"db":"connected","status":"ok","version":"1.5.0"}
   ```

> **Schema Initialization & Migrations:** On first PostgreSQL initialization, `db/init.sql` is automatically executed by the `postgres:16-alpine` container (`/docker-entrypoint-initdb.d/init.sql`). On every application startup, `src/main.rs` also runs idempotent Rust schema-migration helpers (`ensure_schema` / `ensure_*_columns`), automatically adding any newly introduced tables or columns to existing databases.

> **Networking Note:** `docker-compose.prod.yml` binds `scheduler_app` to `172.55.0.1:3000:3000` on the `course_scheduler_network` bridge (with a commented `127.0.0.1:3000:3000` option) and keeps `scheduler_db` internal-only. For HTTPS reverse-proxy setup and automated cron backups, see [docs/DEPLOY.md](docs/DEPLOY.md).

---

## Installation — Local Development (Cargo)

1. **Clone the repository and prepare `.env`:**
   ```bash
   git clone git@github.com:alfredo-ardito/course_scheduler.git
   cd course_scheduler
   cp .env.example .env
   ```
   Update `.env` for local HTTP development:
   ```dotenv
   COMPOSE_FILE=docker-compose.dev.yml
   POSTGRES_USER=scheduler_user
   POSTGRES_PASSWORD=<local_dev_password>
   POSTGRES_DB=course_scheduler
   DATABASE_URL=postgres://scheduler_user:<local_dev_password>@localhost:5432/course_scheduler
   BIND_ADDR=127.0.0.1:3000
   COOKIE_SECURE=false
   ADMIN_USERNAME=admin
   ADMIN_PASSWORD=<local_admin_password>
   ```

2. **Start PostgreSQL 16:**
   - **With Docker (recommended):**
     ```bash
     mkdir -p ./persist/pgdata ./persist/backups
     docker compose -f docker-compose.dev.yml up -d
     ```
     This starts `scheduler_db` on `127.0.0.1:5432` and initializes the base schema from `db/init.sql`.
   - **With a native local PostgreSQL 16 instance:**
     Create the role and database matching `DATABASE_URL`, then apply the base schema once:
     ```bash
     psql "$DATABASE_URL" -f db/init.sql
     ```

3. **Build and run the server:**
   ```bash
   cargo run
   ```
   Or build an optimized release binary:
   ```bash
   cargo build --release
   ./target/release/course-scheduler
   ```
   *(Offline builds once dependencies are cached: `cargo check --offline && cargo build --offline`.)*

4. **Open the application:**
   - App UI: **http://127.0.0.1:3000**
   - Health check: **http://127.0.0.1:3000/health**
   - Built-in bilingual User Guide: **http://127.0.0.1:3000/help**

---

## Updating / Upgrading

### Docker Compose Deployment
```bash
git pull origin main
docker compose -f docker-compose.prod.yml up -d --build
```
The multi-stage `Dockerfile` compiles the new release binary (with Askama templates embedded), restarts `scheduler_app`, and runs all idempotent startup schema-migration helpers automatically against your existing `./persist/pgdata` PostgreSQL database.

*(Recommended before major upgrades: take a backup first via `./backup.sh` or **Settings → Database Backup & Restore**.)*

### Local Development
```bash
git pull origin main
cargo build --release
```

---

## First Login & Admin Setup

On startup, `auth::bootstrap_admin_if_empty` checks whether the `users` table is empty:

1. **If `ADMIN_PASSWORD` is set in `.env`:** Creates an `ADMIN` account using `ADMIN_USERNAME` (default: `admin`) and `ADMIN_PASSWORD`.
2. **If `ADMIN_PASSWORD` is left blank:** Generates a strong 20-character random password and prints the credentials **once** in the server logs:
   ```bash
   docker logs scheduler_app
   ```
3. **If the `users` table already has rows:** Bootstrap is skipped (existing accounts are never overwritten).

Sign in at `/login` (`http://127.0.0.1:3000/login` locally), then:
- Configure your organization details and default language under **Settings → School Settings**.
- Create additional `ADMIN` or `STAFF` accounts under **Settings → Users** (`/users`).
- Optionally enable TOTP Two-Factor Authentication and set your preferred language under **Account → Security** (`/settings/security`).

---

## Additional Documentation

- **Production Deployment & HTTPS Proxy Guide:** [docs/DEPLOY.md](docs/DEPLOY.md)
- **Architecture & Technical Report:** [docs/TECHNICAL_REPORT.md](docs/TECHNICAL_REPORT.md)
- **In-App Bilingual User Guide:** `/help` (`templates/help.html`)
