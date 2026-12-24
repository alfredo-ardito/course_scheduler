# Course & Timetable Scheduler — Technical Report

**Project:** Course & Timetable Scheduler  
**Version / Status:** Production-Ready (December 2026)  
**Built With:** Made by Gemini and agy CLI (Google Antigravity)  
**Author / Copyright:** Mediavobis di Ardito Alfredo · Corato (BA), Italy  
**Stack:** Rust (Axum 0.8 + SQLx 0.8 + Askama 0.12) · HTMX 2 · PostgreSQL 16 (`btree_gist`) · Docker  

---

## 1. Executive Summary

**Course & Timetable Scheduler** is a self-hosted, single-binary web application built in Rust for vocational training centers (aligned with *Regione Puglia — Allegato 4* reporting requirements). It manages multi-course training programs, instructors, classrooms, students, holidays, stage host companies, and live conflict-free scheduling with database-level overlap guarantees, bilingual (`IT` / `EN`) UI and documentation, spreadsheet-style Matrix scheduling, executive reporting, clean A4 print & wall-poster layouts (Standard Grid, Holland Calendar, and Matrix Print — scalable cleanly to A3/A2/A1 via printer Fit-to-Page), application-level audit logging, and built-in compressed PostgreSQL backup and restore.

Key architectural goals achieved:
- **Zero-Node Frontend:** All HTML templates are compiled directly into the Rust binary via Askama; interactivity uses HTMX 2 and lightweight vanilla HTML/CSS/JS (native `<dialog>`, Popover API, CSS Anchor Positioning with fallbacks).
- **Offline-Buildable:** All Rust crates are vendored/locked in `Cargo.lock` (`cargo check --offline && cargo build --offline` compiles with 0 errors and 0 warnings).
- **Database-Enforced Integrity:** Double-booking of teachers or classrooms is impossible at the PostgreSQL layer via `btree_gist` `EXCLUDE USING gist` range constraints, reinforced by transactional application-level conflict checks.
- **Italian Date Consistency:** Every user-visible date (pages, modals, previews, conflict messages, printouts, CSV exports) is standardized to Italian `dd-mm-yyyy`, while PostgreSQL, API JSON, and URL parameters remain ISO `YYYY-MM-DD`.

---

## 2. System Architecture & Technology Stack

| Layer | Technology | Purpose |
| :--- | :--- | :--- |
| **HTTP Server & Routing** | `axum 0.8`, `tokio 1` | Async web server, typed extractors, middleware layers, static asset serving |
| **Database Access** | `sqlx 0.8` (`postgres`, `chrono`, `rust_decimal`) | Async PostgreSQL connection pooling, compile-safe queries, ACID transactions |
| **Database Engine** | PostgreSQL 16 (`postgres:16-alpine`) + `btree_gist` | Relational storage, generated `tsrange` columns, GiST exclusion constraints |
| **Templating & UI** | `askama 0.12`, HTMX 2, Vanilla CSS/JS | Type-checked SSR templates, partial swaps, native `<dialog>` & `[popover]` controls |
| **Authentication** | `argon2 0.5`, DB-backed `sessions` table | Argon2 password hashing, `HttpOnly; SameSite=Lax; Secure` session cookies, RBAC (`ADMIN` / `STAFF`) |
| **Localization** | Custom `src/i18n.rs` (`Lang::It` / `Lang::En`) | Per-request language resolution (cookie → `school_settings.default_language` → `it`) |
| **Observability** | `tracing` + `tracing-subscriber` | Structured logging (`RUST_LOG=course_scheduler=info`) |
| **Containerization** | Multi-stage `Dockerfile` (`rust:1-bookworm` → `debian:bookworm-slim`) | Minimal runtime image with `postgresql-client-16` (`pg_dump` / `psql`) and `gzip` |

### Pool & Schema Resilience
In `src/main.rs`, the PostgreSQL pool is configured with:
- `PgConnectOptions::statement_cache_capacity(0)`
- `PgPoolOptions::test_before_acquire(true)`

Combined with post-restore connection recycling (`pg_terminate_backend` on other idle database sessions), live database restores never trigger PostgreSQL `0A000` (`cached plan must not change result type`) errors or require a server restart.

---

## 3. Repository Structure

