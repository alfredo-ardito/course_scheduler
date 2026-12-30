# Course & Timetable Scheduler — Technical Report

**Project:** Course & Timetable Scheduler  
**Version / Status:** v1.2.0 — Production-Ready (December 2026)  
**Built With:** Made by Gemini and agy CLI (Google Antigravity)  
**Author / Copyright:** Mediavobis di Ardito Alfredo · Corato (BA), Italy  
**Stack:** Rust (Axum 0.8 + SQLx 0.8 + Askama 0.12) · HTMX 2 · PostgreSQL 16 (`btree_gist`) · Docker  

---

## 1. Executive Summary

**Course & Timetable Scheduler** is a self-hosted, single-binary web application built in Rust for vocational training centers (aligned with *Regione Puglia — Allegato 4* reporting requirements). It manages multi-course training programs, instructors, classrooms, students, holidays, stage host companies, and live conflict-free scheduling with database-level overlap guarantees, bilingual (`IT` / `EN`) UI and documentation, spreadsheet-style Matrix scheduling, executive reporting, clean A4 print & wall-poster layouts (Standard Grid, Holland Calendar, and Matrix Print — scalable cleanly to A3/A2/A1 via printer Fit-to-Page), built-in pure-Rust in-memory PDF generation and SMTP email delivery for staff and students (with delivery logs), application-level audit logging, and built-in compressed PostgreSQL backup and restore.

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
| **Email & Pure-Rust PDF** | `lettre 0.11` (`tokio1-rustls-tls`), `printpdf 0.7` | Native in-memory A4 PDF generation and async SMTP delivery with zero external binaries (no Chromium, `weasyprint`, or `wkhtmltopdf`) |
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
├── README.md                      # Installation, configuration, upgrading, and first-login guide
├── .env.example                   # Environment template (DB, cookie security, admin bootstrap, optional SMTP_* & APP_BASE_URL)
├── Dockerfile                     # Multi-stage Rust build + Debian Bookworm runtime (pg_dump/psql 16 + gzip)
├── docker-compose.dev.yml         # Local dev PostgreSQL 16 container only (./persist/pgdata bind mount)
├── docker-compose.prod.yml        # Full production stack (scheduler_db + scheduler_app with env_file: [.env])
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
│   ├── main.rs                    # AppState, PgPool setup, optional SmtpConfig, /health JSON probe, middleware stack, graceful shutdown
│   ├── auth.rs                    # Login/logout, /login/2fa, rate limiter, /settings/security (+ superuser 2FA policy), Argon2, sessions, RBAC, /users, /forgot-password & /reset-password
│   ├── totp.rs                    # Pure-Rust RFC 6238 TOTP (HMAC-SHA1), Base32, one-time recovery codes & ISO/IEC 18004 QR SVG generator
│   ├── conflicts.rs               # Shared real-time conflict & overload detection engine (clashes, holidays, >=90% near-cap, >100% overload)
│   ├── holiday_rules.rs           # Pure-Rust movable holiday rule engine (Gregorian Computus Easter, nth/last weekday, Corato 1st-week >3d, optional day offsets)
│   ├── ical.rs                    # Pure-Rust RFC 5545 iCal (.ics) generator & ADMIN-only /staff|students/{id}/email-ical dispatch
│   ├── audit.rs                   # Application-level audit_logs helper, /settings/audit-logs read-only viewer & CSV export
│   ├── email.rs                   # Optional SMTP config, multi-attachment async lettre mailer (PDF + .ics), email_logs schema & /settings/email-logs UI + SMTP test
│   ├── pdf.rs                     # Pure-Rust in-memory A4 PDF generator (printpdf) for course & teacher schedules
│   ├── i18n.rs                    # IT/EN dictionary, dd-mm-yyyy date helpers, /lang/{code} middleware/route
│   ├── errors.rs                  # AppError -> HTTP status & JSON mapping (incl. PG 23P01, 23505, 23503)
│   ├── models.rs                  # Domain structs, FromRow models, API request/response DTOs
│   └── routes/
│       ├── mod.rs                 # Router aggregation
│       ├── pages.rs               # SSR pages, HTMX partials, calendars, staffing, employee hours, print/email routes, /help
│       ├── matrix.rs              # Spreadsheet-style /courses/{id}/matrix, /matrix/print, and /api/.../matrix/cell
│       ├── course_students.rs     # /courses/{id}/students UI, unified enrollments+course_students roster, CRUD & CSV import
│       ├── reports.rs             # /reports executive dashboard + courses/teachers CSV exports
│       ├── backup.rs              # Admin-only /admin/backup-restore, /admin/backup (.sql.gz), /admin/restore
│       ├── courses.rs             # Course CRUD, projections, auto-distribute, one-click /courses/{id}/clone, bulk/shift/delete/time/replace ops, CSV
│       ├── schedule.rs            # Single-entry create/update (Overwrite/Shift/Allow modes), /api/schedule/check-conflicts, swap, ripple shift, availability
│       ├── employees.rs           # Employee CRUD (incl. email/phone), /staff/import bulk CSV, & employee_subjects qualification links
│       ├── subjects.rs            # Subject CRUD (CLASSROOM / STAGE / ORIENTAMENTO / STARTUP)
│       ├── classrooms.rs          # Classroom CRUD
│       ├── students.rs            # Directory Student CRUD & /students/import bulk CSV
│       ├── holidays.rs            # Fixed, one-off date-range & movable-rule holiday CRUD + idempotent rule schema migration
│       └── school.rs              # Organization settings, host_companies CRUD (+ email/phone) & host-company email dispatch
└── templates/
    ├── base.html                  # Shared layout, single-row desktop navbar, mobile drawer, global CSS, CSV parser & JS helpers
    ├── index.html                 # Project-grouped, color-coded Courses dashboard (+ Clone modal trigger)
    ├── course_calendar.html       # Interactive course calendar, context menu, conflict badges & all scheduling modals
    ├── course_matrix.html         # Interactive monthly spreadsheet editor (Staff/Subject rows, Quick-Fill)
    ├── course_matrix_print.html   # Clean A4 auto-apply two-row toolbar Matrix Print view
    ├── course_students.html       # Per-course unified student roster (Directory enrollments + course_students + CSV import)
    ├── master_calendar.html       # School-wide calendar (Standard Grid / Holland Calendar, Entry Order, conflict filter, iCal export)
    ├── master_calendar_print.html # Clean A4 Master Calendar print/poster view (Grid/Holland, Compact Mode, 1 page/course, Email Staff)
    ├── course_print.html          # Clean A4 Course Print Preview (2-row auto-apply filters, All/Group by month, CSV, unified Send Email)
    ├── reports.html               # Executive Reports & Overview dashboard
    ├── staffing.html              # Course Staffing & missing-teacher overview
    ├── employee_hours.html        # Employee Assigned / Used / Remaining hours summary (dedicated right-aligned Actions column for iCal)
    ├── employees.html / subjects.html / classrooms.html / students.html / host_companies.html / holidays.html / school.html
    ├── users.html / change_password.html / security.html / admin_backup.html / admin_audit_log.html / admin_email_logs.html / login.html / login_2fa.html / forgot_password.html / reset_password.html / help.html
    └── partials/                  # Unified course shell (course_header, course_banners, course_bottom_accordions, course_shared_modals, course_shared_scripts), calendar grids, subjects, enrollments, host companies, schedule_day_modal, slot_collision_modal, day_context_menu, edit/clone/CSV-import modals
