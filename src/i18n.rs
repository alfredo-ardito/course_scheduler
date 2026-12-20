use axum::{
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue},
    middleware::Next,
    response::{IntoResponse, Redirect, Response},
    routing::get,
    Router,
};
use chrono::{NaiveDate, Weekday};
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::{models::SessionType, AppState};

pub const LANG_COOKIE_NAME: &str = "lang";
const LANG_COOKIE_MAX_AGE_SECS: i64 = 365 * 86_400;

/// Format a `NaiveDate` in Italian `dd-mm-yyyy` display format.
pub fn format_date_it(date: NaiveDate) -> String {
    date.format("%d-%m-%Y").to_string()
}

/// Convert an ISO `YYYY-MM-DD` string into `dd-mm-yyyy`, safely returning the original if unparseable.
pub fn format_date_str_it(s: &str) -> String {
    let trimmed = s.trim();
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        format_date_it(d)
    } else {
        s.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    It,
    En,
}

impl Lang {
    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim().to_ascii_lowercase().as_str() {
            "it" => Some(Self::It),
            "en" => Some(Self::En),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::It => "it",
            Self::En => "en",
        }
    }

    pub fn is_it(self) -> bool {
        self == Self::It
    }

    pub fn is_en(self) -> bool {
        self == Self::En
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MonthOption {
    pub num: u32,
    pub name: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct I18n {
    pub lang: Lang,
}

impl I18n {
    pub fn new(lang: Lang) -> Self {
        Self { lang }
    }

    pub fn code(&self) -> &'static str {
        self.lang.code()
    }

    pub fn is_it(&self) -> bool {
        self.lang.is_it()
    }

    pub fn is_en(&self) -> bool {
        self.lang.is_en()
    }

    pub fn format_date_str(&self, s: &str) -> String {
        format_date_str_it(s)
    }

    pub fn month_name(&self, month: u32) -> &'static str {
        match (self.lang, month) {
            (Lang::It, 1) => "Gennaio",
            (Lang::It, 2) => "Febbraio",
            (Lang::It, 3) => "Marzo",
            (Lang::It, 4) => "Aprile",
            (Lang::It, 5) => "Maggio",
            (Lang::It, 6) => "Giugno",
            (Lang::It, 7) => "Luglio",
            (Lang::It, 8) => "Agosto",
            (Lang::It, 9) => "Settembre",
            (Lang::It, 10) => "Ottobre",
            (Lang::It, 11) => "Novembre",
            (Lang::It, 12) => "Dicembre",
            (Lang::En, 1) => "January",
            (Lang::En, 2) => "February",
            (Lang::En, 3) => "March",
            (Lang::En, 4) => "April",
            (Lang::En, 5) => "May",
            (Lang::En, 6) => "June",
            (Lang::En, 7) => "July",
            (Lang::En, 8) => "August",
            (Lang::En, 9) => "September",
            (Lang::En, 10) => "October",
            (Lang::En, 11) => "November",
            (Lang::En, 12) => "December",
            _ => "",
        }
    }

    pub fn month_options(&self) -> Vec<MonthOption> {
        (1..=12)
            .map(|num| MonthOption {
                num,
                name: self.month_name(num),
            })
            .collect()
    }

    pub fn weekday_short(&self, w: Weekday) -> &'static str {
        match (self.lang, w) {
            (Lang::It, Weekday::Mon) => "Lun",
            (Lang::It, Weekday::Tue) => "Mar",
            (Lang::It, Weekday::Wed) => "Mer",
            (Lang::It, Weekday::Thu) => "Gio",
            (Lang::It, Weekday::Fri) => "Ven",
            (Lang::It, Weekday::Sat) => "Sab",
            (Lang::It, Weekday::Sun) => "Dom",
            (Lang::En, Weekday::Mon) => "Mon",
            (Lang::En, Weekday::Tue) => "Tue",
            (Lang::En, Weekday::Wed) => "Wed",
            (Lang::En, Weekday::Thu) => "Thu",
            (Lang::En, Weekday::Fri) => "Fri",
            (Lang::En, Weekday::Sat) => "Sat",
            (Lang::En, Weekday::Sun) => "Sun",
        }
    }

    pub fn format_weekdays(&self, weekdays: &[i32]) -> String {
        let mut sorted: Vec<i32> = weekdays.to_vec();
        sorted.sort_unstable();
        sorted.dedup();

        if sorted == [1, 2, 3, 4, 5] {
            return match self.lang {
                Lang::It => "Lun–Ven".to_string(),
                Lang::En => "Mon–Fri".to_string(),
            };
        }
        if sorted == [1, 2, 3, 4, 5, 6, 7] {
            return match self.lang {
                Lang::It => "Lun–Dom".to_string(),
                Lang::En => "Mon–Sun".to_string(),
            };
        }

        sorted
            .into_iter()
            .filter_map(|d| match (self.lang, d) {
                (Lang::It, 1) => Some("Lun"),
                (Lang::It, 2) => Some("Mar"),
                (Lang::It, 3) => Some("Mer"),
                (Lang::It, 4) => Some("Gio"),
                (Lang::It, 5) => Some("Ven"),
                (Lang::It, 6) => Some("Sab"),
                (Lang::It, 7) => Some("Dom"),
                (Lang::En, 1) => Some("Mon"),
                (Lang::En, 2) => Some("Tue"),
                (Lang::En, 3) => Some("Wed"),
                (Lang::En, 4) => Some("Thu"),
                (Lang::En, 5) => Some("Fri"),
                (Lang::En, 6) => Some("Sat"),
                (Lang::En, 7) => Some("Sun"),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn session_label(&self, st: SessionType) -> &'static str {
        match (self.lang, st) {
            (Lang::It, SessionType::Morning) => "Mattina",
            (Lang::It, SessionType::Afternoon) => "Pomeriggio",
            (Lang::En, SessionType::Morning) => "Morning",
            (Lang::En, SessionType::Afternoon) => "Afternoon",
        }
    }

    pub fn track_tag(
        &self,
        name: &str,
        parent_course_id: Option<i64>,
        session: SessionType,
    ) -> &'static str {
        if parent_course_id.is_none() {
            return match self.lang {
                Lang::It => "Corso Principale",
                Lang::En => "Main Course",
            };
        }
        let lower = name.to_lowercase();
        if lower.contains("orientamento") {
            "Orientamento"
        } else if lower.contains("start-up") || lower.contains("startup") {
            "Start-Up"
        } else if session == SessionType::Afternoon {
            match self.lang {
                Lang::It => "Percorso Pomeridiano",
                Lang::En => "Afternoon Track",
            }
        } else {
            match self.lang {
                Lang::It => "Percorso Collegato",
                Lang::En => "Linked Track",
            }
        }
    }

    pub fn missing_teacher_warning(&self, subject_name: &str, remaining: Decimal) -> String {
        match self.lang {
            Lang::It => format!(
                "La materia '{subject_name}' non ha docenti qualificati assegnati; {remaining:.2}h non ancora pianificate."
            ),
            Lang::En => format!(
                "Subject '{subject_name}' has no qualified employees assigned; {remaining:.2}h left unplaced."
            ),
        }
    }

    pub fn swap_same_entry_err(&self) -> String {
        match self.lang {
            Lang::It => "Seleziona due lezioni diverse da scambiare.".to_string(),
            Lang::En => "Please select two different lessons to swap.".to_string(),
        }
    }

    pub fn shift_same_entry_err(&self) -> String {
        match self.lang {
            Lang::It => "Seleziona una lezione di destinazione diversa per lo slittamento.".to_string(),
            Lang::En => "Please select a different target lesson to shift to.".to_string(),
        }
    }

    pub fn shift_same_course_err(&self) -> String {
        match self.lang {
            Lang::It => "Lo slittamento è consentito solo tra lezioni dello stesso corso.".to_string(),
            Lang::En => "Shift is only supported between lessons belonging to the same course.".to_string(),
        }
    }

    pub fn shift_block_days_range_err(&self) -> String {
        match self.lang {
            Lang::It => "I giorni di spostamento devono essere diversi da zero e compresi tra -365 e 365.".to_string(),
            Lang::En => "shift_days must be non-zero and between -365 and 365.".to_string(),
        }
    }

    pub fn shift_block_no_entries_err(&self, from_date: &str) -> String {
        match self.lang {
            Lang::It => format!("Nessuna lezione corrispondente trovata dal {from_date} in poi."),
            Lang::En => format!("No matching lessons found on or after {from_date}."),
        }
    }

    pub fn delete_range_filter_required_err(&self) -> String {
        match self.lang {
            Lang::It => "Seleziona almeno un filtro (materia, data inizio, data fine o docente) prima di eliminare.".to_string(),
            Lang::En => "Select at least one filter (subject, from date, to date, or employee) before deleting.".to_string(),
        }
    }

    pub fn delete_range_dates_order_err(&self) -> String {
        match self.lang {
            Lang::It => "La data fine deve essere uguale o successiva alla data inizio.".to_string(),
            Lang::En => "To date must be on or after from date.".to_string(),
        }
    }

    pub fn delete_range_no_entries_err(&self) -> String {
        match self.lang {
            Lang::It => "Nessuna lezione corrisponde ai filtri selezionati.".to_string(),
            Lang::En => "No lessons match the selected filters.".to_string(),
        }
    }

    pub fn swap_not_found_err(&self, id: i64) -> String {
        match self.lang {
            Lang::It => format!("Lezione {id} non trovata."),
            Lang::En => format!("Schedule entry {id} not found."),
        }
    }

    pub fn swap_holiday_err(&self, date: &str, holiday: &str) -> String {
        match self.lang {
            Lang::It => format!(
                "Impossibile scambiare: il {date} è un giorno festivo ({holiday})."
            ),
            Lang::En => format!("Cannot swap: {date} is a holiday ({holiday})."),
        }
    }

    pub fn swap_employee_conflict_err(
        &self,
        emp: &str,
        date: &str,
        course: &str,
        room: &str,
        window: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Conflitto docente: {emp} è già impegnato il {date} ({window}) nel corso '{course}' ({room})."
            ),
            Lang::En => format!(
                "Employee conflict: {emp} is already scheduled on {date} ({window}) for '{course}' in {room}."
            ),
        }
    }

    pub fn swap_classroom_conflict_err(
        &self,
        room: &str,
        date: &str,
        course: &str,
        window: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Conflitto aula: '{room}' è già occupata il {date} ({window}) dal corso '{course}'."
            ),
            Lang::En => format!(
                "Classroom conflict: '{room}' is already booked on {date} ({window}) by '{course}'."
            ),
        }
    }

    pub fn swap_course_conflict_err(
        &self,
        course: &str,
        date: &str,
        subject: &str,
        window: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Conflitto corso: '{course}' ha già la lezione '{subject}' il {date} ({window})."
            ),
            Lang::En => format!(
                "Course conflict: '{course}' already has '{subject}' scheduled on {date} ({window})."
            ),
        }
    }

    pub fn auto_distribute_reason(
        &self,
        subjects_hours_match: bool,
        has_remaining: bool,
        has_classroom: bool,
        subjects_required: Decimal,
        total_hours: Decimal,
    ) -> String {
        if !subjects_hours_match {
            match self.lang {
                Lang::It => format!(
                    "Il totale ore delle materie ({subjects_required}h) deve corrispondere alle ore totali del corso ({total_hours}h)."
                ),
                Lang::En => format!(
                    "Total subject hours ({subjects_required}h) must match course total hours ({total_hours}h)."
                ),
            }
        } else if !has_remaining {
            match self.lang {
                Lang::It => "Tutte le ore del corso sono già pianificate.".to_string(),
                Lang::En => "All course hours are already scheduled.".to_string(),
            }
        } else if !has_classroom {
            match self.lang {
                Lang::It => "Assegna prima un'aula predefinita al corso.".to_string(),
                Lang::En => "Assign a default classroom to this course first.".to_string(),
            }
        } else {
            match self.lang {
                Lang::It => "Distribuisci automaticamente le ore residue delle materie nel calendario.".to_string(),
                Lang::En => "Automatically distribute remaining subject hours across the calendar.".to_string(),
            }
        }
    }

    pub fn t(&self, key: &str) -> &'static str {
        let it = self.lang == Lang::It;
        match key {
            // App & Navigation
            "app.title" => if it { "Gestione Corsi e Orari" } else { "Course & Timetable Scheduler" },
            "app.brand" => if it { "Gestione Corsi" } else { "Course Scheduler" },
            "nav.courses" => if it { "Corsi" } else { "Courses" },
            "nav.calendar" => if it { "Calendario Generale" } else { "Master Calendar" },
            "nav.staffing" => if it { "Copertura Docenti" } else { "Staffing" },
            "nav.employees" => if it { "Personale" } else { "Employees" },
            "nav.subjects" => if it { "Materie" } else { "Subjects" },
            "nav.classrooms" => if it { "Aule" } else { "Classrooms" },
            "nav.students" => if it { "Allievi" } else { "Students" },
            "nav.holidays" => if it { "Festività" } else { "Holidays" },
            "nav.school" => if it { "Ente" } else { "School" },
            "nav.users" => if it { "Utenti" } else { "Users" },
            "nav.logout" => if it { "Esci" } else { "Logout" },
            "nav.admin_badge" => "Admin",

            // Common Buttons & Labels
            "common.save" => if it { "Salva" } else { "Save" },
            "common.save_changes" => if it { "Salva Modifiche" } else { "Save Changes" },
            "common.cancel" => if it { "Annulla" } else { "Cancel" },
            "common.close" => if it { "Chiudi" } else { "Close" },
            "common.edit" => if it { "Modifica" } else { "Edit" },
            "common.delete" => if it { "Elimina" } else { "Delete" },
            "common.remove" => if it { "Rimuovi" } else { "Remove" },
            "common.unlink" => if it { "Scollega" } else { "Unlink" },
            "common.add" => if it { "Aggiungi" } else { "Add" },
            "common.actions" => if it { "Azioni" } else { "Actions" },
            "common.name" => if it { "Nome" } else { "Name" },
            "common.description" => if it { "Descrizione" } else { "Description" },
            "common.notes" => if it { "Note" } else { "Notes" },
            "common.email" => "Email",
            "common.phone" => if it { "Telefono" } else { "Phone" },
            "common.category" => if it { "Categoria" } else { "Category" },
            "common.status" => if it { "Stato" } else { "Status" },
            "common.unassigned" => if it { "Non assegnata" } else { "Unassigned" },
            "common.morning" => if it { "Mattina" } else { "Morning" },
            "common.afternoon" => if it { "Pomeriggio" } else { "Afternoon" },
            "common.all" => if it { "Tutti" } else { "All" },
            "common.prev" => if it { "Prec" } else { "Prev" },
            "common.next" => if it { "Succ" } else { "Next" },
            "common.show" => if it { "Mostra" } else { "Show" },
            "common.hide" => if it { "Nascondi" } else { "Hide" },
            "common.hours" => if it { "Ore" } else { "Hours" },
            "common.total" => if it { "Totale" } else { "Total" },
            "common.required" => if it { "Previste" } else { "Required" },
            "common.scheduled" => if it { "Pianificate" } else { "Scheduled" },
            "common.remaining" => if it { "Residue" } else { "Remaining" },
            "common.left" => if it { "residue" } else { "left" },
            "common.classroom" => if it { "Aula" } else { "Classroom" },
            "common.stage" => "Stage",
            "common.yes" => if it { "Sì" } else { "Yes" },
            "common.no" => "No",
            "common.you" => if it { "Tu" } else { "You" },
            "common.missing" => if it { "mancanti" } else { "missing" },
            "common.every_year" => if it { "Ogni anno" } else { "Every year" },
            "common.seats" => if it { "posti" } else { "seats" },
            "common.cap" => if it { "cap." } else { "cap." },
            "common.loading" => if it { "Caricamento..." } else { "Loading..." },

            // Weekdays
            "wd.mon" => if it { "Lun" } else { "Mon" },
            "wd.tue" => if it { "Mar" } else { "Tue" },
            "wd.wed" => if it { "Mer" } else { "Wed" },
            "wd.thu" => if it { "Gio" } else { "Thu" },
            "wd.fri" => if it { "Ven" } else { "Fri" },
            "wd.sat" => if it { "Sab" } else { "Sat" },
            "wd.sun" => if it { "Dom" } else { "Sun" },
            "wd_n.mon" => if it { "L" } else { "M" },
            "wd_n.tue" => if it { "M" } else { "T" },
            "wd_n.wed" => if it { "M" } else { "W" },
            "wd_n.thu" => if it { "G" } else { "T" },
            "wd_n.fri" => if it { "V" } else { "F" },
            "wd_n.sat" => "S",
            "wd_n.sun" => if it { "D" } else { "S" },

            // Login
            "login.title" => if it { "Accedi" } else { "Sign In" },
            "login.subtitle" => if it { "Accedi per gestire corsi e calendari" } else { "Sign in to manage courses & timetables" },
            "login.username" => if it { "Nome utente" } else { "Username" },
            "login.password" => "Password",
            "login.submit" => if it { "Accedi" } else { "Sign In" },
            "login.err_empty" => if it { "Inserisci sia nome utente che password." } else { "Please enter both username and password." },
            "login.err_invalid" => if it { "Nome utente o password non validi." } else { "Invalid username or password." },
            "login.err_internal" => if it { "Errore interno durante l'accesso. Riprova." } else { "Internal error during sign-in. Please try again." },

            // Dashboard (/)
            "dash.title" => if it { "Dashboard Corsi" } else { "Courses Dashboard" },
            "dash.subtitle" => if it { "Raggruppati per progetto formativo — monitora ore pianificate, data fine stimata e apri i calendari interattivi." } else { "Grouped by training project — track scheduled hours, projected end dates, and open interactive timetables." },
            "dash.staffing_btn" => if it { "Copertura Docenti" } else { "Course Staffing" },
            "dash.new_course" => if it { "+ Nuovo Corso" } else { "+ New Course" },
            "dash.empty_title" => if it { "Nessun corso pianificato" } else { "No courses scheduled yet" },
            "dash.empty_desc" => if it { "Crea il primo corso per iniziare a pianificare docenti e aule." } else { "Create your first course to start scheduling instructors and classrooms." },
            "dash.create_first" => if it { "+ Crea Corso" } else { "+ Create Course" },
            "dash.open_calendar" => if it { "Apri Calendario" } else { "Open Calendar" },
            "dash.schedule" => if it { "Orario" } else { "Schedule" },
            "dash.classroom_stage" => if it { "Aula / Stage" } else { "Classroom / Stage" },
            "dash.days" => if it { "Giorni" } else { "Days" },
            "dash.start_date" => if it { "Data Inizio" } else { "Start Date" },
            "dash.projected_end" => if it { "Fine Stimata" } else { "Projected End" },
            "dash.other_courses" => if it { "Altri Corsi / Autonomi" } else { "Other / Standalone Courses" },
            "dash.combined" => if it { "complessive" } else { "combined" },
            "dash.main_tracks_prefix" => if it { "1 Principale ·" } else { "1 Main ·" },
            "dash.tracks_suffix" => if it { "Percorsi" } else { "Track(s)" },
            "dash.courses_word" => if it { "corsi" } else { "course(s)" },
            "dash.projects_word" => if it { "progetti" } else { "project(s)" },
            "dash.showing" => if it { "Mostrati" } else { "Showing" },
            "dash.across" => if it { "in" } else { "across" },

            // Course Create / Edit Modals
            "course.create_title" => if it { "Crea Nuovo Corso" } else { "Create New Course" },
            "course.edit_title" => if it { "Modifica Corso" } else { "Edit Course" },
            "course.edit_note" => if it { "La modifica dei parametri predefiniti mantiene intatte le lezioni già pianificate." } else { "Updating course defaults will keep all already-scheduled lessons intact." },
            "course.name" => if it { "Nome Corso" } else { "Course Name" },
            "course.total_hours" => if it { "Ore Totali" } else { "Total Hours" },
            "course.classroom_hours" => if it { "Ore Aula" } else { "Classroom Hours" },
            "course.stage_hours" => if it { "Ore Stage" } else { "Stage Hours" },
            "course.daily_hours" => if it { "Ore Giornaliere" } else { "Daily Hours" },
            "course.start_date" => if it { "Data Inizio" } else { "Start Date" },
            "course.daily_start_time" => if it { "Ora Inizio Giornaliera" } else { "Daily Start Time" },
            "course.session_type" => if it { "Fascia Oraria" } else { "Session Type" },
            "course.default_classroom" => if it { "Aula Predefinita" } else { "Default Classroom" },
            "course.parent_course" => if it { "Corso Principale (opzionale)" } else { "Parent Course (optional)" },
            "course.parent_none" => if it { "— Corso Principale / Autonomo —" } else { "— Main / Standalone Course —" },
            "course.accent_color" => if it { "Colore Accento" } else { "Accent Color" },
            "course.active_weekdays" => if it { "Giorni Attivi" } else { "Active Weekdays" },
            "course.create_submit" => if it { "Crea Corso" } else { "Create Course" },

            // Course Calendar (/courses/{id})
            "cal.back_to_courses" => if it { "Torna ai Corsi" } else { "Back to Courses" },
            "cal.edit_course" => if it { "Modifica Corso" } else { "Edit Course" },
            "cal.default_slot" => if it { "Fascia predefinita" } else { "Default slot" },
            "cal.start" => if it { "Inizio" } else { "Start" },
            "cal.active" => if it { "Attivi" } else { "Active" },
            "cal.holidays_skipped" => if it { "festività saltate" } else { "holiday(s) skipped" },
            "cal.subjects_ready" => if it { "Pronto" } else { "Ready" },
            "cal.subjects_mismatch" => if it { "Non coincide" } else { "Mismatch" },
            "cal.scheduled_lessons" => if it { "lezioni pianificate" } else { "scheduled lesson(s)" },
            "cal.print_pdf" => if it { "Stampa / PDF" } else { "Print / PDF" },
            "cal.export_csv" => if it { "Esporta CSV" } else { "Export CSV" },
            "cal.fill_range" => if it { "Compila Intervallo" } else { "Fill Date Range" },
            "cal.auto_distribute" => if it { "Distribuisci Auto" } else { "Auto-Distribute" },
            "cal.clear_calendar" => if it { "Svuota Calendario" } else { "Clear Calendar" },
            "cal.missing_instructors_title" => if it { "Docenti qualificati mancanti — ore residue non pianificate:" } else { "Missing qualified instructor(s) — remaining unplaced:" },
            "cal.assign_in_employees" => if it { "Assegna in Personale" } else { "Assign in Employees" },
            "cal.legend_holiday" => if it { "Festività / Chiuso" } else { "Holiday / Closed" },
            "cal.legend_inactive" => if it { "Giorno non attivo" } else { "Non-active day" },
            "cal.legend_tap" => if it { "Clicca un giorno per pianificare o visualizzare le lezioni" } else { "Tap any day to schedule or view lessons" },
            "cal.start_badge" => if it { "Inizio" } else { "Start" },
            "cal.go" => if it { "Vai" } else { "Go" },
            "cal.select_month_year" => if it { "Seleziona mese e anno" } else { "Select month and year" },
            "cal.month_label" => if it { "Mese" } else { "Month" },
            "cal.year_label" => if it { "Anno" } else { "Year" },
            "cal.section_subjects" => if it { "Materie del Corso" } else { "Course Subjects" },
            "cal.section_students" => if it { "Allievi Iscritti" } else { "Enrolled Students" },
            "cal.section_companies" => if it { "Aziende Ospitanti Stage" } else { "Stage Host Companies" },
            "cal.day_modal_title" => if it { "Pianifica Lezione" } else { "Schedule Lesson" },
            "cal.existing_lessons" => if it { "Lezioni Pianificate in Questo Giorno" } else { "Scheduled Lessons on This Day" },
            "cal.add_new_lesson" => if it { "Aggiungi Nuova Lezione" } else { "Add New Lesson" },
            "cal.start_time" => if it { "Ora Inizio" } else { "Start Time" },
            "cal.end_time" => if it { "Ora Fine" } else { "End Time" },
            "cal.subject_module" => if it { "Materia / Modulo" } else { "Subject / Module" },
            "cal.select_subject" => if it { "— Seleziona materia —" } else { "— Select subject —" },
            "cal.employee_live" => if it { "Docente / Personale (Disponibilità Live)" } else { "Employee / Instructor (Live Availability)" },
            "cal.classroom_live" => if it { "Aula (Disponibilità Live)" } else { "Classroom (Live Availability)" },
            "cal.notes_placeholder" => if it { "Argomento o note opzionali della lezione" } else { "Optional topic or session notes" },
            "cal.schedule_submit" => if it { "Pianifica Lezione" } else { "Schedule Lesson" },
            "cal.clear_title" => if it { "Svuotare l'Intero Calendario del Corso?" } else { "Clear Entire Course Calendar?" },
            "cal.clear_confirm" => if it { "Elimina Tutte le Lezioni" } else { "Delete All Lessons" },

            // Bulk Fill Modal
            "bulk.title" => if it { "Compila Intervallo di Date" } else { "Fill Date Range" },
            "bulk.desc" => if it { "Pianifica un blocco ripetitivo nei giorni selezionati. Le festività vengono sempre saltate." } else { "Schedule a repeating subject block across selected weekdays. Holidays are always skipped." },
            "bulk.end_date" => if it { "Data Fine" } else { "End Date" },
            "bulk.weekdays" => if it { "Giorni della Settimana" } else { "Weekdays" },
            "bulk.duration" => if it { "Durata (ore)" } else { "Duration (hours)" },
            "bulk.employee" => if it { "Docente / Personale" } else { "Employee / Instructor" },
            "bulk.select_employee" => if it { "— Seleziona docente —" } else { "— Select employee —" },
            "bulk.select_classroom" => if it { "— Seleziona aula —" } else { "— Select classroom —" },
            "bulk.notes_placeholder" => if it { "Etichetta opzionale per il blocco" } else { "Optional label for this repeating block" },
            "bulk.skip_conflicts" => if it { "Salta festività e giorni in conflitto (non interrompere l'intero blocco)" } else { "Skip holidays and conflicting days (don't fail the whole batch)" },

            // Course Partials (Subjects, Enrollments, Host Companies)
            "cs.add_subject" => if it { "Aggiungi Materia al Corso" } else { "Add Subject to Course" },
            "cs.select_subject" => if it { "— Seleziona materia —" } else { "— Select subject —" },
            "cs.required_hours" => if it { "Ore Previste" } else { "Required Hours" },
            "cs.link_btn" => if it { "Collega" } else { "Link" },
            "cs.all_linked" => if it { "Tutte le materie del catalogo sono già collegate a questo corso." } else { "All catalog subjects are already linked to this course." },
            "cs.empty" => if it { "Nessuna materia collegata a questo corso." } else { "No subjects linked to this course yet." },
            "enr.add_student" => if it { "Iscrivi Allievo" } else { "Enroll Student" },
            "enr.select_student" => if it { "— Seleziona allievo —" } else { "— Select student —" },
            "enr.enroll_btn" => if it { "Iscrivi" } else { "Enroll" },
            "enr.all_enrolled" => if it { "Tutti gli allievi sono già iscritti a questo corso." } else { "All students are already enrolled in this course." },
            "enr.empty" => if it { "Nessun allievo iscritto a questo corso." } else { "No students enrolled in this course yet." },
            "enr.student" => if it { "Allievo" } else { "Student" },
            "hc.add_company" => if it { "Collega Azienda Ospitante" } else { "Link Host Company" },
            "hc.select_company" => if it { "— Seleziona azienda —" } else { "— Select company —" },
            "hc.max_slots" => if it { "Posti Max" } else { "Max Slots" },
            "hc.all_linked" => if it { "Tutte le aziende ospitanti sono già collegate a questo corso." } else { "All host companies are already linked to this course." },
            "hc.empty" => if it { "Nessuna azienda ospitante collegata a questo corso." } else { "No stage host companies linked to this course yet." },
            "hc.company" => if it { "Azienda" } else { "Company" },

            // Master Calendar (/calendar) & Poster (/calendar/print)
            "master.title" => if it { "Calendario Generale Scuola" } else { "Master School Calendar" },
            "master.subtitle" => if it { "Panoramica completa di tutti i corsi, aule e docenti. Clicca su una lezione per aprire il calendario del corso." } else { "School-wide view across all courses, classrooms, and instructors. Click any lesson chip to open its course calendar." },
            "master.print_poster" => if it { "Stampa Poster / PDF" } else { "Print Poster / PDF" },
            "master.course" => if it { "Corso" } else { "Course" },
            "master.all_courses" => if it { "Tutti i Corsi" } else { "All Courses" },
            "master.all_classrooms" => if it { "Tutte le Aule" } else { "All Classrooms" },
            "master.all_employees" => if it { "Tutto il Personale" } else { "All Employees" },
            "master.session" => if it { "Fascia" } else { "Session" },
            "master.all_sessions" => if it { "Tutte le Fasce" } else { "All Sessions" },
            "master.clear_filters" => if it { "Azzera Filtri" } else { "Clear Filters" },
            "master.legend_weekend" => "Weekend",
            "master.legend_click" => if it { "Clicca una lezione per aprire il corso" } else { "Click any lesson to open its course" },
            "master.lessons_word" => if it { "lezioni" } else { "lesson(s)" },
            "master.total_hours_across" => if it { "ore totali in" } else { "total hours across" },
            "master.active_days" => if it { "giorni attivi" } else { "active day(s)" },

            "poster.month" => if it { "Mese" } else { "Month" },
            "poster.scope" => if it { "Ambito / Corso" } else { "Scope / Course" },
            "poster.paper" => if it { "Formato Foglio" } else { "Paper Size" },
            "poster.orientation" => if it { "Orientamento" } else { "Orientation" },
            "poster.landscape" => if it { "Orizzontale" } else { "Landscape" },
            "poster.portrait" => if it { "Verticale" } else { "Portrait" },
            "poster.all_rooms" => if it { "Tutte le Aule" } else { "All Rooms" },
            "poster.all_staff" => if it { "Tutto il Personale" } else { "All Staff" },
            "poster.print_btn" => if it { "Stampa / Salva PDF" } else { "Print / Save as PDF" },
            "poster.back_master" => if it { "Calendario Generale" } else { "Master Calendar" },
            "poster.generated" => if it { "Generato il" } else { "Generated" },
            "poster.org_fallback" => if it { "Ente di Formazione" } else { "Training Organization" },

            // Course Print (/courses/{id}/print)
            "print.preview" => if it { "Anteprima di Stampa" } else { "Print Preview" },
            "print.download_csv" => if it { "Scarica CSV" } else { "Download CSV" },
            "print.back_calendar" => if it { "Torna al Calendario" } else { "Back to Calendar" },
            "print.doc_label" => if it { "Calendario Didattico" } else { "Teaching Timetable" },
            "print.scheduled_lessons" => if it { "Lezioni Pianificate" } else { "Scheduled Lessons" },
            "print.no_lessons" => if it { "Nessuna lezione ancora pianificata per questo corso." } else { "No lessons have been scheduled for this course yet." },
            "print.col_date" => if it { "Data" } else { "Date" },
            "print.col_day" => if it { "Giorno" } else { "Day" },
            "print.col_time" => if it { "Orario" } else { "Time" },
            "print.col_hours" => if it { "Ore" } else { "Hours" },
            "print.col_subject" => if it { "Materia" } else { "Subject" },
            "print.col_employee" => if it { "Docente / Tutor" } else { "Employee" },
            "print.total_lessons" => if it { "Totale Lezioni Pianificate" } else { "Total Scheduled Lessons" },
            "print.hours_by_subject" => if it { "Riepilogo Ore per Materia" } else { "Hours by Subject" },
            "print.no_subjects" => if it { "Nessuna materia collegata a questo corso." } else { "No subjects are linked to this course yet." },
            "print.legal_rep" => "Il Legale Rappresentante",
            "print.tutor" => "Il Tutor",
            "print.stamp_sig" => if it { "Timbro e Firma" } else { "Stamp & Signature" },
            "print.sig" => if it { "Firma" } else { "Signature" },

            // Staffing (/staffing)
            "staffing.title" => if it { "Copertura Docenti per Corso" } else { "Course Staffing & Teachers Overview" },
            "staffing.subtitle" => if it { "Visualizza le materie di ogni corso, i docenti qualificati assegnati e le eventuali carenze che bloccano la distribuzione automatica." } else { "See every course's subjects, qualified teachers assigned, and any staffing gaps blocking Auto-Distribute." },
            "staffing.manage_emp" => if it { "Gestisci Personale" } else { "Manage Employees" },
            "staffing.filter_all" => if it { "Tutti i Corsi" } else { "All Courses" },
            "staffing.filter_missing" => if it { "Solo Docenti Mancanti" } else { "Missing Teachers Only" },
            "staffing.all_staffed" => if it { "Tutti i corsi hanno copertura completa" } else { "All courses fully staffed" },
            "staffing.missing_summary_mid" => if it { "materie senza docente qualificato in" } else { "subject(s) missing a qualified teacher across" },
            "staffing.fully_staffed" => if it { "Copertura completa" } else { "Fully staffed" },
            "staffing.subjects_staffed" => if it { "materie coperte" } else { "subjects staffed" },
            "staffing.calendar_btn" => if it { "Calendario" } else { "Calendar" },
            "staffing.no_subjects" => if it { "Nessuna materia collegata a questo corso." } else { "No subjects linked to this course yet." },
            "staffing.qualified_teachers" => if it { "Docenti Qualificati" } else { "Qualified Teacher(s)" },
            "staffing.auto_stage_tutor" => if it { "Tutor Stage Automatico" } else { "Auto Stage Tutor" },
            "staffing.none_assigned" => if it { "Nessuno assegnato" } else { "None assigned" },
            "staffing.missing_badge" => if it { "Docente mancante" } else { "Missing teacher" },
            "staffing.assign_btn" => if it { "Assegna" } else { "Assign" },
            "staffing.staffed_badge" => if it { "Coperta" } else { "Staffed" },
            "staffing.empty_filtered_title" => if it { "Nessun docente mancante!" } else { "No missing teachers!" },
            "staffing.empty_filtered_desc" => if it { "Tutte le materie d'aula hanno almeno un docente qualificato assegnato." } else { "Every non-Stage subject across all courses currently has at least one qualified instructor assigned." },
            "staffing.all_courses" => if it { "Tutti i corsi" } else { "All courses" },
            "staffing.all_employees" => if it { "Tutti i dipendenti" } else { "All employees" },
            "staffing.clear_filters" => if it { "Azzera filtri" } else { "Clear filters" },
            "staffing.empty_title" => if it { "Nessun risultato trovato" } else { "No matching courses or subjects" },
            "staffing.empty_desc" => if it { "Nessun corso o materia corrisponde ai filtri selezionati." } else { "No courses or subjects match the selected filters." },

            // Employees (/employees)
            "emp.title" => if it { "Personale e Docenti" } else { "Employees & Staff" },
            "emp.subtitle" => if it { "Gestisci personale interno, docenti esterni, tutor, inquadramento CCNL e materie abilitate." } else { "Manage internal staff, external instructors, tutors, CCNL roles, and qualified subjects." },
            "emp.staffing_link" => if it { "Copertura Docenti" } else { "Course Staffing Overview" },
            "emp.add_heading" => if it { "Aggiungi Persona" } else { "Add Employee" },
            "emp.first_name" => if it { "Nome" } else { "First Name" },
            "emp.last_name" => if it { "Cognome" } else { "Last Name" },
            "emp.employment_type" => if it { "Tipo Rapporto" } else { "Employment Type" },
            "emp.role_function" => if it { "Ruolo / Funzione" } else { "Role / Function" },
            "emp.contract_role" => if it { "Inquadramento CCNL" } else { "Contract / CCNL Role" },
            "emp.holds_office" => if it { "Riveste cariche societarie" } else { "Holds corporate office" },
            "emp.assigned_units" => if it { "Unità Formative Assegnate" } else { "Assigned Units (UF)" },
            "emp.profile" => if it { "Profilo / Note" } else { "Profile / Notes" },
            "emp.color" => if it { "Colore Calendario" } else { "Calendar Color" },
            "emp.add_btn" => if it { "Aggiungi Persona" } else { "Add Employee" },
            "emp.list_caption" => if it { "Elenco Personale" } else { "All Employees" },
            "emp.col_person" => if it { "Persona" } else { "Employee" },
            "emp.col_type_role" => if it { "Tipo / Ruolo" } else { "Type / Role" },
            "emp.col_subjects" => if it { "Materie Abilitate" } else { "Qualified Subjects" },
            "emp.col_contact" => if it { "Contatti" } else { "Contact" },
            "emp.edit_title" => if it { "Modifica Persona" } else { "Edit Employee" },
            "emp.qualified_subjects_label" => if it { "Materie Abilitate all'Insegnamento" } else { "Qualified Subjects" },

            // Subjects (/subjects)
            "subj.title" => if it { "Materie / Unità Formative" } else { "Subjects & Modules" },
            "subj.subtitle" => if it { "Catalogo delle Unità Formative (Aula, Stage, Orientamento, Start-Up) e ore standard." } else { "Catalog of training units (Classroom, Stage, Orientamento, Start-Up) and default hours." },
            "subj.add_heading" => if it { "Aggiungi Materia" } else { "Add Subject" },
            "subj.default_hours" => if it { "Ore Standard" } else { "Default Hours" },
            "subj.add_btn" => if it { "Aggiungi Materia" } else { "Add Subject" },
            "subj.list_caption" => if it { "Catalogo Materie" } else { "All Subjects" },

            // Classrooms (/classrooms)
            "room.title" => if it { "Aule e Laboratori" } else { "Classrooms & Labs" },
            "room.subtitle" => if it { "Gestisci aule didattiche, laboratori informatici, capienza e sede." } else { "Manage classrooms, computer labs, seating capacity, and locations." },
            "room.add_heading" => if it { "Aggiungi Aula" } else { "Add Classroom" },
            "room.capacity" => if it { "Capienza" } else { "Capacity" },
            "room.location" => if it { "Sede / Ubicazione" } else { "Location" },
            "room.add_btn" => if it { "Aggiungi Aula" } else { "Add Classroom" },
            "room.list_caption" => if it { "Elenco Aule" } else { "All Classrooms" },
            "room.edit_title" => if it { "Modifica Aula" } else { "Edit Classroom" },

            // Students (/students)
            "stud.title" => if it { "Allievi" } else { "Students" },
            "stud.subtitle" => if it { "Anagrafica allievi iscrivibili ai corsi di formazione." } else { "Manage student records for course enrollments." },
            "stud.add_heading" => if it { "Aggiungi Allievo" } else { "Add Student" },
            "stud.add_btn" => if it { "Aggiungi Allievo" } else { "Add Student" },
            "stud.list_caption" => if it { "Elenco Allievi" } else { "All Students" },
            "stud.empty" => if it { "Nessun allievo registrato." } else { "No students added yet." },

            // Holidays (/holidays)
            "hol.title" => if it { "Festività e Chiusure" } else { "Holidays & Closures" },
            "hol.subtitle" => if it { "Festività ricorrenti annuali o chiusure straordinarie (singolo giorno o intervallo), saltate automaticamente dai calendari." } else { "Recurring annual holidays or one-off closures (single day or range), automatically skipped by schedules." },
            "hol.add_heading" => if it { "Aggiungi Festività / Chiusura" } else { "Add Holiday / Closure" },
            "hol.name_label" => if it { "Descrizione Festività" } else { "Holiday Description" },
            "hol.repeats_every_year" => if it { "Si ripete ogni anno (festività fissa)" } else { "Repeats every year (fixed holiday)" },
            "hol.day" => if it { "Giorno" } else { "Day" },
            "hol.month" => if it { "Mese" } else { "Month" },
            "hol.year" => if it { "Anno" } else { "Year" },
            "hol.end_range_heading" => if it { "Data Fine (opzionale, per intervallo)" } else { "End Date (optional, for a holiday range)" },
            "hol.end_day" => if it { "Giorno Fine" } else { "End Day" },
            "hol.end_month" => if it { "Mese Fine" } else { "End Month" },
            "hol.end_year" => if it { "Anno Fine" } else { "End Year" },
            "hol.add_btn" => if it { "Aggiungi Festività" } else { "Add Holiday" },
            "hol.list_caption" => if it { "Festività Configurate" } else { "Configured Holidays" },
            "hol.col_date" => if it { "Data / Intervallo" } else { "Date / Range" },
            "hol.col_recurrence" => if it { "Ricorrenza" } else { "Recurrence" },
            "hol.edit_title" => if it { "Modifica Festività" } else { "Edit Holiday" },

            // School (/school)
            "school.title" => if it { "Impostazioni Ente e Aziende Stage" } else { "School Settings & Host Companies" },
            "school.subtitle" => if it { "Dati ufficiali dell'ente accreditato (usati nelle stampe e report Regione Puglia), lingua predefinita e aziende ospitanti stage." } else { "Official accredited organization details (used in printouts and reports), default language, and stage host companies." },
            "school.details_heading" => if it { "Dati Ente di Formazione" } else { "Organization Details" },
            "school.org_name" => if it { "Denominazione Ente" } else { "Organization Name" },
            "school.legal_rep" => if it { "Legale Rappresentante" } else { "Legal Representative" },
            "school.accr_code" => if it { "Codice Accreditamento" } else { "Accreditation Code" },
            "school.accr_details" => if it { "Estremi Accreditamento" } else { "Accreditation Details" },
            "school.address" => if it { "Indirizzo" } else { "Address" },
            "school.postal_code" => if it { "CAP" } else { "Postal Code" },
            "school.city" => if it { "Comune" } else { "City" },
            "school.province" => if it { "Provincia" } else { "Province" },
            "school.fax" => "Fax",
            "school.default_lang" => if it { "Lingua Predefinita dell'Applicazione" } else { "Default Application Language" },
            "school.default_lang_hint" => if it { "Usata come lingua iniziale quando l'utente non ha selezionato una preferenza dalla barra in alto." } else { "Used as the default language when a user has not selected a preference in the top bar." },
            "school.save_btn" => if it { "Salva Impostazioni Ente" } else { "Save School Settings" },
            "school.saved_msg" => if it { "Impostazioni ente salvate correttamente." } else { "School settings saved successfully." },
            "school.companies_heading" => if it { "Aziende Ospitanti Stage" } else { "Stage Host Companies" },
            "school.add_company" => if it { "Aggiungi Azienda" } else { "Add Host Company" },
            "school.company_name" => if it { "Ragione Sociale" } else { "Company Name" },

            // Users (/users)
            "users.title" => if it { "Gestione Utenti" } else { "User Accounts" },
            "users.subtitle" => if it { "Gestisci gli account amministratore e staff (password cifrate con Argon2)." } else { "Manage administrator and staff login accounts (Argon2-hashed passwords)." },
            "users.new_btn" => if it { "+ Nuovo Utente" } else { "+ New User" },
            "users.caption" => if it { "Account Registrati" } else { "Registered Accounts" },
            "users.username" => if it { "Nome utente" } else { "Username" },
            "users.full_name" => if it { "Nome completo" } else { "Full Name" },
            "users.role" => if it { "Ruolo" } else { "Role" },
            "users.created" => if it { "Creato il" } else { "Created" },
            "users.reset_pw" => if it { "Reimposta Password" } else { "Reset Password" },
            "users.create_title" => if it { "Crea Account Utente" } else { "Create User Account" },
            "users.initial_pw" => if it { "Password Iniziale (min 8 caratteri)" } else { "Initial Password (min 8 chars)" },
            "users.create_btn" => if it { "Crea Utente" } else { "Create User" },
            "users.role_staff" => if it { "STAFF (Accesso Standard)" } else { "STAFF (Standard Access)" },
            "users.role_admin" => if it { "ADMIN (Accesso Completo + Gestione Utenti)" } else { "ADMIN (Full Access + User Management)" },
            "users.new_pw" => if it { "Nuova Password (min 8 caratteri)" } else { "New Password (min 8 chars)" },
            "users.update_pw" => if it { "Aggiorna Password" } else { "Update Password" },
            "users.pw_updated" => if it { "Password aggiornata con successo." } else { "Password updated successfully." },

            // Swap Lessons
            "swap.btn" => if it { "Scambia" } else { "Swap" },
            "swap.with_another" => if it { "Scambia con un'altra lezione" } else { "Swap with another lesson" },
            "swap.with_this" => if it { "Scambia con questa lezione" } else { "Swap with this lesson" },
            "swap.swapping" => if it { "Scambio:" } else { "Swapping:" },
            "swap.tap_target" => if it { "Seleziona un'altra lezione da scambiare (anche in un altro mese)" } else { "Tap another lesson to swap (even in another month)" },
            "swap.confirm_title" => if it { "Conferma Scambio Lezioni" } else { "Confirm Lesson Swap" },
            "swap.before" => if it { "Prima" } else { "Before" },
            "swap.after" => if it { "Dopo" } else { "After" },
            "swap.lesson_a" => if it { "Lezione A" } else { "Lesson A" },
            "swap.lesson_b" => if it { "Lezione B" } else { "Lesson B" },
            "swap.confirm_btn" => if it { "Conferma Scambio" } else { "Confirm Swap" },
            "swap.swapping_btn" => if it { "Scambio in corso..." } else { "Swapping..." },
            "swap.success" => if it { "Lezioni scambiate con successo." } else { "Lessons swapped successfully." },
            "swap.same_entry" => if it { "Seleziona una lezione diversa per eseguire lo scambio." } else { "Select a different lesson to swap with." },

            // Shift (Ripple Move)
            "shift.btn" => if it { "Slitta" } else { "Shift" },
            "shift.with_another" => if it { "Slitta (sposta a cascata)" } else { "Shift (ripple move)" },
            "shift.to_here" => if it { "Slitta fino a qui" } else { "Shift to here" },
            "shift.shifting" => if it { "Slittamento:" } else { "Shifting:" },
            "shift.tap_target" => if it { "Tocca la lezione di destinazione per far slittare tutte le lezioni intermedie" } else { "Tap target lesson to shift all in between" },
            "shift.confirm_title" => if it { "Conferma Slittamento Lezioni" } else { "Confirm Lesson Shift" },
            "shift.confirm_btn" => if it { "Conferma Slittamento" } else { "Confirm Shift" },
            "shift.shifting_btn" => if it { "Slittamento..." } else { "Shifting..." },
            "shift.loading_preview" => if it { "Calcolo anteprima e controllo conflitti..." } else { "Calculating shift preview and checking conflicts..." },
            "shift.summary_prefix" => if it { "Lezioni interessate dallo slittamento:" } else { "Lessons affected by shift:" },
            "shift.success_prefix" => if it { "Slittate" } else { "Shifted" },
            "shift.success_suffix" => if it { "lezioni con successo." } else { "lesson(s) successfully." },
            "shift.source_tag" => if it { "Spostata" } else { "Moved" },

            // Shift Block / Insert Gap
            "shift_block.btn" => if it { "Sposta Blocco / Spazio" } else { "Shift Block / Gap" },
            "shift_block.title" => if it { "Sposta Blocco / Inserisci Spazio" } else { "Shift Block / Insert Gap" },
            "shift_block.desc" => if it { "Sposta in avanti (o indietro) le lezioni dalla data scelta di N giorni didattici attivi, saltando automaticamente weekend, giorni non attivi e festività." } else { "Push lessons forward (or pull earlier) from a given date by N active teaching days, automatically skipping weekends, non-active weekdays, and holidays." },
            "shift_block.from_date" => if it { "Dalla data" } else { "From date" },
            "shift_block.days_label" => if it { "Sposta di (giorni didattici attivi)" } else { "Shift by (active teaching days)" },
            "shift_block.days_hint" => if it { "Positivo per spostare avanti e aprire uno spazio (es. 10), negativo per anticipare (es. -5)." } else { "Use a positive number to push forward and open a gap (e.g. 10), or negative to pull earlier (e.g. -5)." },
            "shift_block.scope" => if it { "Ambito lezioni" } else { "Scope" },
            "shift_block.scope_all" => if it { "Tutte le lezioni dalla data in poi" } else { "All lessons from date onward" },
            "shift_block.scope_stage" => if it { "Solo STAGE" } else { "Only STAGE" },
            "shift_block.preview_btn" => if it { "Anteprima" } else { "Preview" },
            "shift_block.previewing" => if it { "Calcolo anteprima..." } else { "Calculating preview..." },
            "shift_block.apply_btn" => if it { "Applica Spostamento" } else { "Apply Shift" },
            "shift_block.applying" => if it { "Applicazione..." } else { "Applying..." },
            "shift_block.affected" => if it { "Lezioni spostate" } else { "Affected lessons" },
            "shift_block.old_range" => if it { "Intervallo attuale" } else { "Current range" },
            "shift_block.new_range" => if it { "Nuovo intervallo" } else { "New range" },
            "shift_block.gap_created" => if it { "Spazio creato" } else { "Gap created" },
            "shift_block.no_gap" => if it { "Nessuno spazio aperto (anticipo)" } else { "No forward gap (pulled earlier)" },
            "shift_block.success_prefix" => if it { "Spostate" } else { "Shifted" },
            "shift_block.success_mid" => if it { "lezioni" } else { "lesson(s)" },
            "shift_block.invalid_days" => if it { "Inserisci un numero di giorni diverso da zero (tra -365 e 365)." } else { "Enter a non-zero number of active days (between -365 and 365)." },
            "shift_block.invalid_date" => if it { "Seleziona una data iniziale." } else { "Please select a start date." },

            // Delete Range
            "del_range.btn" => if it { "Elimina Intervallo" } else { "Delete Range" },
            "del_range.title" => if it { "Elimina Intervallo di Lezioni" } else { "Delete Lesson Range" },
            "del_range.desc" => if it { "Elimina in modo mirato un intervallo di date, l'intero blocco STAGE o una specifica materia/docente senza svuotare l'intero calendario." } else { "Targeted deletion of a date range, the entire STAGE block, or a specific subject/employee without clearing the entire calendar." },
            "del_range.scope" => if it { "Ambito / Materia" } else { "Scope / Subject" },
            "del_range.all_subjects" => if it { "Tutte le materie" } else { "All subjects" },
            "del_range.only_stage" => if it { "Solo STAGE" } else { "Only STAGE" },
            "del_range.from_date" => if it { "Dalla data (opzionale)" } else { "From date (optional)" },
            "del_range.to_date" => if it { "Alla data (opzionale)" } else { "To date (optional)" },
            "del_range.employee" => if it { "Docente / Personale (opzionale)" } else { "Employee (optional)" },
            "del_range.all_employees" => if it { "Tutto il personale" } else { "All employees" },
            "del_range.preview_btn" => if it { "Anteprima" } else { "Preview" },
            "del_range.previewing" => if it { "Verifica in corso..." } else { "Checking..." },
            "del_range.delete_btn" => if it { "Elimina Selezionate" } else { "Delete Selected" },
            "del_range.deleting" => if it { "Eliminazione..." } else { "Deleting..." },
            "del_range.preview_heading" => if it { "Lezioni che verranno eliminate permanentemente:" } else { "Lessons that will be permanently deleted:" },
            "del_range.matched_label" => if it { "Lezioni trovate" } else { "Matched lessons" },
            "del_range.hours_label" => if it { "Ore totali" } else { "Total hours" },
            "del_range.range_label" => if it { "Intervallo date" } else { "Date range" },
            "del_range.no_matches" => if it { "Nessuna lezione corrisponde ai filtri selezionati." } else { "No lessons match the selected filters." },
            "del_range.filter_required" => if it { "Seleziona almeno un filtro (materia, data inizio, data fine o docente)." } else { "Please select at least one filter (subject, from date, to date, or employee)." },
            "del_range.dates_order" => if it { "La data fine deve essere uguale o successiva alla data inizio." } else { "To date must be on or after from date." },
            "del_range.success_prefix" => if it { "Eliminate" } else { "Deleted" },
            "del_range.success_mid" => if it { "lezioni con successo" } else { "lesson(s) successfully" },

            _ => "",
        }
    }
}