```text
course-scheduler/
├── Cargo.toml / Cargo.lock        # Rust dependencies & reproducible offline build lockfile
├── Dockerfile                     # Multi-stage Rust build + Debian Bookworm runtime (pg_dump/psql 16 + gzip)
├── docker-compose.yml             # Local dev PostgreSQL 16 container (./persist/pgdata bind mount)
├── docker-compose.prod.yml        # Production stack (scheduler_db + scheduler_app behind Nginx Proxy Manager)
├── backup.sh                      # CLI helper writing timestamped .sql.gz dumps to ./persist/backups/
├── AGENTS.md                      # AI coding agent conventions & repository rules
├── db/
│   └── init.sql                   # Full idempotent schema, constraints, view, and seed data
├── static/
│   └── images/                    # Static branding assets served via /static/{*path}
├── docs/
│   ├── DEPLOY.md                  # Production deployment & Nginx Proxy Manager guide
│   └── TECHNICAL_REPORT.md        # This technical report
├── src/
│   ├── main.rs                    # AppState, PgPool setup, middleware stack, graceful shutdown
│   ├── auth.rs                    # Login/logout, Argon2 hashing, sessions, RBAC, /account/password, /users
│   ├── audit.rs                   # Application-level audit_logs helper, /admin/audit-log UI & CSV export
│   ├── i18n.rs                    # IT/EN dictionary, dd-mm-yyyy date helpers, /lang/{code} middleware/route
│   ├── errors.rs                  # AppError -> HTTP status & JSON mapping (incl. PG 23P01, 23505, 23503)
│   ├── models.rs                  # Domain structs, FromRow models, API request/response DTOs
│   └── routes/
│       ├── mod.rs                 # Router aggregation
│       ├── pages.rs               # SSR pages, HTMX partials, calendars, staffing, employee hours, print views, /help
│       ├── matrix.rs              # Spreadsheet-style /courses/{id}/matrix, /matrix/print, and /api/.../matrix/cell
│       ├── reports.rs             # /reports executive dashboard + courses/teachers CSV exports
│       ├── backup.rs              # Admin-only /admin/backup-restore, /admin/backup (.sql.gz), /admin/restore
│       ├── courses.rs             # Course CRUD, projections, auto-distribute, bulk/shift/delete/time/replace ops, CSV
│       ├── schedule.rs            # Single-entry creation (with Overwrite/Shift collision modes), swap, ripple shift, availability
│       ├── employees.rs           # Employee CRUD & employee_subjects qualification links
│       ├── subjects.rs            # Subject CRUD (CLASSROOM / STAGE / ORIENTAMENTO / STARTUP)
│       ├── classrooms.rs          # Classroom CRUD
│       ├── students.rs            # Student CRUD
│       ├── holidays.rs            # Single-day & date-range recurring/specific holiday CRUD
│       └── school.rs              # Organization settings & host_companies CRUD
└── templates/
    ├── base.html                  # Shared layout, single-row desktop navbar, mobile drawer, global CSS & JS helpers
    ├── index.html                 # Project-grouped, color-coded Courses dashboard
    ├── course_calendar.html       # Interactive course calendar, context menu, and all scheduling modals
    ├── course_matrix.html         # Interactive monthly spreadsheet editor (Staff/Subject rows, Quick-Fill)
    ├── course_matrix_print.html   # Clean A4 auto-apply two-row toolbar Matrix Print view
    ├── master_calendar.html       # School-wide calendar (Standard Grid / Holland Calendar, Entry Order, HTMX filters)
    ├── master_calendar_print.html # Clean A4 Master Calendar print/poster view (Grid/Holland, Compact Mode, 1 page/course)
    ├── course_print.html          # Clean A4 Course Print Preview (2-row auto-apply filters, All/Group by month, filtered CSV)
    ├── reports.html               # Executive Reports & Overview dashboard
    ├── staffing.html              # Course Staffing & missing-teacher overview
    ├── employee_hours.html        # Employee Assigned / Used / Remaining hours summary
    ├── employees.html / subjects.html / classrooms.html / students.html / holidays.html / school.html
    ├── users.html / change_password.html / admin_backup.html / admin_audit_log.html / login.html / help.html
    └── partials/                  # HTMX-swappable header, calendar grids, subjects, enrollments, host companies, edit modal
```

---

## 4. Database Schema & Integrity Guarantees

Defined in `db/init.sql` (PostgreSQL 16 with `CREATE EXTENSION IF NOT EXISTS btree_gist;`):