```

---

## 4. Database Schema & Integrity Guarantees

Defined in `db/init.sql` (PostgreSQL 16 with `CREATE EXTENSION IF NOT EXISTS btree_gist;`):

### Core Tables & Views
- **`school_settings`**: Organization identity, accreditation code/details, address, contacts, `default_language` (`'it' | 'en'`), `after_lesson_save` (`'close_modal' | 'advance_time' | 'keep_open'`, `DEFAULT 'close_modal'`, added via idempotent startup migration `ensure_school_settings_columns` + `db/init.sql`, audited on change), and `enforce_admin_2fa` (`BOOLEAN NOT NULL DEFAULT FALSE`).
- **`employees`**: Staff/teachers/tutors with optional `email` and mobile `phone` contact columns (ready for future SMS/WhatsApp integration), `employment_type` (`INTERNO` / `ESTERNO`), `role_function`, `contract_role`, `holds_corporate_office`, `assigned_units`, and hex `color_code`.
- **`subjects`**: Global training-unit catalog (`name`, `category` in `CLASSROOM`, `STAGE`, `ORIENTAMENTO`, `STARTUP`, `description`). Legacy `default_hours` is retained only for schema compatibility and removed from the Directory → Subjects UI; per-course hour allocations live strictly in `course_subjects.required_hours` (backfilled on startup from legacy `schedule_entries` via `ensure_course_subjects_schema`).
- **`classrooms`**: Rooms and labs with optional `capacity` and `location`.
- **`students`**, **`enrollments`**, & **`course_students`**: Global student registry (`students` + many-to-many `enrollments`) plus lightweight per-course roster table `course_students` (`id`, `course_id`, `full_name`, `email`, `phone`, `created_at`). Application queries unify both sources seamlessly and deduplicate email recipients case-insensitively.
- **`host_companies`** & **`course_host_companies`**: Stage host companies (`id`, `name`, optional nullable `email TEXT` and `phone TEXT` added via idempotent migration `ensure_host_company_contact_columns` + `db/init.sql`, `description`), linked many-to-many to courses with optional `max_slots` and `notes`.
- **`holidays`**: Unified table supporting single-day and *From → To* date ranges, annual recurring (`is_recurring = TRUE`, including year-wrap ranges such as Dec 20 – Jan 6), specific-year closures, and **movable holiday formulas** stored in a single nullable `rule TEXT` column (`NULL` for fixed `MM-DD` and one-off ranges, added via idempotent startup migration `ensure_rule_schema` + `db/init.sql`, requiring no extra columns or scripting-engine dependencies). Guarded by check constraints and partial unique indexes (`idx_holidays_recurring` and `idx_holidays_specific` scoped to `AND rule IS NULL`, plus `idx_holidays_rule` unique on `rule WHERE rule IS NOT NULL`).
- **`courses`**: Course metadata, `total_hours`, `classroom_hours`, `stage_hours`, `start_date`, `session_type` (`MORNING` / `AFTERNOON`), `daily_start_time`, `daily_hours`, `classroom_id`, `active_weekdays INT[]`, `parent_course_id` (grouping main courses with afternoon tracks), and `color_code`.
- **`course_subjects`** & **`employee_subjects`**: Per-course required subject hours (`course_subjects.required_hours`, `ON DELETE CASCADE` on `course_id`/`subject_id`) and per-employee subject qualifications (`employee_subjects`, `ON DELETE CASCADE`). Deletion of in-use `subjects` and `employees` is additionally guarded at the application layer with transactional `FOR UPDATE` + `COUNT(*)` pre-delete checks returning `409 Conflict` (`schedule_entries` also enforces `ON DELETE RESTRICT` at PostgreSQL level).
- **`schedule_entries`**: Scheduled lessons containing a stored generated timestamp range indexed with GiST (`idx_schedule_entries_lesson_range`) for fast overlap queries:
  ```sql
  lesson_range TSRANGE GENERATED ALWAYS AS (
      tsrange(lesson_date + start_time, lesson_date + end_time, '[)')
  ) STORED
  ```
  Legacy hard GiST exclusion constraints (`no_employee_overlap`, `no_classroom_overlap`) are dropped idempotently on startup (`conflicts::ensure_soft_conflict_schema`) so schedulers can intentionally override overlaps when needed while `src/conflicts.rs` flags all clashes and overloads visually across every calendar view.
- **`course_progress` (View)**: Dynamically aggregates `scheduled_hours` and `remaining_hours` (`total_hours - scheduled_hours`) per course.
- **`users`**, **`sessions`**, **`password_reset_tokens`**, **`user_recovery_codes`**, & **`pending_2fa_sessions`**:
  - `users`: Authentication accounts (`role IN ('ADMIN', 'STAFF')`, optional `email` with partial unique index `idx_users_email_unique` on `LOWER(BTRIM(email)) WHERE email IS NOT NULL AND BTRIM(email) <> ''`, optional mobile `phone` ready for future SMS/WhatsApp integration, `is_active`, Argon2 `password_hash`, optional `preferred_language TEXT` constrained to `'it'`, `'en'`, or `NULL` for organization default, plus optional TOTP 2FA columns `totp_secret TEXT`, `totp_enabled BOOLEAN NOT NULL DEFAULT FALSE`, and `totp_confirmed_at TIMESTAMPTZ`).
  - `sessions`: Expiring authenticated session tokens (`ON DELETE CASCADE`).
  - `password_reset_tokens`: Single-use SHA-256 hashed 30-minute password recovery tokens (`id`, `user_id` FK `ON DELETE CASCADE`, unique `token_hash`, `expires_at`, `used_at`, `created_at`).
  - `user_recovery_codes`: Single-use SHA-256 hashed 2FA recovery codes (`id`, `user_id` FK `ON DELETE CASCADE`, `code_hash`, `used_at`, `created_at`).
  - `pending_2fa_sessions`: Short-lived (5-minute TTL) Step-1 pending login tokens (`id`, `user_id` FK `ON DELETE CASCADE`, unique SHA-256 `token_hash`, `expires_at`, `created_at`).
- **`audit_logs`**: Application-level activity log (`created_at`, `user_id`, `username`, `action`, `entity_type`, `entity_id`, `summary`, `old_data` / `new_data` JSONB snapshots) indexed by timestamp, user, entity, and action.
- **`email_logs`**: Outbound email delivery audit table (`id`, `recipient`, `recipient_type IN ('test', 'staff', 'student', 'password_reset', 'host_company', 'smtp_test', 'staff_ical', 'student_ical', 'course_ical')`, `course_id`, `staff_id`, `subject`, `status IN ('sent', 'failed')`, `error_message`, `sent_at`) indexed by `sent_at DESC`, `recipient_type`, and `status`.

---

## 5. Scheduling Engine & Calendar Operations

All multi-entry mutations execute inside PostgreSQL transactions (`BEGIN … COMMIT`) with row-level `FOR UPDATE` locking and dry-run preview support:

1. **Projected End Date Calculator**: Walks forward from `courses.start_date`, skipping non-active weekdays and single-day/range recurring or specific holidays until accumulated daily hours reach `total_hours`.
2. **Auto-Distribute (`POST /api/courses/{id}/auto-distribute`) & Per-Course Subject Allocation (`course_subjects`)**:
   - Global `subjects` entries hold catalog metadata (**Name**, **Category**, **Description** — `Default Hours` removed from Directory → Subjects UI/modals); per-course hour targets live strictly in `course_subjects.required_hours` (managed via the searchable **Assigned Subjects** checklist with inline per-subject hours inputs and live total-hours comparison badge in Create/Edit Course modals, synced transactionally in `POST /api/courses` and `PUT /api/courses/{id}`, and backfilled from legacy `schedule_entries` on startup via `ensure_course_subjects_schema`).
   - Queries strictly subjects linked to `course_id` in `course_subjects` (aborting with a bilingual warning when 0 subjects are assigned and rejecting when assigned hours exceed `courses.total_hours`).
   - Preserves existing lessons; schedules remaining `CLASSROOM` subjects first via proportional remaining-ratio balancing (avoiding consecutive-day repetition), then schedules `STAGE` consecutively afterward.
   - Strictly caps each subject at its exact remaining per-course hours (never negative) and is idempotent on completed subjects.
3. **Smart Slot Collision Handling (`POST /api/schedule`)**:
   - Detects same-course overlaps and offers **Overwrite** (replaces overlapping slot) or **Shift Right & Insert** (pushes the occupied lesson and all subsequent lessons forward by `+1` active teaching day, checking all affected instructors and rooms across all courses before committing).
4. **Cross-Month Swap, Swap Classroom, Swap Date & Ripple Shift (`src/routes/schedule.rs`)**:
   - **Full Slot Swap (`POST /api/schedule/swap`)**: Atomically exchanges `(lesson_date, start_time, end_time, hours_count, classroom_id)` between two lessons across any months.
   - **Swap Classroom (`GET /api/schedule/{id}/swap-classroom-candidates`, `POST /api/schedule/swap-classroom`, alias `POST /lessons/swap-classroom`)**: Lists same-day lessons with a different classroom (prioritizing overlapping time slots first). Locks both rows deterministically (`ORDER BY se.id ASC FOR UPDATE OF se`) in a single PostgreSQL transaction, validates distinct lessons and classrooms, exchanges **only** `classroom_id` (leaving teacher, subject, date, time, and notes untouched), and records a `SWAP_CLASSROOM` entry in `audit_logs`.
   - **Swap Date (`GET /api/schedule/{id}/swap-date-candidates`, `POST /api/schedule/swap-date`, alias `POST /lessons/swap-date`)**: Lists all other scheduled lessons in the **same course** ordered chronologically. Locks both rows deterministically (`FOR UPDATE OF se`) in a single transaction, validates same course and differing date/time slot, swaps **only** `lesson_date`, `start_time`, `end_time`, and `hours_count` via a 3-step sentinel-date update (keeping `course_id`, `subject_id`, `employee_id`, `classroom_id`, and `notes` attached to their respective lessons), and records a `SWAP_DATE` entry in `audit_logs`.
   - **Ripple Shift (`POST /api/schedule/shift`)**: Moves one lesson earlier or later within the same course and shifts all intermediate lessons by one slot, with a full *Before → After* preview table.
5. **Shift Entire Course Start Date (`POST /api/courses/{id}/schedule/shift-start`)**:
   - Moves `courses.start_date` and every scheduled lesson forward or backward while skipping weekends/holidays, warns when the chosen start date falls on a holiday/weekend, checks external instructor/room overlaps, and commits atomically using a **2-pass GiST-safe update** (sentinel date pass → final date pass).
6. **Shift Block / Insert Gap (`POST /api/courses/{id}/schedule/shift-block`)**:
   - Shifts all lessons (or only `STAGE`, or a selected subject) from a date forward/backward by `N` active teaching days using the same 2-pass GiST-safe update.
7. **Bulk Fill Range, Change Time Range, Bulk Replace Staff & Delete Range**:
   - `POST /api/courses/{id}/schedule/bulk`: Repeats a lesson across chosen weekdays in a date range, skipping holidays and optionally skipping conflicts.
   - `POST /api/courses/{id}/schedule/update-times`: Bulk-updates start/end times with total-hours delta preview and conflict checks.
   - `POST /api/courses/{id}/schedule/replace-employee`: Bulk-reassigns lessons from one employee to another (filtered by date range, subject, and role), accessible both from the toolbar and pre-filled directly from any lesson's context menu. During preview (`dry_run: true`) and execution, also checks `employee_subjects` for the selected `to_employee_id` across all matched lessons and returns `to_employee_name`, `unqualified_subjects`, and `unqualified_lesson_count` as a **soft warning** (non-blocking for temporary emergency substitutions, while schedule-overlap conflicts across courses continue to block confirmation).
   - `POST /api/courses/{id}/schedule/delete-range`: Filtered deletion with mandatory filter guard and preview breakdown.
8. **Real-Time Conflict & Overload Detection (`src/conflicts.rs`, `GET /api/schedule/check-conflicts`, `PUT /api/schedule/{id}`)**:
   - Shared pure-Rust conflict-checking helper reused across Course Calendar, Master Calendar (Grid & Holland), Course Subjects, `GET /api/schedule`, `GET /api/schedule/check-conflicts`, `POST /api/schedule` (including `collision_mode: "allow"`), and `PUT /api/schedule/{id}`.
   - Batched range detection (`detect_conflicts_for_range`) and candidate lesson preview (`check_candidate_lesson_conflicts`) flag:
     - **Instructor Clash** (`Conflitto Docente`, red), **Room Clash** (`Conflitto Aula`, red), and **Group Clash** (`Conflitto Corso`, red) on overlapping time windows (`start_time < other.end_time AND end_time > other.start_time`) across any course on the same date.
     - **Holiday / Closure Warning** (`Festività`, amber) matching fixed recurring `MM-DD`, specific/date-range, and movable `rule` entries in `holidays`.
     - **Hours Cap / Overload**: compares scheduled vs. planned subject/module and course hours (`>= 90%` & `< 100%` → amber **Near Cap**, `== 100%` → green **Complete** on the subjects table and clean on lesson chips, `> 100%` → red **Overload**). Normal non-conflicting lessons render clean with zero badges.
   - Calendar headers display a clickable `Conflicts: N` / `Conflitti: N` filter pill (`.no-print`), and the Create / Edit Lesson modal shows a live inline yellow/red warning banner with exact conflict details while keeping saves non-blocking and recording conflict warnings in `audit_logs`.
9. **One-Click Course Cloning (`POST /courses/{id}/clone`)**:
   - Restricted to `ADMIN` users (`403 Forbidden` otherwise) and wrapped in a single PostgreSQL transaction (atomic rollback on failure).
   - Duplicates the course metadata, optionally copies linked `course_subjects`, and optionally clones `schedule_entries` shifted proportionally from the original course's first lesson date to the chosen **New Start Date**.
   - When **Skip configured holidays & weekends** is checked, `compute_cloned_date_map` advances any shifted date landing on Saturday/Sunday or a configured `holidays` entry (fixed, one-off, or movable rule) to the next valid working day while preserving original start/end times and preventing distinct original dates from collapsing onto the same day. Records a `CLONE` entry in `audit_logs` and redirects to `/courses/{new_id}?cloned=1&lessons=N&shifted=M` with a dismissible success banner.
10. **Pure-Rust Movable Holiday Rules Engine (`src/holiday_rules.rs`, `src/routes/holidays.rs`, `templates/holidays.html`)**:
    - Evaluates formula-driven holidays stored in `holidays.rule` (`TEXT NULL`, zero new crates):
      - `easter:<offset>`: Anonymous Gregorian Computus algorithm (Meeus/Jones/Butcher) for Easter Sunday + `chrono::Duration::days(offset)` (e.g., `easter:0` = Easter Sunday, `easter:+1` = Easter Monday / *Pasquetta*).
      - `nth_weekday:<1-5>:<day>:<month>[:<offset>]` and `last_weekday:<day>:<month>[:<offset>]`: Nth or last occurrence of `<day>` (`mon`..`sun`) in `<month>` (`1..=12`), plus an optional signed day `<offset>` (`-180..=180`, omitted when `0`).
      - `fullweek_weekday:<1-4>:<day>:<month>[:<offset>]`: Computes `days_in_first_week = 8 - first_weekday` (`Mon=1 .. Sun=7`), selects the `<n>`-th occurrence when `days_in_first_week > 3` and the `(<n>+1)`-th when `<= 3`, then applies the optional signed `<offset>` (omitted when `0`). Supports Corato's *San Cataldo* patronal feast across Saturday (`:-1`), Sunday (`0`), and Monday (`:+1`) (e.g., `fullweek_weekday:3:sun:8` → `2026-08-23`, `2027-08-22`, `2028-08-20`; `:+1` → `2026-08-24`, `2027-08-23`, `2028-08-21`).
    - **Integration Points**: Centralized `Holiday::matches_date(NaiveDate)` transparently powers conflict/holiday warning detection (`src/conflicts.rs`), course cloning skip logic, end-date projection, auto-distribute, start/block shifts, and Master/Course/Matrix calendar highlighting. The **Settings → Holidays & Closures** page (`/holidays`) provides a 5-option **Recurrence Type** modal with live 3-year JS date preview, current-year resolved date badges in the table, **Search**, **Recurrence** filter (`All / Every year / Movable Rule / One-off`), **Export CSV**, **Columns** popover, and filtered **Print / PDF** output.
    - **Architectural Trade-off**: Keeping rule formulas as typed, hard-coded pure-Rust enum variants keeps the application zero-extra-crate, single-binary, fast, and immune to admin syntax errors; introducing a brand-new calendar formula requires adding a Rust `match` arm + UI option and rebuilding the binary.

---

## 6. Web Interface, Reporting, Printing & Bilingual UX

- **Responsive Navigation & Directory Ordering**: Single-row desktop navbar (`Courses`, `Master Calendar`, `Staffing`, `Reports`, `Directory ▾`, `Settings ▾`, `IT | EN`, `?`, user badge, `Logout`) with parent-active highlighting, tightened nav spacing (`0.45rem`–`0.6rem` gap, `0.35rem 0.5rem` link padding, `0.85rem` font size, `white-space: nowrap`) and responsive `.user-badge-name` ellipsis truncation (`max-width: 120px` under `1280px`) so `Impostazioni ▾` fits cleanly in `IT` without clipping, switching to a clean hamburger (`☰`) slide-down drawer on screens `<= 960px`. Both the desktop **Directory ▾** dropdown and mobile drawer order **`Subjects`** (`/subjects`) 1st and **`Employees`** (`/employees`) 2nd, followed by `Classrooms`, `Students`, and `Stage Host Companies`.
- **Global Back to Top Button (`templates/base.html`)**: Pure HTML/CSS/vanilla JS floating `#back-to-top` (`↑`) button (zero new crates) fixed in the bottom-right corner (`bottom: 24px; right: 24px; z-index: 900;`) with a compact `40px × 40px` footprint to avoid interfering with sticky table `ACTIONS` buttons. Starts hidden (`opacity: 0; pointer-events: none`), fades in after scrolling past `300px`, smoothly scrolls back to the top on click (respecting `prefers-reduced-motion`), carries bilingual `Back to top` / `Torna su` tooltips and `aria-label`, and is excluded from print/PDF output via `@media print { #back-to-top { display: none !important; } }`.
- **Global Dismissible Flash / Toast Notification Banners (`templates/base.html`, `templates/security.html`)**: Pure HTML/CSS/vanilla JS mechanism (zero new crates) giving status notification banners (`.alert-success`, `.alert-error`, `.alert-warning`, `.alert-info`) a flex-row layout (`display: flex; align-items: center; justify-content: space-between; gap: 12px;`) with a subtle, borderless `.alert-close` (`×`) button inheriting banner text color and bilingual `Close` / `Chiudi` tooltips and `aria-label` (from `<html data-close-label="...">`). A shared `DOMContentLoaded` enhancer automatically injects `.alert-close` into server-rendered flash banners—and the upgraded `showAlert(...)` helper renders it for dynamic client-side banners—while skipping static inline note/hint boxes (`role="note"`, `data-alert-static="1"` such as `enforce_2fa_notice`, `#reports-warnings`, and persistent course/modal hint boxes). Clicking `×` fades the banner out smoothly (`opacity: 0; transition: opacity 0.2s ease;`) before removing one-shot banners or clearing reusable alert containers, strips one-shot URL flash query parameters (`saved`, `msg`, `policy_saved`, `lang_saved`, `recovery_left`, `reset`) via `window.history.replaceState(...)` so dismissed banners do not reappear on refresh, and hides banners and close buttons under `@media print`.
- **Full-Width Directory & Course Student Tables (Modal Forms + Inline Actions)**:
  - **Employees & Staff (`templates/employees.html`, `src/routes/employees.rs`)**: Removed the permanent left-hand Add Employee sidebar so the table spans 100% width with no horizontal scrolling; **`+ Add Employee`** (`+ Aggiungi Dipendente`) in the top header bar opens the add form in a native `<dialog>` modal, now including the same scrollable **`Qualified Subjects`** (`subject_ids`) checklist between **Holds corporate office** and **Assigned Units (UF)** (resetting unchecked on open) backed by transactional `employee_subjects` inserts inside `POST /api/employees` (`CreateEmployee.subject_ids`). `QUALIFIED SUBJECTS` pills wrap compactly (`flex-wrap: wrap; gap: 4px;`), and `ACTIONS` lays out **`Email`**, **`Edit`**, and **`Delete`** inline on a single horizontal row (sticky on the right on narrow viewports via `.emp-actions-col`), matching the Students button palette.
  - **Directory → Students (`templates/students.html`) & Course → Students (`templates/course_students.html`)**: Removed permanent side-by-side add/enroll form columns so both tables span 100% width; moved **Add Student**, **Enroll from Directory**, and **CSV Import** into top header modal buttons. Both tables use the standardized inline **`Email`**, **`Edit`**, and **`Delete` / `Remove`** action row (sticky on the right on narrow viewports), disabling **Email** when `email` is blank and logging all student sends (`POST /api/students/{id}/email` and `POST /courses/{id}/print/email`) to `email_logs` with `recipient_type = 'student'`.
  - **Directory → Stage Host Companies (`templates/host_companies.html`)**: Relocated from **Settings → School** into the **Directory ▾** menu (`/host-companies`, with `/school` dedicated to organization settings plus a quick link to `/host-companies`). Replaced the old left-hand sidebar form with a 100%-width `.emp-table`, top header **`+ Add Host Company`** (`+ Aggiungi Azienda Ospitante`) modal (`#add-hc-dialog`), **`EMAIL`** (with missing-email badge when blank) and **`PHONE`** columns, and sticky-right inline **`Email`**, **`Edit`** (`Modifica`, `#edit-hc-dialog` submitting to `POST /api/host-companies/{id}/edit` with full `audit_logs` snapshots), and **`Delete`** actions matching Staff and Students. Outbound emails (`POST /api/host-companies/{id}/email`) send via `lettre` and log to `email_logs` with `recipient_type = 'host_company'`. All modal labels and row fields are wired safely through HTML `data-*` attributes (`#hc-i18n` + `dataset`) with zero Askama `{{ ... }}` interpolations inside `<script>` tags, preventing inline JS quote/newline escaping issues across `IT` and `EN`.
  - **Settings → Users (`templates/users.html`)**: Full-width table displaying optional **`EMAIL`** (unique when non-empty, with a subtle `(no email)` / `(nessuna email)` indicator highlighting accounts unable to use self-service password recovery), mobile **`PHONE`** (ready for future SMS/WhatsApp integration), and a compact **`2FA`** status badge (`On`/`Off` — `Attiva`/`Disattiva`), with inline sticky **`Edit`** (`Modifica`), password reset, Enable/Disable, and Delete actions. Clicking **Edit** opens `#edit-user-dialog` (`POST /api/users/{id}/edit`, `PUT /api/users/{id}`, `POST /users/{id}/edit`) pre-filled with `username`, `full_name`, `role`, optional `preferred_language` (`Default` / `Italiano` / `English`), `email`, `phone`, an optional **New Password** field (leaving it blank keeps the existing password), and—when `totp_enabled = TRUE`—an admin **`Reset 2FA`** (`Reimposta 2FA`) button (`POST /api/users/{id}/reset-2fa`).