// --- Cookie Parsing & Middleware ---

fn extract_lang_cookie(headers: &HeaderMap) -> Option<Lang> {
    for val in headers.get_all(header::COOKIE) {
        let Ok(cookie_str) = val.to_str() else {
            continue;
        };
        for pair in cookie_str.split(';') {
            let trimmed = pair.trim();
            if let Some((name, value)) = trimmed.split_once('=') {
                if name.trim() == LANG_COOKIE_NAME {
                    if let Some(lang) = Lang::from_code(value) {
                        return Some(lang);
                    }
                }
            }
        }
    }
    None
}

pub async fn resolve_lang(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let lang = if let Some(cookie_lang) = extract_lang_cookie(req.headers()) {
        cookie_lang
    } else {
        let db_lang: Option<String> = sqlx::query_scalar(
            "SELECT default_language FROM school_settings ORDER BY id ASC LIMIT 1",
        )
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten();

        db_lang
            .as_deref()
            .and_then(Lang::from_code)
            .unwrap_or(Lang::It)
    };

    req.extensions_mut().insert(lang);
    req.extensions_mut().insert(I18n::new(lang));
    next.run(req).await
}

// --- Language Switch Route (/lang/{code}) ---

#[derive(Debug, Deserialize)]
pub struct LangSwitchQuery {
    pub next: Option<String>,
}

