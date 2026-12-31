CREATE EXTENSION IF NOT EXISTS btree_gist;

CREATE TYPE session_type AS ENUM ('MORNING', 'AFTERNOON');

CREATE TABLE school_settings (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL,
    legal_representative TEXT,
    accreditation_code TEXT,
    accreditation_details TEXT,
    address TEXT,
    postal_code TEXT,
    city TEXT,
    province TEXT,
    phone TEXT,
    fax TEXT,
    email TEXT,
    default_language TEXT NOT NULL DEFAULT 'it' CHECK (default_language IN ('it', 'en')),
    after_lesson_save TEXT NOT NULL DEFAULT 'close_modal' CHECK (after_lesson_save IN ('close_modal', 'advance_time', 'keep_open')),
    enforce_admin_2fa BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE employees (
    id SERIAL PRIMARY KEY,
    first_name VARCHAR(100) NOT NULL,
    last_name VARCHAR(100) NOT NULL,
    email VARCHAR(255) UNIQUE,
    phone VARCHAR(50),
    color_code VARCHAR(7) NOT NULL DEFAULT '#3B82F6',
    employment_type TEXT NOT NULL DEFAULT 'ESTERNO' CHECK (employment_type IN ('INTERNO', 'ESTERNO')),
    role_function TEXT NOT NULL DEFAULT 'Docente',
    contract_role TEXT,
    holds_corporate_office BOOLEAN NOT NULL DEFAULT FALSE,
    profile_description TEXT,
    assigned_units TEXT
);

CREATE TABLE subjects (
    id SERIAL PRIMARY KEY,
    name VARCHAR(150) NOT NULL UNIQUE,
    description TEXT,
    default_hours NUMERIC(6, 2) NOT NULL DEFAULT 0 CHECK (default_hours >= 0),
    category TEXT NOT NULL DEFAULT 'CLASSROOM' CHECK (category IN ('CLASSROOM', 'STAGE', 'ORIENTAMENTO', 'STARTUP'))
);

CREATE TABLE classrooms (
    id SERIAL PRIMARY KEY,
    name VARCHAR(100) NOT NULL UNIQUE,
    capacity INT CHECK (capacity IS NULL OR capacity > 0),
    location VARCHAR(255)
);

CREATE TABLE students (
    id SERIAL PRIMARY KEY,
    first_name VARCHAR(100) NOT NULL,
    last_name VARCHAR(100) NOT NULL,
    email VARCHAR(255) UNIQUE,
    phone VARCHAR(50)
);

CREATE TABLE holidays (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL,
    day INT NOT NULL CHECK (day BETWEEN 1 AND 31),
    month INT NOT NULL CHECK (month BETWEEN 1 AND 12),
    year INT NULL,
    end_day INT NULL CHECK (end_day IS NULL OR end_day BETWEEN 1 AND 31),
    end_month INT NULL CHECK (end_month IS NULL OR end_month BETWEEN 1 AND 12),
    end_year INT NULL,
    is_recurring BOOLEAN NOT NULL DEFAULT FALSE,
    rule TEXT NULL,
    CONSTRAINT holiday_year_check CHECK (
        (is_recurring = TRUE AND year IS NULL)
        OR (is_recurring = FALSE AND year IS NOT NULL)
    ),
    CONSTRAINT holiday_end_pair_check CHECK (
        (end_day IS NULL AND end_month IS NULL AND end_year IS NULL)
        OR (end_day IS NOT NULL AND end_month IS NOT NULL)
    ),
    CONSTRAINT holiday_end_year_check CHECK (
        (end_day IS NULL)
        OR (is_recurring = TRUE AND end_year IS NULL)
        OR (is_recurring = FALSE AND end_year IS NOT NULL)
    )
);

CREATE UNIQUE INDEX idx_holidays_recurring
    ON holidays (month, day)
    WHERE is_recurring = TRUE AND rule IS NULL;

CREATE UNIQUE INDEX idx_holidays_specific
    ON holidays (year, month, day)
    WHERE is_recurring = FALSE AND rule IS NULL;

CREATE UNIQUE INDEX idx_holidays_rule
    ON holidays (rule)
    WHERE rule IS NOT NULL;

CREATE TABLE host_companies (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    email TEXT NULL,
    phone TEXT NULL,
    description TEXT
);

CREATE TABLE users (
    id BIGSERIAL PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    full_name TEXT,
    email TEXT,
    phone TEXT,
    role TEXT NOT NULL DEFAULT 'STAFF' CHECK (role IN ('ADMIN', 'STAFF')),
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    is_hidden BOOLEAN NOT NULL DEFAULT FALSE,
    totp_secret TEXT NULL,
    totp_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    totp_confirmed_at TIMESTAMPTZ NULL,
    preferred_language TEXT NULL CHECK (preferred_language IS NULL OR preferred_language IN ('it', 'en')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE UNIQUE INDEX idx_users_email_unique
    ON users (LOWER(BTRIM(email)))
    WHERE email IS NOT NULL AND BTRIM(email) <> '';

CREATE TABLE user_recovery_codes (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash TEXT NOT NULL,
    used_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_user_recovery_codes_user_id
    ON user_recovery_codes (user_id);

CREATE INDEX idx_user_recovery_codes_lookup
    ON user_recovery_codes (user_id, code_hash);

CREATE TABLE pending_2fa_sessions (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_pending_2fa_sessions_user_id
    ON pending_2fa_sessions (user_id);

CREATE INDEX idx_pending_2fa_sessions_expires_at
    ON pending_2fa_sessions (expires_at);

CREATE TABLE password_reset_tokens (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_password_reset_tokens_user_id ON password_reset_tokens (user_id);
CREATE INDEX idx_password_reset_tokens_expires_at ON password_reset_tokens (expires_at);

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_sessions_user_id ON sessions (user_id);
CREATE INDEX idx_sessions_expires_at ON sessions (expires_at);

CREATE TABLE audit_logs (
    id BIGSERIAL PRIMARY KEY,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    user_id BIGINT NULL REFERENCES users(id) ON DELETE SET NULL,
    username TEXT NOT NULL,
    is_hidden_actor BOOLEAN NOT NULL DEFAULT FALSE,
    action TEXT NOT NULL,
    entity_type TEXT NOT NULL,
    entity_id TEXT NULL,
    summary TEXT NOT NULL,
    old_data JSONB NULL,
    new_data JSONB NULL
);

CREATE INDEX idx_audit_logs_created_at ON audit_logs (created_at DESC);
CREATE INDEX idx_audit_logs_user_id ON audit_logs (user_id);
CREATE INDEX idx_audit_logs_entity_type ON audit_logs (entity_type);
CREATE INDEX idx_audit_logs_action ON audit_logs (action);

CREATE TABLE courses (
    id SERIAL PRIMARY KEY,
    name VARCHAR(200) NOT NULL,
    description TEXT,
    total_hours NUMERIC(6, 2) NOT NULL CHECK (total_hours > 0),
    classroom_hours NUMERIC(6, 2) CHECK (classroom_hours IS NULL OR classroom_hours >= 0),
    stage_hours NUMERIC(6, 2) NOT NULL DEFAULT 0 CHECK (stage_hours >= 0),
    start_date DATE NOT NULL,
    session_type session_type NOT NULL,
    daily_start_time TIME NOT NULL,
    daily_hours NUMERIC(4, 2) NOT NULL CHECK (daily_hours > 0),
    classroom_id INT REFERENCES classrooms(id) ON DELETE SET NULL,
    active_weekdays INT[] NOT NULL DEFAULT '{1,2,3,4,5}',
    parent_course_id BIGINT NULL REFERENCES courses(id) ON DELETE SET NULL,
    color_code TEXT NULL
);

CREATE TABLE enrollments (
    course_id INT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
    student_id INT NOT NULL REFERENCES students(id) ON DELETE CASCADE,
    PRIMARY KEY (course_id, student_id)
);

CREATE TABLE course_students (
    id BIGSERIAL PRIMARY KEY,
    course_id BIGINT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
    full_name TEXT NOT NULL,
    email TEXT,
    phone TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_course_students_course_id ON course_students (course_id);

CREATE TABLE email_logs (
    id BIGSERIAL PRIMARY KEY,
    recipient TEXT NOT NULL,
    recipient_type TEXT NOT NULL CHECK (recipient_type IN ('test', 'staff', 'student', 'password_reset', 'host_company', 'smtp_test')),
    course_id BIGINT NULL REFERENCES courses(id) ON DELETE SET NULL,
    staff_id BIGINT NULL REFERENCES employees(id) ON DELETE SET NULL,
    subject TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('sent', 'failed')),
    error_message TEXT NULL,
    sent_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_email_logs_sent_at ON email_logs (sent_at DESC);
CREATE INDEX idx_email_logs_type ON email_logs (recipient_type);
CREATE INDEX idx_email_logs_status ON email_logs (status);

CREATE TABLE course_host_companies (
    course_id BIGINT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
    host_company_id BIGINT NOT NULL REFERENCES host_companies(id) ON DELETE CASCADE,
    max_slots INT CHECK (max_slots IS NULL OR max_slots > 0),
    notes TEXT,
    PRIMARY KEY (course_id, host_company_id)
);

CREATE TABLE course_subjects (
    course_id BIGINT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
    subject_id BIGINT NOT NULL REFERENCES subjects(id) ON DELETE CASCADE,
    required_hours NUMERIC(6, 2) NOT NULL CHECK (required_hours > 0),
    PRIMARY KEY (course_id, subject_id)
);

CREATE TABLE employee_subjects (
    employee_id BIGINT NOT NULL REFERENCES employees(id) ON DELETE CASCADE,
    subject_id BIGINT NOT NULL REFERENCES subjects(id) ON DELETE CASCADE,
    PRIMARY KEY (employee_id, subject_id)
);

CREATE TABLE schedule_entries (
    id SERIAL PRIMARY KEY,
    course_id INT NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
    employee_id INT NOT NULL REFERENCES employees(id) ON DELETE RESTRICT,
    subject_id INT NOT NULL REFERENCES subjects(id) ON DELETE RESTRICT,
    classroom_id INT NOT NULL REFERENCES classrooms(id) ON DELETE RESTRICT,
    lesson_date DATE NOT NULL,
    start_time TIME NOT NULL,
    end_time TIME NOT NULL,
    hours_count NUMERIC(4, 2) NOT NULL CHECK (hours_count > 0),
    notes TEXT,
    lesson_range TSRANGE GENERATED ALWAYS AS (
        tsrange(lesson_date + start_time, lesson_date + end_time, '[)')
    ) STORED,
    CONSTRAINT valid_time_range CHECK (end_time > start_time)
);

CREATE INDEX idx_schedule_entries_course_date
    ON schedule_entries (course_id, lesson_date);

CREATE INDEX idx_schedule_entries_lesson_range
    ON schedule_entries USING gist (lesson_range);

CREATE VIEW course_progress AS
SELECT
    c.id AS course_id,
    c.name AS course_name,
    c.total_hours,
    c.classroom_hours,
    c.stage_hours,
    COALESCE(SUM(se.hours_count), 0) AS scheduled_hours,
    c.total_hours - COALESCE(SUM(se.hours_count), 0) AS remaining_hours
FROM courses c
LEFT JOIN schedule_entries se ON se.course_id = c.id
GROUP BY c.id, c.name, c.total_hours, c.classroom_hours, c.stage_hours;

-- Seed School Settings (Allegato 4)
INSERT INTO school_settings (
    name, legal_representative, accreditation_code, accreditation_details,
    address, postal_code, city, province, phone, fax, email
)
SELECT
    'DIDATTICAWEB Soc. Coop. Soc.',
    'Sergio Balducci',
    'GYABE45',
    'A.D. N. 1323 del 22/07/2020',
    'Via Belvedere, n. 16',
    '70033',
    'Corato',
    'Bari',
    '+39 3294725415',
    NULL,
    'segreteria@didatticaweb.it'
WHERE NOT EXISTS (SELECT 1 FROM school_settings);

-- Seed 5 Classrooms (4 Aule + 1 Laboratorio Informatico)
INSERT INTO classrooms (name, capacity, location) VALUES
    ('Aula 1', 20, 'Via Belvedere 16, Corato'),
    ('Aula 2', 20, 'Via Belvedere 16, Corato'),
    ('Aula 3', 20, 'Via Belvedere 16, Corato'),
    ('Aula 4', 20, 'Via Belvedere 16, Corato'),
    ('Laboratorio Informatico', 20, 'Via Belvedere 16, Corato')
ON CONFLICT (name) DO NOTHING;

-- Seed 18 Employees (Allegato 4 — all 3 courses)
INSERT INTO employees (
    first_name, last_name, color_code, employment_type, role_function,
    contract_role, holds_corporate_office, assigned_units
)
SELECT v.first_name, v.last_name, v.color_code, v.employment_type, v.role_function,
       v.contract_role, v.holds_corporate_office, v.assigned_units
FROM (VALUES
    ('Sterpeta', 'Palmitessa', '#2563EB', 'ESTERNO', 'Docente / Orientamento', NULL, FALSE, 'Sportello Start-up'),
    ('Rosalba', 'Di Terlizzi', '#7C3AED', 'ESTERNO', 'Docente / Orientamento', NULL, FALSE, 'Sportello Orientamento'),
    ('Sergio', 'Balducci', '#0F766E', 'INTERNO', 'Direzione', 'CCNL Formazione Professionale - Capo Ufficio', TRUE, 'Direzione / Sicurezza'),
    ('Valentina', 'Diaferia', '#059669', 'INTERNO', 'Coordinamento', 'CCNL Formazione Professionale - Tutor/Coordinatore', FALSE, 'Coordinamento / Tutoraggio'),
    ('Ernesta', 'Leo', '#D97706', 'INTERNO', 'Segreteria', 'CCNL Formazione Professionale - Responsabile Amministrativo', FALSE, 'Amministrazione'),
    ('Michele', 'D''Amore', '#DC2626', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 5: Amministrazione e contabilità, UF 6: Economia aziendale'),
    ('Francesco', 'Altamura', '#16A34A', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 7: Economia verde, sostenibilità e dematerializzazione dell''ufficio'),
    ('Francesco', 'Di Candia', '#4F46E5', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 2: Informatica gestionale, UF 8: Digital & Innovation System'),
    ('Luigi', 'De Robertis', '#EA580C', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 3: Sicurezza e salute sui luoghi di lavoro'),
    ('Maria Assunta Pia', 'Filograsso', '#DB2777', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 1: Comunicazione e relazioni interpersonali'),
    ('Rosa', 'Piarulli', '#0891B2', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 4: Inglese tecnico'),
    ('Giuseppe', 'Tarantino', '#65A30D', 'ESTERNO', 'Tutor', NULL, FALSE, 'Tutoraggio'),
    ('Alfredo', 'Ardito', '#0284C7', 'INTERNO', 'Docente', 'CCNL Formazione Professionale - Formatore', FALSE, 'UF 1-9 Tecnico Office Automation'),
    ('Domenico', 'Gatta', '#9333EA', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 1-9 Tecnico Office Automation'),
    ('Giuseppe', 'Cafagna', '#CA8A04', 'ESTERNO', 'Tutor', NULL, FALSE, 'Tutoraggio (Tecnico Office Automation)'),
    ('Gaetano', 'Amendolagine', '#BE123C', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 5: Gestione e Organizzazione di magazzino, UF 6: Principi di contabilità di magazzino'),
    ('Danilo', 'Corcella', '#0D9488', 'ESTERNO', 'Docente', NULL, FALSE, 'UF 7: Transizione verde, sostenibilità e dematerializzazione, UF 8: Digital & Innovation Management'),
    ('Giuseppe Mariano', 'Balducci', '#4338CA', 'ESTERNO', 'Tutor', NULL, FALSE, 'Tutoraggio (Addetto contabile di magazzino)')
) AS v(first_name, last_name, color_code, employment_type, role_function, contract_role, holds_corporate_office, assigned_units)
WHERE NOT EXISTS (
    SELECT 1 FROM employees e
    WHERE e.first_name = v.first_name AND e.last_name = v.last_name
);

-- Seed Core Subjects / Unità Formative + Optional Afternoon Modules (26 total)
INSERT INTO subjects (name, default_hours, category) VALUES
    ('Comunicazione e relazioni interpersonale', 70, 'CLASSROOM'),
    ('Informatica gestionale', 70, 'CLASSROOM'),
    ('Sicurezza e salute sui luoghi di lavoro', 30, 'CLASSROOM'),
    ('Inglese tecnico', 70, 'CLASSROOM'),
    ('Amministrazione e contabilità', 100, 'CLASSROOM'),
    ('Economia aziendale', 100, 'CLASSROOM'),
    ('Economia verde, sostenibilità e dematerializzazione dell''ufficio', 90, 'CLASSROOM'),
    ('Digital & Innovation System', 100, 'CLASSROOM'),
    ('Stage', 270, 'STAGE'),
    ('Sportello Orientamento', 180, 'ORIENTAMENTO'),
    ('Laboratorio Start-Up Aziendale', 180, 'STARTUP'),
    ('Concetti di base della tecnologia dell''informazione', 30, 'CLASSROOM'),
    ('Informatica di base', 40, 'CLASSROOM'),
    ('Elaborazione testi in Word', 50, 'CLASSROOM'),
    ('Foglio elettronico Excel', 70, 'CLASSROOM'),
    ('Strumenti di presentazione PowerPoint', 50, 'CLASSROOM'),
    ('Database Access Web', 50, 'CLASSROOM'),
    ('Reti informatiche e Internet', 50, 'CLASSROOM'),
    ('Sicurezza sui luoghi di lavoro', 30, 'CLASSROOM'),
    ('Economia verde e sostenibilità ambientale', 50, 'CLASSROOM'),
    ('Comunicazione: Tecniche e strategie', 70, 'CLASSROOM'),
    ('Gestione dei flussi informativi', 90, 'CLASSROOM'),
    ('Gestione e Organizzazione di magazzino', 100, 'CLASSROOM'),
    ('Principi di contabilità di magazzino', 70, 'CLASSROOM'),
    ('Transizione verde, sostenibilità e dematerializzazione', 100, 'CLASSROOM'),
    ('Digital & Innovation Management', 100, 'CLASSROOM')
ON CONFLICT (name) DO NOTHING;

-- Seed 13 Host Companies (Stage Placements)
INSERT INTO host_companies (name, description) VALUES
    ('TOPS ENERGY SRL', NULL),
    ('STEEL TECH SRL', NULL),
    ('POLLICE BIO SRL', NULL),
    ('FORZA VITALE ITALIA SRL', NULL),
    ('MEDIAVOBIS di Ardito Alfredo', NULL),
    ('ENERGIE PUGLIA SRL', NULL),
    ('FLORNATURA SRL', NULL),
    ('MEDITRANS SRL', NULL),
    ('OMRI OPTICAL SRL', NULL),
    ('PROMOFLORA SRL', NULL),
    ('A.P.O.L. ASSOCIAZIONE PRODUTTORI OLIVICOLI', NULL),
    ('TRES COMMERCIALISTI ASSOCIATI', NULL),
    ('SOC. COOP. MURGIA A.R.L.', 'Attività agricole per conto terzi, gestione sistemi irrigazione e manutenzione terreni')
ON CONFLICT (name) DO NOTHING;

-- Seed Courses 2 & 3 (Regione Puglia Allegato 4)
INSERT INTO courses (
    name, description, total_hours, classroom_hours, stage_hours,
    start_date, session_type, daily_start_time, daily_hours,
    classroom_id, active_weekdays
)
SELECT
    'Tecnico Office Automation',
    'RRFP Codice 456 - Tecnico per la gestione automatizzata dell''ufficio (8 mesi, max 18 allievi)',
    600, 420, 180,
    DATE '2027-01-11', 'MORNING'::session_type, TIME '09:00', 4,
    (SELECT id FROM classrooms WHERE name = 'Laboratorio Informatico' LIMIT 1),
    '{1,2,3,4,5}'
WHERE NOT EXISTS (SELECT 1 FROM courses WHERE name = 'Tecnico Office Automation');

INSERT INTO courses (
    name, description, total_hours, classroom_hours, stage_hours,
    start_date, session_type, daily_start_time, daily_hours,
    classroom_id, active_weekdays
)
SELECT
    'Addetto contabile di magazzino',
    'RRFP Codice 140 - Operatore/operatrice per le attività di gestione e controllo della contabilità del magazzino (12 mesi, max 18 allievi)',
    900, 630, 270,
    DATE '2027-01-11', 'MORNING'::session_type, TIME '09:00', 4,
    (SELECT id FROM classrooms WHERE name = 'Aula 2' LIMIT 1),
    '{1,2,3,4,5}'
WHERE NOT EXISTS (SELECT 1 FROM courses WHERE name = 'Addetto contabile di magazzino');

-- Seed 2 Mandatory Afternoon Supplementary Courses (Addetto amministrativo)
INSERT INTO courses (
    name, description, total_hours, classroom_hours, stage_hours,
    start_date, session_type, daily_start_time, daily_hours,
    classroom_id, active_weekdays
)
SELECT
    'Sportello Orientamento - Addetto amministrativo',
    'Attività di orientamento e counselling aggiuntive (pomeridiane) — progetto Addetto amministrativo',
    180, 180, 0,
    DATE '2027-01-11', 'AFTERNOON'::session_type, TIME '14:30', 3,
    (SELECT id FROM classrooms WHERE name = 'Aula 1' LIMIT 1),
    '{1,2,3,4,5}'
WHERE NOT EXISTS (SELECT 1 FROM courses WHERE name = 'Sportello Orientamento - Addetto amministrativo');

INSERT INTO courses (
    name, description, total_hours, classroom_hours, stage_hours,
    start_date, session_type, daily_start_time, daily_hours,
    classroom_id, active_weekdays
)
SELECT
    'Laboratorio Start-Up Aziendale - Addetto amministrativo',
    'Laboratorio pomeridiano Start-Up aziendale — progetto Addetto amministrativo',
    180, 180, 0,
    DATE '2027-01-11', 'AFTERNOON'::session_type, TIME '14:30', 3,
    (SELECT id FROM classrooms WHERE name = 'Aula 2' LIMIT 1),
    '{1,2,3,4,5}'
WHERE NOT EXISTS (SELECT 1 FROM courses WHERE name = 'Laboratorio Start-Up Aziendale - Addetto amministrativo');

-- Seed 4 Mandatory Afternoon Supplementary Courses (Tecnico Office Automation & Addetto contabile di magazzino)
INSERT INTO courses (
    name, description, total_hours, classroom_hours, stage_hours,
    start_date, session_type, daily_start_time, daily_hours,
    classroom_id, active_weekdays
)
SELECT
    'Sportello Orientamento - Tecnico Office Automation',
    'Attività di orientamento e counselling aggiuntive (pomeridiane) — progetto Tecnico Office Automation',
    180, 180, 0,
    DATE '2027-01-11', 'AFTERNOON'::session_type, TIME '14:30', 3,
    (SELECT id FROM classrooms WHERE name = 'Aula 2' LIMIT 1),
    '{1,2,3,4,5}'
WHERE NOT EXISTS (SELECT 1 FROM courses WHERE name = 'Sportello Orientamento - Tecnico Office Automation');

INSERT INTO courses (
    name, description, total_hours, classroom_hours, stage_hours,
    start_date, session_type, daily_start_time, daily_hours,
    classroom_id, active_weekdays
)
SELECT
    'Laboratorio Start-Up Aziendale - Tecnico Office Automation',
    'Laboratorio pomeridiano Start-Up aziendale — progetto Tecnico Office Automation',
    180, 180, 0,
    DATE '2027-01-11', 'AFTERNOON'::session_type, TIME '14:30', 3,
    (SELECT id FROM classrooms WHERE name = 'Aula 2' LIMIT 1),
    '{1,2,3,4,5}'
WHERE NOT EXISTS (SELECT 1 FROM courses WHERE name = 'Laboratorio Start-Up Aziendale - Tecnico Office Automation');

INSERT INTO courses (
    name, description, total_hours, classroom_hours, stage_hours,
    start_date, session_type, daily_start_time, daily_hours,
    classroom_id, active_weekdays
)
SELECT
    'Sportello Orientamento - Addetto contabile di magazzino',
    'Attività di orientamento e counselling aggiuntive (pomeridiane) — progetto Addetto contabile di magazzino',
    180, 180, 0,
    DATE '2027-01-11', 'AFTERNOON'::session_type, TIME '14:30', 3,
    (SELECT id FROM classrooms WHERE name = 'Aula 3' LIMIT 1),
    '{1,2,3,4,5}'
WHERE NOT EXISTS (SELECT 1 FROM courses WHERE name = 'Sportello Orientamento - Addetto contabile di magazzino');

INSERT INTO courses (
    name, description, total_hours, classroom_hours, stage_hours,
    start_date, session_type, daily_start_time, daily_hours,
    classroom_id, active_weekdays
)
SELECT
    'Laboratorio Start-Up Aziendale - Addetto contabile di magazzino',
    'Laboratorio pomeridiano Start-Up aziendale — progetto Addetto contabile di magazzino',
    180, 180, 0,
    DATE '2027-01-11', 'AFTERNOON'::session_type, TIME '14:30', 3,
    (SELECT id FROM classrooms WHERE name = 'Aula 3' LIMIT 1),
    '{1,2,3,4,5}'
WHERE NOT EXISTS (SELECT 1 FROM courses WHERE name = 'Laboratorio Start-Up Aziendale - Addetto contabile di magazzino');

-- Assign Project Colors and Parent-Child Links for Grouped Dashboard
UPDATE courses SET color_code = '#2563eb' WHERE LOWER(name) = 'addetto amministrativo' AND color_code IS NULL;
UPDATE courses SET color_code = '#0d9488' WHERE name = 'Tecnico Office Automation' AND color_code IS NULL;
UPDATE courses SET color_code = '#7c3aed' WHERE name = 'Addetto contabile di magazzino' AND color_code IS NULL;

UPDATE courses
SET parent_course_id = (SELECT id FROM courses WHERE LOWER(name) = 'addetto amministrativo' LIMIT 1),
    color_code = '#d97706'
WHERE name = 'Sportello Orientamento - Addetto amministrativo';

UPDATE courses
SET parent_course_id = (SELECT id FROM courses WHERE LOWER(name) = 'addetto amministrativo' LIMIT 1),
    color_code = '#e11d48'
WHERE name = 'Laboratorio Start-Up Aziendale - Addetto amministrativo';

UPDATE courses
SET parent_course_id = (SELECT id FROM courses WHERE name = 'Tecnico Office Automation' LIMIT 1),
    color_code = '#d97706'
WHERE name = 'Sportello Orientamento - Tecnico Office Automation';

UPDATE courses
SET parent_course_id = (SELECT id FROM courses WHERE name = 'Tecnico Office Automation' LIMIT 1),
    color_code = '#e11d48'
WHERE name = 'Laboratorio Start-Up Aziendale - Tecnico Office Automation';

UPDATE courses
SET parent_course_id = (SELECT id FROM courses WHERE name = 'Addetto contabile di magazzino' LIMIT 1),
    color_code = '#d97706'
WHERE name = 'Sportello Orientamento - Addetto contabile di magazzino';

UPDATE courses
SET parent_course_id = (SELECT id FROM courses WHERE name = 'Addetto contabile di magazzino' LIMIT 1),
    color_code = '#e11d48'
WHERE name = 'Laboratorio Start-Up Aziendale - Addetto contabile di magazzino';

-- Link Stage Host Companies to Courses 2 & 3
INSERT INTO course_host_companies (course_id, host_company_id)
SELECT c.id, hc.id
FROM courses c
JOIN host_companies hc ON hc.name IN (
    'TOPS ENERGY SRL',
    'STEEL TECH SRL',
    'SOC. COOP. MURGIA A.R.L.',
    'POLLICE BIO SRL',
    'FORZA VITALE ITALIA SRL',
    'MEDIAVOBIS di Ardito Alfredo',
    'ENERGIE PUGLIA SRL',
    'FLORNATURA SRL',
    'MEDITRANS SRL',
    'OMRI OPTICAL SRL',
    'PROMOFLORA SRL'
)
WHERE c.name = 'Tecnico Office Automation'
ON CONFLICT (course_id, host_company_id) DO NOTHING;

INSERT INTO course_host_companies (course_id, host_company_id)
SELECT c.id, hc.id
FROM courses c
JOIN host_companies hc ON hc.name IN (
    'TOPS ENERGY SRL',
    'STEEL TECH SRL',
    'POLLICE BIO SRL',
    'FORZA VITALE ITALIA SRL',
    'MEDIAVOBIS di Ardito Alfredo',
    'ENERGIE PUGLIA SRL',
    'FLORNATURA SRL',
    'MEDITRANS SRL',
    'OMRI OPTICAL SRL',
    'A.P.O.L. ASSOCIAZIONE PRODUTTORI OLIVICOLI'
)
WHERE c.name = 'Addetto contabile di magazzino'
ON CONFLICT (course_id, host_company_id) DO NOTHING;

-- Seed Course Subjects (Regione Puglia Allegato 4)
INSERT INTO course_subjects (course_id, subject_id, required_hours)
SELECT c.id, s.id, v.required_hours
FROM courses c
JOIN (VALUES
    ('Comunicazione e relazioni interpersonale', 70::NUMERIC(6,2)),
    ('Informatica gestionale', 70::NUMERIC(6,2)),
    ('Sicurezza e salute sui luoghi di lavoro', 30::NUMERIC(6,2)),
    ('Inglese tecnico', 70::NUMERIC(6,2)),
    ('Amministrazione e contabilità', 100::NUMERIC(6,2)),
    ('Economia aziendale', 100::NUMERIC(6,2)),
    ('Economia verde, sostenibilità e dematerializzazione dell''ufficio', 90::NUMERIC(6,2)),
    ('Digital & Innovation System', 100::NUMERIC(6,2)),
    ('Stage', 270::NUMERIC(6,2))
) AS v(subject_name, required_hours) ON TRUE
JOIN subjects s ON s.name = v.subject_name
WHERE c.name ILIKE '%addetto amministrativo%'
ON CONFLICT (course_id, subject_id) DO NOTHING;

INSERT INTO course_subjects (course_id, subject_id, required_hours)
SELECT c.id, s.id, v.required_hours
FROM courses c
JOIN (VALUES
    ('Concetti di base della tecnologia dell''informazione', 30::NUMERIC(6,2)),
    ('Informatica di base', 40::NUMERIC(6,2)),
    ('Elaborazione testi in Word', 50::NUMERIC(6,2)),
    ('Foglio elettronico Excel', 70::NUMERIC(6,2)),
    ('Strumenti di presentazione PowerPoint', 50::NUMERIC(6,2)),
    ('Database Access Web', 50::NUMERIC(6,2)),
    ('Reti informatiche e Internet', 50::NUMERIC(6,2)),
    ('Sicurezza sui luoghi di lavoro', 30::NUMERIC(6,2)),
    ('Economia verde e sostenibilità ambientale', 50::NUMERIC(6,2)),
    ('Stage', 180::NUMERIC(6,2))
) AS v(subject_name, required_hours) ON TRUE
JOIN subjects s ON s.name = v.subject_name
WHERE c.name = 'Tecnico Office Automation'
ON CONFLICT (course_id, subject_id) DO NOTHING;

INSERT INTO course_subjects (course_id, subject_id, required_hours)
SELECT c.id, s.id, v.required_hours
FROM courses c
JOIN (VALUES
    ('Comunicazione: Tecniche e strategie', 70::NUMERIC(6,2)),
    ('Gestione dei flussi informativi', 90::NUMERIC(6,2)),
    ('Sicurezza e salute sui luoghi di lavoro', 30::NUMERIC(6,2)),
    ('Inglese tecnico', 70::NUMERIC(6,2)),
    ('Gestione e Organizzazione di magazzino', 100::NUMERIC(6,2)),
    ('Principi di contabilità di magazzino', 70::NUMERIC(6,2)),
    ('Transizione verde, sostenibilità e dematerializzazione', 100::NUMERIC(6,2)),
    ('Digital & Innovation Management', 100::NUMERIC(6,2)),
    ('Stage', 270::NUMERIC(6,2))
) AS v(subject_name, required_hours) ON TRUE
JOIN subjects s ON s.name = v.subject_name
WHERE c.name = 'Addetto contabile di magazzino'
ON CONFLICT (course_id, subject_id) DO NOTHING;

INSERT INTO course_subjects (course_id, subject_id, required_hours)
SELECT c.id, s.id, 180::NUMERIC(6,2)
FROM courses c
JOIN subjects s ON s.name = 'Sportello Orientamento'
WHERE c.name = 'Sportello Orientamento - Addetto amministrativo'
ON CONFLICT (course_id, subject_id) DO NOTHING;

INSERT INTO course_subjects (course_id, subject_id, required_hours)
SELECT c.id, s.id, 180::NUMERIC(6,2)
FROM courses c
JOIN subjects s ON s.name = 'Laboratorio Start-Up Aziendale'
WHERE c.name = 'Laboratorio Start-Up Aziendale - Addetto amministrativo'
ON CONFLICT (course_id, subject_id) DO NOTHING;

INSERT INTO course_subjects (course_id, subject_id, required_hours)
SELECT c.id, s.id, 180::NUMERIC(6,2)
FROM courses c
JOIN subjects s ON s.name = 'Sportello Orientamento'
WHERE c.name IN (
    'Sportello Orientamento - Tecnico Office Automation',
    'Sportello Orientamento - Addetto contabile di magazzino'
)
ON CONFLICT (course_id, subject_id) DO NOTHING;

INSERT INTO course_subjects (course_id, subject_id, required_hours)
SELECT c.id, s.id, 180::NUMERIC(6,2)
FROM courses c
JOIN subjects s ON s.name = 'Laboratorio Start-Up Aziendale'
WHERE c.name IN (
    'Laboratorio Start-Up Aziendale - Tecnico Office Automation',
    'Laboratorio Start-Up Aziendale - Addetto contabile di magazzino'
)
ON CONFLICT (course_id, subject_id) DO NOTHING;

-- Seed Employee Subjects (based on assigned_units / UF roles)
INSERT INTO employee_subjects (employee_id, subject_id)
SELECT e.id, s.id
FROM (VALUES
    ('Sterpeta', 'Palmitessa', 'Laboratorio Start-Up Aziendale'),
    ('Rosalba', 'Di Terlizzi', 'Sportello Orientamento'),
    ('Michele', 'D''Amore', 'Amministrazione e contabilità'),
    ('Michele', 'D''Amore', 'Economia aziendale'),
    ('Francesco', 'Altamura', 'Economia verde, sostenibilità e dematerializzazione dell''ufficio'),
    ('Francesco', 'Di Candia', 'Informatica gestionale'),
    ('Francesco', 'Di Candia', 'Digital & Innovation System'),
    ('Luigi', 'De Robertis', 'Sicurezza e salute sui luoghi di lavoro'),
    ('Maria Assunta Pia', 'Filograsso', 'Comunicazione e relazioni interpersonale'),
    ('Rosa', 'Piarulli', 'Inglese tecnico'),
    ('Alfredo', 'Ardito', 'Concetti di base della tecnologia dell''informazione'),
    ('Alfredo', 'Ardito', 'Informatica di base'),
    ('Alfredo', 'Ardito', 'Elaborazione testi in Word'),
    ('Alfredo', 'Ardito', 'Foglio elettronico Excel'),
    ('Alfredo', 'Ardito', 'Strumenti di presentazione PowerPoint'),
    ('Alfredo', 'Ardito', 'Database Access Web'),
    ('Alfredo', 'Ardito', 'Reti informatiche e Internet'),
    ('Alfredo', 'Ardito', 'Sicurezza sui luoghi di lavoro'),
    ('Alfredo', 'Ardito', 'Economia verde e sostenibilità ambientale'),
    ('Domenico', 'Gatta', 'Concetti di base della tecnologia dell''informazione'),
    ('Domenico', 'Gatta', 'Informatica di base'),
    ('Domenico', 'Gatta', 'Elaborazione testi in Word'),
    ('Domenico', 'Gatta', 'Foglio elettronico Excel'),
    ('Domenico', 'Gatta', 'Strumenti di presentazione PowerPoint'),
    ('Domenico', 'Gatta', 'Database Access Web'),
    ('Domenico', 'Gatta', 'Reti informatiche e Internet'),
    ('Domenico', 'Gatta', 'Sicurezza sui luoghi di lavoro'),
    ('Domenico', 'Gatta', 'Economia verde e sostenibilità ambientale'),
    ('Gaetano', 'Amendolagine', 'Gestione e Organizzazione di magazzino'),
    ('Gaetano', 'Amendolagine', 'Principi di contabilità di magazzino'),
    ('Danilo', 'Corcella', 'Transizione verde, sostenibilità e dematerializzazione'),
    ('Danilo', 'Corcella', 'Digital & Innovation Management'),
    ('Giuseppe', 'Tarantino', 'Stage'),
    ('Giuseppe', 'Cafagna', 'Stage'),
    ('Giuseppe Mariano', 'Balducci', 'Stage')
) AS v(first_name, last_name, subject_name)
JOIN employees e ON e.first_name = v.first_name AND e.last_name = v.last_name
JOIN subjects s ON s.name = v.subject_name
ON CONFLICT (employee_id, subject_id) DO NOTHING;

-- Per-course multi-level Undo/Redo snapshot history
CREATE TABLE IF NOT EXISTS course_history (
    id              BIGSERIAL PRIMARY KEY,
    course_id       INTEGER NOT NULL REFERENCES courses(id) ON DELETE CASCADE,
    user_id         BIGINT REFERENCES users(id) ON DELETE SET NULL,
    action_type     TEXT NOT NULL,
    description_en  TEXT NOT NULL,
    description_it  TEXT NOT NULL,
    before_state    JSONB NOT NULL DEFAULT '[]'::jsonb,
    after_state     JSONB NOT NULL DEFAULT '[]'::jsonb,
    status          TEXT NOT NULL DEFAULT 'applied' CHECK (status IN ('applied', 'undone')),
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_course_history_course_status
    ON course_history (course_id, status, id DESC);