- **Unified Course Page Shell (`[ Calendar | Matrix ]`), Confirmation Modals & Delete Safeguards**:
  - **Shared Outer Shell (`templates/partials/course_header.html`, `course_banners.html`, `course_bottom_accordions.html`, `course_shared_modals.html`, `course_shared_scripts.html`, `load_course_shell_context` in `src/routes/pages.rs`)**: Both **Calendar View** (`/courses/{id}`) and **Matrix View** (`/courses/{id}/matrix`) share the exact same Course Header Card (`← Back to Courses`, KPI strip, progress bar, primary toolbar, and **`[ Calendar | Matrix ]`** segmented view switcher hydrated to preserve the displayed month across switches), HTMX header partial (`/courses/{id}/partials/header?view=calendar|matrix`), shared scheduling/bulk modals (`window.CourseShell`), and collapsible bottom accordions (**Course Subjects**, **Enrolled Students**, **Stage Host Companies**). Matrix inline cell saves dispatch `matrixCellChanged` (updating the header & subjects accordion without disturbing grid cursor focus), while bulk/toolbar actions dispatch `scheduleChanged` (refreshing both views live).
  - **Assigned Subjects Two-Column Picker (`templates/index.html`, `templates/partials/edit_course_modal.html`, `templates/base.html`)**: Uses a strict two-column CSS Grid (`minmax(0, 1fr) 96px`) keeping wrapping subject names/tags on the left and fixed-width hours inputs aligned on the right, with a live summary badge (`X selected · Yh / Zh`) and non-blocking amber mismatch indicator.
  - **Standardized Custom Modals & Pre-Delete Usage Validation (`409 Conflict`)**: All destructive or bulk-scheduling prompts—**Auto-Distribute** (`#auto-distribute-dialog`), **Delete Lesson** (`#delete-lesson-dialog`, replacing `window.confirm()` across both Calendar/Matrix context menus and Day Modal rows using native `<dialog>.showModal()` top-layer stacking), **Delete Subject** (`#delete-subject-dialog`), **Delete Employee** (`#delete-employee-dialog`), and **Clear Entire Course Calendar** (`#clear-calendar-dialog`)—share one consistent native `<dialog>` shell. `DELETE /api/subjects/{id}` (`src/routes/subjects.rs`) checks `course_subjects`, `schedule_entries`, and `employee_subjects` in one transactional `COUNT(*)` query, and `DELETE /api/employees/{id}` (`src/routes/employees.rs`) checks `schedule_entries`; any non-zero usage aborts with HTTP `409 Conflict` (`AppError::Conflict`) and bilingual usage counts, surfaced client-side via `apiRequest` (`err.status === 409`) inside styled `#cannot-delete-subject-dialog` / `#cannot-delete-employee-dialog` alert modals with a single **Close** button.