### Core Tables & Views
- **`school_settings`**: Organization identity, accreditation code/details, address, contacts, and `default_language` (`'it' | 'en'`).
- **`employees`**: Staff/teachers/tutors with `employment_type` (`INTERNO` / `ESTERNO`), `role_function`, `contract_role`, `holds_corporate_office`, `assigned_units`, and hex `color_code`.
- **`subjects`**: Training units with `default_hours` and `category` (`CLASSROOM`, `STAGE`, `ORIENTAMENTO`, `STARTUP`).
- **`classrooms`**: Rooms and labs with optional `capacity` and `location`.
- **`students`** & **`enrollments`**: Student registry and many-to-many course enrollments.
- **`host_companies`** & **`course_host_companies`**: Stage host companies linked many-to-many to courses with optional `max_slots` and `notes`.
- **`holidays`**: Unified table supporting single-day and *From → To* date ranges, both annual recurring (`is_recurring = TRUE`, including year-wrap ranges such as Dec 20 – Jan 6) and specific-year closures, guarded by check constraints and partial unique indexes.
- **`courses`**: Course metadata, `total_hours`, `classroom_hours`, `stage_hours`, `start_date`, `session_type` (`MORNING` / `AFTERNOON`), `daily_start_time`, `daily_hours`, `classroom_id`, `active_weekdays INT[]`, `parent_course_id` (grouping main courses with afternoon tracks), and `color_code`.
- **`course_subjects`** & **`employee_subjects`**: Per-course required subject hours and per-employee subject qualifications.
- **`schedule_entries`**: Scheduled lessons containing a stored generated timestamp range:
  ```sql
  lesson_range TSRANGE GENERATED ALWAYS AS (
      tsrange(lesson_date + start_time, lesson_date + end_time, '[)')
  ) STORED
  ```
  Enforced by two GiST exclusion constraints:
  - `no_employee_overlap`: `EXCLUDE USING gist (employee_id WITH =, lesson_range WITH &&)`
  - `no_classroom_overlap`: `EXCLUDE USING gist (classroom_id WITH =, lesson_range WITH &&)`
- **`course_progress` (View)**: Dynamically aggregates `scheduled_hours` and `remaining_hours` (`total_hours - scheduled_hours`) per course.
- **`users`** & **`sessions`**: Authentication accounts (`role IN ('ADMIN', 'STAFF')`, `is_active`, Argon2 `password_hash`) and expiring session tokens (`ON DELETE CASCADE`).
- **`audit_logs`**: Application-level activity log (`created_at`, `user_id`, `username`, `action`, `entity_type`, `entity_id`, `summary`, `old_data` / `new_data` JSONB snapshots) indexed by timestamp, user, entity, and action.

---

## 5. Scheduling Engine & Calendar Operations

All multi-entry mutations execute inside PostgreSQL transactions (`BEGIN … COMMIT`) with row-level `FOR UPDATE` locking and dry-run preview support:

1. **Projected End Date Calculator**: Walks forward from `courses.start_date`, skipping non-active weekdays and single-day/range recurring or specific holidays until accumulated daily hours reach `total_hours`.
2. **Auto-Distribute (`POST /api/courses/{id}/auto-distribute`)**:
   - Validates `SUM(course_subjects.required_hours) == courses.total_hours`.
   - Preserves existing lessons; schedules remaining `CLASSROOM` subjects first via proportional remaining-ratio balancing (avoiding consecutive-day repetition), then schedules `STAGE` consecutively afterward.
   - Strictly caps each subject at its exact remaining hours (never negative) and is idempotent on completed subjects.
3. **Smart Slot Collision Handling (`POST /api/schedule`)**:
   - Detects same-course overlaps and offers **Overwrite** (replaces overlapping slot) or **Shift Right & Insert** (pushes the occupied lesson and all subsequent lessons forward by `+1` active teaching day, checking all affected instructors and rooms across all courses before committing).
4. **Cross-Month Swap & Ripple Shift (`POST /api/schedule/swap`, `POST /api/schedule/shift`)**:
   - **Swap**: Atomically exchanges `(lesson_date, start_time, end_time, classroom_id)` between two lessons across any months.
   - **Ripple Shift**: Moves one lesson earlier or later within the same course and shifts all intermediate lessons by one slot, with a full *Before → After* preview table.