fn sanitize_next_url(candidate: Option<&str>) -> String {
    let Some(raw) = candidate.map(str::trim).filter(|s| !s.is_empty()) else {
        return "/".to_string();
    };
    if raw.starts_with('/') && !raw.starts_with("//") {
        return raw.to_string();
    }
    // Extract relative path+query from same-origin Referer URL like http://127.0.0.1:3000/courses/5?year=2027
    if let Some(rest) = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"))
    {
        if let Some(idx) = rest.find('/') {
            let path = &rest[idx..];
            if path.starts_with('/') && !path.starts_with("//") && !path.starts_with("/lang/") {
                return path.to_string();
            }
        }
    }
    "/".to_string()
}

pub fn router() -> Router<AppState> {
    Router::new().route("/lang/{code}", get(switch_language).post(switch_language))
}

async fn switch_language(
    State(state): State<AppState>,
    Path(code): Path<String>,
    Query(query): Query<LangSwitchQuery>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let lang = Lang::from_code(&code).unwrap_or(Lang::It);

    let referer = headers.get(header::REFERER).and_then(|v| v.to_str().ok());
    let target = if query.next.as_deref().map(str::trim).is_some_and(|s| !s.is_empty()) {
        sanitize_next_url(query.next.as_deref())
    } else {
        sanitize_next_url(referer)
    };

    let mut cookie = format!(
        "{LANG_COOKIE_NAME}={}; Path=/; SameSite=Lax; Max-Age={LANG_COOKIE_MAX_AGE_SECS}",
        lang.code()
    );
    if state.cookie_secure {
        cookie.push_str("; Secure");
    }

    let mut resp = Redirect::to(&target).into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}