- **3-State Client-Side Directory Table Sorting (`initSortableTables` in `templates/base.html`)**: Snapshots each table's initial `<tbody>` row order (`initialRows`) once on page load and wires clickable `.sortable-th` headers with muted neutral (`↕`), ascending (`▲`), and descending (`▼`) indicators + `aria-sort` cycling cleanly through **Ascending → Descending → Default server order** via locale-aware `localeCompare`. Enabled on **Employees** (`Name`, `Employment Type`, `Type / Role`), **Subjects** (`Name`), **Students** (`Name`), and **Stage Host Companies** (`Company Name`), and preserved automatically in filtered CSV exports.
- **Course Toolbar, Day Modal, Duplicate Guard & Shared Context Menu**: Grouped single-row course toolbar (**Auto-Distribute**, **`[ Calendar | Matrix ]`**, **Students (N)**, **Schedule Tools ▾**, **Export ▾** including **Export iCal (.ics)** via `POST /courses/{id}/email-ical`, **Clear / Delete ▾**), clickable Month/Year jump popovers, 3-line lesson chips (`Time → Subject → Teacher`), persistent non-dismissible over-scheduling alert banner, live missing-instructor warnings, contextual `?` help links in complex modals, and a shared day/lesson quick-action context menu (`⋯` / right-click).
  - **Schedule Day Modal UI Refactor (`#day-modal`, `templates/partials/schedule_day_modal.html`, `templates/base.html`)**: Switched each scheduled-lesson card (`.day-lesson-card`) from a cramped horizontal row to a vertical flex layout (`flex-direction: column; gap: 0.5rem`, wider `640px` max dialog width) with full-width lesson details on top (`.day-lesson-info`) and a dedicated bottom action bar (`.day-lesson-actions` using `flex-wrap: wrap` + `white-space: nowrap` on **Edit / Swap / Shift / Replace / Delete**) to eliminate right-edge clipping and horizontal scrollbars.
  - **Exact-Match Duplicate Lesson Guard (Frontend + Backend)**: Inside the shared `#day-modal` (used on both Course Calendar and Matrix View), comparing (`lesson_date`, `start_time`, `end_time`, `subject_id`, `employee_id`, `classroom_id`) against existing lessons on the open date suppresses false-positive self-clash warnings (`#sched-conflict-banner`), disables `#sched-submit-btn`, and displays an amber flex notice (`#sched-duplicate-banner`) with an inline `16×16` SVG circle-info icon until any field changes. Server-side `POST /api/schedule` enforces the same exact-match check and rejects duplicate submissions with HTTP `409 Conflict`.
  - **Shared Context Menu, Swap Classroom, Swap Date & Delete Lesson (`templates/partials/day_context_menu.html`, `templates/partials/course_shared_modals.html`, `templates/partials/course_shared_scripts.html`, `templates/base.html`)**: Extracted `#day-menu-anchor` / `#day-context-menu` and shared popover positioning + keyboard helpers (`openSharedDayContextMenuPopover`, `closeSharedDayContextMenuPopover`, `bindSharedDayContextMenuKeyboard`) for reuse across both Course Calendar and Matrix View. Includes:
    - **`Swap Classroom`** (`#day-ctx-swap-room-btn` → `#swap-classroom-dialog`, exposed via `window.CourseShell.openSwapClassroomModal`) and **`Swap Date`** (`#day-ctx-swap-date-btn` directly below it → `#swap-date-dialog`, exposed via `window.CourseShell.openSwapDateModal`), both also available on every scheduled lesson card inside the **Schedule for [date]** day modal. Each modal renders a read-only current lesson summary, candidate selector, clear empty-state alert (disabling confirmation when no eligible candidate exists), live `⇄` exchange preview, and refreshes both Calendar and Matrix views via `scheduleChanged`.
    - **`Replace Teacher / Tutor` Qualification Filter & Soft Warning (`#replace-employee-dialog`)**: Uses `bulkEmployeesData` to append `(Not qualified)` / `(Non abilitato)` to unqualified options in `To Employee *` when a specific subject is selected, adds a one-click **`Only show qualified teachers`** (`#re-only-qualified`) checkbox directly beneath `To Employee *`, and displays a non-blocking amber warning banner (`#re-qual-warning`) inside the Preview card whenever the backend preview reports `unqualified_subjects`.
    - Destructive **`Delete lesson`** (`Elimina lezione`) action with confirmation modal (`#delete-lesson-dialog`) calling `DELETE /api/schedule/{id}` and refreshing the active view (HTMX `scheduleChanged` + green flash banner on Calendar; `refreshMatrixGridInPlace()` updating affected cell hours, row/column `TOT HRS`, and top summary badges while preserving active month/filter state on Matrix View).
  - **Global `after_lesson_save` Setting (`school_settings.after_lesson_save`)**: Stored in PostgreSQL (`'close_modal' | 'advance_time' | 'keep_open'`, default `'close_modal'`, idempotently migrated via `ensure_school_settings_columns`, audited on update), passed to `#day-modal` via `data-after-save`, and handled in vanilla JS/HTMX on save (`close_modal` closes the dialog and displays the dismissible top success banner; `advance_time` advances `Start Time` → previous `End Time` preserving duration capped at `23:59` and re-checks availability/conflicts; `keep_open` clears `Notes` and suppresses `#sched-conflict-banner` until any time/subject/instructor/classroom input is edited).
