# Course & Timetable Scheduler — Development Conventions

- **Tech Stack**: Rust (Axum 0.8 + SQLx 0.8 + Askama 0.12 + HTMX + PostgreSQL 16). Keep offline-buildable (`cargo check --offline && cargo build --offline` with 0 errors and 0 warnings).
- **Bilingual Support (`IT` / `EN`)**: All user-facing strings belong in `src/i18n.rs`. Keep all user-visible dates formatted as Italian `dd-mm-yyyy` (`format_date_it` / `formatDateIt`), while keeping ISO `YYYY-MM-DD` internally for PostgreSQL, API JSON, URL parameters, and `<input type="date">`.
- **User Manual Maintenance**: Whenever a user-facing feature is added or changed, update both the Italian (`IT`) and English (`EN`) sections of `templates/help.html` so `/help` stays accurate.
- **Data Persistence & Secrets**: Never commit `.env` or anything inside `./persist/` (`./persist/pgdata/` and `./persist/backups/`).