5. **Shift Entire Course Start Date (`POST /api/courses/{id}/schedule/shift-start`)**:
   - Moves `courses.start_date` and every scheduled lesson forward or backward while skipping weekends/holidays, warns when the chosen start date falls on a holiday/weekend, checks external instructor/room overlaps, and commits atomically using a **2-pass GiST-safe update** (sentinel date pass → final date pass).
6. **Shift Block / Insert Gap (`POST /api/courses/{id}/schedule/shift-block`)**:
   - Shifts all lessons (or only `STAGE`, or a selected subject) from a date forward/backward by `N` active teaching days using the same 2-pass GiST-safe update.
7. **Bulk Fill Range, Change Time Range, Bulk Replace Staff & Delete Range**:
   - `POST /api/courses/{id}/schedule/bulk`: Repeats a lesson across chosen weekdays in a date range, skipping holidays and optionally skipping conflicts.
   - `POST /api/courses/{id}/schedule/update-times`: Bulk-updates start/end times with total-hours delta preview and conflict checks.
   - `POST /api/courses/{id}/schedule/replace-employee`: Bulk-reassigns lessons from one employee to another (filtered by date range, subject, and role), accessible both from the toolbar and pre-filled directly from any lesson's context menu.
   - `POST /api/courses/{id}/schedule/delete-range`: Filtered deletion with mandatory filter guard and preview breakdown.

---

## 6. Web Interface, Reporting, Printing & Bilingual UX

- **Responsive Navigation**: Single-row desktop navbar (`Courses`, `Master Calendar`, `Staffing`, `Reports`, `Directory ▾`, `Settings ▾`, `IT | EN`, `?`, user badge, `Logout`) with parent-active highlighting, switching to a clean hamburger (`☰`) slide-down menu on screens `<= 960px`.
- **Course Toolbar & Context Menu**: Grouped 4-control single-row course toolbar (**Auto-Distribute**, **Schedule Tools ▾**, **Export ▾**, **Clear / Delete ▾**), clickable Month/Year jump popovers, 3-line lesson chips (`Time → Subject → Teacher`), persistent non-dismissible over-scheduling alert banner, live missing-instructor warnings, contextual `?` help links in complex modals, and a day/lesson quick-action context menu (`⋯` / right-click).
- **Consistent `dd-mm-yyyy` Date Handling**: Custom `dd-mm-yyyy` display/parser controls paired with native calendar pickers ensure Italian date formatting even on `en-US` browsers.
- **Reports & Analytics**:
  - **Reports & Overview (`/reports`)**: Live KPI cards, clickable Warnings & Health Checks panel, client-side filterable Course Progress table, tabbed **By Teacher** (expandable per-course breakdown) & **By Subject** views, UTF-8 BOM CSV exports (`/reports/export/courses.csv`, `/reports/export/teachers.csv`), and print styles.
  - **Staffing (`/staffing`) & Employee Hours (`/employees/hours`)**: Subject coverage alerts, deduplicated shared-subject KPIs, utilization bars, and CSV/print exports.
- **Spreadsheet Matrix View & Print (`/courses/{id}/matrix`, `/courses/{id}/matrix/print`)**:
  - Horizontal monthly scheduling grid (`1–31`, sticky `TOT HRS` column and totals footer) built directly on `schedule_entries`, switchable between **Staff** (`Personale`) and **Subject** (`Materia`) rows with independent `show_subject` / `show_teacher` subtitle toggles, `hide_empty` filtering, Quick-Fill mode, and per-course `localStorage` persistence (`matrix_prefs_{id}`, `matrix_print_prefs_{id}`).
  - **Matrix Print** opens in the **same browser tab** (returning via **← Back to Matrix**), features a standardized **two-row print toolbar** with **auto-apply on change** (no Apply button), a `Last Course Month` shortcut, optional per-month page breaks, and clean fixed **A4** scaling (`Landscape` default / `Portrait` selector).