- **Consistent `dd-mm-yyyy` Date Handling**: Custom `dd-mm-yyyy` display/parser controls paired with native calendar pickers ensure Italian date formatting even on `en-US` browsers.
- **Reports & Analytics**:
  - **Reports & Overview (`/reports`, `templates/reports.html`)**: Live KPI cards, compact client-side **Report Section Selector** bar (`.rep-section-selector.no-print`, zero new crates) with three checked-by-default checkboxes (**Warnings & Health Checks**, **Course Progress**, **Teacher & Subject Breakdown**) plus an **All** reset button—vanilla JS toggles `.rep-section-hidden` (`display: none !important;`) so unchecked sections are excluded both on-screen and under `@media print` (showing a subtle centered notice if all three are unchecked, and auto-revealing Warnings if the top Warnings KPI card is clicked)—alongside the filterable Course Progress table, tabbed **By Teacher** (expandable per-course breakdown) & **By Subject** views, UTF-8 BOM CSV exports (`/reports/export/courses.csv`, `/reports/export/teachers.csv`), and print styles.
  - **Shared Directory Print / PDF Pipeline (`templates/base.html` across `/employees`, `/students`, `/host-companies`, `/classrooms`, `/subjects`)**: Extends `initDirectoryTableTools()` (pure HTML/CSS/vanilla JS, zero new crates) across all five Directory/Catalog tables:
    - Reuses active client-side search row filtering (`tr[hidden] { display: none !important; }`) so **Print / PDF** outputs only currently visible matching rows.
    - Adds a **Columns** (`Colonne`) popover toggling `.print-hide-col` (`display: none !important;`) per data column (keeping at least one column visible; `ACTIONS` is always excluded in print).
    - Injects a print-only `.dir-print-header` (refreshed on click and `beforeprint`) displaying the localized page title, generated `dd-mm-yyyy HH:MM` timestamp, and active filter/record count summary.
    - Applies clean `@media print` pagination (`thead { display: table-header-group; }`, `tr { page-break-inside: avoid; break-inside: avoid; }`, crisp table borders) while automatically hiding top navigation, `.no-print` page headers/`+ Add ...` buttons, `.dir-toolbar`, modals, alerts, and `.emp-actions-col`.
  - **Directory CSV Import with Preview (`POST /students/import`, `POST /staff/import`, `templates/partials/csv_import_modal.html`)**: `ADMIN`-only (`403` for non-admins) two-step bulk import modal opened from **`Import CSV`** next to **`Export CSV`** in `.dir-toolbar.no-print` on both `/students` and `/employees`. Uses a shared RFC-4180 client-side parser (`window.parseCsvText` in `templates/base.html`) handling UTF-8 with or without BOM and auto-detecting `,` and `;` delimiters, displaying a preview table flagging duplicate emails (amber, against existing records and in-file duplicates) and missing required fields (red) before committing inside a single PostgreSQL transaction, skipping invalid/duplicate rows, logging an `IMPORT` entry in `audit_logs`, and showing a dismissible summary banner.
  - **Read-Only Audit Log Viewer (`GET /settings/audit-logs`, `src/audit.rs`, `templates/admin_audit_log.html`)**: `ADMIN`-only (`403 Forbidden` for non-admins, with `/admin/audit-log` kept as a backward-compatible alias), querying the latest **200** `audit_logs` rows per page ordered by timestamp descending, with server-side date-range (`From`/`To`), user, action, and entity filters, shared client-side instant search (`data-dir-toolbar="audit-logs-table"`), live count badge, expandable JSON before/after snapshots, and filtered UTF-8 BOM CSV export (`audit_logs_YYYY-MM-DD.csv`). All filter/toolbar controls hide under `@media print`.
  - **Pure-Rust RFC 5545 iCal (`.ics`) Export, Consolidated Modal & Email Dispatch (`src/ical.rs`, `src/email.rs`, `templates/base.html`)**:
    - **RFC 5545 Generator (`src/ical.rs`)**: Authenticated download routes `GET /courses/{id}/export.ics`, `GET /staff/{id}/export.ics`, `GET /students/{id}/export.ics`, and `GET /schedule/export.ics` (honoring active Master Calendar filters) generate standards-compliant `.ics` files in pure Rust (zero new crates) with strict CRLF (`\r\n`) endings, `,`/`;`/`\`/newline escaping, UTF-8–safe 75-octet line folding, an embedded `VTIMEZONE` for `Europe/Rome` (`DTSTART;TZID=Europe/Rome` / `DTEND;TZID=Europe/Rome`), stable `UID:lesson-<id>@<host>`, `DTSTAMP` (UTC), `SUMMARY`, `LOCATION`, and localized `DESCRIPTION`.
    - **Consolidated `.ics` UI & Shared Modal (`templates/base.html`)**: On **Staff** (`templates/employees.html`), **Students** (`templates/students.html`), and **Employee Hours / Staffing** (`templates/employee_hours.html`, dedicated right-aligned `ACTIONS` column with `colspan="7"` on expanded detail rows), each row displays a **single compact `.ics` button** (replacing separate download/email row buttons to keep the sticky `ACTIONS` column narrow and prevent overlap). Clicking `.ics` triggers a delegated handler (`event.stopPropagation()` on accordion rows) reading safe `data-*` attributes (`data-name`, `data-email`, `data-download-url`, `data-email-url`) to open one shared `#ical-options-dialog` (`class="no-print"`, hidden in `@media print`) offering **Download `.ics`** and **Send via Email** (displaying `to: <email>` or disabling the button with `No email address on file` when blank).
    - **Individual iCal Email Routes (`ADMIN`-only)**: `POST /staff/{id}/email-ical` and `POST /students/{id}/email-ical` (`403 Forbidden` for non-admins) generate the recipient's `.ics` in memory, send it via `email::send_email_with_attachments` (`Content-Type: text/calendar; charset=utf-8`, filename `schedule_<name>.ics`), record the delivery in `email_logs` (`recipient_type = 'staff_ical'` / `'student_ical'`) and `audit_logs` (`EMAIL_ICAL`), and redirect back with a dismissible `#ical-flash-banner` status alert.
    - **Optional `.ics` Attachment in Batch PDF Schedule Emails**: Both the Course Print **Send Email** modal (`POST /courses/{id}/print/email`) and the Master Calendar teacher email modal (`POST /master-calendar/email-staff`) include a checked-by-default **Include `.ics` calendar file** (`attach_ical`) toggle that attaches each recipient's personalized `.ics` alongside the A4 PDF in a single multipart email.
  - **Staffing (`/staffing`) & Employee Hours (`/employees/hours`)**: Subject coverage alerts, deduplicated shared-subject KPIs, utilization bars, dedicated right-aligned `ACTIONS` column for per-staff `.ics` export (hidden in print), and CSV/print exports.
