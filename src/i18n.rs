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

pub fn build_lang_cookie(code: &str, secure: bool) -> String {
    let mut cookie = format!(
        "{LANG_COOKIE_NAME}={code}; Path=/; SameSite=Lax; Max-Age={LANG_COOKIE_MAX_AGE_SECS}"
    );
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

pub fn build_clear_lang_cookie(secure: bool) -> String {
    let mut cookie = format!("{LANG_COOKIE_NAME}=; Path=/; SameSite=Lax; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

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

    pub fn app_version(&self) -> &'static str {
        crate::APP_VERSION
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

    pub fn shift_start_holiday_note(
        &self,
        chosen_date: &str,
        holiday_name: &str,
        effective_date: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Nota: il {chosen_date} è una festività ({holiday_name}). La prima lezione verrà posizionata il {effective_date}."
            ),
            Lang::En => format!(
                "Note: {chosen_date} is a holiday ({holiday_name}). The first lesson will start on {effective_date}."
            ),
        }
    }

    pub fn shift_start_inactive_note(&self, chosen_date: &str, effective_date: &str) -> String {
        match self.lang {
            Lang::It => format!(
                "Nota: il {chosen_date} cade in un giorno non attivo o weekend. La prima lezione verrà posizionata il {effective_date}."
            ),
            Lang::En => format!(
                "Note: {chosen_date} falls on a weekend or non-active weekday. The first lesson will start on {effective_date}."
            ),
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

    pub fn update_times_order_err(&self) -> String {
        match self.lang {
            Lang::It => "La nuova ora di fine deve essere successiva alla nuova ora di inizio.".to_string(),
            Lang::En => "New end time must be after new start time.".to_string(),
        }
    }

    pub fn update_times_same_day_conflict_err(&self, date: &str) -> String {
        match self.lang {
            Lang::It => format!(
                "Conflitto interno: il {date} ha più lezioni corrispondenti che si sovrapporrebbero con lo stesso orario."
            ),
            Lang::En => format!(
                "Internal conflict: {date} has multiple matching lessons that would overlap at the same time."
            ),
        }
    }

    pub fn slot_collision_err(&self, date: &str, window: &str) -> String {
        match self.lang {
            Lang::It => format!(
                "Fascia già occupata il {date} ({window}) in questo corso. Scegli se sovrascrivere o spostare a destra le lezioni."
            ),
            Lang::En => format!(
                "This time slot on {date} ({window}) is already occupied in this course. Choose Overwrite or Shift Right."
            ),
        }
    }

    pub fn oversched_subject_line(
        &self,
        subject_name: &str,
        scheduled: Decimal,
        required: Decimal,
        overage: Decimal,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "{subject_name}: {scheduled:.2}h / {required:.2}h (+{overage:.2}h in eccesso)"
            ),
            Lang::En => format!(
                "{subject_name}: {scheduled:.2}h / {required:.2}h (+{overage:.2}h over)"
            ),
        }
    }

    pub fn oversched_course_total_line(
        &self,
        scheduled: Decimal,
        required: Decimal,
        overage: Decimal,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Totale corso: {scheduled:.2}h / {required:.2}h (+{overage:.2}h in eccesso)"
            ),
            Lang::En => format!(
                "Course total: {scheduled:.2}h / {required:.2}h (+{overage:.2}h over)"
            ),
        }
    }

    pub fn replace_same_employee_err(&self) -> String {
        match self.lang {
            Lang::It => "Seleziona un docente/tutor di destinazione diverso da quello di origine.".to_string(),
            Lang::En => "Please select a different replacement employee.".to_string(),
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

    pub fn conflict_instructor_detail(
        &self,
        emp: &str,
        date: &str,
        window: &str,
        course: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Il docente {emp} è già impegnato il {date} {window} per il corso \"{course}\"."
            ),
            Lang::En => format!(
                "Instructor {emp} is already booked on {date} {window} for course \"{course}\"."
            ),
        }
    }

    pub fn conflict_room_detail(
        &self,
        room: &str,
        date: &str,
        window: &str,
        course: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "L'aula {room} è già occupata il {date} {window} per il corso \"{course}\"."
            ),
            Lang::En => format!(
                "Classroom {room} is already booked on {date} {window} for course \"{course}\"."
            ),
        }
    }

    pub fn conflict_group_detail(
        &self,
        course: &str,
        date: &str,
        window: &str,
        subject: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Il corso \"{course}\" ha già una lezione sovrapposta ({subject}) il {date} {window}."
            ),
            Lang::En => format!(
                "Course \"{course}\" already has an overlapping lesson ({subject}) on {date} {window}."
            ),
        }
    }

    pub fn conflict_holiday_detail(&self, holiday: &str, date: &str) -> String {
        match self.lang {
            Lang::It => format!(
                "Pianificata in una festività/chiusura configurata: {holiday} ({date})."
            ),
            Lang::En => format!(
                "Scheduled on a configured holiday/closure: {holiday} ({date})."
            ),
        }
    }

    pub fn conflict_subject_overload_detail(
        &self,
        subject: &str,
        scheduled: &str,
        planned: &str,
        over: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Superamento ore per \"{subject}\": {scheduled}h / {planned}h (+{over}h oltre il limite)."
            ),
            Lang::En => format!(
                "Hours overload for \"{subject}\": {scheduled}h / {planned}h (+{over}h over cap)."
            ),
        }
    }

    pub fn conflict_subject_near_cap_detail(
        &self,
        subject: &str,
        scheduled: &str,
        planned: &str,
        pct: i32,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "\"{subject}\" vicino al limite ore: {scheduled}h / {planned}h ({pct}%)."
            ),
            Lang::En => format!(
                "\"{subject}\" near hours cap: {scheduled}h / {planned}h ({pct}%)."
            ),
        }
    }

    pub fn conflict_course_overload_detail(
        &self,
        course: &str,
        scheduled: &str,
        total: &str,
        over: &str,
    ) -> String {
        match self.lang {
            Lang::It => format!(
                "Superamento ore totali del corso \"{course}\": {scheduled}h / {total}h (+{over}h)."
            ),
            Lang::En => format!(
                "Course total hours overload for \"{course}\": {scheduled}h / {total}h (+{over}h)."
            ),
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
        assigned_subjects_count: usize,
        has_remaining: bool,
        has_classroom: bool,
        subjects_required: Decimal,
        total_hours: Decimal,
    ) -> String {
        if assigned_subjects_count == 0 {
            self.t("auto_dist.no_subjects").to_string()
        } else if subjects_required > total_hours {
            match self.lang {
                Lang::It => format!(
                    "Il totale ore delle materie assegnate ({subjects_required}h) supera le ore totali del corso ({total_hours}h)."
                ),
                Lang::En => format!(
                    "Total assigned subject hours ({subjects_required}h) exceed course total hours ({total_hours}h)."
                ),
            }
        } else if !has_remaining {
            match self.lang {
                Lang::It => "Tutte le ore delle materie assegnate sono già pianificate.".to_string(),
                Lang::En => "All assigned subject hours are already scheduled.".to_string(),
            }
        } else if !has_classroom {
            match self.lang {
                Lang::It => "Assegna prima un'aula predefinita al corso.".to_string(),
                Lang::En => "Assign a default classroom to this course first.".to_string(),
            }
        } else {
            match self.lang {
                Lang::It => "Distribuisci automaticamente le ore residue delle materie assegnate nel calendario.".to_string(),
                Lang::En => "Automatically distribute remaining hours of assigned subjects across the calendar.".to_string(),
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
            "nav.reports" => if it { "Report" } else { "Reports" },
            "nav.directory" => if it { "Anagrafiche" } else { "Directory" },
            "nav.settings" => if it { "Impostazioni" } else { "Settings" },
            "nav.main_group" => if it { "Principale" } else { "Main" },
            "nav.menu" => "Menu",
            "nav.employees" => if it { "Personale" } else { "Employees" },
            "nav.subjects" => if it { "Materie" } else { "Subjects" },
            "nav.classrooms" => if it { "Aule" } else { "Classrooms" },
            "nav.students" => if it { "Allievi" } else { "Students" },
            "nav.host_companies" => if it { "Aziende Ospitanti Stage" } else { "Stage Host Companies" },
            "nav.holidays" => if it { "Festività" } else { "Holidays" },
            "nav.school" => if it { "Ente" } else { "School" },
            "nav.users" => if it { "Utenti" } else { "Users" },
            "nav.change_password" => if it { "Cambia password" } else { "Change Password" },
            "nav.backup_restore" => if it { "Backup e ripristino" } else { "Backup & Restore" },
            "nav.audit_log" => if it { "Log Audit" } else { "Audit Logs" },
            "nav.email_logs" => if it { "Registro Email" } else { "Email Logs" },
            "nav.backup_db" => if it { "Backup database" } else { "Backup Database" },
            "nav.help" => if it { "Guida" } else { "Help" },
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
            "login.forgot_link" => if it { "Password dimenticata?" } else { "Forgot password?" },
            "login.reset_success" => if it { "Password aggiornata. Ora puoi accedere." } else { "Password updated. You can now sign in." },
            "login.back_to_login" => if it { "Torna al login" } else { "Back to sign in" },
            "forgot.title" => if it { "Recupero Password" } else { "Forgot Password" },
            "forgot.subtitle" => if it { "Inserisci il tuo nome utente o indirizzo email per ricevere il link di reimpostazione." } else { "Enter your username or email address to receive a password reset link." },
            "forgot.identifier_label" => if it { "Nome utente o Email" } else { "Username or Email" },
            "forgot.identifier_placeholder" => if it { "m.rossi oppure nome@esempio.it" } else { "j.smith or name@example.com" },
            "forgot.submit" => if it { "Invia link di reimpostazione" } else { "Send reset link" },
            "forgot.generic_sent" => if it { "Se esiste un account attivo con quel nome utente o indirizzo email, abbiamo inviato un link per reimpostare la password (valido per 30 minuti)." } else { "If an active account with that username or email exists, we sent a password reset link (valid for 30 minutes)." },
            "forgot.email_subject" => if it { "Reimpostazione password — Course Scheduler" } else { "Password Reset — Course Scheduler" },
            "forgot.email_body_intro" => if it { "Hai richiesto la reimpostazione della password per il tuo account. Apri il link seguente entro 30 minuti per impostare una nuova password:" } else { "You requested a password reset for your account. Open the link below within 30 minutes to set a new password:" },
            "forgot.email_body_outro" => if it { "Se non hai richiesto questa operazione, puoi ignorare questa email." } else { "If you did not request this, you can safely ignore this email." },
            "reset.title" => if it { "Imposta Nuova Password" } else { "Set New Password" },
            "reset.subtitle" => if it { "Scegli una nuova password sicura (almeno 8 caratteri)." } else { "Choose a strong new password (at least 8 characters)." },
            "reset.new_pw" => if it { "Nuova password" } else { "New password" },
            "reset.confirm_pw" => if it { "Conferma nuova password" } else { "Confirm new password" },
            "reset.submit" => if it { "Aggiorna Password" } else { "Update Password" },
            "reset.err_invalid_token" => if it { "Questo link di reimpostazione non è valido, è scaduto oppure è già stato utilizzato." } else { "This password reset link is invalid, expired, or has already been used." },
            "reset.request_new_link" => if it { "Richiedi un nuovo link" } else { "Request a new reset link" },
            "pw.show" => if it { "Mostra password" } else { "Show password" },
            "pw.hide" => if it { "Nascondi password" } else { "Hide password" },
            "login.err_empty" => if it { "Inserisci sia nome utente che password." } else { "Please enter both username and password." },
            "login.err_invalid" => if it { "Nome utente o password non validi." } else { "Invalid username or password." },
            "login.err_disabled" => if it { "Questo account è stato disabilitato. Contatta un amministratore." } else { "This account has been disabled. Please contact an administrator." },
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
            "cal.toolbar_tools" => if it { "Strumenti calendario" } else { "Schedule Tools" },
            "cal.toolbar_export" => if it { "Esporta" } else { "Export" },
            "cal.toolbar_clear" => if it { "Elimina" } else { "Clear / Delete" },
            "cal.view_switcher_label" => if it { "Vista corso" } else { "Course view" },
            "cal.view_calendar" => if it { "Calendario" } else { "Calendar" },
            "cal.view_matrix" => if it { "Matrice" } else { "Matrix" },
            "cal.clear_calendar" => if it { "Svuota Calendario" } else { "Clear Calendar" },
            "auto_dist.confirm_title" => if it { "Distribuire automaticamente le materie?" } else { "Auto-Distribute Course Subjects?" },
            "auto_dist.confirm_msg" => if it { "Verranno pianificate automaticamente le materie assegnate a questo corso nei giorni e negli orari attivi. Potrai comunque rivedere o modificare le singole lezioni in seguito." } else { "This will automatically schedule the assigned subjects for this course across its active weekdays and hours. You can review or adjust individual lessons afterward." },
            "auto_dist.confirm_summary_tpl" => if it { "{subjects} materie assegnate · {hours}h rimanenti da pianificare." } else { "{subjects} assigned subject(s) · {hours}h remaining to schedule." },
            "auto_dist.confirm_existing_note_tpl" => if it { "Le {count} lezioni già pianificate verranno mantenute; saranno pianificate solo le ore rimanenti." } else { "Existing {count} scheduled lesson(s) will be preserved; only remaining unplaced hours will be scheduled." },
            "auto_dist.confirm_btn" => if it { "Distribuisci" } else { "Auto-Distribute" },
            "auto_dist.running_btn" => if it { "Distribuzione..." } else { "Distributing..." },
            "lesson.delete_title" => if it { "Eliminare la lezione?" } else { "Delete Lesson?" },
            "lesson.delete_confirm" => if it { "Elimina Lezione" } else { "Delete Lesson" },
            "lesson.delete_msg_generic" => if it { "Verrà eliminata definitivamente questa lezione dal calendario di questo corso." } else { "This will permanently delete this lesson from this course's calendar." },
            "lesson.delete_msg_prefix" => if it { "Verrà eliminata definitivamente la lezione " } else { "This will permanently delete the lesson " },
            "lesson.delete_msg_on" => if it { " programmata per il " } else { " scheduled on " },
            "lesson.delete_msg_suffix" => if it { " dal calendario di questo corso." } else { " from this course's calendar." },
            "swap_room.btn" => if it { "Scambia Aula" } else { "Swap Classroom" },
            "swap_room.title" => if it { "Scambia Aula" } else { "Swap Classroom" },
            "swap_room.desc" => if it { "Sposta questa lezione in un'aula disponibile, oppure scambia l'aula con un'altra lezione programmata nello stesso giorno. Docenti, materie, date e orari restano invariati." } else { "Move this lesson to an available classroom, or exchange classrooms with another scheduled lesson on the same day. Teachers, subjects, dates, and times remain unchanged." },
            "swap_room.current_label" => if it { "Lezione corrente" } else { "Current Lesson" },
            "swap_room.target_label" => if it { "Scambia aula con" } else { "Swap classroom with" },
            "swap_room.select_placeholder" => if it { "— Seleziona un'aula disponibile o una lezione dello stesso giorno —" } else { "— Select an available classroom or scheduled lesson —" },
            "swap_room.group_available" => if it { "Aule Disponibili" } else { "Available Classrooms" },
            "swap_room.group_scheduled" => if it { "Scambia con Lezione Programmata" } else { "Swap with Scheduled Lesson" },
            "swap_room.available_tag" => if it { "Disponibile" } else { "Available" },
            "swap_room.current_prefix" => if it { "Attuale" } else { "Current" },
            "swap_room.overlap_tag" => if it { "Sovrapposta" } else { "Overlapping" },
            "swap_room.empty" => if it { "Nessuna aula disponibile né altre lezioni programmate con un'aula diversa trovate in questa data." } else { "No available classrooms and no other scheduled lessons with a different classroom were found on this date." },
            "swap_room.preview_label" => if it { "Anteprima aula" } else { "Classroom change preview" },
            "swap_room.confirm_btn" => if it { "Scambia Aule" } else { "Swap Classrooms" },
            "swap_room.move_confirm_btn" => if it { "Sposta Aula" } else { "Move Classroom" },
            "swap_room.swapping_btn" => if it { "Scambio in corso..." } else { "Swapping..." },
            "swap_room.moving_btn" => if it { "Spostamento in corso..." } else { "Moving..." },
            "swap_room.same_lesson" => if it { "Seleziona due lezioni diverse per scambiare le aule." } else { "Please select two different lessons to swap classrooms." },
            "swap_room.same_classroom" => if it { "Entrambe le lezioni sono già assegnate alla stessa aula." } else { "Both lessons are already assigned to the same classroom." },
            "swap_room.room_now_busy" => if it { "L'aula selezionata è stata appena occupata in questa fascia oraria. Riapri la finestra per aggiornare la disponibilità." } else { "The selected classroom is no longer available in this time slot. Reopen the dialog to refresh availability." },
            "swap_room.success_tpl" => if it { "Aule scambiate con successo: {a} ⇄ {b}." } else { "Classrooms swapped successfully: {a} ⇄ {b}." },
            "swap_room.move_success_tpl" => if it { "Aula spostata con successo: {a} → {b}." } else { "Classroom moved successfully: {a} → {b}." },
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
            "hc.page_title" => if it { "Aziende Ospitanti Stage" } else { "Stage Host Companies" },
            "hc.page_subtitle" => if it { "Gestisci le aziende partner per gli stage formativi e i relativi contatti." } else { "Manage partner companies hosting course internships and their contact details." },
            "hc.add_modal_btn" => if it { "+ Aggiungi Azienda Ospitante" } else { "+ Add Host Company" },
            "hc.desc_notes_label" => if it { "Descrizione / Note" } else { "Description / Notes" },
            "hc.edit_title" => if it { "Modifica Azienda Ospitante" } else { "Edit Host Company" },
            "hc.confirm_delete" => if it { "Eliminare l'azienda ospitante" } else { "Delete host company" },
            "hc.email_modal_title" => if it { "Invia Email all'Azienda Ospitante" } else { "Email Host Company" },
            "hc.email_default_subject" => if it { "Comunicazione Stage — Corso di Formazione" } else { "Internship Communication — Training Course" },
            "hc.email_default_body" => if it { "Gentile Referente,\n\nLa contattiamo in merito all'organizzazione dello stage formativo.\n\nCordiali saluti," } else { "Dear Partner,\n\nWe are reaching out regarding upcoming internship coordination.\n\nBest regards," },
            "hc.email_subject_body_required" => if it { "Oggetto e messaggio sono obbligatori." } else { "Subject and message are required." },
            "hc.email_sent_ok" => if it { "Email inviata con successo." } else { "Email sent successfully." },

            // iCal (.ics) Export & Email
            "ical.export_btn" => if it { "Esporta iCal (.ics)" } else { "Export iCal (.ics)" },
            "ical.export_short" => "iCal (.ics)",
            "ical.modal_title_prefix" => if it { "Calendario (.ics)" } else { "Calendar (.ics)" },
            "ical.download_btn" => if it { "Scarica .ics" } else { "Download .ics" },
            "ical.send_email_btn" => if it { "Invia tramite Email" } else { "Send via Email" },
            "ical.to_prefix" => if it { "a:" } else { "to:" },
            "ical.no_email_on_file" => if it { "Nessuna email registrata" } else { "No email address on file" },
            "ical.recipient_email_label" => if it { "Email destinatario" } else { "Recipient email" },
            "ical.recipient_email_placeholder" => if it { "nome@esempio.it" } else { "name@example.com" },
            "ical.email_invalid" => if it { "Inserisci un indirizzo email valido." } else { "Please enter a valid email address." },
            "ical.course_email_body" => if it { "In allegato trovi il file calendario in formato iCal (.ics) del corso {course}, importabile su Google Calendar, Apple Calendar, Outlook o Thunderbird.\n\nCordiali saluti,\nLa Segreteria" } else { "Please find attached the lesson schedule in iCal (.ics) format for the course {course}, ready to import into Google Calendar, Apple Calendar, Outlook, or Thunderbird.\n\nBest regards,\nAdministration Office" },
            "ical.email_btn" => if it { "Invia iCal" } else { "Email iCal" },
            "ical.email_title" => if it { "Invia calendario iCal (.ics) via email" } else { "Email iCal (.ics) calendar file" },
            "ical.email_attach_cb" => if it { "Allega file calendario .ics" } else { "Include .ics calendar file" },
            "ical.email_subject" => if it { "Calendario lezioni (iCal)" } else { "Lesson Schedule (iCal)" },
            "ical.email_body" => if it { "Gentile {name},\n\nin allegato trovi il file calendario in formato iCal (.ics) con le tue lezioni programmate, importabile su Google Calendar, Apple Calendar, Outlook o Thunderbird.\n\nCordiali saluti,\nLa Segreteria" } else { "Dear {name},\n\nPlease find attached your scheduled lessons in iCal (.ics) format, ready to import into Google Calendar, Apple Calendar, Outlook, or Thunderbird.\n\nBest regards,\nAdministration Office" },
            "ical.email_sent_ok" => if it { "File calendario .ics inviato con successo a {email}." } else { "iCal (.ics) calendar file sent successfully to {email}." },
            "ical.email_missing" => if it { "Nessun indirizzo email configurato per questo contatto." } else { "No email address is configured for this contact." },
            "ical.email_forbidden" => if it { "Accesso negato: solo gli amministratori possono inviare file iCal via email." } else { "Forbidden: administrator role required to email iCal files." },
            "ical.desc_course" => if it { "Corso" } else { "Course" },
            "ical.desc_instructor" => if it { "Docente" } else { "Instructor" },
            "ical.desc_hours" => if it { "Ore" } else { "Hours" },
            "ical.desc_notes" => if it { "Note" } else { "Notes" },

            // Course Cloning & Directory CSV Import
            "clone.btn" => if it { "Duplica" } else { "Clone" },
            "clone.title" => if it { "Duplica Corso / Calendario" } else { "Clone Course / Schedule" },
            "clone.copy_suffix" => if it { "(Copia)" } else { "(Copy)" },
            "clone.new_name" => if it { "Nuovo Nome Corso" } else { "New Course Name" },
            "clone.new_start_date" => if it { "Nuova Data Inizio" } else { "New Start Date" },
            "clone.include_subjects" => if it { "Includi materie / moduli assegnati" } else { "Include assigned subjects / modules" },
            "clone.include_lessons" => if it { "Includi lezioni pianificate (spostate proporzionalmente dalla prima lezione)" } else { "Include scheduled lessons (shifted proportionally from the first lesson date)" },
            "clone.skip_holidays" => if it { "Salta festività configurate e weekend (avanza al giorno lavorativo successivo)" } else { "Skip configured holidays & weekends (advance to next working day)" },
            "clone.submit_btn" => if it { "Duplica Corso" } else { "Clone Course" },
            "clone.forbidden" => if it { "Accesso negato: solo gli amministratori possono duplicare corsi." } else { "Forbidden: administrator role required to clone courses." },
            "clone.success_banner" => if it { "Corso duplicato con successo: {lessons} lezioni create ({shifted} date spostate per saltare festività/weekend)." } else { "Course cloned successfully: {lessons} lesson(s) created ({shifted} date(s) shifted to skip holidays/weekends)." },
            "clone.success_no_lessons" => if it { "Corso duplicato con successo (nessuna lezione pianificata copiata)." } else { "Course cloned successfully (no scheduled lessons copied)." },
            "import.btn" => if it { "Importa CSV" } else { "Import CSV" },
            "import.students_title" => if it { "Importa Allievi da CSV" } else { "Import Students from CSV" },
            "import.staff_title" => if it { "Importa Personale da CSV" } else { "Import Staff from CSV" },
            "import.step1_label" => if it { "1. Seleziona file CSV (.csv UTF-8, delimitatore virgola o punto e virgola)" } else { "1. Select CSV file (.csv UTF-8, comma or semicolon delimiter)" },
            "import.students_hint" => if it { "Intestazioni attese: first_name, last_name, email, phone (supportati anche nome, cognome, telefono e separatore ';')." } else { "Expected headers: first_name, last_name, email, phone (supports ',' or ';' delimiter and UTF-8 BOM)." },
            "import.staff_hint" => if it { "Intestazioni attese: first_name, last_name, email, phone, role_function, employment_type, notes (supportato separatore ',' o ';')." } else { "Expected headers: first_name, last_name, email, phone, role_function, employment_type, notes (supports ',' or ';' delimiter)." },
            "import.step2_label" => if it { "2. Anteprima e verifica" } else { "2. Preview & Confirm" },
            "import.total_rows" => if it { "Righe totali" } else { "Total rows" },
            "import.valid_rows" => if it { "Valide" } else { "Valid" },
            "import.dup_rows" => if it { "Duplicate" } else { "Duplicates" },
            "import.invalid_rows" => if it { "Non valide" } else { "Invalid" },
            "import.status_ok" => if it { "Valida" } else { "OK" },
            "import.status_dup" => if it { "Email duplicata" } else { "Duplicate email" },
            "import.status_missing" => if it { "Nome o cognome mancante" } else { "Missing first/last name" },
            "import.col_status" => if it { "Stato" } else { "Status" },
            "import.confirm_btn" => if it { "Conferma Importazione" } else { "Confirm Import" },
            "import.importing" => if it { "Importazione in corso..." } else { "Importing..." },
            "import.empty_csv" => if it { "Il file CSV non contiene righe dati valide." } else { "No data rows found in the selected CSV file." },
            "import.no_valid_rows" => if it { "Nessuna riga valida da importare." } else { "No valid rows to import." },
            "import.summary_banner" => if it { "Importazione completata: {imported} importati, {dup} duplicati saltati, {inv} righe non valide saltate." } else { "Import complete: {imported} imported, {dup} duplicate(s) skipped, {inv} invalid row(s) skipped." },
            "import.forbidden" => if it { "Accesso negato: solo gli amministratori possono importare file CSV." } else { "Forbidden: administrator role required to import CSV files." },

            // Conflict & Overload Detection
            "conflict.badge_instructor" => if it { "Conflitto Docente" } else { "Instructor Clash" },
            "conflict.badge_room" => if it { "Conflitto Aula" } else { "Room Clash" },
            "conflict.badge_group" => if it { "Conflitto Corso" } else { "Group Clash" },
            "conflict.badge_holiday" => if it { "Festività" } else { "Holiday" },
            "conflict.badge_near_cap" => if it { "Vicino al Limite" } else { "Near Cap" },
            "conflict.badge_overload" => if it { "Superamento Ore" } else { "Overload" },
            "conflict.badge_complete" => if it { "Completo" } else { "Complete" },
            "conflict.counter_label" => if it { "Conflitti" } else { "Conflicts" },
            "conflict.filter_active" => if it { "Solo conflitti" } else { "Conflicts only" },
            "conflict.filter_title" => if it { "Clicca per filtrare solo le lezioni con conflitti o avvisi" } else { "Click to filter to lessons with conflicts or warnings" },
            "conflict.modal_warning_title" => if it { "Avviso conflitto / superamento ore" } else { "Conflict / Overload Warning" },
            "conflict.modal_save_note" => if it { "Puoi comunque salvare la lezione: i conflitti resteranno evidenziati sul calendario." } else { "You can still save this lesson — conflicts will remain highlighted on the calendar." },
            "conflict.saved_with_warnings" => if it { "Lezione salvata con avvisi:" } else { "Lesson saved with warnings:" },
            "conflict.updated_with_warnings" => if it { "Lezione aggiornata con avvisi:" } else { "Lesson updated with warnings:" },
            "conflict.updated_ok" => if it { "Lezione aggiornata con successo." } else { "Lesson updated successfully." },
            "conflict.scheduled_ok" => if it { "Lezione pianificata con successo." } else { "Lesson scheduled successfully." },
            "conflict.duplicate_lesson" => if it { "Questa lezione identica è già pianificata in questo giorno. Modifica almeno un campo per aggiungerne una nuova." } else { "This exact lesson is already scheduled on this day. Change at least one field to add a new lesson." },
            "conflict.edit_lesson_title" => if it { "Modifica lezione" } else { "Edit lesson" },
            "conflict.update_submit" => if it { "Salva modifiche" } else { "Save Changes" },
            "conflict.cancel_edit" => if it { "Annulla modifica" } else { "Cancel Edit" },
            "conflict.allow_overlap_btn" => if it { "Salva comunque (Consenti sovrapposizione)" } else { "Save Anyway (Allow Overlap)" },
            "conflict.allow_overlap_success" => if it { "Lezione salvata con sovrapposizione segnalata." } else { "Lesson saved with overlap flagged." },

            // Directory Search / Filter & CSV Export
            "dir.search_placeholder" => if it { "Cerca nome, email, telefono..." } else { "Search name, email, phone..." },
            "dir.search_subjects_placeholder" => if it { "Cerca materia, codice, modulo, categoria..." } else { "Search subject, code, module, category..." },
            "dir.search_classrooms_placeholder" => if it { "Cerca aula, tipo, capienza, sede..." } else { "Search classroom, type, capacity, location..." },
            "dir.search_holidays_placeholder" => if it { "Cerca festività, data, anno..." } else { "Search holiday, date, year..." },
            "dir.search_logs_placeholder" => if it { "Cerca destinatario, oggetto, errore..." } else { "Search recipient, subject, error..." },
            "dir.search_audit_placeholder" => if it { "Cerca utente, azione, dettagli..." } else { "Search user, action, details..." },
            "hol.add_modal_btn" => if it { "+ Aggiungi Festività / Chiusura" } else { "+ Add Holiday / Closure" },
            "hol.empty" => if it { "Nessuna festività configurata. Aggiungine una con il pulsante in alto." } else { "No holidays configured yet. Add one using the button above." },
            "hol.err_end_pair" => if it { "Inserisci sia Mese Fine sia Giorno Fine per un intervallo, oppure lascia entrambi vuoti per un giorno singolo." } else { "Provide both End Month and End Day for a holiday range, or leave both blank for a single day." },
            "hol.filter_all" => if it { "Tutti" } else { "All" },
            "hol.filter_every_year" => if it { "Annuale" } else { "Every year" },
            "hol.filter_movable" => if it { "Regola mobile" } else { "Movable Rule" },
            "hol.filter_one_off" => if it { "Occasionale" } else { "One-off" },
            "hol.recurrence_movable" => if it { "Regola mobile" } else { "Movable Rule" },
            "hol.type_label" => if it { "Tipo di ricorrenza" } else { "Recurrence Type" },
            "hol.type_fixed" => if it { "Data fissa annuale" } else { "Fixed annual date" },
            "hol.type_oneoff" => if it { "Data / periodo occasionale" } else { "One-off date / range" },
            "hol.type_easter" => if it { "Pasqua / scostamento da Pasqua" } else { "Easter / Easter offset" },
            "hol.type_nth_weekday" => if it { "Feste Locali con \"Ordine del Mese\"" } else { "Feste Locali con \"Ordine del Mese\"" },
            "hol.type_fullweek_weekday" => if it { "San Cataldo 3ª/4ª settimana (1ª sett. > 3 giorni)" } else { "San Cataldo 3rd/4th week (1st wk > 3 days)" },
            "hol.fullweek_hint" => if it { "Se la 1ª settimana del mese ha più di 3 giorni usa la 3ª occorrenza, altrimenti la 4ª (es. Festa Patronale di Corato ad Agosto)." } else { "Uses the 3rd occurrence if the 1st week of the month has more than 3 days, otherwise the 4th (e.g., Corato Festa Patronale in August)." },
            "hol.day_offset_label" => if it { "Scostamento (giorni)" } else { "Day Offset" },
            "hol.day_offset_hint" => if it { "0 = stesso giorno, +1 = lunedì successivo" } else { "0 = same day, +1 = Monday after" },
            "hol.easter_offset_label" => if it { "Scostamento in giorni da Pasqua" } else { "Offset in days from Easter Sunday" },
            "hol.easter_offset_hint" => if it { "0 = Domenica di Pasqua, +1 = Lunedì dell'Angelo (Pasquetta), -46 = Mercoledì delle Ceneri, +60 = Corpus Domini" } else { "0 = Easter Sunday, +1 = Easter Monday (Pasquetta), -46 = Ash Wednesday, +60 = Corpus Christi" },
            "hol.preset_easter" => if it { "0 · Pasqua" } else { "0 · Easter Sunday" },
            "hol.preset_pasquetta" => if it { "+1 · Pasquetta" } else { "+1 · Easter Monday" },
            "hol.ordinal_label" => if it { "Ordine nel mese" } else { "Ordinal" },
            "hol.ord_1" => if it { "1° / 1ª" } else { "1st" },
            "hol.ord_2" => if it { "2° / 2ª" } else { "2nd" },
            "hol.ord_3" => if it { "3° / 3ª" } else { "3rd" },
            "hol.ord_4" => if it { "4° / 4ª" } else { "4th" },
            "hol.ord_5" => if it { "5° / 5ª" } else { "5th" },
            "hol.ord_last" => if it { "Ultimo / Ultima" } else { "Last" },
            "hol.weekday_label" => if it { "Giorno della settimana" } else { "Weekday" },
            "hol.wd_mon" => if it { "Lunedì" } else { "Monday" },
            "hol.wd_tue" => if it { "Martedì" } else { "Tuesday" },
            "hol.wd_wed" => if it { "Mercoledì" } else { "Wednesday" },
            "hol.wd_thu" => if it { "Giovedì" } else { "Thursday" },
            "hol.wd_fri" => if it { "Venerdì" } else { "Friday" },
            "hol.wd_sat" => if it { "Sabato" } else { "Saturday" },
            "hol.wd_sun" => if it { "Domenica" } else { "Sunday" },
            "hol.preview_label" => if it { "Anteprima prossimi 3 anni:" } else { "Next 3 years preview:" },
            "hol.preview_none" => if it { "Nessuna data valida" } else { "No valid dates" },
            "room.add_modal_btn" => if it { "+ Aggiungi Aula / Laboratorio" } else { "+ Add Classroom / Lab" },
            "room.empty" => if it { "Nessuna aula presente. Aggiungine una con il pulsante in alto." } else { "No classrooms yet. Add one using the button above." },
            "subj.add_modal_btn" => if it { "+ Aggiungi Materia / Modulo" } else { "+ Add Subject / Module" },
            "subj.empty" => if it { "Nessuna materia presente. Aggiungine una con il pulsante in alto." } else { "No subjects yet. Add one using the button above." },
            "dir.clear_search" => if it { "Pulisci ricerca" } else { "Clear search" },
            "dir.showing_of" => if it { "Mostrati {visible} di {total}" } else { "Showing {visible} of {total}" },
            "dir.export_csv" => if it { "Esporta CSV" } else { "Export CSV" },
            "dir.print_pdf" => if it { "Stampa / PDF" } else { "Print / PDF" },
            "dir.columns_btn" => if it { "Colonne" } else { "Columns" },
            "dir.columns_hint" => if it { "Colonne incluse in stampa" } else { "Columns included in print" },
            "dir.print_generated" => if it { "Generato il" } else { "Generated" },
            "dir.print_search_label" => if it { "Filtro" } else { "Filter" },
            "dir.print_filter_tpl" => if it { "Filtro: \"{q}\" — {visible} di {total} record" } else { "Filter: \"{q}\" — {visible} of {total} records" },
            "dir.print_filtered_count_tpl" => if it { "{visible} di {total} record" } else { "{visible} of {total} records" },
            "dir.print_all_tpl" => if it { "Tutti i record ({total})" } else { "All records ({total})" },
            "dir.print_title_staff" => if it { "Anagrafiche — Personale" } else { "Directory — Staff" },
            "dir.print_title_students" => if it { "Anagrafiche — Allievi" } else { "Directory — Students" },
            "dir.print_title_host_companies" => if it { "Anagrafiche — Aziende Ospitanti Stage" } else { "Directory — Stage Host Companies" },
            "dir.print_title_classrooms" => if it { "Anagrafiche — Aule e Laboratori" } else { "Directory — Classrooms & Labs" },
            "dir.print_title_subjects" => if it { "Anagrafiche — Materie e Moduli" } else { "Directory — Subjects & Modules" },
            "dir.no_matches" => if it { "Nessun risultato corrispondente alla ricerca." } else { "No matching records found." },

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
            "master.layout_label" => if it { "Layout" } else { "Layout" },
            "master.layout_grid" => if it { "Griglia Standard" } else { "Standard Grid" },
            "master.layout_holland" => if it { "Calendario Olandese" } else { "Holland Calendar" },
            "master.entry_order_label" => if it { "Ordine Lezioni" } else { "Entry Order" },
            "master.order_subject_first" => if it { "Ora e Materia / Aula e Personale" } else { "Time & Subject / Classroom & Staff" },
            "master.order_staff_first" => if it { "Ora e Personale / Aula e Materia" } else { "Time & Staff / Classroom & Subject" },

            "poster.month" => if it { "Mese" } else { "Month" },
            "poster.scope" => if it { "Ambito / Corso" } else { "Scope / Course" },
            "poster.paper" => if it { "Formato Foglio" } else { "Paper Size" },
            "poster.orientation" => if it { "Orientamento" } else { "Orientation" },
            "poster.landscape" => if it { "Orizzontale" } else { "Landscape" },
            "poster.portrait" => if it { "Verticale" } else { "Portrait" },
            "poster.all_rooms" => if it { "Tutte le Aule" } else { "All Rooms" },
            "poster.staff" => if it { "Personale" } else { "Staff" },
            "poster.all_staff" => if it { "Tutto il Personale" } else { "All Staff" },
            "poster.compact_mode" => if it { "Modalità compatta" } else { "Compact mode" },
            "poster.page_per_course" => if it { "1 pagina per corso" } else { "1 page per course" },
            "poster.email_schedule_btn" => if it { "Invia calendario" } else { "Email Schedule" },
            "poster.email_modal_title" => if it { "Invia Calendario Docente via Email" } else { "Email Teacher Schedule" },
            "poster.email_no_saved_email" => if it { "Nessuna email salvata per questo docente: inseriscine una qui sotto (o salvala nella pagina Personale)." } else { "No email saved for this teacher yet: enter one below (or save it on the Employees page)." },
            "poster.email_teacher_doc_title" => if it { "Calendario Docente" } else { "Teacher Schedule" },
            "poster.email_teacher_default_body" => if it { "In allegato il tuo calendario lezioni mensile in formato PDF." } else { "Please find attached your monthly teaching schedule in PDF format." },
            "poster.print_btn" => if it { "Stampa / Salva PDF" } else { "Print / Save as PDF" },
            "poster.back_master" => if it { "Calendario Generale" } else { "Master Calendar" },
            "poster.generated" => if it { "Generato il" } else { "Generated" },
            "poster.org_fallback" => if it { "Ente di Formazione" } else { "Training Organization" },

            // Course Print (/courses/{id}/print)
            "print.preview" => if it { "Anteprima di Stampa" } else { "Print Preview" },
            "print.download_csv" => if it { "Scarica CSV" } else { "Download CSV" },
            "print.back_calendar" => if it { "Torna al Calendario" } else { "Back to Calendar" },
            "print.doc_label" => if it { "Calendario Didattico" } else { "Teaching Timetable" },
            "print.view_mode" => if it { "Visualizzazione" } else { "View Mode" },
            "print.view_all" => if it { "Tutte" } else { "All" },
            "print.view_by_month" => if it { "Raggruppa per mese" } else { "Group by month" },
            "print.all_months" => if it { "Tutti i mesi" } else { "All months" },
            "print.all_years" => if it { "Tutti gli anni" } else { "All years" },
            "print.all_subjects" => if it { "Tutte le materie" } else { "All Subjects" },
            "print.month_subtotal" => if it { "Subtotale mese" } else { "Month Subtotal" },
            "print.scheduled_lessons" => if it { "Lezioni Pianificate" } else { "Scheduled Lessons" },
            "print.no_lessons" => if it { "Nessuna lezione ancora pianificata per questo corso." } else { "No lessons have been scheduled for this course yet." },
            "print.no_lessons_filtered" => if it { "Nessuna lezione corrisponde ai filtri selezionati." } else { "No lessons match the selected filters." },
            "print.col_date" => if it { "Data" } else { "Date" },
            "print.col_day" => if it { "Giorno" } else { "Day" },
            "print.col_time" => if it { "Orario" } else { "Time" },
            "print.col_hours" => if it { "Ore" } else { "Hours" },
            "print.col_subject" => if it { "Materia" } else { "Subject" },
            "print.col_employee" => if it { "Personale" } else { "Staff" },
            "print.total_lessons" => if it { "Totale Lezioni Pianificate" } else { "Total Scheduled Lessons" },
            "print.hours_by_subject" => if it { "Riepilogo Ore per Materia" } else { "Hours by Subject" },
            "print.no_subjects" => if it { "Nessuna materia collegata a questo corso." } else { "No subjects are linked to this course yet." },
            "print.legal_rep" => "Il Legale Rappresentante",
            "print.tutor" => "Il Tutor",
            "print.stamp_sig" => if it { "Timbro e Firma" } else { "Stamp & Signature" },
            "print.sig" => if it { "Firma" } else { "Signature" },
            "print.date_range_label" => if it { "Periodo" } else { "Date Range" },
            "print.filters_label" => if it { "Filtri" } else { "Filters" },
            "print.page_word" => if it { "Pagina" } else { "Page" },
            "print.email_btn" => if it { "Invia PDF (Test)" } else { "Email PDF (Test)" },
            "print.email_modal_title" => if it { "Invia Calendario PDF via Email (Test)" } else { "Send Schedule PDF via Email (Test)" },
            "print.email_to" => if it { "Email destinatario" } else { "Recipient Email" },
            "print.email_subject" => if it { "Oggetto" } else { "Subject" },
            "print.email_message" => if it { "Messaggio" } else { "Message" },
            "print.email_send" => if it { "Invia PDF" } else { "Send PDF" },
            "print.email_sending" => if it { "Invio in corso..." } else { "Sending..." },
            "print.email_scope_summary" => if it { "Allegato PDF" } else { "PDF Attachment" },
            "print.email_smtp_missing_hint" => if it { "SMTP non configurato: imposta SMTP_HOST e SMTP_FROM in .env per abilitare l'invio." } else { "SMTP is not configured: set SMTP_HOST and SMTP_FROM in .env to enable sending." },
            "print.email_smtp_not_configured" => if it { "Configurazione SMTP mancante: imposta SMTP_HOST e SMTP_FROM nel file .env e riavvia il server." } else { "SMTP is not configured: please set SMTP_HOST and SMTP_FROM in .env and restart the server." },
            "print.email_invalid_recipient" => if it { "Inserisci un indirizzo email destinatario valido." } else { "Please enter a valid recipient email address." },
            "print.email_sent_ok" => if it { "Email con PDF allegato inviata con successo" } else { "Email with PDF attachment sent successfully" },
            "print.email_default_body" => if it { "In allegato il calendario didattico aggiornato in formato PDF." } else { "Please find attached the updated teaching timetable in PDF format." },
            "print.email_students_btn" => if it { "Invia agli studenti" } else { "Email Students" },
            "print.email_students_title" => if it { "Invia Calendario PDF a Tutti gli Studenti" } else { "Send Schedule PDF to All Students" },
            "print.email_students_recipients" => if it { "Destinatari con email valida" } else { "Recipients with valid email" },
            "print.email_students_skipped" => if it { "Saltati (senza email)" } else { "Skipped (no email)" },
            "print.email_students_none" => if it { "Nessuno studente di questo corso ha un indirizzo email valido." } else { "No students in this course have a valid email address." },
            "print.email_students_manage" => if it { "Gestisci elenco studenti" } else { "Manage student roster" },
            "print.email_students_send" => if it { "Invia a tutti" } else { "Send to All" },
            "print.email_students_sent_label" => if it { "Inviate" } else { "Sent" },
            "print.email_students_failed_label" => if it { "Fallite" } else { "Failed" },
            "print.send_email_btn" => if it { "Invia Email" } else { "Send Email" },
            "print.send_email_title" => if it { "Invia Calendario PDF via Email" } else { "Send Schedule PDF via Email" },
            "print.send_email_action" => if it { "Invia" } else { "Send" },
            "print.email_with_email_suffix" => if it { "con email" } else { "with email" },
            "print.email_select_all" => if it { "Seleziona tutti" } else { "Select All" },
            "print.email_select_none" => if it { "Nessuno" } else { "None" },
            "print.email_no_email_tag" => if it { "nessuna email" } else { "no email" },
            "print.email_no_students_course" => if it { "Nessuno studente iscritto a questo corso." } else { "No students enrolled in this course." },
            "print.email_no_staff_course" => if it { "Nessun docente o tutor assegnato a questo corso." } else { "No staff assigned to this course." },
            "print.email_extra_label" => if it { "Email aggiuntiva / di test (opzionale)" } else { "Additional / Test Email (optional)" },
            "print.email_extra_hint" => if it { "Inserisci uno o più indirizzi separati da virgola per test rapidi o copie aggiuntive." } else { "Enter one or more comma-separated email addresses for quick tests or extra copies." },
            "print.email_no_recipients" => if it { "Seleziona almeno un destinatario o inserisci un indirizzo email valido." } else { "Select at least one recipient or enter a valid email address." },
            "print.email_invalid_extra" => if it { "Indirizzo email non valido nel campo aggiuntivo" } else { "Invalid email address in Additional / Test Email" },

            // Course Students (/courses/{id}/students)
            "cstud.nav_btn" => if it { "Studenti" } else { "Students" },
            "cstud.title" => if it { "Studenti del Corso" } else { "Course Students" },
            "cstud.subtitle" => if it { "Gestisci l'elenco studenti del corso con email e cellulare per l'invio massivo del calendario PDF." } else { "Manage this course's student roster with email and mobile phone for bulk PDF schedule delivery." },
            "cstud.with_email" => if it { "Con email" } else { "With email" },
            "cstud.missing_email" => if it { "Senza email" } else { "Missing email" },
            "cstud.add_heading" => if it { "Aggiungi Studente" } else { "Add Student" },
            "cstud.full_name" => if it { "Nome e Cognome" } else { "Full Name" },
            "cstud.add_btn" => if it { "Aggiungi Studente" } else { "Add Student" },
            "cstud.csv_heading" => if it { "Importa da CSV" } else { "CSV Import" },
            "cstud.csv_hint" => if it { "Carica o incolla righe nel formato full_name,email,phone (intestazione opzionale, separatore virgola o punto e virgola)." } else { "Upload or paste rows as full_name,email,phone (header optional, comma or semicolon separated)." },
            "cstud.csv_file_label" => if it { "File CSV (opzionale)" } else { "CSV File (optional)" },
            "cstud.csv_paste_label" => if it { "Contenuto CSV" } else { "CSV Content" },
            "cstud.csv_import_btn" => if it { "Importa Studenti" } else { "Import Students" },
            "cstud.csv_empty_err" => if it { "Incolla o carica un file CSV prima di importare." } else { "Paste or upload CSV data before importing." },
            "cstud.roster_caption" => if it { "Elenco Studenti del Corso" } else { "Course Student Roster" },
            "cstud.col_added" => if it { "Aggiunto" } else { "Added" },
            "cstud.empty" => if it { "Nessuno studente inserito per questo corso. Aggiungine uno dal modulo o importa un CSV." } else { "No students added to this course yet. Add one using the form or import a CSV." },
            "cstud.no_email_skipped" => if it { "Email mancante (saltato in invio)" } else { "No email (skipped in bulk send)" },
            "cstud.edit_title" => if it { "Modifica Studente" } else { "Edit Student" },
            "cstud.source_enrolled" => if it { "Anagrafica" } else { "Directory" },
            "cstud.enroll_dir_heading" => if it { "Iscrivi da Anagrafica" } else { "Enroll from Directory" },
            "cstud.enroll_dir_btn" => if it { "+ Iscrivi da Anagrafica" } else { "+ Enroll from Directory" },
            "cstud.enroll_dir_hint" => if it { "Collega uno studente già presente in Anagrafica → Allievi." } else { "Link a student already saved in Directory → Students." },
            "cstud.email_attach_pdf_cb" => if it { "Allega il calendario PDF di questo corso" } else { "Attach this course's schedule PDF" },

            // Email Logs (/admin/email-logs)
            "elog.title" => if it { "Registro Email" } else { "Email Logs" },
            "elog.subtitle" => if it { "Storico delle email con calendario PDF inviate a destinatari di test, personale e studenti." } else { "History of schedule PDF emails sent to test recipients, staff members, and students." },
            "elog.recent_caption" => if it { "Invii Email Recenti" } else { "Recent Email Sends" },
            "elog.col_type" => if it { "Tipo" } else { "Type" },
            "elog.col_sent_at" => if it { "Inviata il" } else { "Sent At" },
            "elog.col_recipient" => if it { "Destinatario" } else { "Recipient" },
            "elog.col_context" => if it { "Corso / Personale" } else { "Course / Staff" },
            "elog.col_status" => if it { "Stato" } else { "Status" },
            "elog.col_error" => if it { "Errore" } else { "Error" },
            "elog.type_test" => "Test",
            "elog.type_staff" => if it { "Personale" } else { "Staff" },
            "elog.type_student" => if it { "Studente" } else { "Student" },
            "elog.type_host_company" => if it { "Azienda Ospitante" } else { "Host Company" },
            "elog.type_smtp_test" => if it { "Test SMTP" } else { "SMTP Test" },
            "elog.type_staff_ical" => if it { "iCal Personale" } else { "Staff iCal" },
            "elog.type_student_ical" => if it { "iCal Allievo" } else { "Student iCal" },
            "elog.type_course_ical" => if it { "iCal Corso" } else { "Course iCal" },
            "elog.type_password_reset" => if it { "Reset Password" } else { "Password Reset" },
            "smtp_test.title" => if it { "Verifica SMTP — Invia Email di Prova" } else { "SMTP Health Check — Send Test Email" },
            "smtp_test.desc" => if it { "Invia un breve messaggio di prova per verificare la configurazione SMTP; l'esito viene registrato nel log qui sotto." } else { "Send a short test message to verify your SMTP configuration; the outcome is recorded in the log below." },
            "smtp_test.recipient_label" => if it { "Email destinatario" } else { "Recipient email" },
            "smtp_test.btn" => if it { "Invia Email di Prova" } else { "Send Test Email" },
            "smtp_test.subject" => if it { "Email di prova SMTP — Course & Timetable Scheduler" } else { "SMTP Test Email — Course & Timetable Scheduler" },
            "smtp_test.body" => if it { "Questa è un'email di prova inviata da Course & Timetable Scheduler per confermare il corretto funzionamento della configurazione SMTP." } else { "This is a test email sent from Course & Timetable Scheduler to confirm your SMTP delivery settings are working properly." },
            "smtp_test.ok_prefix" => if it { "Email di prova inviata con successo a" } else { "Test email sent successfully to" },
            "smtp_test.err_invalid_email" => if it { "Inserisci un indirizzo email destinatario valido." } else { "Please enter a valid recipient email address." },
            "elog.status_sent" => if it { "Inviata" } else { "Sent" },
            "elog.status_failed" => if it { "Fallita" } else { "Failed" },
            "elog.empty" => if it { "Nessun invio email registrato." } else { "No email sends recorded yet." },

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
            "emp.add_modal_btn" => if it { "+ Aggiungi Dipendente" } else { "+ Add Employee" },
            "emp.empty" => if it { "Nessun dipendente registrato. Clicca + Aggiungi Dipendente per iniziare." } else { "No employees yet. Click + Add Employee to add one." },
            "emp.list_caption" => if it { "Elenco Personale" } else { "All Employees" },
            "emp.col_person" => if it { "Persona" } else { "Employee" },
            "emp.col_type_role" => if it { "Tipo / Ruolo" } else { "Type / Role" },
            "emp.col_subjects" => if it { "Materie Abilitate" } else { "Qualified Subjects" },
            "emp.col_contact" => if it { "Contatti" } else { "Contacts" },
            "emp.mobile_phone" => if it { "Cellulare" } else { "Mobile Phone" },
            "emp.no_email_badge" => if it { "Email mancante" } else { "No email" },
            "emp.email_schedule_btn" => if it { "Invia calendario" } else { "Email schedule" },
            "emp.email_schedule_disabled" => if it { "Aggiungi prima un indirizzo email" } else { "Add an email address first" },
            "emp.edit_title" => if it { "Modifica Persona" } else { "Edit Employee" },
            "emp.qualified_subjects_label" => if it { "Materie Abilitate all'Insegnamento" } else { "Qualified Subjects" },

            // Subjects (/subjects)
            "subj.title" => if it { "Materie / Unità Formative" } else { "Subjects & Modules" },
            "subj.subtitle" => if it { "Catalogo delle Unità Formative (Aula, Stage, Orientamento, Start-Up) e ore standard." } else { "Catalog of training units (Classroom, Stage, Orientamento, Start-Up) and default hours." },
            "subj.add_heading" => if it { "Aggiungi Materia" } else { "Add Subject" },
            "subj.default_hours" => if it { "Ore Standard" } else { "Default Hours" },
            "subj.add_btn" => if it { "Aggiungi Materia" } else { "Add Subject" },
            "subj.list_caption" => if it { "Catalogo Materie" } else { "All Subjects" },
            "subj.delete_title" => if it { "Eliminare la materia?" } else { "Delete Subject?" },
            "subj.delete_msg_prefix" => if it { "Verrà eliminata definitivamente " } else { "This will permanently delete " },
            "subj.delete_msg_suffix" => if it { " dal catalogo delle materie. Le materie attualmente utilizzate in corsi, lezioni o abilitazioni docenti non possono essere eliminate." } else { " from the subjects catalog. Subjects currently used in courses, scheduled lessons, or teacher qualifications cannot be deleted." },
            "subj.delete_confirm" => if it { "Elimina Materia" } else { "Delete Subject" },
            "subj.cannot_delete_title" => if it { "Impossibile eliminare la materia" } else { "Cannot Delete Subject" },
            "subj.cannot_delete_tpl" => if it { "Questa materia non può essere eliminata perché è attualmente utilizzata in: {items}. Rimuovi prima questi riferimenti." } else { "This subject cannot be deleted because it is currently used in: {items}. Remove those references first." },
            "subj.in_use_courses_tpl" => if it { "{n} corso/i" } else { "{n} course(s)" },
            "subj.in_use_lessons_tpl" => if it { "{n} lezione/i programmata/e" } else { "{n} scheduled lesson(s)" },
            "subj.in_use_teachers_tpl" => if it { "{n} docente/i" } else { "{n} teacher(s)" },
            "emp.delete_title" => if it { "Eliminare il dipendente?" } else { "Delete Employee?" },
            "emp.delete_msg_prefix" => if it { "Verrà eliminato definitivamente " } else { "This will permanently delete " },
            "emp.delete_msg_suffix" => if it { " dall'anagrafica del personale. I dipendenti assegnati a lezioni programmate non possono essere eliminati." } else { " from the staff directory. Employees assigned to scheduled lessons cannot be deleted." },
            "emp.delete_confirm" => if it { "Elimina Dipendente" } else { "Delete Employee" },
            "emp.cannot_delete_title" => if it { "Impossibile eliminare il dipendente" } else { "Cannot Delete Employee" },
            "emp.cannot_delete_tpl" => if it { "Questo dipendente non può essere eliminato perché è assegnato a {n} lezione/i programmata/e. Riassegna o rimuovi prima tali lezioni." } else { "This employee cannot be deleted because they are assigned to {n} scheduled lesson(s). Reassign or remove those lessons first." },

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
            "stud.add_modal_btn" => if it { "+ Aggiungi Studente" } else { "+ Add Student" },
            "stud.list_caption" => if it { "Elenco Allievi" } else { "All Students" },
            "stud.empty" => if it { "Nessun allievo registrato." } else { "No students added yet." },
            "stud.edit_title" => if it { "Modifica Allievo" } else { "Edit Student" },
            "stud.email_btn" => if it { "Email" } else { "Email" },
            "stud.no_email_tip" => if it { "Nessun indirizzo email" } else { "No email address" },
            "stud.email_modal_title" => if it { "Invia Email all'Allievo" } else { "Send Email to Student" },
            "stud.email_attach_label" => if it { "Allega calendario PDF del corso (opzionale)" } else { "Attach Course Schedule PDF (optional)" },
            "stud.email_direct_only" => if it { "Messaggio diretto (nessun allegato PDF)" } else { "Direct message (no PDF attachment)" },
            "stud.email_default_subject" => if it { "Comunicazione segreteria didattica" } else { "Message from Training Office" },
            "stud.email_default_body" => if it { "Gentile allievo," } else { "Dear student," },
            "stud.email_sent_ok" => if it { "Email inviata con successo" } else { "Email sent successfully" },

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
            "school.after_lesson_save" => if it { "Dopo aver pianificato una lezione" } else { "After Scheduling a Lesson" },
            "school.after_lesson_save_close" => if it { "Chiudi automaticamente la finestra" } else { "Close modal automatically" },
            "school.after_lesson_save_advance" => if it { "Mantieni aperta e avanza fascia oraria" } else { "Keep modal open & advance time slot" },
            "school.after_lesson_save_keep" => if it { "Mantieni aperta e nascondi avviso fino alla modifica" } else { "Keep modal open & hide clash warning until edited" },
            "school.after_lesson_save_hint" => if it { "Chiudere la finestra evita falsi avvisi di auto-sovrapposizione sui corsi che saltano giorni, mentre avanzare la fascia oraria velocizza l'inserimento di più sessioni nello stesso giorno." } else { "Closing the modal avoids false-positive self-clash warnings on courses that skip days, while advancing the time slot speeds up scheduling multiple sessions on the same day." },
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
            "users.edit_title" => if it { "Modifica Utente" } else { "Edit User" },
            "users.edit_pw_optional" => if it { "Nuova Password (opzionale — lascia vuoto per mantenere quella attuale)" } else { "New Password (optional — leave blank to keep current password)" },
            "users.updated_ok" => if it { "Utente aggiornato con successo." } else { "User updated successfully." },
            "users.no_email_tag" => if it { "nessuna email" } else { "no email" },
            "users.initial_pw" => if it { "Password Iniziale (min 8 caratteri)" } else { "Initial Password (min 8 chars)" },
            "users.create_btn" => if it { "Crea Utente" } else { "Create User" },
            "users.role_staff" => if it { "STAFF (Accesso Standard)" } else { "STAFF (Standard Access)" },
            "users.role_admin" => if it { "ADMIN (Accesso Completo + Gestione Utenti)" } else { "ADMIN (Full Access + User Management)" },
            "users.new_pw" => if it { "Nuova Password (min 8 caratteri)" } else { "New Password (min 8 chars)" },
            "users.update_pw" => if it { "Aggiorna Password" } else { "Update Password" },
            "users.pw_updated" => if it { "Password aggiornata con successo." } else { "Password updated successfully." },
            "users.status" => if it { "Stato" } else { "Status" },
            "users.active" => if it { "Attivo" } else { "Active" },
            "users.disabled" => if it { "Disabilitato" } else { "Disabled" },
            "users.enable" => if it { "Abilita" } else { "Enable" },
            "users.disable" => if it { "Disabilita" } else { "Disable" },
            "users.err_self_disable" => if it { "Non puoi disabilitare il tuo account mentre sei connesso." } else { "You cannot disable your own account while signed in." },
            "users.err_protected" => if it { "Operazione non consentita su questo account protetto." } else { "Operation not permitted on this protected account." },
            "users.confirm_disable" => if it { "Disabilitare questo utente? Le sue sessioni attive verranno terminate immediatamente." } else { "Disable this user? Their active sessions will be ended immediately." },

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

            // Day Quick-Action Context Menu
            "day_menu.more_actions" => if it { "Altre azioni" } else { "More actions" },
            "day_menu.add_lesson" => if it { "Aggiungi lezione" } else { "Add Lesson" },
            "day_menu.fill_from_here" => if it { "Compila intervallo da qui" } else { "Fill Date Range from here" },
            "day_menu.shift_from_here" => if it { "Sposta blocco / spazio da qui" } else { "Shift Block / Gap from here" },
            "day_menu.delete_from_here" => if it { "Elimina intervallo da qui" } else { "Delete Range from here" },
            "day_menu.delete_lesson" => if it { "Elimina lezione" } else { "Delete lesson" },
            "day_menu.delete_lesson_confirm" => if it { "Eliminare questa lezione?" } else { "Delete this lesson?" },
            "day_menu.lesson_deleted" => if it { "Lezione eliminata." } else { "Lesson deleted." },
            "day_menu.manage_day" => if it { "Visualizza / Gestisci giorno" } else { "View / Manage Day" },
            "day_menu.manage_holidays" => if it { "Gestisci festività" } else { "Manage Holidays" },

            // Employee Hours Summary (/employees/hours)
            "eh.title" => if it { "Riepilogo Ore Personale" } else { "Employee Hours Summary" },
            "eh.subtitle" => if it { "Monitora ore assegnate, ore pianificate (usate), ore residue e utilizzo per ciascun docente e tutor." } else { "Track assigned, scheduled (used), remaining hours, and utilization for every instructor and tutor." },
            "eh.nav_btn" => if it { "Riepilogo Ore" } else { "Hours Summary" },
            "eh.kpi_employees" => if it { "Personale Totale" } else { "Total Employees" },
            "eh.kpi_assigned" => if it { "Ore Assegnate Totali" } else { "Total Assigned Hours" },
            "eh.kpi_used" => if it { "Ore Usate (Pianificate)" } else { "Total Used Hours" },
            "eh.kpi_remaining" => if it { "Ore Residue Totali" } else { "Total Remaining Hours" },
            "eh.role_filter" => if it { "Ruolo" } else { "Role" },
            "eh.role_all" => if it { "Tutti i ruoli" } else { "All roles" },
            "eh.role_teacher" => if it { "Docenti" } else { "Teachers" },
            "eh.role_tutor" => if it { "Tutor" } else { "Tutors" },
            "eh.role_cooperator" => if it { "Staff / Collaboratori" } else { "Staff / Cooperators" },
            "eh.col_employee" => if it { "Dipendente / Docente" } else { "Employee" },
            "eh.col_role" => if it { "Ruolo" } else { "Role" },
            "eh.col_assigned" => if it { "Ore Assegnate" } else { "Assigned Hours" },
            "eh.col_used" => if it { "Ore Usate" } else { "Used Hours" },
            "eh.col_remaining" => if it { "Ore Residue" } else { "Remaining Hours" },
            "eh.col_utilization" => if it { "Utilizzo" } else { "Utilization" },
            "eh.over_allocated" => if it { "Sovra-allocato" } else { "Over-allocated" },
            "eh.completed" => if it { "Completato" } else { "Completed" },
            "eh.shared_badge" => if it { "Condivisa" } else { "Shared" },
            "eh.shared_note" => if it { "Nota: le materie condivise tra più docenti qualificati mostrano le ore totali della materia su ciascun docente (contrassegnate 'Condivisa'), ma vengono conteggiate una sola volta nel totale KPI in alto." } else { "Note: subjects shared by multiple qualified employees display the subject's required hours on each linked employee (tagged 'Shared'), but are deduplicated in the top KPI total." },
            "eh.breakdown_title" => if it { "Dettaglio per Corso e Materia" } else { "Per-Course & Subject Breakdown" },
            "eh.no_breakdown" => if it { "Nessuna materia assegnata o lezione pianificata nei filtri correnti." } else { "No assigned subjects or scheduled lessons under the current filters." },
            "eh.empty_title" => if it { "Nessun dipendente trovato" } else { "No employees match these filters" },
            "eh.empty_desc" => if it { "Prova a modificare o azzerare i filtri per visualizzare tutti i dipendenti." } else { "Try adjusting or clearing the filters to see all employees." },
            "eh.print_btn" => if it { "Stampa / PDF" } else { "Print / PDF" },
            "eh.export_csv" => if it { "Esporta CSV" } else { "Export CSV" },
            "eh.toggle_details" => if it { "Dettagli" } else { "Details" },

            // Change Time Range
            "upd_time.btn" => if it { "Cambia Orari" } else { "Change Times" },
            "upd_time.menu_from_here" => if it { "Cambia orari da qui" } else { "Change times from here" },
            "upd_time.title" => if it { "Cambia Fascia Oraria" } else { "Change Time Range" },
            "upd_time.desc" => if it { "Aggiorna ora di inizio e ora di fine per le lezioni nell'intervallo selezionato, verificando conflitti di docenti e aule." } else { "Bulk-update start and end times for lessons in the selected date range, checking for employee and classroom conflicts." },
            "upd_time.from_date" => if it { "Dalla data" } else { "From date" },
            "upd_time.to_date" => if it { "Alla data (opzionale)" } else { "To date (optional)" },
            "upd_time.new_start" => if it { "Nuova ora inizio" } else { "New start time" },
            "upd_time.new_end" => if it { "Nuova ora fine" } else { "New end time" },
            "upd_time.hours_change" => if it { "Variazione ore totali" } else { "Total hours change" },
            "upd_time.apply_btn" => if it { "Applica Modifiche" } else { "Apply Changes" },
            "upd_time.applying" => if it { "Aggiornamento..." } else { "Updating..." },
            "upd_time.success_prefix" => if it { "Orari aggiornati per" } else { "Times updated for" },
            "upd_time.success_mid" => if it { "lezioni con successo" } else { "lesson(s) successfully" },
            "upd_time.invalid_times" => if it { "La nuova ora di fine deve essere successiva alla nuova ora di inizio." } else { "New end time must be after new start time." },

            // Help / User Manual (/help)
            "help.title" => if it { "Guida Utente" } else { "User Manual" },
            "help.subtitle" => if it { "Manuale operativo per gestire corsi, calendari, docenti, ore e stampe." } else { "Operational guide for managing courses, timetables, staff hours, and printouts." },
            "help.toc" => if it { "Indice dei Contenuti" } else { "Table of Contents" },
            "help.print_btn" => if it { "Stampa / Salva PDF" } else { "Print / Save as PDF" },
            "help.back_top" => if it { "Torna su" } else { "Back to top" },
            "help.updated_stamp" => if it { "Aggiornato Dicembre 2026" } else { "Updated December 2026" },

            // Brand / Credits & Copyright
            "brand.developed_by" => if it { "Sviluppato da" } else { "Developed by" },
            "brand.copyright_full" => if it {
                "© 2026–2027 Mediavobis di Ardito Alfredo · Viale Luigi Cadorna 24/B, 70033 Corato (BA), Italy — Tutti i diritti riservati"
            } else {
                "© 2026–2027 Mediavobis di Ardito Alfredo · Viale Luigi Cadorna 24/B, 70033 Corato (BA), Italy — All rights reserved"
            },
            "brand.footer_city" => "Corato (BA), Italy",
            "brand.version" => if it { "Versione" } else { "Version" },

            // Slot Collision (Overwrite vs Shift Right)
            "coll.title" => if it { "Fascia Oraria Già Occupata" } else { "Time Slot Already Occupied" },
            "coll.subtitle" => if it { "Questo corso ha già una lezione pianificata in questa fascia. Scegli come procedere:" } else { "This course already has a lesson scheduled in this slot. Choose how to proceed:" },
            "coll.current_slot" => if it { "Attualmente in questa fascia" } else { "Currently occupying this slot" },
            "coll.overwrite_title" => if it { "Opzione 1 — Sovrascrivi" } else { "Option 1 — Overwrite" },
            "coll.overwrite_desc" => if it { "Sostituisce la lezione esistente in questa fascia con quella nuova, lasciando invariate tutte le altre date." } else { "Replaces the existing lesson(s) in this slot with the new lesson, leaving all other dates unchanged." },
            "coll.overwrite_btn" => if it { "Sovrascrivi" } else { "Overwrite" },
            "coll.overwriting_btn" => if it { "Sovrascrittura..." } else { "Overwriting..." },
            "coll.shift_title" => if it { "Opzione 2 — Sposta a destra e inserisci" } else { "Option 2 — Shift Right & Insert" },
            "coll.shift_desc" => if it { "Sposta in avanti di 1 giorno didattico attivo (saltando weekend e festività) la lezione occupata e tutte le lezioni successive del corso, inserendo la nuova lezione nello spazio liberato." } else { "Pushes the occupied lesson and all subsequent lessons in this course forward by 1 active teaching day (skipping weekends and holidays), then inserts the new lesson in the freed slot." },
            "coll.shift_btn" => if it { "Sposta a destra e inserisci" } else { "Shift Right & Insert" },
            "coll.shifting_btn" => if it { "Spostamento..." } else { "Shifting..." },
            "coll.ready" => if it { "Pronto — nessun conflitto rilevato." } else { "Ready — no conflicts detected." },
            "coll.blocked" => if it { "Bloccato per conflitto docente/aula:" } else { "Blocked due to teacher/classroom conflict:" },
            "coll.shift_summary_prefix" => if it { "Lezioni che slitteranno in avanti di +1 giorno attivo:" } else { "Lessons that will shift forward by +1 active day:" },
            "coll.preview_more" => if it { "altre lezioni..." } else { "more lesson(s)..." },
            "coll.overwrite_success" => if it { "Lezione sovrascritta con successo." } else { "Lesson overwritten successfully." },
            "coll.shift_success_prefix" => if it { "Lezione inserita e" } else { "Lesson inserted and" },
            "coll.shift_success_suffix" => if it { "lezioni spostate avanti di 1 giorno attivo." } else { "lesson(s) shifted forward by 1 active day." },
            "coll.same_course_occupied" => if it { "(Occupata in questo corso)" } else { "(Occupied in this course)" },

            // Over-scheduling Persistent Alert
            "oversched.banner_title" => if it { "Attenzione: ore pianificate in eccesso" } else { "Warning: Over-scheduled hours detected" },
            "oversched.banner_desc" => if it { "Il totale del corso o una o più materie superano le ore previste. Riduci o elimina le lezioni in eccesso per risolvere questo avviso." } else { "The course total or one or more subjects exceed their required hours. Remove or shorten the extra lessons to clear this alert." },
            "oversched.review_btn" => if it { "Verifica Materie del Corso" } else { "Review Course Subjects" },
            "oversched.badge" => if it { "Sovra-pianificato" } else { "Over-scheduled" },

            // Bulk Replace Teacher / Tutor
            "rep_emp.btn" => if it { "Sostituisci Docente" } else { "Replace Staff" },
            "rep_emp.short_btn" => if it { "Sostituisci" } else { "Replace" },
            "rep_emp.title" => if it { "Sostituisci Docente / Tutor" } else { "Replace Teacher / Tutor" },
            "rep_emp.desc" => if it { "Riassegna in blocco le lezioni di questo corso da un docente o tutor a un altro, filtrando per date, materia e ruolo, con controllo automatico dei conflitti." } else { "Bulk-reassign lessons in this course from one employee to another, filtered by date range, subject, and role, with automatic conflict checking." },
            "rep_emp.from_emp" => if it { "Da Docente / Tutor" } else { "From Employee" },
            "rep_emp.to_emp" => if it { "A Docente / Tutor" } else { "To Employee" },
            "rep_emp.select_from" => if it { "— Seleziona chi sostituire —" } else { "— Select employee to replace —" },
            "rep_emp.select_to" => if it { "— Seleziona nuovo docente/tutor —" } else { "— Select replacement employee —" },
            "rep_emp.subject" => if it { "Materia (opzionale)" } else { "Subject (optional)" },
            "rep_emp.role_filter" => if it { "Ruolo" } else { "Role" },
            "rep_emp.role_all" => if it { "Tutti" } else { "All" },
            "rep_emp.role_teacher" => if it { "Docente" } else { "Teacher" },
            "rep_emp.role_tutor" => "Tutor",
            "rep_emp.this_day_only" => if it { "Solo questo giorno" } else { "This day only" },
            "rep_emp.pick_to_preview" => if it { "Seleziona il nuovo docente/tutor per visualizzare automaticamente anteprima, ore totali ed eventuali conflitti." } else { "Select a replacement employee to automatically preview matching lessons, total hours, and any conflicts." },
            "rep_emp.apply_btn" => if it { "Conferma Sostituzione" } else { "Confirm Replacement" },
            "rep_emp.applying" => if it { "Sostituzione..." } else { "Replacing..." },
            "rep_emp.total_hours" => if it { "Ore da riassegnare" } else { "Hours to reassign" },
            "rep_emp.success_prefix" => if it { "Riassegnate" } else { "Reassigned" },
            "rep_emp.success_mid" => if it { "lezioni con successo" } else { "lesson(s) successfully" },
            "rep_emp.same_emp" => if it { "Il docente di destinazione deve essere diverso da quello di origine." } else { "Replacement employee must be different from the current employee." },
            "rep_emp.select_both" => if it { "Seleziona sia il docente di origine che quello di destinazione." } else { "Please select both From Employee and To Employee." },

            // Shift Entire Course Start Date
            "shift_start.btn" => if it { "Sposta Inizio Corso" } else { "Shift Course Start" },
            "shift_start.title" => if it { "Sposta Data di Inizio Corso" } else { "Shift Entire Course Start Date" },
            "shift_start.desc" => if it { "Sposta la data di inizio del corso e tutte le lezioni pianificate avanti o indietro, saltando automaticamente weekend, giorni non attivi e festività e controllando eventuali conflitti di docenti o aule." } else { "Move the course start date and every scheduled lesson forward or backward, automatically skipping weekends, non-active weekdays, and holidays while checking for teacher and classroom overlaps." },
            "shift_start.current_start" => if it { "Data inizio attuale" } else { "Current Start Date" },
            "shift_start.new_start" => if it { "Nuova data inizio" } else { "New Start Date" },
            "shift_start.first_lesson" => if it { "Prima lezione" } else { "First lesson" },
            "shift_start.last_lesson" => if it { "Ultima lezione / Fine prevista" } else { "Last lesson / Projected end" },
            "shift_start.lessons_offset" => if it { "Lezioni e spostamento" } else { "Lessons & offset" },
            "shift_start.active_days" => if it { "giorni didattici attivi" } else { "active teaching days" },
            "shift_start.holidays_skipped" => if it { "festività saltate" } else { "holidays skipped" },
            "shift_start.apply_btn" => if it { "Conferma Spostamento Corso" } else { "Confirm Course Shift" },
            "shift_start.applying" => if it { "Spostamento corso..." } else { "Shifting course..." },
            "shift_start.select_date" => if it { "Seleziona una nuova data di inizio." } else { "Please select a new start date." },
            "shift_start.invalid_date" => if it { "Inserisci una data valida nel formato gg-mm-aaaa (es. 11-01-2027)." } else { "Please enter a valid date in dd-mm-yyyy format (e.g. 11-01-2027)." },
            "shift_start.pick_date" => if it { "Apri calendario" } else { "Open calendar picker" },
            "shift_start.date_placeholder" => if it { "gg-mm-aaaa" } else { "dd-mm-yyyy" },
            "shift_start.no_change" => if it { "La nuova data di inizio coincide con quella attuale." } else { "The new start date is the same as the current start date." },
            "shift_start.no_lessons_note" => if it { "Nessuna lezione pianificata da spostare: verrà aggiornata solo la data di inizio corso." } else { "No scheduled lessons to move: only the course start date will be updated." },
            "shift_start.success_prefix" => if it { "Inizio corso spostato al" } else { "Course start shifted to" },
            "shift_start.success_mid" => if it { "lezioni aggiornate" } else { "lesson(s) updated" },

            // Reports / Overview Dashboard (/reports)
            "rep.title" => if it { "Report e Panoramica" } else { "Reports & Overview" },
            "rep.subtitle" => if it { "Statistiche in tempo reale su corsi, docenti e materie, controlli di coerenza ed esportazioni." } else { "Live statistics across all courses, teachers, and subjects, health checks, and exports." },
            "rep.export_courses_csv" => if it { "Esporta Corsi CSV" } else { "Export Courses CSV" },
            "rep.export_teachers_csv" => if it { "Esporta Docenti CSV" } else { "Export Teachers CSV" },
            "rep.kpi_courses" => if it { "Corsi Totali" } else { "Total Courses" },
            "rep.kpi_active" => if it { "Attivi" } else { "Active" },
            "rep.kpi_upcoming" => if it { "In arrivo" } else { "Upcoming" },
            "rep.kpi_completed" => if it { "Completati" } else { "Completed" },
            "rep.kpi_hours" => if it { "Ore Pianificate / Previste" } else { "Scheduled vs. Required Hours" },
            "rep.kpi_warnings" => if it { "Avvisi Attivi" } else { "Active Warnings" },
            "rep.kpi_warnings_hint" => if it { "Vai al pannello avvisi" } else { "Jump to warnings panel" },
            "rep.kpi_missing_subj" => if it { "Materie Senza Docenti" } else { "Subjects Missing Instructors" },
            "rep.kpi_missing_hint" => if it { "Materie d'aula senza personale qualificato" } else { "Classroom subjects with 0 qualified staff" },
            "rep.warnings_title" => if it { "Avvisi e Controlli di Stato" } else { "Warnings & Health Checks" },
            "rep.warnings_empty" => if it { "Nessun avviso attivo: tutti i corsi, le ore e i docenti risultano configurati correttamente." } else { "No active warnings: all courses, hours, and instructors are properly configured." },
            "rep.warn_oversched" => if it { "Sovra-pianificato" } else { "Over-scheduled" },
            "rep.warn_missing_teacher" => if it { "Docente mancante" } else { "Missing Instructor" },
            "rep.warn_no_lessons" => if it { "Nessuna lezione" } else { "Zero Lessons" },
            "rep.warn_missing_room" => if it { "Aula mancante" } else { "Missing Classroom" },
            "rep.warn_incomplete" => if it { "Incompleto" } else { "Incomplete" },
            "rep.open_course" => if it { "Apri corso" } else { "Open course" },
            "rep.course_progress_title" => if it { "Avanzamento Corsi" } else { "Course Progress" },
            "rep.filter_all" => if it { "Tutti" } else { "All" },
            "rep.filter_warnings" => if it { "Con Avvisi" } else { "Has Warnings" },
            "rep.filter_incomplete" => if it { "Incompleti" } else { "Incomplete" },
            "rep.filter_ready" => if it { "Pronti" } else { "Ready" },
            "rep.col_course" => if it { "Corso" } else { "Course" },
            "rep.col_status" => if it { "Stato" } else { "Status" },
            "rep.col_dates" => if it { "Inizio → Fine Stimata" } else { "Start → Projected End" },
            "rep.col_req_h" => if it { "Previste (h)" } else { "Required h" },
            "rep.col_sched_h" => if it { "Pianificate (h)" } else { "Scheduled h" },
            "rep.col_rem_h" => if it { "Residue (h)" } else { "Remaining h" },
            "rep.col_progress" => if it { "% Avanzamento" } else { "% Progress" },
            "rep.col_warnings" => if it { "Avvisi" } else { "Warnings" },
            "rep.status_active" => if it { "Attivo" } else { "Active" },
            "rep.status_upcoming" => if it { "In arrivo" } else { "Upcoming" },
            "rep.status_completed" => if it { "Completato" } else { "Completed" },
            "rep.status_ready_ok" => if it { "OK" } else { "OK" },
            "rep.filter_no_match" => if it { "Nessun corso corrisponde al filtro selezionato." } else { "No courses match the selected filter." },
            "rep.breakdown_title" => if it { "Dettaglio per Docente e Materia" } else { "Teacher & Subject Breakdown" },
            "rep.tab_teachers" => if it { "Per Docente" } else { "By Teacher" },
            "rep.tab_subjects" => if it { "Per Materia" } else { "By Subject" },
            "rep.col_teacher" => if it { "Docente / Personale" } else { "Teacher / Staff" },
            "rep.col_courses_cnt" => if it { "Corsi" } else { "Courses" },
            "rep.col_subjects_cnt" => if it { "Materie" } else { "Subjects" },
            "rep.col_lessons_cnt" => if it { "Lezioni" } else { "Lessons" },
            "rep.col_qualified" => if it { "Docenti Qualificati" } else { "Qualified Staff" },
            "rep.no_teachers" => if it { "Nessun docente presente nel sistema." } else { "No employees found in the system." },
            "rep.no_subjects" => if it { "Nessuna materia collegata ai corsi." } else { "No subjects linked to courses yet." },
            "rep.teacher_courses_title" => if it { "Dettaglio lezioni per corso" } else { "Per-course scheduled breakdown" },
            "rep.no_teacher_lessons" => if it { "Nessuna lezione pianificata per questo dipendente." } else { "No scheduled lessons for this employee yet." },
            "rep.sections_label" => if it { "Sezioni:" } else { "Sections:" },
            "rep.sec_warnings" => if it { "Avvisi e Controlli" } else { "Warnings & Health Checks" },
            "rep.sec_courses" => if it { "Avanzamento Corsi" } else { "Course Progress" },
            "rep.sec_breakdown" => if it { "Ripartizione Docenti e Materie" } else { "Teacher & Subject Breakdown" },
            "rep.sec_charts" => if it { "Panoramica Grafica" } else { "Visual Overview" },
            "rep.sec_empty" => if it { "Seleziona almeno una sezione da visualizzare." } else { "Select at least one section to display." },
            "rep.filter_from" => if it { "Dal" } else { "From" },
            "rep.filter_to" => if it { "Al" } else { "To" },
            "rep.filter_course" => if it { "Corso" } else { "Course" },
            "rep.filter_all_courses" => if it { "Tutti i corsi" } else { "All courses" },
            "rep.filter_apply" => if it { "Applica" } else { "Apply" },
            "rep.filter_reset" => if it { "Ripristina" } else { "Reset" },
            "rep.charts_title" => if it { "Panoramica Grafica" } else { "Visual Overview" },
            "rep.chart_teacher_title" => if it { "Distribuzione Carico Docenti" } else { "Teacher Workload Distribution" },
            "rep.chart_classroom_title" => if it { "Utilizzo Aule" } else { "Classroom Utilization" },
            "rep.chart_course_progress_title" => if it { "Avanzamento Corsi" } else { "Course Progress Overview" },
            "rep.chart_subject_progress_title" => if it { "Avanzamento Materie" } else { "Subject Progress" },
            "rep.chart_empty" => if it { "Nessuna lezione pianificata nel periodo selezionato." } else { "No scheduled lessons found for the selected period." },
            "rep.chart_subjects_empty" => if it { "Nessuna materia assegnata al corso selezionato." } else { "No subjects assigned to the selected course." },
            "rep.chart_courses_empty" => if it { "Nessun corso trovato per il filtro selezionato." } else { "No courses found for the selected filter." },
            "rep.chart_lessons_word" => if it { "lezioni" } else { "lessons" },
            "rep.chart_lesson_word" => if it { "lezione" } else { "lesson" },
            "rep.chart_courses_word" => if it { "corsi" } else { "courses" },
            "rep.chart_course_word" => if it { "corso" } else { "course" },
            "rep.chart_high_load" => if it { "Carico elevato" } else { "High workload" },
            "rep.chart_legend_scheduled" => if it { "Pianificate" } else { "Scheduled" },
            "rep.chart_legend_target" => if it { "Previste" } else { "Target" },
            "rep.chart_legend_over" => if it { "Sovra-pianificate" } else { "Over target" },

            // Admin Database Backup & Restore
            "backup.forbidden" => if it { "Accesso negato: solo gli amministratori possono gestire backup e ripristino del database." } else { "Forbidden: administrator role required to manage database backups and restores." },
            "backup.not_available" => if it { "Impossibile eseguire il backup: pg_dump non è installato o non è disponibile nel sistema." } else { "Backup unavailable: pg_dump is not installed or not found in PATH." },
            "backup.missing_db_url" => if it { "Configurazione database mancante (DATABASE_URL)." } else { "Database configuration missing (DATABASE_URL)." },
            "backup.failed" => if it { "Errore durante la generazione del backup PostgreSQL. Verifica i log del server." } else { "Failed to generate PostgreSQL backup. Check server logs for details." },
            "backup.page_title" => if it { "Backup e Ripristino Database" } else { "Database Backup & Restore" },
            "backup.page_subtitle" => if it { "Scarica un backup compresso del database PostgreSQL o ripristina un backup esistente con controlli di sicurezza." } else { "Download a compressed PostgreSQL backup or restore an existing backup with safety guardrails." },
            "backup.download_title" => if it { "Scarica Backup Database" } else { "Download Database Backup" },
            "backup.download_desc" => if it { "Genera e scarica immediatamente un dump PostgreSQL completo in formato compresso .sql.gz contenente schema e tutti i dati." } else { "Generate and immediately download a full compressed .sql.gz PostgreSQL dump containing the complete schema and data." },
            "backup.download_btn" => if it { "Scarica Backup (.sql.gz)" } else { "Download Backup (.sql.gz)" },
            "backup.restore_title" => if it { "Ripristina Database" } else { "Restore Database" },
            "backup.restore_warn" => if it { "Attenzione: il ripristino sostituisce integralmente i dati attuali del database con il contenuto del file caricato. Prima del ripristino viene salvato automaticamente uno snapshot di sicurezza." } else { "Warning: restoring replaces all current database data with the contents of the uploaded backup. An automatic pre-restore safety snapshot is saved right before restoring." },
            "backup.restore_file_label" => if it { "File di backup (.sql.gz o .sql)" } else { "Backup file (.sql.gz or .sql)" },
            "backup.restore_confirm_label" => if it { "Digita RESTORE per confermare" } else { "Type RESTORE to confirm" },
            "backup.restore_btn" => if it { "Ripristina Database" } else { "Restore Database" },
            "backup.restore_err_confirm" => if it { "Conferma non valida: digita esattamente RESTORE in maiuscolo per procedere." } else { "Invalid confirmation: type RESTORE in uppercase to proceed." },
            "backup.restore_err_no_file" => if it { "Seleziona un file di backup (.sql.gz o .sql) prima di procedere." } else { "Please select a backup file (.sql.gz or .sql) before submitting." },
            "backup.restore_err_ext" => if it { "Formato file non supportato: carica un file .sql.gz oppure .sql." } else { "Unsupported file type: please upload a .sql.gz or .sql file." },
            "backup.restore_err_corrupt_gz" => if it { "File .sql.gz non valido o danneggiato: impossibile decomprimere. Il database non è stato modificato." } else { "Invalid or corrupted .sql.gz archive: decompression failed. The database was not modified." },
            "backup.restore_err_empty_sql" => if it { "Il file SQL caricato è vuoto o non è testo UTF-8 valido. Il database non è stato modificato." } else { "Uploaded SQL file is empty or not valid UTF-8 text. The database was not modified." },
            "backup.restore_err_snapshot" => if it { "Impossibile creare lo snapshot automatico pre-ripristino; operazione annullata senza modificare il database." } else { "Failed to create automatic pre-restore snapshot; restore aborted with no changes made." },
            "backup.restore_err_psql_missing" => if it { "Impossibile ripristinare: psql non è installato o non è disponibile nel sistema." } else { "Restore unavailable: psql is not installed or not found in PATH." },
            "backup.restore_err_failed" => if it { "Ripristino fallito e annullato automaticamente (nessun dato perso). Dettaglio:" } else { "Restore failed and was rolled back automatically (no data lost). Detail:" },
            "backup.restore_success" => if it { "Database ripristinato con successo dal file caricato. Snapshot pre-ripristino salvato in:" } else { "Database restored successfully from the uploaded backup. Pre-restore snapshot saved to:" },

            // Self-service Change My Password (/account/password)
            "pw_change.title" => if it { "Cambia Password" } else { "Change Password" },
            "pw_change.subtitle" => if it { "Aggiorna la password del tuo account mantenendo attiva la sessione corrente." } else { "Update your account password while keeping your current session active." },
            "pw_change.current" => if it { "Password attuale" } else { "Current Password" },
            "pw_change.new" => if it { "Nuova password" } else { "New Password" },
            "pw_change.confirm" => if it { "Conferma nuova password" } else { "Confirm New Password" },
            "pw_change.hint" => if it { "Minimo 8 caratteri." } else { "Minimum 8 characters." },
            "pw_change.submit" => if it { "Aggiorna Password" } else { "Update Password" },
            "pw_change.success" => if it { "Password aggiornata con successo." } else { "Your password has been updated successfully." },
            "pw_change.err_current_empty" => if it { "Inserisci la password attuale." } else { "Please enter your current password." },
            "pw_change.err_current_wrong" => if it { "La password attuale non è corretta." } else { "Current password is incorrect." },
            "pw_change.err_too_short" => if it { "La nuova password deve contenere almeno 8 caratteri." } else { "New password must be at least 8 characters long." },
            "pw_change.err_mismatch" => if it { "La nuova password e la conferma non coincidono." } else { "New password and confirmation do not match." },

            // Admin Audit Log (/admin/audit-log)
            "audit.forbidden" => if it { "Accesso negato: solo gli amministratori possono visualizzare il registro attività." } else { "Forbidden: administrator role required to view the audit log." },
            "audit.title" => if it { "Log Audit" } else { "Audit Logs" },
            "audit.subtitle" => if it { "Cronologia in sola lettura delle modifiche a corsi, calendari, anagrafiche, utenti e impostazioni." } else { "Read-only history of changes across courses, timetables, directories, users, and settings." },
            "audit.recent_caption" => if it { "Eventi di audit recenti" } else { "Recent audit events" },
            "audit.total_badge" => if it { "Totale" } else { "Total" },
            "audit.export_csv" => if it { "Esporta CSV" } else { "Export CSV" },
            "audit.export_all_csv" => if it { "Esporta tutto CSV" } else { "Export All CSV" },
            "audit.filter_from" => if it { "Dal" } else { "From Date" },
            "audit.filter_to" => if it { "Al" } else { "To Date" },
            "audit.filter_user" => if it { "Utente" } else { "User" },
            "audit.filter_action" => if it { "Azione" } else { "Action" },
            "audit.filter_entity" => if it { "Entità" } else { "Entity Type" },
            "audit.filter_search" => if it { "Cerca nel riepilogo" } else { "Search summary" },
            "audit.filter_search_placeholder" => if it { "Es. nome corso, festività, #ID..." } else { "e.g. course name, holiday, #ID..." },
            "audit.filter_all" => if it { "Tutti" } else { "All" },
            "audit.apply_filters" => if it { "Filtra" } else { "Filter" },
            "audit.reset_filters" => if it { "Azzera" } else { "Reset" },
            "audit.showing" => if it { "Visualizzati" } else { "Showing" },
            "audit.of" => if it { "di" } else { "of" },
            "audit.page" => if it { "Pagina" } else { "Page" },
            "audit.prev" => if it { "Precedente" } else { "Previous" },
            "audit.next" => if it { "Successiva" } else { "Next" },
            "audit.empty_count" => if it { "0 eventi trovati" } else { "0 events found" },
            "audit.empty" => if it { "Nessun evento registrato per i filtri selezionati." } else { "No audit events match the selected filters." },
            "audit.col_time" => if it { "Data / Ora" } else { "Timestamp" },
            "audit.col_user" => if it { "Utente" } else { "User" },
            "audit.col_action" => if it { "Azione" } else { "Action" },
            "audit.col_entity" => if it { "Oggetto" } else { "Target / Entity" },
            "audit.col_summary" => if it { "Riepilogo" } else { "Summary" },
            "audit.col_details" => if it { "Dettagli" } else { "Details" },
            "audit.view_json" => if it { "Dati JSON" } else { "JSON Data" },
            "audit.old_data" => if it { "Prima (old_data)" } else { "Before (old_data)" },
            "audit.new_data" => if it { "Dopo (new_data)" } else { "After (new_data)" },

            // Audit action labels
            "audit.act_create" => if it { "Creazione" } else { "Create" },
            "audit.act_clone" => if it { "Duplicazione" } else { "Clone" },
            "audit.act_import" => if it { "Importazione CSV" } else { "CSV Import" },
            "audit.act_email_ical" => if it { "Invio iCal" } else { "Email iCal" },
            "audit.act_update" => if it { "Modifica" } else { "Update" },
            "audit.act_delete" => if it { "Eliminazione" } else { "Delete" },
            "audit.act_auto_distribute" => if it { "Auto-distribuzione" } else { "Auto-Distribute" },
            "audit.act_bulk_fill" => if it { "Riempi intervallo" } else { "Bulk Fill" },
            "audit.act_bulk_shift" => if it { "Sposta blocco" } else { "Bulk Shift" },
            "audit.act_shift_start" => if it { "Sposta inizio corso" } else { "Shift Start" },
            "audit.act_swap" => if it { "Scambio lezioni" } else { "Swap" },
            "audit.act_ripple_shift" => if it { "Spostamento a catena" } else { "Ripple Shift" },
            "audit.act_update_times" => if it { "Cambio orari" } else { "Update Times" },
            "audit.act_replace_staff" => if it { "Sostituzione staff" } else { "Replace Staff" },
            "audit.act_delete_range" => if it { "Elimina intervallo" } else { "Delete Range" },
            "audit.act_clear_schedule" => if it { "Svuota calendario" } else { "Clear Schedule" },
            "audit.act_backup" => if it { "Backup DB" } else { "DB Backup" },
            "audit.act_restore" => if it { "Ripristino DB" } else { "DB Restore" },
            "audit.act_login" => if it { "Accesso" } else { "Login" },
            "audit.act_logout" => if it { "Disconnessione" } else { "Logout" },
            "audit.act_login_failed" => if it { "Accesso fallito" } else { "Login Failed" },
            "audit.act_user_disable" => if it { "Utente disabilitato" } else { "User Disabled" },
            "audit.act_user_enable" => if it { "Utente riabilitato" } else { "User Enabled" },
            "audit.act_password_change" => if it { "Cambio password" } else { "Password Change" },
            "audit.act_2fa_enable" => if it { "2FA attivata" } else { "2FA Enabled" },
            "audit.act_2fa_disable" => if it { "2FA disattivata" } else { "2FA Disabled" },
            "audit.act_2fa_reset" => if it { "2FA reimpostata" } else { "2FA Reset" },
            "audit.act_2fa_recovery_used" => if it { "Codice recupero 2FA" } else { "2FA Recovery Used" },
            "audit.act_2fa_recovery_regen" => if it { "Codici 2FA rigenerati" } else { "2FA Codes Regenerated" },

            // Security / Two-Factor Authentication (/settings/security & /login/2fa)
            "nav.security" => if it { "Sicurezza / 2FA" } else { "Security / 2FA" },
            "twofa.login_title" => if it { "Verifica in due passaggi" } else { "Two-Factor Verification" },
            "twofa.login_subtitle" => if it { "Inserisci il codice a 6 cifre della tua app di autenticazione oppure un codice di recupero monouso." } else { "Enter the 6-digit code from your authenticator app or a one-time recovery code." },
            "twofa.code_label" => if it { "Codice di verifica o di recupero" } else { "Verification or recovery code" },
            "twofa.code_placeholder" => if it { "123456 oppure XXXX-XXXX" } else { "123456 or XXXX-XXXX" },
            "twofa.code_hint" => if it { "Supporta codici TOTP a 6 cifre e codici di recupero monouso." } else { "Accepts 6-digit TOTP codes or single-use recovery codes." },
            "twofa.verify_btn" => if it { "Verifica e accedi" } else { "Verify & Sign in" },
            "twofa.err_invalid" => if it { "Codice non valido o già utilizzato. Riprova." } else { "Invalid or already used code. Please try again." },
            "twofa.err_expired" => if it { "Sessione di verifica scaduta. Accedi nuovamente." } else { "Verification session expired. Please sign in again." },
            "twofa.banner_recovery_used" => if it { "Hai effettuato l'accesso con un codice di recupero monouso. Codici di recupero rimanenti: {count}." } else { "You signed in with a one-time recovery code. Remaining recovery codes: {count}." },
            "twofa.banner_manage_link" => if it { "Gestisci codici in Sicurezza / 2FA" } else { "Manage codes in Security / 2FA" },

            "sec.title" => if it { "Sicurezza e Autenticazione a Due Fattori (2FA)" } else { "Security & Two-Factor Authentication (2FA)" },
            "sec.subtitle" => if it { "Proteggi il tuo account con codici TOTP a 6 cifre generati dalla tua app di autenticazione e codici di recupero monouso." } else { "Protect your account with 6-digit TOTP codes from your authenticator app and one-time recovery codes." },
            "sec.status_label" => if it { "Stato 2FA" } else { "2FA Status" },
            "sec.status_enabled" => if it { "Attivo" } else { "Enabled" },
            "sec.status_disabled" => if it { "Disattivo" } else { "Disabled" },
            "sec.confirmed_on" => if it { "Attivata il" } else { "Enabled on" },
            "sec.recovery_remaining" => if it { "Codici di recupero disponibili" } else { "Unused recovery codes remaining" },
            "sec.enable_btn" => if it { "Attiva 2FA" } else { "Enable 2FA" },
            "sec.disabled_desc" => if it { "L'autenticazione a due fattori aggiunge un secondo livello di sicurezza: oltre alla password, all'accesso verrà richiesto un codice a 6 cifre generato sul tuo telefono o gestore password." } else { "Two-factor authentication adds an extra layer of security: in addition to your password, sign-in will require a 6-digit code from your phone or password manager." },
            "sec.apps_hint" => if it { "Compatibile con Google Authenticator, Authy, 1Password, Bitwarden e Apple Password." } else { "Works with Google Authenticator, Authy, 1Password, Bitwarden, and Apple Passwords." },
            "sec.setup_title" => if it { "Configura l'app di autenticazione" } else { "Set up your authenticator app" },
            "sec.setup_step1" => if it { "1. Scansiona questo codice QR con la tua app di autenticazione (oppure inserisci manualmente la chiave segreta)." } else { "1. Scan this QR code with your authenticator app (or enter the manual secret key below)." },
            "sec.setup_step2" => if it { "2. Inserisci il codice a 6 cifre mostrato dall'app per confermare l'attivazione:" } else { "2. Enter the 6-digit code shown by your app to confirm setup:" },
            "sec.manual_key" => if it { "Chiave manuale (Base32)" } else { "Manual setup key (Base32)" },
            "sec.copy_key" => if it { "Copia chiave" } else { "Copy key" },
            "sec.copied" => if it { "Copiato!" } else { "Copied!" },
            "sec.verify_code_label" => if it { "Codice a 6 cifre" } else { "6-digit code" },
            "sec.confirm_btn" => if it { "Conferma e attiva 2FA" } else { "Verify & Enable 2FA" },
            "sec.cancel_setup" => if it { "Annulla configurazione" } else { "Cancel setup" },
            "sec.codes_title" => if it { "Salva i tuoi codici di recupero monouso" } else { "Save your one-time recovery codes" },
            "sec.codes_warning" => if it { "Questi 8 codici vengono mostrati una sola volta. Conservali in un luogo sicuro (es. gestore password o stampa cartacea): ciascun codice può essere usato una sola volta se perdi l'accesso alla tua app di autenticazione." } else { "These 8 codes are shown only once. Store them in a safe place (e.g., password manager or printed copy): each code can be used once if you lose access to your authenticator app." },
            "sec.codes_copy_all" => if it { "Copia tutti i codici" } else { "Copy all codes" },
            "sec.codes_print" => if it { "Stampa codici" } else { "Print codes" },
            "sec.regen_title" => if it { "Rigenera codici di recupero" } else { "Regenerate Recovery Codes" },
            "sec.regen_desc" => if it { "Genera 8 nuovi codici di recupero monouso e invalida immediatamente quelli precedenti. Inserisci la tua password attuale oppure un codice TOTP a 6 cifre." } else { "Generate 8 fresh one-time recovery codes and immediately invalidate all previous ones. Enter your current password or a 6-digit TOTP code." },
            "sec.regen_btn" => if it { "Rigenera 8 codici" } else { "Regenerate 8 Codes" },
            "sec.disable_title" => if it { "Disattiva 2FA" } else { "Disable 2FA" },
            "sec.disable_desc" => if it { "Rimuove l'autenticazione a due fattori e cancella tutti i codici di recupero. Richiede la password attuale e un codice TOTP a 6 cifre o di recupero." } else { "Turns off two-factor authentication and deletes all recovery codes. Requires your current password plus a current 6-digit TOTP or recovery code." },
            "sec.disable_btn" => if it { "Disattiva 2FA" } else { "Disable 2FA" },
            "sec.current_pw" => if it { "Password attuale" } else { "Current password" },
            "sec.current_pw_optional" => if it { "Password attuale (oppure usa il codice TOTP sotto)" } else { "Current password (or use the TOTP code below)" },
            "sec.totp_optional" => if it { "Codice TOTP a 6 cifre (oppure usa la password sopra)" } else { "6-digit TOTP code (or use password above)" },
            "sec.current_totp_or_recovery" => if it { "Codice TOTP a 6 cifre o codice di recupero" } else { "Current 6-digit TOTP or recovery code" },
            "sec.err_invalid_totp" => if it { "Codice a 6 cifre non valido. Verifica l'ora del dispositivo e riprova." } else { "Invalid 6-digit code. Check your device clock and try again." },
            "sec.err_invalid_pw" => if it { "La password attuale non è corretta." } else { "Current password is incorrect." },
            "sec.err_invalid_code" => if it { "Codice TOTP o codice di recupero non valido." } else { "Invalid TOTP or recovery code." },
            "sec.err_pw_or_totp_required" => if it { "Inserisci la password attuale oppure un codice TOTP a 6 cifre valido." } else { "Enter your current password or a valid 6-digit TOTP code." },
            "sec.ok_enabled" => if it { "Autenticazione a due fattori attivata! Salva subito i codici di recupero qui sotto." } else { "Two-factor authentication is now enabled! Save your recovery codes below right away." },
            "sec.ok_disabled" => if it { "Autenticazione a due fattori disattivata." } else { "Two-factor authentication has been disabled." },
            "sec.ok_regenerated" => if it { "Nuovi codici di recupero generati. I codici precedenti non sono più validi." } else { "New recovery codes generated. Previous codes are no longer valid." },
            "sec.lang_title" => if it { "Preferenza Lingua" } else { "Language Preference" },
            "sec.lang_desc" => if it { "Scegli la lingua predefinita da caricare automaticamente quando accedi al tuo account." } else { "Choose the default language to load automatically whenever you sign in to your account." },
            "sec.lang_label" => if it { "Lingua preferita" } else { "Preferred language" },
            "sec.lang_default" => if it { "Predefinita (Ente)" } else { "Default" },
            "sec.lang_save_btn" => if it { "Salva lingua" } else { "Save Language" },
            "sec.lang_saved_ok" => if it { "Preferenza lingua aggiornata." } else { "Language preference saved." },
            "auth.rate_limited" => if it { "Troppi tentativi. Attendi qualche minuto e riprova." } else { "Too many attempts. Please wait a few minutes and try again." },
            "sec.enforce_2fa_notice" => if it { "L'autenticazione a due fattori è obbligatoria per gli account amministratore. Attivala per continuare." } else { "Two-factor authentication is required for administrator accounts. Please enable it to continue." },
            "sec.policy_title" => if it { "Policy di Sicurezza (Superuser)" } else { "Superuser Security Policy" },
            "sec.policy_desc" => if it { "Se attiva, tutti gli account con ruolo ADMIN devono abilitare la 2FA TOTP prima di accedere alle altre sezioni." } else { "When enabled, all ADMIN accounts must enable TOTP 2FA before accessing other sections of the application." },
            "sec.policy_toggle_label" => if it { "Richiedi 2FA per gli account Admin" } else { "Require 2FA for Admin accounts" },
            "sec.policy_save_btn" => if it { "Salva policy" } else { "Save Policy" },
            "sec.policy_saved_ok" => if it { "Policy di sicurezza aggiornata." } else { "Security policy updated." },

            "users.preferred_lang" => if it { "Lingua preferita" } else { "Preferred Language" },

            "users.col_2fa" => "2FA",
            "users.2fa_on" => if it { "Attiva" } else { "On" },
            "users.2fa_off" => if it { "Disattiva" } else { "Off" },
            "users.reset_2fa_btn" => if it { "Reimposta 2FA" } else { "Reset 2FA" },
            "users.reset_2fa_desc" => if it { "Questo utente ha la 2FA attiva. Se ha perso telefono e codici di recupero, puoi reimpostarla:" } else { "This user has 2FA enabled. If they lost their authenticator and recovery codes, you can reset it:" },
            "users.confirm_reset_2fa" => if it { "Reimpostare la 2FA per questo utente? Il segreto TOTP e tutti i codici di recupero verranno eliminati." } else { "Reset 2FA for this user? Their TOTP secret and all recovery codes will be deleted." },
            "users.reset_2fa_ok" => if it { "2FA reimpostata per l'utente." } else { "2FA has been reset for this user." },

            // Audit entity labels
            "audit.ent_course" => if it { "Corso" } else { "Course" },
            "audit.ent_schedule_entry" => if it { "Calendario" } else { "Schedule" },
            "audit.ent_employee" => if it { "Personale" } else { "Employee" },
            "audit.ent_subject" => if it { "Materia" } else { "Subject" },
            "audit.ent_classroom" => if it { "Aula" } else { "Classroom" },
            "audit.ent_student" => if it { "Allievo" } else { "Student" },
            "audit.ent_holiday" => if it { "Festività" } else { "Holiday" },
            "audit.ent_school_settings" => if it { "Impostazioni Ente" } else { "School Settings" },
            "audit.ent_host_company" => if it { "Azienda Ospitante" } else { "Host Company" },
            "audit.ent_user" => if it { "Utente" } else { "User" },
            "audit.ent_database" => "Database",

            // Course Matrix View & Print (/courses/{id}/matrix, /courses/{id}/matrix/print)
            "matrix.title" => if it { "Vista Matrice" } else { "Matrix View" },
            "matrix.view_btn" => if it { "Vista Matrice" } else { "Matrix View" },
            "matrix.calendar_view" => if it { "Vista Calendario" } else { "Calendar View" },
            "matrix.back_calendar" => if it { "Torna al Calendario del Corso" } else { "Back to Course Calendar" },
            "matrix.back_matrix" => if it { "Torna alla Matrice" } else { "Back to Matrix" },
            "matrix.badge" => if it { "Griglia Mensile" } else { "Monthly Grid" },
            "matrix.date_range" => if it { "Periodo corso" } else { "Course span" },
            "matrix.print_btn" => if it { "Stampa Matrice" } else { "Print Matrix" },
            "matrix.print_title" => if it { "Stampa Matrice Oraria" } else { "Course Matrix Print" },
            "matrix.group_by" => if it { "Raggruppa per" } else { "Group by" },
            "matrix.group_teacher" => if it { "Docente" } else { "Teacher" },
            "matrix.group_subject" => if it { "Materia" } else { "Subject" },
            "matrix.group_teachers_plural" => if it { "Personale" } else { "Staff" },
            "matrix.group_subjects_plural" => if it { "Materie" } else { "Subjects" },
            "matrix.col_teacher" => if it { "Personale" } else { "Staff" },
            "matrix.col_subject" => if it { "Materia" } else { "Subject" },
            "matrix.all_subjects_tpl" => if it { "Tutte le materie ({count})" } else { "All subjects ({count})" },
            "matrix.tot_hours" => if it { "TOT ORE" } else { "TOT HRS" },
            "matrix.rem_short" => if it { "res." } else { "rem." },
            "matrix.quickfill_label" => if it { "Clic rapido" } else { "Quick-Fill" },
            "matrix.quickfill_hint" => if it { "Quando attivo, un clic su una cella vuota inserisce le ore giornaliere predefinite e un clic su una cella compilata la svuota." } else { "When enabled, clicking an empty cell fills the default daily hours and clicking a filled cell clears it." },
            "matrix.legend_filled" => if it { "Ore pianificate" } else { "Scheduled hours" },
            "matrix.legend_blocked" => if it { "Weekend / Giorno non attivo / Festività" } else { "Weekend / Inactive weekday / Holiday" },
            "matrix.legend_hint" => if it { "Digita le ore (es. 5 o 2.5) e premi Invio, oppure clicca l'intestazione del giorno / fai doppio clic su una cella per aprire la finestra di pianificazione." } else { "Type hours (e.g. 5 or 2.5) and press Enter, or click a day header / double-click a cell to open the full schedule popup." },
            "matrix.day_header_hint" => if it { "Clicca o fai doppio clic per aprire la finestra di pianificazione del giorno" } else { "Click or double-click to open schedule popup for this day" },
            "matrix.footer_day_hint" => if it { "Fai doppio clic per aprire la finestra di pianificazione del giorno" } else { "Double-click to open schedule popup for this day" },
            "matrix.inactive_day" => if it { "Giorno non attivo" } else { "Inactive day" },
            "matrix.empty_rows" => if it { "Nessuna riga disponibile per questo corso. Aggiungi docenti o collega materie al corso. Clicca o fai doppio clic su qualsiasi giorno in alto per pianificare una lezione." } else { "No rows available for this course yet. Add a teacher row or link subjects to the course. Click or double-click any day column header above to schedule a lesson directly." },
            "matrix.empty_filtered" => if it { "Nessuna riga ha ore pianificate in questo mese. Disattiva il filtro, aggiungi una riga qui sotto oppure clicca o fai doppio clic su qualsiasi giorno in alto per pianificare una lezione." } else { "No rows have scheduled hours in this month. Uncheck the filter, add a row below, or click or double-click any day column header above to schedule a lesson directly." },
            "matrix.hide_empty_teachers" => if it { "Nascondi personale senza ore" } else { "Hide staff without hours" },
            "matrix.hide_empty_subjects" => if it { "Nascondi materie senza ore" } else { "Hide subjects without hours" },
            "matrix.show_sub_subject" => if it { "Mostra materia" } else { "Show subject" },
            "matrix.show_sub_teacher" => if it { "Mostra docente" } else { "Show teacher's name" },
            "matrix.add_row_label" => if it { "Aggiungi riga docente" } else { "Add teacher row" },
            "matrix.add_row_placeholder" => if it { "— Seleziona un dipendente attivo —" } else { "— Select an active employee —" },
            "matrix.add_subject_row_label" => if it { "Aggiungi riga materia" } else { "Add subject row" },
            "matrix.add_subject_row_placeholder" => if it { "— Seleziona una materia del corso —" } else { "— Select a course subject —" },
            "matrix.add_row_btn" => if it { "Aggiungi Riga" } else { "Add Row" },
            "matrix.err_invalid_hours" => if it { "Inserisci un numero di ore valido tra 0 e 24 (es. 5 oppure 2.5)." } else { "Enter a valid number of hours between 0 and 24 (e.g. 5 or 2.5)." },
            "matrix.err_no_classroom" => if it { "Nessuna aula predefinita configurata per questo corso." } else { "No default classroom configured for this course." },
            "matrix.err_no_employee_for_subject" => if it { "Nessun docente qualificato assegnato a questa materia: seleziona un docente o collegalo in Personale." } else { "No qualified employee assigned to this subject: pick an employee or assign one in Employees." },
            "matrix.err_no_subject_for_course" => if it { "Nessuna materia collegata a questo corso: aggiungi almeno una materia prima di pianificare." } else { "No subjects linked to this course: link at least one subject before scheduling." },
            "matrix.print_course" => if it { "Corso" } else { "Course" },
            "matrix.print_from" => if it { "Da" } else { "From" },
            "matrix.print_to" => if it { "A" } else { "To" },
            "matrix.print_axis" => if it { "Righe" } else { "Rows" },
            "matrix.print_page_break" => if it { "Stampa ogni mese su una pagina separata" } else { "Print each month on a separate page" },
            "matrix.print_apply" => if it { "Aggiorna" } else { "Apply" },
            "matrix.print_legend_red" => if it { "Colonne rosse = weekend / giorni non attivi / festività" } else { "Red columns = weekends / inactive weekdays / holidays" },
            "matrix.print_printed" => if it { "Stampato" } else { "Printed" },
            "matrix.last_course_month" => if it { "Ultimo mese del corso" } else { "Last Course Month" },
            "matrix.print_paper" => if it { "Formato Carta" } else { "Paper Size" },
            "matrix.send_email_title" => if it { "Invia Matrice Oraria via Email" } else { "Send Schedule Matrix via Email" },
            "matrix.email_default_body" => if it { "In allegato trovi il file CSV e il riepilogo della matrice oraria del corso." } else { "Please find attached the CSV spreadsheet and summary of the course schedule matrix." },
            "matrix.months_word" => if it { "mese/i" } else { "month(s)" },

            // Live Availability Select Dropdowns (Schedule Day Modal)
            "avail.select_employee" => if it { "— Seleziona dipendente —" } else { "— Select employee —" },
            "avail.select_classroom" => if it { "— Seleziona aula —" } else { "— Select classroom —" },
            "avail.group_qualified" => if it { "Abilitati per la Materia Selezionata" } else { "Qualified for Selected Subject" },
            "avail.group_others" => if it { "Altro Personale" } else { "Other Employees" },
            "avail.tag_qualified" => if it { "★ Abilitato" } else { "★ Qualified" },
            "avail.tag_other_subject" => if it { "(Altra materia)" } else { "(Other subject)" },
            "avail.tag_busy" => if it { "Occupato" } else { "Busy" },
            "avail.tag_booked" => if it { "Prenotato" } else { "Booked" },
            "avail.seats" => if it { "posti" } else { "seats" },
            "avail.end_after_start" => if it { "L'ora di fine deve essere successiva all'ora di inizio." } else { "End time must be after start time." },
            "avail.hint_qualified_prefix" => if it { "{count} abilitato/i per questa materia. " } else { "{count} qualified for this subject. " },
            "avail.hint_emp_busy" => if it { "{count} dipendente/i occupato/i tra {start}–{end} (indicati con ⚠)." } else { "{count} employee(s) booked during {start}–{end} (marked ⚠)." },
            "avail.hint_emp_all_avail" => if it { "Tutti i dipendenti disponibili in questa fascia oraria." } else { "All employees available in this time window." },
            "avail.hint_room_busy" => if it { "{count} aula/e già occupata/e tra {start}–{end} (indicate con ⚠)." } else { "{count} classroom(s) already booked during {start}–{end} (marked ⚠)." },
            "avail.hint_room_all_avail" => if it { "Tutte le aule disponibili in questa fascia oraria." } else { "All classrooms available in this time window." },

            // Course Assigned Subjects & Auto-Distribute Scoping
            "course.assigned_subjects" => if it { "Materie Assegnate" } else { "Assigned Subjects" },
            "course.filter_subjects_placeholder" => if it { "Filtra materie..." } else { "Filter subjects..." },
            "course.subjects_selected_tpl" => if it { "{count} selezionate · {hours}h" } else { "{count} selected · {hours}h" },
            "course.subjects_selected_vs_total_tpl" => if it { "{count} selezionate · {hours}h / {total}h" } else { "{count} selected · {hours}h / {total}h" },
            "course.subjects_none_selected" => if it { "Nessuna materia selezionata" } else { "No subjects selected" },
            "course.subjects_hours_required" => if it { "Inserisci ore valide (> 0) per ogni materia selezionata." } else { "Enter valid hours (> 0) for every selected subject." },
            "auto_dist.no_subjects" => if it { "Nessuna materia assegnata a questo corso. Modifica il corso per assegnare prima le materie." } else { "No subjects assigned to this course yet. Edit the course to assign subjects first." },
            "auto_dist.no_classroom" => if it { "Assegna prima un'aula predefinita al corso prima di eseguire la distribuzione automatica." } else { "Course must have a default classroom assigned before auto-distributing." },
            "auto_dist.exceeds_total_tpl" => if it { "Il totale ore delle materie assegnate ({assigned}h) supera le ore totali del corso ({total}h)." } else { "Total assigned subject hours ({assigned}h) exceed course total hours ({total}h)." },
            "auto_dist.partial_hours_note_tpl" => if it { "Nota: le ore delle materie assegnate ({assigned}h) sono inferiori alle ore totali del corso ({total}h). Sono state distribuite solo le materie assegnate." } else { "Note: assigned subject hours ({assigned}h) are less than course total hours ({total}h). Only the assigned subjects were distributed." },

            // Swap Date modal & API
            "swap_date.btn" => if it { "Scambia Data" } else { "Swap Date" },
            "swap_date.title" => if it { "Scambia Data" } else { "Swap Date" },
            "swap_date.desc" => if it { "Scambia data e fascia oraria tra questa lezione e un'altra lezione dello stesso corso. Ogni docente mantiene la propria materia, aula e note." } else { "Swap the date and time slot between this lesson and another lesson in the same course. Each teacher keeps their own subject, classroom, and notes." },
            "swap_date.current_label" => if it { "Lezione corrente" } else { "Current Lesson" },
            "swap_date.target_label" => if it { "Seleziona la lezione di destinazione (stesso corso)" } else { "Select Target Lesson (same course)" },
            "swap_date.filter_placeholder" => if it { "Filtra per data, materia, docente o aula..." } else { "Filter by date, subject, teacher, or room..." },
            "swap_date.no_matches" => if it { "Nessuna lezione corrispondente" } else { "No matching lessons" },
            "swap_date.select_placeholder" => if it { "— Seleziona un'altra lezione del corso —" } else { "— Select another lesson in this course —" },
            "swap_date.empty" => if it { "Non ci sono altre lezioni pianificate in questo corso con cui scambiare la data." } else { "No other scheduled lessons exist in this course to swap dates with." },
            "swap_date.preview_label" => if it { "Anteprima scambio data" } else { "Date Swap Preview" },
            "swap_date.confirm_btn" => if it { "Scambia Date" } else { "Swap Dates" },
            "swap_date.swapping_btn" => if it { "Scambio in corso..." } else { "Swapping..." },
            "swap_date.same_lesson" => if it { "Seleziona due lezioni diverse da scambiare." } else { "Please select two different lessons to swap." },
            "swap_date.different_course" => if it { "È possibile scambiare la data solo tra lezioni dello stesso corso." } else { "Dates can only be swapped between lessons in the same course." },
            "swap_date.same_slot" => if it { "Le due lezioni hanno già la stessa data e la stessa fascia oraria." } else { "Both lessons already have the exact same date and time slot." },
            "swap_date.success_tpl" => if it { "Date scambiate con successo: {a} ⇄ {b}." } else { "Dates swapped successfully: {a} ⇄ {b}." },

            // Replace Teacher / Tutor subject qualification warning & filter
            "rep_emp.only_qualified" => if it { "Mostra solo docenti abilitati" } else { "Only show qualified teachers" },
            "rep_emp.not_qualified_tag" => if it { "(Non abilitato)" } else { "(Not qualified)" },
            "rep_emp.unqualified_warn_prefix" => if it { "Attenzione:" } else { "Warning:" },
            "rep_emp.unqualified_warn_mid" => if it { "non risulta abilitato per" } else { "is not qualified for" },
            "rep_emp.unqualified_warn_suffix" => if it { ". Puoi comunque procedere se si tratta di una sostituzione temporanea." } else { ". You can still proceed if this is a temporary substitution." },
            "rep_emp.no_qualified_match" => if it { "— Nessun altro docente abilitato —" } else { "— No other qualified teachers —" },

            // Per-course Undo / Redo history
            "history.undo_btn" => if it { "Annulla" } else { "Undo" },
            "history.redo_btn" => if it { "Ripeti" } else { "Redo" },
            "history.btn" => if it { "Cronologia" } else { "History" },
            "history.title" => if it { "Cronologia modifiche" } else { "Change History" },
            "history.empty" => if it { "Nessuna modifica registrata per questo corso." } else { "No history recorded yet for this course." },
            "history.status_undone" => if it { "Annullato" } else { "Undone" },
            "history.loading" => if it { "Caricamento..." } else { "Loading..." },
            "history.undo_empty" => if it { "Nessuna azione da annullare" } else { "Nothing to undo" },
            "history.redo_empty" => if it { "Nessuna azione da ripetere" } else { "Nothing to redo" },
            "history.undo_tooltip_tpl" => if it { "Annulla: {label} (Ctrl+Z)" } else { "Undo: {label} (Ctrl+Z)" },
            "history.redo_tooltip_tpl" => if it { "Ripeti: {label} (Ctrl+Shift+Z)" } else { "Redo: {label} (Ctrl+Shift+Z)" },
            "history.undone_tpl" => if it { "Annullato: {label}" } else { "Undone: {label}" },
            "history.redone_tpl" => if it { "Ripetuto: {label}" } else { "Redone: {label}" },
            "history.nothing_to_undo" => if it { "Nessuna azione disponibile da annullare." } else { "There are no actions to undo." },
            "history.nothing_to_redo" => if it { "Nessuna azione disponibile da ripetere." } else { "There are no actions to redo." },
            "qc.new_subject_btn" => if it { "+ Nuova Materia" } else { "+ New Subject" },
            "qc.new_subject_title" => if it { "Nuova Materia" } else { "New Subject" },
            "qc.new_subject_tooltip" => if it { "Crea rapidamente una nuova materia" } else { "Quick-create a new subject" },
            "qc.subject_name_placeholder" => if it { "es. Marketing Digitale" } else { "e.g. Digital Marketing" },
            "qc.subject_name_required" => if it { "Il nome della materia è obbligatorio." } else { "Subject name is required." },
            "qc.subject_duplicate" => if it { "Esiste già una materia chiamata «{name}»." } else { "A subject named \"{name}\" already exists." },
            "qc.subject_created" => if it { "Materia «{name}» aggiunta e selezionata." } else { "Subject \"{name}\" added and selected." },
            "qc.new_teacher_btn" => if it { "+ Nuovo Docente" } else { "+ New Teacher" },
            "qc.new_teacher_title" => if it { "Nuovo Docente / Personale" } else { "New Teacher / Staff" },
            "qc.new_teacher_tooltip" => if it { "Crea rapidamente un nuovo docente o membro del personale" } else { "Quick-create a new teacher or staff member" },
            "qc.teacher_name_required" => if it { "Nome e cognome sono obbligatori." } else { "First name and last name are required." },
            "qc.teacher_duplicate" => if it { "Esiste già un docente chiamato «{name}»." } else { "A teacher named \"{name}\" already exists." },
            "qc.teacher_email_duplicate" => if it { "L'indirizzo email «{email}» è già assegnato a un altro dipendente." } else { "Email \"{email}\" is already assigned to another employee." },
            "qc.teacher_created" => if it { "Docente «{name}» aggiunto e selezionato." } else { "Teacher \"{name}\" added and selected." },
            "qc.new_classroom_btn" => if it { "+ Nuova Aula" } else { "+ New Classroom" },
            "qc.new_classroom_title" => if it { "Nuova Aula / Laboratorio" } else { "New Classroom / Lab" },
            "qc.new_classroom_tooltip" => if it { "Crea rapidamente una nuova aula o laboratorio" } else { "Quick-create a new classroom or lab" },
            "qc.classroom_name_placeholder" => if it { "es. Laboratorio 3" } else { "e.g. Lab 3" },
            "qc.classroom_name_required" => if it { "Il nome dell'aula è obbligatorio." } else { "Classroom name is required." },
            "qc.classroom_capacity_invalid" => if it { "La capienza deve essere maggiore di 0." } else { "Capacity must be greater than 0." },
            "qc.classroom_duplicate" => if it { "Esiste già un'aula chiamata «{name}»." } else { "A classroom named \"{name}\" already exists." },
            "qc.classroom_created" => if it { "Aula «{name}» aggiunta e selezionata." } else { "Classroom \"{name}\" added and selected." },
            "qc.create_btn" => if it { "Crea e Seleziona" } else { "Create & Select" },
            "qc.creating_btn" => if it { "Salvataggio..." } else { "Saving..." },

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

    let cookie = build_lang_cookie(lang.code(), state.cookie_secure);

    let mut resp = Redirect::to(&target).into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}