- **Master Calendar & Wall Print Poster (`/calendar`, `/calendar/print`)**:
  - **Two Layouts (`layout=grid|holland`)**: classic 7-column **Standard Grid** (`Griglia Standard`, default `A4 landscape`) and vertical two-column **Holland Calendar** (`Calendario Olandese`, days `1–16` left, `17–31` right, red Sundays/holidays, default `A4 portrait`).
  - **Entry Display Order (`entry_order=subject_first|staff_first`)**: swaps `Time & Subject / Classroom & Staff` (`Ora e Materia / Aula e Personale`) with `Time & Staff / Classroom & Subject` (`Ora e Personale / Aula e Materia`) consistently across both layouts.
  - **Adaptive Course Name Cards**: renders 3-row cards (with Course Name on Row 1) under **All Courses**, and compact 2-row cards when filtered to a single course.
  - **Dense Multi-Course & Single-Course Print Controls**: **Compact Mode** (`compact=1`, tight 1-line color-coded chips), **1 page per course** (`page_per_course=1`, rendering one self-contained A4 sheet per active course with `break-after: page` for classroom-door posting), and **Single-Course Boosted Typography** (`.single-course-boost`, automatically enlarging lesson text and day badges when `page_per_course=1` or single-course scope is active and `compact=0`, fitting cleanly on 1 A4 page in both Holland Portrait and Grid Landscape).
  - **Unified Print Workflow & Clean A4 Scaling**: **Print Poster** opens in the **same browser tab** (returning via **← Master Calendar**) with a standardized **two-row auto-apply dark toolbar**, unified **Staff** / **Personale** terminology, `localStorage` preference persistence (`master_calendar_prefs`), and clean fixed **A4** `@page` rules (`margin: 8mm`). Because ISO A4/A3/A2/A1 share the identical $1:\sqrt{2}$ aspect ratio, large wall posters print crisply by choosing **A3 / A2 / A1** and **Fit to page** in the browser/OS print dialog.
- **Course Print Preview & Filtered CSV (`/courses/{id}/print`, `/api/courses/{id}/export/csv`)**:
  - Opens in the **same browser tab** from the Course Calendar toolbar (returning via **← Back to Calendar**) with clean fixed **A4** `@page` sizing (`margin: 10mm`), organization header, and signature lines.
  - **Two-Row Auto-Apply Toolbar & Persistence**: Row 1 provides **View Mode** (`All` continuous table with full `dd-mm-yyyy` dates vs. `Group by month` with monthly headings, lesson/hour subtotals, and larger bold day numbers in the `DATE` column), **From / To** Month & Year range (including `Last Course Month`), **Subject**, and **Staff** filters; Row 2 shows the document title and **Print / Save as PDF**, **Download CSV**, and **← Back to Calendar** actions. Every control auto-applies on `change` (no Apply button), persists per course in `localStorage` (`course_print_prefs_{id}`), and keeps URL query params authoritative.
  - **Terminology & CSV Alignment**: Uses unified **`STAFF`** (`PERSONALE` in `IT`) column headers and passes active `from_month`, `from_year`, `to_month`, `to_year`, `subject_id`, and `staff_id` filters to both displayed lesson counts/totals and the UTF-8 BOM CSV download.
- **Built-in Bilingual Manual (`/help`)**: Complete `IT` and `EN` operational manual with 12-section TOC, modal deep-link anchors, 6-step Recommended Setup Order, and print-to-PDF layout.

---

## 7. Security, Access Control & Disaster Recovery

- **Authentication & Sessions**: Argon2 password hashing (`src/auth.rs`), 256-bit cryptographically random session tokens stored in PostgreSQL (`sessions`), `HttpOnly; SameSite=Lax` cookies (`Secure` enabled in production via `COOKIE_SECURE=true`), and automatic expired-session cleanup on startup.
- **Role-Based Access Control**:
  - `STAFF` & `ADMIN`: Operational access to courses, calendars, directory, staffing, reports, and self-service **Change Password** (`/account/password`, verifying the current password hash while keeping the session active).
  - `ADMIN` only: User management (`/users`, `/api/users/*`, including **Enable / Disable** accounts with immediate session revocation and disabled-login blocking) and Database Backup & Restore (`/admin/backup-restore`, `/admin/backup`, `/admin/restore`). Non-admin requests receive `403 Forbidden`.