- **Spreadsheet Matrix View & Print (`/courses/{id}/matrix`, `/courses/{id}/matrix/print`)**:
  - Horizontal monthly scheduling grid (`1–31`, sticky `TOT HRS` column and totals footer) built directly on `schedule_entries`, switchable between **Staff** (`Personale`) and **Subject** (`Materia`) rows with independent `show_subject` / `show_teacher` subtitle toggles, `hide_empty` filtering, inline numeric input + **Quick-Fill** mode, **Add Teacher Row** (`Group by: Teacher`) and **Add Subject Row** (`Group by: Subject`, revealing hidden rows or inserting new rows even when `Hide subjects without hours` is checked), and per-course `localStorage` persistence (`matrix_prefs_{id}`, `matrix_print_prefs_{id}`).
  - **Shared Schedule Day Modal, Empty-Row Scheduling & Live Availability Parity (`templates/partials/schedule_day_modal.html`, `templates/partials/slot_collision_modal.html`, `templates/partials/day_context_menu.html`, `src/routes/matrix.rs`)**: Reuses the Course Calendar's **`Schedule for [date]`**, **Slot Collision**, and **Context Menu** partials directly inside `templates/course_matrix.html` with full `subjects` (falling back to all catalog `subjects` / `GET /api/subjects` when `course_subjects` is empty), `employees`, `classrooms`, and `after_lesson_save` context from `course_matrix_page`, plus per-cell lesson metadata (`entry_count`, `entry_id`, `entry_subject_id`, `entry_employee_id`, `entry_summary`) returned both on SSR and from `upsert_matrix_cell`. Empty-state rows (`#matrix-empty-row`, `#matrix-filter-empty-row`) render individual `td.matrix-empty-day-td[data-date]` cells behind a `pointer-events: none` viewport-centered `#matrix-empty-overlay` inside `.matrix-grid-stage`, enabling double-clicks directly under any day column before and after horizontal scrolling (alongside day header click/dblclick, `TOT HRS` footer dblclick, and populated cell dblclick). Inside `#day-modal`, Matrix View and Course Calendar both call the shared `window.populateScheduleModalAvailabilitySelects` helper (`templates/base.html`, localized via `avail.*` attributes on `#day-modal`) backed by `/api/availability`'s `subject_id -> employee` qualification mapping (`teaches_subject`), grouping **`Qualified for Selected Subject`** (`★ Qualified`) above **`Other Employees`** (`(Other subject)`) with live busy warnings (`⚠`) on modal open, Subject `change`, and Start/End Time `input`/`change`. Supports Add, Edit, Swap, Shift, Replace Teacher, Delete, exact-duplicate guard, and all three `after_lesson_save` modes while refreshing cells, row/column `TOT HRS`, grand total, and top `Total / Scheduled / Remaining` badges in place (`refreshMatrixGridInPlace`) without losing active month/filter state.
  - **Multi-Subject Teacher Grouping, `Show subject` Toggle & State Sync (`src/routes/matrix.rs`, `templates/course_matrix.html`)**: Under `Group by: Teacher`, `build_teacher_subject_options` renders **`All subjects (N)`** (`value="0"`, `selected`) by default whenever a teacher has 2+ distinct subjects scheduled in the displayed month, listing each subject with its monthly hours for client-side drill-down filtering (`applyTeacherRowSubjectFilter`) and subject-scoped cell editing (`upsert_matrix_cell`) alongside per-day subject breakdown tooltips. The `<select class="matrix-secondary-select">` uses `autocomplete="off"`, unchecking **`Show subject`** hides the row dropdown via `.matrix-table.hide-subtitles` and resets any filtered row back to `All subjects (N)`, `refreshMatrixGridInPlace(notifyHeader, resetSubjectFilters)` resets rows to `All subjects (N)` immediately after `Auto-Distribute` / bulk `scheduleChanged` events, and `courseDefaultsUpdated` formats `daily_hours` via `fmtMatrixHours` so `Quick-Fill (Xh)` stays consistent before and after reload.
  - **Matrix Print, Filtered CSV & Email Dispatch (`/courses/{id}/matrix/print`, `/matrix/print/csv`, `/matrix/print/email`)**: Opens in the **same browser tab** (returning via **← Back to Matrix**) with a standardized **two-row auto-apply toolbar**, `Last Course Month` shortcut, optional per-month page breaks, clean fixed **A4** scaling (`Landscape` / `Portrait`), and action buttons matching Print Calendar (**`[ Send Email ] [ Print / PDF ] [ Download CSV ] [ ← Back to Matrix ]`**). `GET /courses/{id}/matrix/print/csv` exports the active filtered matrix (UTF-8 BOM, RFC 4180, day columns `1..31`, row `TOT HRS`, bottom totals row) as `matrix-<course-slug>-<YYYY-MM>-to-<YYYY-MM>.csv`; `POST /courses/{id}/matrix/print/email` reuses `load_course_email_recipients` and `email::send_html_email_with_attachments` (multipart alternative inline-styled HTML matrix tables + plain text + `.csv` + optional `.ics`), logging deliveries in `email_logs` and auditing `EMAIL_COURSE_MATRIX`.
- **Master Calendar & Wall Print Poster (`/calendar`, `/calendar/print`)**:
  - **Two Layouts (`layout=grid|holland`)**: classic 7-column **Standard Grid** (`Griglia Standard`, default `A4 landscape`) and vertical two-column **Holland Calendar** (`Calendario Olandese`, days `1–16` left, `17–31` right, red Sundays/holidays, default `A4 portrait`).
  - **Entry Display Order (`entry_order=subject_first|staff_first`)**: swaps `Time & Subject / Classroom & Staff` (`Ora e Materia / Aula e Personale`) with `Time & Staff / Classroom & Subject` (`Ora e Personale / Aula e Materia`) consistently across both layouts.
  - **Adaptive Course Name Cards**: renders 3-row cards (with Course Name on Row 1) under **All Courses**, and compact 2-row cards when filtered to a single course.
  - **Dense Multi-Course & Single-Course Print Controls**: **Compact Mode** (`compact=1`, tight 1-line color-coded chips), **1 page per course** (`page_per_course=1`, rendering one self-contained A4 sheet per active course with `break-after: page` for classroom-door posting), and **Single-Course Boosted Typography** (`.single-course-boost`, automatically enlarging lesson text and day badges when `page_per_course=1` or single-course scope is active and `compact=0`, fitting cleanly on 1 A4 page in both Holland Portrait and Grid Landscape).
  - **Unified Print Workflow & Clean A4 Scaling**: **Print Poster** opens in the **same browser tab** (returning via **← Master Calendar**) with a standardized **two-row auto-apply dark toolbar**, unified **Staff** / **Personale** terminology, `localStorage` preference persistence (`master_calendar_prefs`), and clean fixed **A4** `@page` rules (`margin: 8mm`). Because ISO A4/A3/A2/A1 share the identical $1:\sqrt{2}$ aspect ratio, large wall posters print crisply by choosing **A3 / A2 / A1** and **Fit to page** in the browser/OS print dialog.
- **Course Print Preview & Filtered CSV (`/courses/{id}/print`, `/api/courses/{id}/export/csv`)**:
  - Opens in the **same browser tab** from the Course Calendar toolbar (returning via **← Back to Calendar**) with clean fixed **A4** `@page` sizing (`margin: 10mm`), organization header, and signature lines.
  - **Two-Row Auto-Apply Toolbar & Persistence**: Row 1 provides **View Mode** (`All` continuous table with full `dd-mm-yyyy` dates across multi-month ranges vs. `Group by month` with monthly headings and lesson/hour subtotals), **From / To** Month & Year range (including `Last Course Month`), **Subject**, and **Staff** filters; Row 2 shows the document title and **Send Email**, **Print / Save as PDF**, **Download CSV**, and **← Back to Calendar** actions. Every control auto-applies on `change` (no Apply button), persists per course in `localStorage` (`course_print_prefs_{id}`), and keeps URL query params authoritative.
  - **Single-Month `All` View & Balanced Day-Number Sizing**: Whenever `From` and `To` resolve to the same month and year (including via `Last Course Month`) while View Mode is **`All`**, both `templates/course_print.html` and `src/pdf.rs` automatically display the selected month/year badge in the Course Header card and print only the standalone **day number** in the `DATE` column instead of the full `DD-MM-YYYY` date. Standalone day numbers across both **`Group by month`** and single-month **`All`** views use a balanced, toned-down font size (`0.96rem` screen / `11px` print / `8.5pt` PDF) so they remain easy to scan without overpowering the row text.
  - **Dynamic Column Hiding & Header Metadata**: In both `templates/course_print.html` and `src/pdf.rs`, filtering to a specific **Staff** member hides the redundant `STAFF` (`PERSONALE`) column and displays the teacher's name in the Course Header card / PDF header; filtering to a specific **Subject** hides the redundant `SUBJECT` (`MATERIA`) column and displays the subject name in the header; filtering by both hides both columns and displays both in the header. Table `colspan` values (`trailing_colspan` in HTML) and exact `190.0 mm` column widths (`PdfColumnSpec` in `src/pdf.rs`) adapt dynamically so all month subtotal and grand total rows remain crisply aligned.
  - **Terminology & CSV Alignment**: Uses unified **`STAFF`** (`PERSONALE` in `IT`) column headers and passes active `from_month`, `from_year`, `to_month`, `to_year`, `subject_id`, and `staff_id` filters to both displayed lesson counts/totals and the UTF-8 BOM CSV download.
- **Built-in Email & Pure-Rust PDF Utility (Phases 1–3)**:
  - **Optional SMTP Configuration (`.env` / `src/email.rs`)**: Reads `SMTP_HOST`, `SMTP_PORT` (default `587`), `SMTP_USER`, `SMTP_PASS`, and `SMTP_FROM` via `SmtpConfig::from_env()`. The application starts cleanly even if SMTP is unconfigured and surfaces a clear bilingual warning when an email action is attempted.
  - **Pure-Rust In-Memory PDF Generator (`src/pdf.rs`)**: Built with `printpdf 0.7`, generating multi-page A4 course schedules (`All`, single-month `All`, and `Group by month` modes with balanced `8.5pt` standalone day numbers, dynamic Staff/Subject column hiding, and header filter lines) and monthly teacher schedules directly into `Vec<u8>` in memory with zero temporary files and zero external binaries (no Chromium, no `weasyprint`, no `wkhtmltopdf`), preserving the minimal Docker runtime image.
  - **Staff Contacts & One-Click Teacher Schedule Email**: Optional `email` and mobile `phone` columns on `employees` (displayed with missing-email indicators and an inline **`✉ Email`** button on `/employees`), paired with **Email Schedule** (`POST /master-calendar/email-staff`) on `/calendar/print` whenever filtered to a single staff member.
  - **Unified Student Roster, Multi-Recipient `Send Email` Modal & Email Logs**: `/courses/{id}/students` manages `course_students` (`full_name`, `email`, `phone`, add/edit/delete + comma/semicolon CSV import) unified seamlessly with `enrollments JOIN students`. On Row 2 of `/courses/{id}/print`, a single **`Send Email`** (`Invia Email`) button opens a unified modal (`POST /courses/{id}/print/email`) with three recipient sections—**Students** (**Select All / None**, disabled `(no email)` rows), **Staff** (**Select All / None**, automatically pre-checking the currently filtered teacher), and optional **Additional / Test Email** (single or comma-separated addresses)—plus a live **`Send (N)`** counter. On submit, the backend generates the filtered A4 PDF once in memory, sends individual emails via `lettre` (never exposing addresses across recipients and deduplicating repeated addresses), and logs every attempt in `email_logs` with `recipient_type` (`student`, `staff`, or `test`), viewable under the read-only **Email Logs** page (`GET /settings/email-logs`, with `/admin/email-logs` alias and an ADMIN-only `POST /settings/smtp-test` SMTP Health Check).
- **Built-in Bilingual Manual (`/help`)**: Complete `IT` and `EN` operational manual with 13-section TOC (including Email & PDF workflows), modal deep-link anchors, 6-step Recommended Setup Order, and print-to-PDF layout.

---

## 7. Security, Access Control & Disaster Recovery

- **Authentication, Sessions & Per-User Language Preference**: Argon2 password hashing (`src/auth.rs`), 256-bit cryptographically random session tokens stored in PostgreSQL (`sessions`), `HttpOnly; SameSite=Lax` cookies (`Secure` enabled in production via `COOKIE_SECURE=true`), and automatic expired-session cleanup on startup. On successful authentication in both `POST /login` and `POST /login/2fa`, if `users.preferred_language` is `'it'` or `'en'`, the response appends `Set-Cookie: lang=<code>` so the user lands directly in their chosen language (overriding any previous browser cookie, while the header `IT | EN` toggle remains available in-session). Users can update their preference at `/settings/security` (`POST /settings/security/language`, immediately setting or clearing the `lang` cookie), and administrators can also set it in the **Edit User** modal (`Settings → Users`).
- **Role-Based Access Control**:
  - `STAFF` & `ADMIN`: Operational access to courses, calendars, directory, staffing, reports, and self-service **Change Password** (`/account/password`, verifying the current password hash while keeping the session active).
  - `ADMIN` only: User management (`/users`, `/api/users/*`, including inline **Edit** modal for `username`, `role`, `email`, `phone`, and optional password update, plus **Enable / Disable** accounts with immediate session revocation and disabled-login blocking) and Database Backup & Restore (`/admin/backup-restore`, `/admin/backup`, `/admin/restore`). Non-admin requests receive `403 Forbidden`.
- **Self-Service Forgot Password Recovery (`password_reset_tokens`)**:
  - The `/login` page includes a **`Forgot password?`** / **`Password dimenticata?`** link leading to `GET/POST /forgot-password`.
  - **Anti-Enumeration**: Accepting either a `username` or an `email` address, `POST /forgot-password` always returns the same generic confirmation message regardless of whether an active account with an email matched, avoiding account enumeration.
  - **Cryptographic Single-Use Tokens**: When an active user with a valid email matches, the backend generates a cryptographically random 32-byte token (64 hex chars), invalidates any prior unused tokens for that user, and stores **only its SHA-256 hash** (pure-Rust FIPS 180-4 implementation in `src/auth.rs`, zero new crates) in `password_reset_tokens` with a **30-minute expiration** (`expires_at`).
  - **Email Delivery & Logging**: Sends a bilingual reset link (`/reset-password?token=<raw_token>`, using `APP_BASE_URL` when configured or falling back to request `X-Forwarded-Proto` / `Host` headers) via `lettre` and logs the outcome in `email_logs` with `recipient_type = 'password_reset'`.
  - **Reset Validation & Audit**: `GET/POST /reset-password` hashes the submitted token and verifies `token_hash` match, `expires_at > NOW()`, and `used_at IS NULL` inside a transaction; on success it updates `users.password_hash` with Argon2, sets `used_at = NOW()`, revokes active sessions for that user, records the password reset in `audit_logs`, and redirects to `/login?reset=1`. Invalid or expired links show a clear bilingual error with a link back to `/forgot-password`.
- **Optional TOTP Two-Factor Authentication (`src/totp.rs`, `user_recovery_codes`, `pending_2fa_sessions`)**:
  - **Pure-Rust TOTP & QR SVG (Zero New Crates)**: `src/totp.rs` implements RFC 2104 HMAC-SHA1, RFC 4648 Base32, RFC 6238 6-digit TOTP (30-second window, ±1 step skew, constant-time comparison), `XXXX-XXXX` recovery code generation, and ISO/IEC 18004 Error-Correction-M QR code SVG data-URI rendering (`data:image/svg+xml;base64,...`) without adding external dependencies.
  - **User Security Page (`/settings/security`)**: Accessible from **Settings ▾ → Security / 2FA** and the top-right user badge. Enabling 2FA generates a pending 160-bit Base32 secret, renders the scannable QR code + manual key, and requires verifying a 6-digit code before setting `totp_enabled = TRUE`, `totp_confirmed_at = NOW()`, storing SHA-256 hashes of **8 one-time recovery codes** in `user_recovery_codes`, and displaying the plaintext codes once. Enabled accounts can **Regenerate Recovery Codes** (requires current password or 6-digit TOTP code) and **Disable 2FA** (requires current password plus a current TOTP or recovery code).
  - **Two-Step Login Session Gating (`/login` → `/login/2fa`)**: When `totp_enabled = TRUE`, `POST /login` validates credentials but **does not** create a `sessions` row or `cs_session` cookie. Instead, it writes a SHA-256 hashed 5-minute token to `pending_2fa_sessions`, sets a short-lived `HttpOnly; SameSite=Lax` `cs_pending_2fa` cookie, and redirects to `GET /login/2fa`. Only after `POST /login/2fa` verifies a valid 6-digit TOTP code or an unused single-use recovery code (marking `used_at = NOW()` inside a transaction so reuse fails) does the server delete the pending 2FA session, clear `cs_pending_2fa`, and issue the real authenticated `cs_session` cookie (redirecting to `/?recovery_left=N` with a subtle remaining-codes banner when a recovery code was used).
  - **Admin Escape Hatch & Audit Logging**: Admins can clear a locked-out user's `totp_secret`, `totp_enabled`, `totp_confirmed_at`, `user_recovery_codes`, and `pending_2fa_sessions` via **Reset 2FA** (`POST /api/users/{id}/reset-2fa`) inside the Edit User modal. All lifecycle events are recorded in `audit_logs` (`2FA_ENABLE`, `2FA_DISABLE`, `2FA_RECOVERY_USED`, `2FA_RECOVERY_REGEN`, `2FA_RESET`), with `audit.rs` stripping any `secret`/`token`/`password` keys from JSON snapshots.
- **In-Memory Authentication Rate Limiter (`src/auth.rs`, `AppState`)**:
  - **Zero-Dependency Sliding Window**: Implemented as `AuthRateLimiter` backed by `Arc<Mutex<HashMap<String, Vec<Instant>>>>` in `AppState`, with stale buckets pruned periodically by the hourly background cleanup task (`spawn_expired_token_cleanup_task`) and on each check.
  - **Protected Endpoints & Thresholds**:
    - `POST /login` and `POST /login/2fa`: max **10 attempts per 5 minutes** per client IP (configurable via `RATE_LIMIT_LOGIN_MAX` / `RATE_LIMIT_LOGIN_WINDOW_SECS`); IP counters are cleared upon successful authentication.
    - `POST /forgot-password`: max **5 requests per 15 minutes** per client IP and per submitted identifier/email (configurable via `RATE_LIMIT_FORGOT_MAX` / `RATE_LIMIT_FORGOT_WINDOW_SECS`) to prevent email abuse.
  - **Client IP Resolution & Response**: Extracts the client IP from `X-Forwarded-For` (first hop) or `X-Real-IP` behind Nginx before falling back to `Option<Extension<ConnectInfo<SocketAddr>>>` (via `into_make_service_with_connect_info::<SocketAddr>()`) or `"unknown"`. When a threshold is exceeded, the server returns HTTP `429 Too Many Requests` with a bilingual notice rendered directly on the form and logs a `WARN` event without plaintext passwords.
- **Superuser-Only `enforce_admin_2fa` Policy (`school_settings.enforce_admin_2fa`)**:
  - **Database Migration**: Adds `enforce_admin_2fa BOOLEAN NOT NULL DEFAULT FALSE` to `school_settings` (in `db/init.sql` and idempotently on startup) so TOTP 2FA remains optional by default.
  - **Strict Server-Side & UI Gate**: Access to view and modify the policy is restricted exclusively to `username.eq_ignore_ascii_case("alfredo.ardito")` (`AuthUser::is_superuser()`). The toggle card on `templates/security.html` is hidden for all other `ADMIN` and `STAFF` accounts, and `POST /settings/security/enforce-admin-2fa` returns `403 Forbidden` for any non-superuser request.
  - **Enforcement & Audit Trail**: When `enforce_admin_2fa == true`, any `ADMIN` user without `totp_enabled` is redirected on login and by `require_auth` middleware to `/settings/security?enforce_2fa=1` (with `/api/*` returning `403` and HTMX requests receiving `HX-Redirect`) until TOTP 2FA enrollment is completed, while `/settings/security*` remains accessible so enrollment or policy updates are never blocked. Every toggle change is recorded in `audit_logs`.
- **Database Backup & Restore Guardrails (`src/routes/backup.rs`)**:
  - **On-Demand Backup (`POST /admin/backup`)**: Streams `pg_dump --no-owner --no-acl --format=plain` directly into `gzip -c` via OS pipes (zero temp files, zero shell interpolation), returning `application/gzip` (`course_scheduler_backup_YYYY-MM-DD_HH-MM.sql.gz`) with `Cache-Control: no-store`.
  - **Safe Restore (`POST /admin/restore`)**: Enforces `ADMIN` role, parses `multipart/form-data` uploads (`.sql.gz` or `.sql`, up to 100 MiB) with zero extra dependencies, requires typing uppercase `RESTORE`, validates archive decompression before touching the database, saves an automatic pre-restore `.sql.gz` safety snapshot, executes `psql --single-transaction -v ON_ERROR_STOP=1` (atomic rollback on any SQL error), and recycles pooled connections so the app stays online without restarting.