- **Database Backup & Restore Guardrails (`src/routes/backup.rs`)**:
  - **On-Demand Backup (`POST /admin/backup`)**: Streams `pg_dump --no-owner --no-acl --format=plain` directly into `gzip -c` via OS pipes (zero temp files, zero shell interpolation), returning `application/gzip` (`course_scheduler_backup_YYYY-MM-DD_HH-MM.sql.gz`) with `Cache-Control: no-store`.
  - **Safe Restore (`POST /admin/restore`)**: Enforces `ADMIN` role, parses `multipart/form-data` uploads (`.sql.gz` or `.sql`, up to 100 MiB) with zero extra dependencies, requires typing uppercase `RESTORE`, validates archive decompression before touching the database, saves an automatic pre-restore `.sql.gz` safety snapshot, executes `psql --single-transaction -v ON_ERROR_STOP=1` (atomic rollback on any SQL error), and recycles pooled connections so the app stays online without restarting.

---

## 8. Route & API Summary

| Area | Endpoints |
| :--- | :--- |
| **Health & Static** | `GET /health`, `GET /static/{*path}`, `GET/POST /lang/{code}` |
| **Auth & Account** | `GET/POST /login`, `POST /logout`, `GET/POST /account/password` |
| **Admin Users, Backup & Audit** | `GET /users`, `GET/POST /api/users`, `DELETE /api/users/{id}`, `POST /api/users/{id}/reset-password`, `POST/PATCH /api/users/{id}/status`, `GET /admin/backup-restore`, `GET/POST /admin/backup`, `POST /admin/restore`, `GET /admin/audit-log`, `GET /admin/audit-log/export.csv` |
| **Pages & Print Views** | `GET /`, `GET /courses`, `GET /courses/{id}`, `GET /courses/{id}/matrix`, `GET /courses/{id}/matrix/print`, `GET /courses/{id}/print`, `GET /calendar`, `GET /calendar/print`, `GET /staffing`, `GET /reports`, `GET /employees`, `GET /employees/hours`, `GET /subjects`, `GET /classrooms`, `GET /students`, `GET /holidays`, `GET /school`, `GET /help` |
| **HTMX Partials** | `GET /courses/{id}/partials/{header,calendar,subjects,enrollments,host-companies}`, `GET /calendar/partials/grid` |
| **Course & Schedule APIs** | CRUD `/api/courses`, `/api/courses/{id}/{projected-end-date,enrollments,host-companies,subjects,scheduled-employees,auto-distribute,export/csv}`, `/api/courses/{id}/matrix/cell`, `/api/courses/{id}/schedule/{bulk,shift-start,shift-block,delete-range,update-times,replace-employee}`, `/api/schedule`, `/api/schedule/{swap,shift}`, `GET /api/availability` |
| **Directory & Export APIs** | CRUD `/api/{employees,subjects,classrooms,students,holidays,school,host-companies}`, `GET /employees/hours/export.csv`, `GET /reports/export/{courses,teachers}.csv` |

---

## 9. Deployment & Maintenance

Full production instructions (behind Nginx Proxy Manager with Let's Encrypt HTTPS, loopback-only container binding, `./persist/pgdata` persistence, and 30-day `cron` backup rotation via `./backup.sh`) are documented in [DEPLOY.md](DEPLOY.md).

### Local Verification Commands
```bash
# Offline compile check (0 errors, 0 warnings)
cargo check --offline && cargo build --offline

# Start local PostgreSQL 16 container and application
docker compose up -d --wait
cargo run --offline
```

### Git Workflow

**Publishing repository updates (development machine):** Use this workflow whenever a change/update has been made to the repository:
```bash
git status
git add .
git commit -m "message goes here"
git push
```
> Always verify `git status` before committing so `.env` and `./persist/` remain untracked (enforced by `.gitignore`).

**Downloading updates and redeploying (production server):** Use `git pull` to download the latest version (typically on the server), then rebuild and restart the application container:
```bash
git pull
docker compose -f docker-compose.prod.yml up -d --build scheduler_app
```

### Querying Daily Audit Log Changes via `psql` (CET)
To inspect all recorded changes for a specific calendar day in CET (`Europe/Rome`) directly from PostgreSQL:
```bash
docker exec -it scheduler_db psql -U scheduler_user -d course_scheduler -c "
SELECT
  to_char(created_at AT TIME ZONE 'Europe/Rome', 'DD-MM-YYYY HH24:MI:SS') AS when_cet,
  username,
  action,
  entity_type,
  entity_id,
  summary
FROM audit_logs
WHERE (created_at AT TIME ZONE 'Europe/Rome')::date = DATE '2026-12-21'
ORDER BY created_at DESC;
"
```