---

## 8. Route & API Summary

| Area | Endpoints |
| :--- | :--- |
| **Health & Static** | `GET /health`, `GET /static/{*path}`, `GET/POST /lang/{code}` |
| **Auth & Account** | `GET/POST /login`, `GET/POST /login/2fa`, `POST /logout`, `GET/POST /forgot-password`, `GET/POST /reset-password`, `GET/POST /account/password`, `GET /settings/security`, `POST /settings/security/language`, `POST /settings/security/enforce-admin-2fa`, `POST /settings/security/2fa/{start,confirm,cancel,regenerate-codes,disable}` |
| **Admin Users, Backup, Audit & Email Logs** | `GET /users`, `POST /users/{id}/edit`, `GET/POST /api/users`, `PUT/DELETE /api/users/{id}`, `POST /api/users/{id}/edit`, `POST /api/users/{id}/reset-password`, `POST /api/users/{id}/reset-2fa`, `POST/PATCH /api/users/{id}/status`, `GET /admin/backup-restore`, `GET/POST /admin/backup`, `POST /admin/restore`, `GET /settings/audit-logs` (+ `/admin/audit-log` alias), `GET /settings/audit-logs/export.csv`, `GET /settings/email-logs` (+ `/admin/email-logs` alias), `POST /settings/smtp-test` |
| **Pages & Print Views** | `GET /`, `GET /courses`, `GET /courses/{id}`, `GET /courses/{id}/students`, `GET /courses/{id}/matrix`, `GET /courses/{id}/matrix/print`, `GET /courses/{id}/print`, `GET /calendar`, `GET /calendar/print`, `GET /staffing`, `GET /reports`, `GET /employees`, `GET /employees/hours`, `GET /subjects`, `GET /classrooms`, `GET /students`, `GET /host-companies`, `GET /holidays`, `GET /school`, `GET /help` |
| **HTMX Partials** | `GET /courses/{id}/partials/{header,calendar,subjects,enrollments,host-companies}`, `GET /calendar/partials/grid` |
| **Course, Email, Cloning, iCal & Schedule APIs** | CRUD `/api/courses`, `POST /courses/{id}/clone`, `/api/courses/{id}/{projected-end-date,enrollments,host-companies,subjects,scheduled-employees,auto-distribute,export/csv}`, `GET /courses/{id}/export.ics`, `POST /courses/{id}/email-ical`, `GET /staff/{id}/export.ics`, `GET /students/{id}/export.ics`, `GET /schedule/export.ics`, `POST /staff/{id}/email-ical`, `POST /students/{id}/email-ical`, CRUD `/api/courses/{id}/students` + `/import-csv`, `POST /api/students/{id}/email`, `POST /api/host-companies/{id}/email`, `POST /courses/{id}/print/email`, `GET /courses/{id}/matrix/print/csv`, `POST /courses/{id}/matrix/print/email`, `POST /master-calendar/email-staff`, `/api/courses/{id}/matrix/cell`, `/api/courses/{id}/schedule/{bulk,shift-start,shift-block,delete-range,update-times,replace-employee}`, `GET/POST /api/schedule`, `PUT/DELETE /api/schedule/{id}`, `GET /api/schedule/check-conflicts`, `GET /api/schedule/{id}/{swap-classroom-candidates,swap-date-candidates}`, `POST /api/schedule/{swap,swap-classroom,swap-date,shift}`, `POST /lessons/{swap-classroom,swap-date}`, `GET /api/availability` |
| **Directory, Bulk Import & Export APIs** | CRUD `/api/{employees,subjects,classrooms,students,holidays,school,host-companies}`, `POST /students/import`, `POST /staff/import`, `POST /api/host-companies/{id}/edit`, `GET /employees/hours/export.csv`, `GET /reports/export/{courses,teachers}.csv` |

---

## 9. Deployment & Maintenance

Full production instructions (behind Nginx Proxy Manager with Let's Encrypt HTTPS, loopback-only container binding, `./persist/pgdata` persistence, and 30-day `cron` backup rotation via `./backup.sh`) are documented in [DEPLOY.md](DEPLOY.md).

### Docker Compose Environment Separation (`docker-compose.dev.yml` / `docker-compose.prod.yml`)
Compose definitions are split cleanly by environment:
- **`docker-compose.dev.yml`**: Starts only the local PostgreSQL 16 container (`scheduler_db` with `./persist/pgdata`) while the Rust app runs locally via `cargo run --offline`.
- **`docker-compose.prod.yml`**: Runs the full production stack (`scheduler_db` + `scheduler_app`). The `scheduler_app` service loads `env_file: [.env]` (in addition to explicit `environment:` overrides) so `SMTP_*` and `APP_BASE_URL` are injected into the container for self-service password resets and PDF email delivery.

Set `COMPOSE_FILE` in each environment's `.env` so plain `docker compose up -d` always targets the intended stack safely:
```env
# Development machine (.env)
COMPOSE_FILE=docker-compose.dev.yml

# Production server (.env)
COMPOSE_FILE=docker-compose.prod.yml
```

### Health Check Endpoint (`GET /health`) & Docker `HEALTHCHECK`
- **Unauthenticated JSON Health Probe & Centralized Versioning (`src/main.rs`)**: `GET /health` executes a lightweight `SELECT 1` against the PostgreSQL pool and returns `200 OK` with `{"status":"ok","db":"connected","version":"<CARGO_PKG_VERSION>"}` when healthy, or `503 Service Unavailable` with `{"status":"error","db":"unreachable","version":"<CARGO_PKG_VERSION>"}` if PostgreSQL is unreachable. Application versioning uses `Cargo.toml` (`1.2.0`) as the single source of truth via `pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");` and is exposed to all Askama templates (`templates/base.html` footer badge, `templates/help.html`, and `templates/login.html`) via `tr.app_version()`. Successful probes produce zero `INFO`-level log noise (failures log only at `debug`).
- **Docker Container Monitoring (`docker-compose.prod.yml`)**: `scheduler_app` defines an automated container `healthcheck` polling `/health` every 30s (`test: ["CMD-SHELL", "curl -fsS http://127.0.0.1:3000/health || exit 1"]`, `interval: 30s`, `timeout: 5s`, `retries: 3`).

### Optional SMTP & App URL Environment Variables (`.env`)
To enable built-in PDF emailing (teacher schedules, test PDFs, bulk student sends) and self-service password reset links, set these optional variables in `.env` (also listed in `.env.example`):
```env
SMTP_HOST=smtp.example.com
SMTP_PORT=587
SMTP_USER=segreteria@didatticaweb.it
SMTP_PASS=<smtp_password>
SMTP_FROM=segreteria@didatticaweb.it
APP_BASE_URL=https://scheduler.example.com
```
If `SMTP_HOST` or `SMTP_FROM` is omitted, the server still boots cleanly and logs that SMTP is not configured. `APP_BASE_URL` is optional and sets the canonical public base URL used to construct absolute `/reset-password?token=...` links in production (falling back to request `X-Forwarded-Proto` / `Host` headers when omitted).

### Local Verification Commands
```bash
# Offline compile check (0 errors, 0 warnings)
cargo check --offline && cargo build --offline

# Start local PostgreSQL 16 container (uses COMPOSE_FILE=docker-compose.dev.yml from .env) and application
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

---

## 10. Changelog

### December 30, 2026 (`v1.2.0`)
- **Swap Classroom (`Scambia Aula`)**: Added atomic `POST /api/schedule/swap-classroom` (`POST /lessons/swap-classroom`) and `GET /api/schedule/{id}/swap-classroom-candidates` endpoints with deterministic `FOR UPDATE OF se` locking, `SWAP_CLASSROOM` audit logging, shared `#swap-classroom-dialog` modal (live `Room A ⇄ Room B` preview and empty-state notice), and context-menu + Day Modal triggers in both **Calendar View** and **Matrix View**.
- **Swap Date (`Scambia Data`)**: Added atomic `POST /api/schedule/swap-date` (`POST /lessons/swap-date`) and `GET /api/schedule/{id}/swap-date-candidates` endpoints exchanging only `lesson_date`, `start_time`, `end_time`, and `hours_count` between two lessons in the same course (keeping each teacher attached to their own subject, classroom, and notes), with `SWAP_DATE` audit logging, shared `#swap-date-dialog` modal (live `DD-MM-YYYY ⇄ DD-MM-YYYY` preview and empty-state notice), and menu items directly below **Swap Classroom** in both Calendar and Matrix views.
- **Replace Teacher / Tutor — Subject Qualification Filter & Soft Warning**: Extended `ReplaceEmployeeResponse` and `POST /api/courses/{id}/schedule/replace-employee` to verify `employee_subjects` for matched lessons without blocking emergency substitutions; added `(Not qualified)` / `(Non abilitato)` option labels, an **`Only show qualified teachers`** (`#re-only-qualified`) filter checkbox, and a soft amber warning banner (`#re-qual-warning`) inside the Preview box.
- **Documentation & Setup Guide**: Created root `README.md` with verified Docker Compose and local Cargo setup instructions, aligned `.env.example` with all runtime environment variables using generic placeholders, and updated bilingual `templates/help.html` (`IT` / `EN`) and `docs/TECHNICAL_REPORT.md`.
