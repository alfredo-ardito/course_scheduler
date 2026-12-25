use std::io::BufWriter;

use printpdf::{
    path::{PaintMode, WindingOrder},
    BuiltinFont, Color, IndirectFontRef, Line, Mm, PdfDocument, PdfDocumentReference,
    PdfLayerIndex, PdfLayerReference, PdfPageIndex, Point, Polygon, Rgb,
};

const PAGE_W: f32 = 210.0;
const PAGE_H: f32 = 297.0;
const MARGIN_X: f32 = 10.0;
const MARGIN_TOP: f32 = 11.0;
const MARGIN_BOTTOM: f32 = 15.0;
const CONTENT_W: f32 = PAGE_W - 2.0 * MARGIN_X; // 190.0 mm

pub struct PdfLessonRow {
    pub index: usize,
    pub date: String,
    pub day_num: String,
    pub weekday: String,
    pub time_window: String,
    pub hours: String,
    pub subject_name: String,
    pub category: String,
    pub staff_name: String,
    pub classroom_name: String,
}

pub struct PdfMonthGroup {
    pub month_label: String,
    pub lesson_count: usize,
    pub subtotal_hours: String,
    pub lessons: Vec<PdfLessonRow>,
}

pub struct PdfLabels {
    pub doc_title: String,
    pub col_num: String,
    pub col_date: String,
    pub col_day: String,
    pub col_time: String,
    pub col_hours: String,
    pub col_subject: String,
    pub col_category: String,
    pub col_staff: String,
    pub col_classroom: String,
    pub date_range: String,
    pub filters: String,
    pub month_subtotal: String,
    pub total_lessons: String,
    pub lessons_word: String,
    pub generated: String,
    pub page_word: String,
    pub no_lessons: String,
}

pub struct CourseSchedulePdfData {
    pub school_name: String,
    pub school_accreditation: String,
    pub school_address: String,
    pub course_name: String,
    pub date_range_label: String,
    pub active_filters_label: String,
    pub filtered_subject_name: String,
    pub filtered_staff_name: String,
    pub hide_subject_col: bool,
    pub hide_staff_col: bool,
    pub is_single_month: bool,
    pub generated_at: String,
    pub group_by_month: bool,
    pub lessons: Vec<PdfLessonRow>,
    pub month_groups: Vec<PdfMonthGroup>,
    pub total_lessons: usize,
    pub total_hours: String,
    pub labels: PdfLabels,
}

/// Sanitize Unicode strings into clean WinAnsi-safe text for PDF built-in Helvetica fonts.
fn sanitize_pdf_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\u{2013}' | '\u{2014}' | '\u{2212}' => out.push('-'),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201C}' | '\u{201D}' => out.push('"'),
            '\u{2026}' => out.push_str("..."),
            '\u{2192}' => out.push_str("->"),
            '\u{20AC}' => out.push_str("EUR"),
            '\u{00A0}' => out.push(' '),
            '\u{00B7}' => out.push_str(" - "),
            c if (c as u32) >= 0x20 && (c as u32) <= 0x7E => out.push(c),
            c if (c as u32) >= 0xA0 && (c as u32) <= 0xFF => out.push(c),
            _ => out.push(' '),
        }
    }
    out
}

/// Estimate character width in mm for built-in Helvetica at `font_size_pt`.
fn approx_text_width_mm(text: &str, font_size_pt: f32, bold: bool) -> f32 {
    let pt_to_mm = 0.352778_f32;
    let factor = if bold { 0.56 } else { 0.52 };
    let mut units = 0.0_f32;
    for ch in text.chars() {
        units += match ch {
            'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' => 0.30,
            'f' | 'j' | 'r' | 't' | ' ' | '-' | '(' | ')' => 0.38,
            'm' | 'w' | 'M' | 'W' => 0.85,
            c if c.is_ascii_uppercase() => 0.68,
            _ => factor,
        };
    }
    units * font_size_pt * pt_to_mm
}

/// Wrap text cleanly to fit within `max_width_mm`, capped at `max_lines`.
fn wrap_text(text: &str, max_width_mm: f32, font_size_pt: f32, bold: bool, max_lines: usize) -> Vec<String> {
    let clean = sanitize_pdf_text(text);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return vec![String::new()];
    }

    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();

    for word in trimmed.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };

        if approx_text_width_mm(&candidate, font_size_pt, bold) <= max_width_mm {
            current = candidate;
        } else if current.is_empty() {
            // Single word exceeds column width; hard-trim with ellipsis
            let mut chunk = String::new();
            for ch in word.chars() {
                let next = format!("{chunk}{ch}");
                if approx_text_width_mm(&next, font_size_pt, bold) > max_width_mm {
                    break;
                }
                chunk = next;
            }
            if chunk.is_empty() {
                chunk.push_str(&word.chars().take(3).collect::<String>());
            }
            lines.push(chunk);
            if lines.len() >= max_lines {
                return lines;
            }
        } else {
            lines.push(current);
            if lines.len() >= max_lines {
                if let Some(last) = lines.last_mut() {
                    if !last.ends_with("...") && last.len() > 3 {
                        let cut: String = last.chars().take(last.chars().count().saturating_sub(2)).collect();
                        *last = format!("{cut}..");
                    }
                }
                return lines;
            }
            current = word.to_string();
        }
    }

    if !current.is_empty() && lines.len() < max_lines {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn fill_rect(layer: &PdfLayerReference, x: f32, y_bottom: f32, w: f32, h: f32, r: f32, g: f32, b: f32) {
    layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
    let poly = Polygon {
        rings: vec![vec![
            (Point::new(Mm(x), Mm(y_bottom)), false),
            (Point::new(Mm(x + w), Mm(y_bottom)), false),
            (Point::new(Mm(x + w), Mm(y_bottom + h)), false),
            (Point::new(Mm(x), Mm(y_bottom + h)), false),
        ]],
        mode: PaintMode::Fill,
        winding_order: WindingOrder::NonZero,
    };
    layer.add_polygon(poly);
}

fn stroke_line(
    layer: &PdfLayerReference,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    thickness: f32,
    r: f32,
    g: f32,
    b: f32,
) {
    layer.set_outline_color(Color::Rgb(Rgb::new(r, g, b, None)));
    layer.set_outline_thickness(thickness);
    let line = Line {
        points: vec![
            (Point::new(Mm(x1), Mm(y1)), false),
            (Point::new(Mm(x2), Mm(y2)), false),
        ],
        is_closed: false,
    };
    layer.add_line(line);
}

fn draw_text_left(
    layer: &PdfLayerReference,
    text: &str,
    size_pt: f32,
    x: f32,
    y: f32,
    font: &IndirectFontRef,
    r: f32,
    g: f32,
    b: f32,
) {
    layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
    layer.use_text(sanitize_pdf_text(text), size_pt, Mm(x), Mm(y), font);
}

fn draw_text_right(
    layer: &PdfLayerReference,
    text: &str,
    size_pt: f32,
    x_right: f32,
    y: f32,
    font: &IndirectFontRef,
    bold: bool,
    r: f32,
    g: f32,
    b: f32,
) {
    let clean = sanitize_pdf_text(text);
    let w = approx_text_width_mm(&clean, size_pt, bold);
    let x = (x_right - w).max(MARGIN_X);
    layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
    layer.use_text(clean, size_pt, Mm(x), Mm(y), font);
}

fn draw_text_center(
    layer: &PdfLayerReference,
    text: &str,
    size_pt: f32,
    x_left: f32,
    col_w: f32,
    y: f32,
    font: &IndirectFontRef,
    bold: bool,
    r: f32,
    g: f32,
    b: f32,
) {
    let clean = sanitize_pdf_text(text);
    let w = approx_text_width_mm(&clean, size_pt, bold);
    let x = x_left + ((col_w - w) * 0.5).max(0.5);
    layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
    layer.use_text(clean, size_pt, Mm(x), Mm(y), font);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PdfColKind {
    Num,
    Date,
    Day,
    Time,
    Hours,
    Subject,
    Category,
    Staff,
    Classroom,
}

struct PdfColumnSpec {
    cols: Vec<(PdfColKind, f32, f32)>,
}

impl PdfColumnSpec {
    fn for_mode(use_day_num: bool, hide_subject: bool, hide_staff: bool) -> Self {
        let date_w = if use_day_num { 12.0_f32 } else { 19.0_f32 };
        let fixed_first_5 = 8.0 + date_w + 10.0 + 21.0 + 11.0;
        let rem = CONTENT_W - fixed_first_5; // 128.0 (month) or 121.0 (all)

        let mut raw: Vec<(PdfColKind, f32)> = vec![
            (PdfColKind::Num, 8.0),
            (PdfColKind::Date, date_w),
            (PdfColKind::Day, 10.0),
            (PdfColKind::Time, 21.0),
            (PdfColKind::Hours, 11.0),
        ];

        match (hide_subject, hide_staff) {
            (false, false) => {
                // Default 9 columns (matches previous exact layout)
                raw.push((PdfColKind::Subject, rem - 72.0));
                raw.push((PdfColKind::Category, 19.0));
                raw.push((PdfColKind::Staff, 31.0));
                raw.push((PdfColKind::Classroom, 22.0));
            }
            (false, true) => {
                // Staff hidden -> give extra space to Subject, Category, Classroom
                raw.push((PdfColKind::Subject, rem - 51.0));
                raw.push((PdfColKind::Category, 23.0));
                raw.push((PdfColKind::Classroom, 28.0));
            }
            (true, false) => {
                // Subject hidden -> give extra space to Staff, Category, Classroom
                raw.push((PdfColKind::Category, 28.0));
                raw.push((PdfColKind::Staff, rem - 64.0));
                raw.push((PdfColKind::Classroom, 36.0));
            }
            (true, true) => {
                // Both Subject and Staff hidden -> spacious Category + Classroom
                raw.push((PdfColKind::Category, 45.0));
                raw.push((PdfColKind::Classroom, rem - 45.0));
            }
        }

        let mut cols = Vec::with_capacity(raw.len());
        let mut acc = MARGIN_X;
        for (kind, w) in raw {
            cols.push((kind, acc, w));
            acc += w;
        }
        Self { cols }
    }

    fn width_of(&self, kind: PdfColKind) -> Option<f32> {
        self.cols.iter().find(|(k, _, _)| *k == kind).map(|(_, _, w)| *w)
    }

    fn hours_right_x(&self) -> f32 {
        self.cols
            .iter()
            .find(|(k, _, _)| *k == PdfColKind::Hours)
            .map(|(_, x, w)| x + w)
            .unwrap_or(MARGIN_X + 62.0)
    }
}

struct PdfBuilder<'a> {
    doc: PdfDocumentReference,
    pages: Vec<(PdfPageIndex, PdfLayerIndex)>,
    cur_page_idx: usize,
    cursor_y: f32,
    font_reg: IndirectFontRef,
    font_bold: IndirectFontRef,
    cols: PdfColumnSpec,
    data: &'a CourseSchedulePdfData,
}

impl<'a> PdfBuilder<'a> {
    fn layer(&self) -> PdfLayerReference {
        let (p, l) = self.pages[self.cur_page_idx];
        self.doc.get_page(p).get_layer(l)
    }

    fn draw_first_page_header(&mut self) {
        let layer = self.layer();
        let mut y = PAGE_H - MARGIN_TOP;

        // School name (left) & doc title (right)
        draw_text_left(&layer, &self.data.school_name, 12.5, MARGIN_X, y - 4.0, &self.font_bold, 0.06, 0.09, 0.16);
        draw_text_right(
            &layer,
            &self.data.labels.doc_title.to_uppercase(),
            8.5,
            PAGE_W - MARGIN_X,
            y - 3.5,
            &self.font_bold,
            true,
            0.28,
            0.33,
            0.41,
        );
        y -= 6.5;

        let mut org_line = Vec::new();
        if !self.data.school_accreditation.trim().is_empty() {
            org_line.push(format!("Cod. Accr.: {}", self.data.school_accreditation.trim()));
        }
        if !self.data.school_address.trim().is_empty() {
            org_line.push(self.data.school_address.trim().to_string());
        }
        if !org_line.is_empty() {
            let meta = org_line.join(" - ");
            draw_text_left(&layer, &meta, 7.5, MARGIN_X, y - 2.0, &self.font_reg, 0.35, 0.40, 0.48);
            y -= 4.5;
        }

        // Bold rule under org header
        stroke_line(&layer, MARGIN_X, y, PAGE_W - MARGIN_X, y, 0.9, 0.06, 0.09, 0.16);
        y -= 4.5;

        // Course title box (including dedicated filtered Period / Staff / Subject header lines)
        let mut header_filter_lines: Vec<(String, String)> = Vec::new();
        if self.data.is_single_month && !self.data.group_by_month && !self.data.date_range_label.trim().is_empty() {
            header_filter_lines.push((
                format!("{}:", self.data.labels.date_range),
                self.data.date_range_label.trim().to_string(),
            ));
        }
        if !self.data.filtered_staff_name.trim().is_empty() {
            header_filter_lines.push((
                format!("{}:", self.data.labels.col_staff),
                self.data.filtered_staff_name.trim().to_string(),
            ));
        }
        if !self.data.filtered_subject_name.trim().is_empty() {
            header_filter_lines.push((
                format!("{}:", self.data.labels.col_subject),
                self.data.filtered_subject_name.trim().to_string(),
            ));
        }
        if header_filter_lines.is_empty() && !self.data.active_filters_label.trim().is_empty() {
            header_filter_lines.push((
                format!("{}:", self.data.labels.filters),
                self.data.active_filters_label.trim().to_string(),
            ));
        }

        // Pre-wrap filter lines so long subject titles never overflow the header card
        let mut rendered_filter_lines: Vec<String> = Vec::new();
        for (lbl, val) in &header_filter_lines {
            let combined = format!("{lbl} {val}");
            for line in wrap_text(&combined, CONTENT_W - 6.0, 8.2, true, 2) {
                if !line.is_empty() {
                    rendered_filter_lines.push(line);
                }
            }
        }

        let extra_h = if rendered_filter_lines.is_empty() {
            0.0
        } else {
            1.4 + (rendered_filter_lines.len() as f32) * 4.2
        };
        let box_h = 13.5 + extra_h;
        fill_rect(&layer, MARGIN_X, y - box_h, CONTENT_W, box_h, 0.97, 0.98, 0.99);
        // Box border
        stroke_line(&layer, MARGIN_X, y, PAGE_W - MARGIN_X, y, 0.4, 0.80, 0.84, 0.88);
        stroke_line(&layer, MARGIN_X, y - box_h, PAGE_W - MARGIN_X, y - box_h, 0.4, 0.80, 0.84, 0.88);
        stroke_line(&layer, MARGIN_X, y, MARGIN_X, y - box_h, 0.4, 0.80, 0.84, 0.88);
        stroke_line(&layer, PAGE_W - MARGIN_X, y, PAGE_W - MARGIN_X, y - box_h, 0.4, 0.80, 0.84, 0.88);

        let course_lines = wrap_text(&self.data.course_name, CONTENT_W - 6.0, 11.0, true, 1);
        draw_text_left(
            &layer,
            &course_lines[0],
            11.0,
            MARGIN_X + 3.0,
            y - 5.0,
            &self.font_bold,
            0.06,
            0.09,
            0.16,
        );

        let range_line = format!(
            "{}: {}   |   {}: {} ({}h)",
            self.data.labels.date_range,
            self.data.date_range_label,
            self.data.labels.total_lessons,
            self.data.total_lessons,
            self.data.total_hours
        );
        draw_text_left(
            &layer,
            &range_line,
            8.0,
            MARGIN_X + 3.0,
            y - 10.2,
            &self.font_reg,
            0.22,
            0.27,
            0.35,
        );

        for (idx, line) in rendered_filter_lines.iter().enumerate() {
            draw_text_left(
                &layer,
                line,
                8.2,
                MARGIN_X + 3.0,
                y - 15.0 - (idx as f32) * 4.2,
                &self.font_bold,
                0.11,
                0.24,
                0.52,
            );
        }

        self.cursor_y = y - box_h - 4.5;
    }

    fn start_new_page(&mut self, draw_table_head: bool) {
        let page_num = self.pages.len() + 1;
        let (p, l) = self
            .doc
            .add_page(Mm(PAGE_W), Mm(PAGE_H), format!("Page {page_num}"));
        self.pages.push((p, l));
        self.cur_page_idx = self.pages.len() - 1;

        let layer = self.layer();
        let y = PAGE_H - MARGIN_TOP;
        let header_line = format!("{} - {}", self.data.school_name, self.data.course_name);
        let wrapped = wrap_text(&header_line, CONTENT_W - 40.0, 8.5, true, 1);
        draw_text_left(&layer, &wrapped[0], 8.5, MARGIN_X, y - 3.0, &self.font_bold, 0.15, 0.20, 0.28);
        draw_text_right(
            &layer,
            &self.data.date_range_label,
            7.5,
            PAGE_W - MARGIN_X,
            y - 3.0,
            &self.font_reg,
            false,
            0.35,
            0.40,
            0.48,
        );
        stroke_line(&layer, MARGIN_X, y - 5.2, PAGE_W - MARGIN_X, y - 5.2, 0.5, 0.70, 0.75, 0.80);
        self.cursor_y = y - 8.5;

        if draw_table_head {
            self.draw_table_header();
        }
    }

    fn ensure_space(&mut self, needed_mm: f32, draw_table_head_on_break: bool) {
        if self.cursor_y - needed_mm < MARGIN_BOTTOM {
            self.start_new_page(draw_table_head_on_break);
        }
    }

    fn draw_table_header(&mut self) {
        let h = 6.2_f32;
        self.ensure_space(h + 6.0, false);
        let layer = self.layer();
        let y_top = self.cursor_y;
        let y_bot = y_top - h;

        fill_rect(&layer, MARGIN_X, y_bot, CONTENT_W, h, 0.94, 0.96, 0.98);
        stroke_line(&layer, MARGIN_X, y_top, PAGE_W - MARGIN_X, y_top, 0.5, 0.58, 0.64, 0.72);
        stroke_line(&layer, MARGIN_X, y_bot, PAGE_W - MARGIN_X, y_bot, 0.6, 0.45, 0.52, 0.62);

        let text_y = y_bot + 2.0;
        for &(kind, x, w) in &self.cols.cols {
            let label = match kind {
                PdfColKind::Num => self.data.labels.col_num.as_str(),
                PdfColKind::Date => self.data.labels.col_date.as_str(),
                PdfColKind::Day => self.data.labels.col_day.as_str(),
                PdfColKind::Time => self.data.labels.col_time.as_str(),
                PdfColKind::Hours => self.data.labels.col_hours.as_str(),
                PdfColKind::Subject => self.data.labels.col_subject.as_str(),
                PdfColKind::Category => self.data.labels.col_category.as_str(),
                PdfColKind::Staff => self.data.labels.col_staff.as_str(),
                PdfColKind::Classroom => self.data.labels.col_classroom.as_str(),
            };
            let up = label.to_uppercase();
            let use_day_num = self.data.group_by_month || self.data.is_single_month;
            if kind == PdfColKind::Num || kind == PdfColKind::Hours {
                draw_text_right(&layer, &up, 7.0, x + w - 1.2, text_y, &self.font_bold, true, 0.12, 0.16, 0.23);
            } else if kind == PdfColKind::Date && use_day_num {
                draw_text_center(&layer, &up, 7.0, x, w, text_y, &self.font_bold, true, 0.12, 0.16, 0.23);
            } else {
                draw_text_left(&layer, &up, 7.0, x + 1.2, text_y, &self.font_bold, 0.12, 0.16, 0.23);
            }
            stroke_line(&layer, x, y_top, x, y_bot, 0.3, 0.78, 0.82, 0.87);
        }
        stroke_line(&layer, PAGE_W - MARGIN_X, y_top, PAGE_W - MARGIN_X, y_bot, 0.3, 0.78, 0.82, 0.87);

        self.cursor_y = y_bot;
    }

    fn draw_month_banner(&mut self, month_label: &str, lesson_count: usize, subtotal_hours: &str) {
        let h = 6.8_f32;
        // Keep month banner together with table header + at least 1 row
        self.ensure_space(h + 15.0, false);
        let layer = self.layer();
        let y_top = self.cursor_y;
        let y_bot = y_top - h;

        fill_rect(&layer, MARGIN_X, y_bot, CONTENT_W, h, 0.93, 0.96, 1.0);
        fill_rect(&layer, MARGIN_X, y_bot, 1.8, h, 0.11, 0.31, 0.85);
        stroke_line(&layer, MARGIN_X, y_top, PAGE_W - MARGIN_X, y_top, 0.35, 0.75, 0.84, 0.96);
        stroke_line(&layer, MARGIN_X, y_bot, PAGE_W - MARGIN_X, y_bot, 0.35, 0.75, 0.84, 0.96);

        let text_y = y_bot + 2.2;
        draw_text_left(
            &layer,
            &month_label.to_uppercase(),
            8.8,
            MARGIN_X + 3.5,
            text_y,
            &self.font_bold,
            0.12,
            0.23,
            0.54,
        );
        let meta = format!(
            "{} {} - {}h",
            lesson_count, self.data.labels.lessons_word, subtotal_hours
        );
        draw_text_right(
            &layer,
            &meta,
            8.0,
            PAGE_W - MARGIN_X - 2.0,
            text_y,
            &self.font_bold,
            true,
            0.20,
            0.25,
            0.33,
        );

        self.cursor_y = y_bot - 1.2;
    }

    fn draw_lesson_row(&mut self, row: &PdfLessonRow, row_idx_in_table: usize) {
        let subj_lines = self
            .cols
            .width_of(PdfColKind::Subject)
            .map(|w| wrap_text(&row.subject_name, w - 2.4, 7.5, false, 3))
            .unwrap_or_default();
        let staff_lines = self
            .cols
            .width_of(PdfColKind::Staff)
            .map(|w| wrap_text(&row.staff_name, w - 2.4, 7.5, false, 2))
            .unwrap_or_default();
        let room_lines = self
            .cols
            .width_of(PdfColKind::Classroom)
            .map(|w| wrap_text(&row.classroom_name, w - 2.4, 7.5, false, 2))
            .unwrap_or_default();
        let cat_lines = self
            .cols
            .width_of(PdfColKind::Category)
            .map(|w| wrap_text(&row.category, w - 2.2, 6.8, true, 2))
            .unwrap_or_default();

        let max_lines = subj_lines
            .len()
            .max(staff_lines.len())
            .max(room_lines.len())
            .max(cat_lines.len())
            .max(1);
        let line_h = 3.4_f32;
        let row_h = (max_lines as f32 * line_h + 2.2).max(5.8);

        self.ensure_space(row_h, true);
        let layer = self.layer();
        let y_top = self.cursor_y;
        let y_bot = y_top - row_h;

        // Subtle zebra tint on even rows
        if row_idx_in_table % 2 == 1 {
            fill_rect(&layer, MARGIN_X, y_bot, CONTENT_W, row_h, 0.98, 0.985, 0.99);
        }

        let first_line_y = y_top - 3.6;
        let mid_y = y_bot + (row_h - 2.6) * 0.5;

        for &(kind, x, w) in &self.cols.cols {
            match kind {
                PdfColKind::Num => {
                    draw_text_right(
                        &layer,
                        &row.index.to_string(),
                        7.4,
                        x + w - 1.2,
                        first_line_y,
                        &self.font_reg,
                        false,
                        0.30,
                        0.35,
                        0.42,
                    );
                }
                PdfColKind::Date => {
                    if self.data.group_by_month || self.data.is_single_month {
                        draw_text_center(
                            &layer,
                            &row.day_num,
                            8.5,
                            x,
                            w,
                            mid_y,
                            &self.font_bold,
                            true,
                            0.06,
                            0.09,
                            0.16,
                        );
                    } else {
                        draw_text_left(
                            &layer,
                            &row.date,
                            7.5,
                            x + 1.2,
                            first_line_y,
                            &self.font_reg,
                            0.06,
                            0.09,
                            0.16,
                        );
                    }
                }
                PdfColKind::Day => {
                    draw_text_left(
                        &layer,
                        &row.weekday,
                        7.4,
                        x + 1.2,
                        first_line_y,
                        &self.font_reg,
                        0.25,
                        0.30,
                        0.38,
                    );
                }
                PdfColKind::Time => {
                    draw_text_left(
                        &layer,
                        &row.time_window,
                        7.4,
                        x + 1.2,
                        first_line_y,
                        &self.font_reg,
                        0.06,
                        0.09,
                        0.16,
                    );
                }
                PdfColKind::Hours => {
                    draw_text_right(
                        &layer,
                        &row.hours,
                        7.5,
                        x + w - 1.2,
                        first_line_y,
                        &self.font_bold,
                        true,
                        0.06,
                        0.09,
                        0.16,
                    );
                }
                PdfColKind::Subject => {
                    for (li, line) in subj_lines.iter().enumerate() {
                        draw_text_left(
                            &layer,
                            line,
                            7.5,
                            x + 1.2,
                            first_line_y - (li as f32) * line_h,
                            &self.font_reg,
                            0.06,
                            0.09,
                            0.16,
                        );
                    }
                }
                PdfColKind::Category => {
                    for (li, line) in cat_lines.iter().enumerate() {
                        draw_text_left(
                            &layer,
                            line,
                            6.8,
                            x + 1.1,
                            first_line_y - (li as f32) * line_h,
                            &self.font_bold,
                            0.28,
                            0.33,
                            0.41,
                        );
                    }
                }
                PdfColKind::Staff => {
                    for (li, line) in staff_lines.iter().enumerate() {
                        draw_text_left(
                            &layer,
                            line,
                            7.5,
                            x + 1.2,
                            first_line_y - (li as f32) * line_h,
                            &self.font_reg,
                            0.06,
                            0.09,
                            0.16,
                        );
                    }
                }
                PdfColKind::Classroom => {
                    for (li, line) in room_lines.iter().enumerate() {
                        draw_text_left(
                            &layer,
                            line,
                            7.4,
                            x + 1.2,
                            first_line_y - (li as f32) * line_h,
                            &self.font_reg,
                            0.18,
                            0.23,
                            0.31,
                        );
                    }
                }
            }
            stroke_line(&layer, x, y_top, x, y_bot, 0.25, 0.82, 0.86, 0.90);
        }

        // Bottom and right borders
        stroke_line(&layer, MARGIN_X, y_bot, PAGE_W - MARGIN_X, y_bot, 0.25, 0.80, 0.84, 0.88);
        stroke_line(&layer, PAGE_W - MARGIN_X, y_top, PAGE_W - MARGIN_X, y_bot, 0.25, 0.82, 0.86, 0.90);

        self.cursor_y = y_bot;
    }

    fn draw_total_row(&mut self, label: &str, hours: &str, emphasize: bool) {
        let h = 6.2_f32;
        self.ensure_space(h, true);
        let layer = self.layer();
        let y_top = self.cursor_y;
        let y_bot = y_top - h;

        if emphasize {
            fill_rect(&layer, MARGIN_X, y_bot, CONTENT_W, h, 0.89, 0.93, 0.98);
        } else {
            fill_rect(&layer, MARGIN_X, y_bot, CONTENT_W, h, 0.95, 0.96, 0.98);
        }
        stroke_line(&layer, MARGIN_X, y_top, PAGE_W - MARGIN_X, y_top, 0.45, 0.58, 0.64, 0.72);
        stroke_line(&layer, MARGIN_X, y_bot, PAGE_W - MARGIN_X, y_bot, 0.55, 0.45, 0.52, 0.62);
        stroke_line(&layer, MARGIN_X, y_top, MARGIN_X, y_bot, 0.35, 0.72, 0.77, 0.83);
        stroke_line(&layer, PAGE_W - MARGIN_X, y_top, PAGE_W - MARGIN_X, y_bot, 0.35, 0.72, 0.77, 0.83);

        let text_y = y_bot + 2.0;
        draw_text_left(&layer, label, 7.8, MARGIN_X + 1.8, text_y, &self.font_bold, 0.06, 0.09, 0.16);
        draw_text_right(
            &layer,
            hours,
            7.8,
            self.cols.hours_right_x() - 1.2,
            text_y,
            &self.font_bold,
            true,
            0.06,
            0.09,
            0.16,
        );

        self.cursor_y = y_bot;
    }

    fn draw_all_footers(&self) {
        let total_pages = self.pages.len();
        for (idx, &(p, l)) in self.pages.iter().enumerate() {
            let layer = self.doc.get_page(p).get_layer(l);
            let y_line = 11.5_f32;
            stroke_line(&layer, MARGIN_X, y_line, PAGE_W - MARGIN_X, y_line, 0.3, 0.80, 0.84, 0.88);
            let left_txt = format!("{}: {}", self.data.labels.generated, self.data.generated_at);
            let right_txt = format!("{} {} / {}", self.data.labels.page_word, idx + 1, total_pages);
            draw_text_left(&layer, &left_txt, 7.2, MARGIN_X, 7.8, &self.font_reg, 0.40, 0.45, 0.53);
            draw_text_right(
                &layer,
                &right_txt,
                7.2,
                PAGE_W - MARGIN_X,
                7.8,
                &self.font_reg,
                false,
                0.40,
                0.45,
                0.53,
            );
        }
    }
}

pub fn generate_course_schedule_pdf(data: &CourseSchedulePdfData) -> Result<Vec<u8>, String> {
    let title = sanitize_pdf_text(&format!("{} - {}", data.labels.doc_title, data.course_name));
    let (doc, page1, layer1) = PdfDocument::new(title, Mm(PAGE_W), Mm(PAGE_H), "Page 1");

    let font_reg = doc
        .add_builtin_font(BuiltinFont::Helvetica)
        .map_err(|err| format!("Failed to load PDF regular font: {err}"))?;
    let font_bold = doc
        .add_builtin_font(BuiltinFont::HelveticaBold)
        .map_err(|err| format!("Failed to load PDF bold font: {err}"))?;

    let cols = PdfColumnSpec::for_mode(
        data.group_by_month || data.is_single_month,
        data.hide_subject_col,
        data.hide_staff_col,
    );

    let mut builder = PdfBuilder {
        doc,
        pages: vec![(page1, layer1)],
        cur_page_idx: 0,
        cursor_y: PAGE_H - MARGIN_TOP,
        font_reg,
        font_bold,
        cols,
        data,
    };

    builder.draw_first_page_header();

    if data.lessons.is_empty() {
        let layer = builder.layer();
        draw_text_left(
            &layer,
            &data.labels.no_lessons,
            9.0,
            MARGIN_X + 2.0,
            builder.cursor_y - 6.0,
            &builder.font_reg,
            0.35,
            0.40,
            0.48,
        );
    } else if data.group_by_month {
        for (gi, grp) in data.month_groups.iter().enumerate() {
            if gi > 0 {
                builder.cursor_y -= 4.0;
            }
            builder.draw_month_banner(&grp.month_label, grp.lesson_count, &grp.subtotal_hours);
            builder.draw_table_header();
            for (ri, row) in grp.lessons.iter().enumerate() {
                builder.draw_lesson_row(row, ri);
            }
            let sub_label = format!("{} ({})", data.labels.month_subtotal, grp.lesson_count);
            builder.draw_total_row(&sub_label, &grp.subtotal_hours, false);
        }
        builder.cursor_y -= 3.5;
        let grand_label = format!("{}: {}", data.labels.total_lessons, data.total_lessons);
        builder.draw_total_row(&grand_label, &data.total_hours, true);
    } else {
        builder.draw_table_header();
        for (ri, row) in data.lessons.iter().enumerate() {
            builder.draw_lesson_row(row, ri);
        }
        let grand_label = format!("{}: {}", data.labels.total_lessons, data.total_lessons);
        builder.draw_total_row(&grand_label, &data.total_hours, true);
    }

    builder.draw_all_footers();

    let mut out = Vec::new();
    builder
        .doc
        .save(&mut BufWriter::new(&mut out))
        .map_err(|err| format!("Failed to serialize PDF document: {err}"))?;
    Ok(out)
}

// --- Teacher Monthly Schedule PDF ---

pub struct TeacherPdfLessonRow {
    pub index: usize,
    pub date: String,
    pub weekday: String,
    pub time_window: String,
    pub hours: String,
    pub course_name: String,
    pub subject_name: String,
    pub classroom_name: String,
}

pub struct TeacherPdfLabels {
    pub doc_title: String,
    pub col_num: String,
    pub col_date: String,
    pub col_day: String,
    pub col_time: String,
    pub col_hours: String,
    pub col_course: String,
    pub col_subject: String,
    pub col_classroom: String,
    pub month_label_key: String,
    pub filters: String,
    pub total_lessons: String,
    pub active_days_word: String,
    pub generated: String,
    pub page_word: String,
    pub no_lessons: String,
}

pub struct TeacherSchedulePdfData {
    pub school_name: String,
    pub school_accreditation: String,
    pub school_address: String,
    pub teacher_name: String,
    pub teacher_role: String,
    pub month_label: String,
    pub active_filters_label: String,
    pub generated_at: String,
    pub lessons: Vec<TeacherPdfLessonRow>,
    pub total_lessons: usize,
    pub total_hours: String,
    pub active_days: usize,
    pub labels: TeacherPdfLabels,
}

pub fn generate_teacher_schedule_pdf(data: &TeacherSchedulePdfData) -> Result<Vec<u8>, String> {
    let title = sanitize_pdf_text(&format!(
        "{} - {} ({})",
        data.labels.doc_title, data.teacher_name, data.month_label
    ));
    let (doc, page1, layer1) = PdfDocument::new(title, Mm(PAGE_W), Mm(PAGE_H), "Page 1");

    let font_reg = doc
        .add_builtin_font(BuiltinFont::Helvetica)
        .map_err(|err| format!("Failed to load PDF regular font: {err}"))?;
    let font_bold = doc
        .add_builtin_font(BuiltinFont::HelveticaBold)
        .map_err(|err| format!("Failed to load PDF bold font: {err}"))?;

    // 8 columns summing to 190.0 mm: #, Date, Day, Time, Hours, Course, Subject, Classroom
    let widths: [f32; 8] = [8.0, 19.0, 10.0, 21.0, 11.0, 44.0, 52.0, 25.0];
    let mut xs = [0.0_f32; 8];
    let mut acc = MARGIN_X;
    for i in 0..8 {
        xs[i] = acc;
        acc += widths[i];
    }

    let mut pages: Vec<(PdfPageIndex, PdfLayerIndex)> = vec![(page1, layer1)];
    let mut cur_page_idx: usize = 0;

    let get_layer = |doc: &PdfDocumentReference, pages: &[(PdfPageIndex, PdfLayerIndex)], idx: usize| {
        let (p, l) = pages[idx];
        doc.get_page(p).get_layer(l)
    };

    // Draw Page 1 header
    let mut cursor_y: f32;
    {
        let layer = get_layer(&doc, &pages, cur_page_idx);
        let mut y = PAGE_H - MARGIN_TOP;

        draw_text_left(&layer, &data.school_name, 12.5, MARGIN_X, y - 4.0, &font_bold, 0.06, 0.09, 0.16);
        draw_text_right(
            &layer,
            &data.labels.doc_title.to_uppercase(),
            8.5,
            PAGE_W - MARGIN_X,
            y - 3.5,
            &font_bold,
            true,
            0.28,
            0.33,
            0.41,
        );
        y -= 6.5;

        let mut org_line = Vec::new();
        if !data.school_accreditation.trim().is_empty() {
            org_line.push(format!("Cod. Accr.: {}", data.school_accreditation.trim()));
        }
        if !data.school_address.trim().is_empty() {
            org_line.push(data.school_address.trim().to_string());
        }
        if !org_line.is_empty() {
            let meta = org_line.join(" - ");
            draw_text_left(&layer, &meta, 7.5, MARGIN_X, y - 2.0, &font_reg, 0.35, 0.40, 0.48);
            y -= 4.5;
        }

        stroke_line(&layer, MARGIN_X, y, PAGE_W - MARGIN_X, y, 0.9, 0.06, 0.09, 0.16);
        y -= 4.5;

        let has_filters = !data.active_filters_label.trim().is_empty();
        let box_h = if has_filters { 18.0 } else { 13.5 };
        fill_rect(&layer, MARGIN_X, y - box_h, CONTENT_W, box_h, 0.97, 0.98, 0.99);
        stroke_line(&layer, MARGIN_X, y, PAGE_W - MARGIN_X, y, 0.4, 0.80, 0.84, 0.88);
        stroke_line(&layer, MARGIN_X, y - box_h, PAGE_W - MARGIN_X, y - box_h, 0.4, 0.80, 0.84, 0.88);
        stroke_line(&layer, MARGIN_X, y, MARGIN_X, y - box_h, 0.4, 0.80, 0.84, 0.88);
        stroke_line(&layer, PAGE_W - MARGIN_X, y, PAGE_W - MARGIN_X, y - box_h, 0.4, 0.80, 0.84, 0.88);

        let teacher_heading = if data.teacher_role.trim().is_empty() {
            data.teacher_name.clone()
        } else {
            format!("{} ({})", data.teacher_name, data.teacher_role.trim())
        };
        let wrapped_heading = wrap_text(&teacher_heading, CONTENT_W - 6.0, 11.0, true, 1);
        draw_text_left(
            &layer,
            &wrapped_heading[0],
            11.0,
            MARGIN_X + 3.0,
            y - 5.0,
            &font_bold,
            0.06,
            0.09,
            0.16,
        );

        let summary_line = format!(
            "{}: {}   |   {}: {} ({}h - {} {})",
            data.labels.month_label_key,
            data.month_label,
            data.labels.total_lessons,
            data.total_lessons,
            data.total_hours,
            data.active_days,
            data.labels.active_days_word
        );
        draw_text_left(
            &layer,
            &summary_line,
            8.0,
            MARGIN_X + 3.0,
            y - 10.2,
            &font_reg,
            0.22,
            0.27,
            0.35,
        );

        if has_filters {
            let filter_line = format!("{}: {}", data.labels.filters, data.active_filters_label);
            let wrapped = wrap_text(&filter_line, CONTENT_W - 6.0, 7.6, false, 1);
            draw_text_left(
                &layer,
                &wrapped[0],
                7.6,
                MARGIN_X + 3.0,
                y - 14.8,
                &font_reg,
                0.28,
                0.33,
                0.42,
            );
        }

        cursor_y = y - box_h - 4.5;
    }

    let draw_head = |layer: &PdfLayerReference, y_top: f32| -> f32 {
        let h = 6.2_f32;
        let y_bot = y_top - h;
        fill_rect(layer, MARGIN_X, y_bot, CONTENT_W, h, 0.94, 0.96, 0.98);
        stroke_line(layer, MARGIN_X, y_top, PAGE_W - MARGIN_X, y_top, 0.5, 0.58, 0.64, 0.72);
        stroke_line(layer, MARGIN_X, y_bot, PAGE_W - MARGIN_X, y_bot, 0.6, 0.45, 0.52, 0.62);

        let headers = [
            data.labels.col_num.as_str(),
            data.labels.col_date.as_str(),
            data.labels.col_day.as_str(),
            data.labels.col_time.as_str(),
            data.labels.col_hours.as_str(),
            data.labels.col_course.as_str(),
            data.labels.col_subject.as_str(),
            data.labels.col_classroom.as_str(),
        ];

        let text_y = y_bot + 2.0;
        for (i, label) in headers.iter().enumerate() {
            let x = xs[i];
            let w = widths[i];
            let up = label.to_uppercase();
            if i == 0 || i == 4 {
                draw_text_right(layer, &up, 7.0, x + w - 1.2, text_y, &font_bold, true, 0.12, 0.16, 0.23);
            } else {
                draw_text_left(layer, &up, 7.0, x + 1.2, text_y, &font_bold, 0.12, 0.16, 0.23);
            }
            stroke_line(layer, x, y_top, x, y_bot, 0.3, 0.78, 0.82, 0.87);
        }
        stroke_line(layer, PAGE_W - MARGIN_X, y_top, PAGE_W - MARGIN_X, y_bot, 0.3, 0.78, 0.82, 0.87);
        y_bot
    };

    if data.lessons.is_empty() {
        let layer = get_layer(&doc, &pages, cur_page_idx);
        draw_text_left(
            &layer,
            &data.labels.no_lessons,
            9.0,
            MARGIN_X + 2.0,
            cursor_y - 6.0,
            &font_reg,
            0.35,
            0.40,
            0.48,
        );
    } else {
        {
            let layer = get_layer(&doc, &pages, cur_page_idx);
            cursor_y = draw_head(&layer, cursor_y);
        }

        for (ri, row) in data.lessons.iter().enumerate() {
            let course_lines = wrap_text(&row.course_name, widths[5] - 2.4, 7.5, true, 3);
            let subj_lines = wrap_text(&row.subject_name, widths[6] - 2.4, 7.5, false, 3);
            let room_lines = wrap_text(&row.classroom_name, widths[7] - 2.4, 7.4, false, 2);

            let max_lines = course_lines.len().max(subj_lines.len()).max(room_lines.len()).max(1);
            let line_h = 3.4_f32;
            let row_h = (max_lines as f32 * line_h + 2.2).max(5.8);

            if cursor_y - row_h < MARGIN_BOTTOM {
                let page_num = pages.len() + 1;
                let (p, l) = doc.add_page(Mm(PAGE_W), Mm(PAGE_H), format!("Page {page_num}"));
                pages.push((p, l));
                cur_page_idx = pages.len() - 1;
                let layer = get_layer(&doc, &pages, cur_page_idx);
                let y = PAGE_H - MARGIN_TOP;
                let cont_head = format!("{} - {}", data.school_name, data.teacher_name);
                let wrapped = wrap_text(&cont_head, CONTENT_W - 40.0, 8.5, true, 1);
                draw_text_left(&layer, &wrapped[0], 8.5, MARGIN_X, y - 3.0, &font_bold, 0.15, 0.20, 0.28);
                draw_text_right(&layer, &data.month_label, 7.5, PAGE_W - MARGIN_X, y - 3.0, &font_reg, false, 0.35, 0.40, 0.48);
                stroke_line(&layer, MARGIN_X, y - 5.2, PAGE_W - MARGIN_X, y - 5.2, 0.5, 0.70, 0.75, 0.80);
                cursor_y = draw_head(&layer, y - 8.5);
            }

            let layer = get_layer(&doc, &pages, cur_page_idx);
            let y_top = cursor_y;
            let y_bot = y_top - row_h;

            if ri % 2 == 1 {
                fill_rect(&layer, MARGIN_X, y_bot, CONTENT_W, row_h, 0.98, 0.985, 0.99);
            }

            let first_line_y = y_top - 3.6;

            draw_text_right(&layer, &row.index.to_string(), 7.4, xs[0] + widths[0] - 1.2, first_line_y, &font_reg, false, 0.30, 0.35, 0.42);
            draw_text_left(&layer, &row.date, 7.5, xs[1] + 1.2, first_line_y, &font_reg, 0.06, 0.09, 0.16);
            draw_text_left(&layer, &row.weekday, 7.4, xs[2] + 1.2, first_line_y, &font_reg, 0.25, 0.30, 0.38);
            draw_text_left(&layer, &row.time_window, 7.4, xs[3] + 1.2, first_line_y, &font_reg, 0.06, 0.09, 0.16);
            draw_text_right(&layer, &row.hours, 7.5, xs[4] + widths[4] - 1.2, first_line_y, &font_bold, true, 0.06, 0.09, 0.16);

            for (li, line) in course_lines.iter().enumerate() {
                draw_text_left(&layer, line, 7.5, xs[5] + 1.2, first_line_y - (li as f32) * line_h, &font_bold, 0.06, 0.09, 0.16);
            }
            for (li, line) in subj_lines.iter().enumerate() {
                draw_text_left(&layer, line, 7.5, xs[6] + 1.2, first_line_y - (li as f32) * line_h, &font_reg, 0.06, 0.09, 0.16);
            }
            for (li, line) in room_lines.iter().enumerate() {
                draw_text_left(&layer, line, 7.4, xs[7] + 1.2, first_line_y - (li as f32) * line_h, &font_reg, 0.18, 0.23, 0.31);
            }

            stroke_line(&layer, MARGIN_X, y_bot, PAGE_W - MARGIN_X, y_bot, 0.25, 0.80, 0.84, 0.88);
            for &x in &xs {
                stroke_line(&layer, x, y_top, x, y_bot, 0.25, 0.82, 0.86, 0.90);
            }
            stroke_line(&layer, PAGE_W - MARGIN_X, y_top, PAGE_W - MARGIN_X, y_bot, 0.25, 0.82, 0.86, 0.90);

            cursor_y = y_bot;
        }

        // Grand total row
        let tot_h = 6.2_f32;
        if cursor_y - tot_h < MARGIN_BOTTOM {
            let page_num = pages.len() + 1;
            let (p, l) = doc.add_page(Mm(PAGE_W), Mm(PAGE_H), format!("Page {page_num}"));
            pages.push((p, l));
            cur_page_idx = pages.len() - 1;
            let layer = get_layer(&doc, &pages, cur_page_idx);
            cursor_y = draw_head(&layer, PAGE_H - MARGIN_TOP - 4.0);
        }
        let layer = get_layer(&doc, &pages, cur_page_idx);
        let y_top = cursor_y;
        let y_bot = y_top - tot_h;
        fill_rect(&layer, MARGIN_X, y_bot, CONTENT_W, tot_h, 0.89, 0.93, 0.98);
        stroke_line(&layer, MARGIN_X, y_top, PAGE_W - MARGIN_X, y_top, 0.45, 0.58, 0.64, 0.72);
        stroke_line(&layer, MARGIN_X, y_bot, PAGE_W - MARGIN_X, y_bot, 0.55, 0.45, 0.52, 0.62);
        stroke_line(&layer, MARGIN_X, y_top, MARGIN_X, y_bot, 0.35, 0.72, 0.77, 0.83);
        stroke_line(&layer, PAGE_W - MARGIN_X, y_top, PAGE_W - MARGIN_X, y_bot, 0.35, 0.72, 0.77, 0.83);
        let tot_label = format!("{}: {}", data.labels.total_lessons, data.total_lessons);
        draw_text_left(&layer, &tot_label, 7.8, MARGIN_X + 1.8, y_bot + 2.0, &font_bold, 0.06, 0.09, 0.16);
        draw_text_right(&layer, &data.total_hours, 7.8, xs[4] + widths[4] - 1.2, y_bot + 2.0, &font_bold, true, 0.06, 0.09, 0.16);
    }

    // Stamp page footers across all pages
    let total_pages = pages.len();
    for (idx, &(p, l)) in pages.iter().enumerate() {
        let layer = doc.get_page(p).get_layer(l);
        let y_line = 11.5_f32;
        stroke_line(&layer, MARGIN_X, y_line, PAGE_W - MARGIN_X, y_line, 0.3, 0.80, 0.84, 0.88);
        let left_txt = format!("{}: {}", data.labels.generated, data.generated_at);
        let right_txt = format!("{} {} / {}", data.labels.page_word, idx + 1, total_pages);
        draw_text_left(&layer, &left_txt, 7.2, MARGIN_X, 7.8, &font_reg, 0.40, 0.45, 0.53);
        draw_text_right(&layer, &right_txt, 7.2, PAGE_W - MARGIN_X, 7.8, &font_reg, false, 0.40, 0.45, 0.53);
    }

    let mut out = Vec::new();
    doc.save(&mut BufWriter::new(&mut out))
        .map_err(|err| format!("Failed to serialize teacher PDF document: {err}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_labels() -> PdfLabels {
        PdfLabels {
            doc_title: "Calendario Didattico".to_string(),
            col_num: "#".to_string(),
            col_date: "Data".to_string(),
            col_day: "Giorno".to_string(),
            col_time: "Orario".to_string(),
            col_hours: "Ore".to_string(),
            col_subject: "Materia".to_string(),
            col_category: "Categoria".to_string(),
            col_staff: "Personale".to_string(),
            col_classroom: "Aula".to_string(),
            date_range: "Periodo".to_string(),
            filters: "Filtri".to_string(),
            month_subtotal: "Subtotale mese".to_string(),
            total_lessons: "Totale Lezioni Pianificate".to_string(),
            lessons_word: "lezioni".to_string(),
            generated: "Generato il".to_string(),
            page_word: "Pagina".to_string(),
            no_lessons: "Nessuna lezione".to_string(),
        }
    }

    #[test]
    fn generates_multipage_all_and_month_grouped_pdfs_in_memory() {
        let mut lessons = Vec::new();
        for i in 1..=55usize {
            lessons.push(PdfLessonRow {
                index: i,
                date: format!("{:02}-01-2027", (i % 28) + 1),
                day_num: format!("{:02}", (i % 28) + 1),
                weekday: "Lun".to_string(),
                time_window: "08:30–12:30".to_string(),
                hours: "4".to_string(),
                subject_name: "Contabilità Generale e Bilancio Aziendale Avanzato".to_string(),
                category: "CLASSROOM".to_string(),
                staff_name: "Maria Rossi".to_string(),
                classroom_name: "Aula Magna 1".to_string(),
            });
        }

        let data_all = CourseSchedulePdfData {
            school_name: "DIDATTICAWEB Soc. Coop. Soc.".to_string(),
            school_accreditation: "GYABE45".to_string(),
            school_address: "Via Roma 1, Corato (BA)".to_string(),
            course_name: "ADDETTO AMMINISTRATIVO".to_string(),
            date_range_label: "Tutti -> Ultimo mese del corso".to_string(),
            active_filters_label: "Materia: Contabilità".to_string(),
            filtered_subject_name: "Contabilità Generale e Bilancio Aziendale Avanzato".to_string(),
            filtered_staff_name: String::new(),
            hide_subject_col: true,
            hide_staff_col: false,
            is_single_month: false,
            generated_at: "24-12-2026 14:00".to_string(),
            group_by_month: false,
            lessons,
            month_groups: vec![],
            total_lessons: 55,
            total_hours: "220".to_string(),
            labels: sample_labels(),
        };

        let bytes = generate_course_schedule_pdf(&data_all).expect("PDF generation should succeed");
        assert!(bytes.starts_with(b"%PDF-1."), "Output must start with PDF header");
        assert!(bytes.len() > 2000, "Multi-page PDF should have substantial content");

        let grp_lessons = vec![PdfLessonRow {
            index: 1,
            date: "04-01-2027".to_string(),
            day_num: "04".to_string(),
            weekday: "Lun".to_string(),
            time_window: "08:30–12:30".to_string(),
            hours: "4".to_string(),
            subject_name: "Informatica di base".to_string(),
            category: "CLASSROOM".to_string(),
            staff_name: "Luigi Verdi".to_string(),
            classroom_name: "Lab 1".to_string(),
        }];
        let data_grouped = CourseSchedulePdfData {
            school_name: "DIDATTICAWEB Soc. Coop. Soc.".to_string(),
            school_accreditation: "GYABE45".to_string(),
            school_address: "Corato (BA)".to_string(),
            course_name: "ADDETTO AMMINISTRATIVO".to_string(),
            date_range_label: "Gennaio 2027 -> Gennaio 2027".to_string(),
            active_filters_label: String::new(),
            filtered_subject_name: String::new(),
            filtered_staff_name: "Luigi Verdi".to_string(),
            hide_subject_col: false,
            hide_staff_col: true,
            is_single_month: true,
            generated_at: "24-12-2026 14:00".to_string(),
            group_by_month: true,
            lessons: vec![PdfLessonRow {
                index: 1,
                date: "04-01-2027".to_string(),
                day_num: "04".to_string(),
                weekday: "Lun".to_string(),
                time_window: "08:30–12:30".to_string(),
                hours: "4".to_string(),
                subject_name: "Informatica di base".to_string(),
                category: "CLASSROOM".to_string(),
                staff_name: "Luigi Verdi".to_string(),
                classroom_name: "Lab 1".to_string(),
            }],
            month_groups: vec![PdfMonthGroup {
                month_label: "Gennaio 2027".to_string(),
                lesson_count: 1,
                subtotal_hours: "4".to_string(),
                lessons: grp_lessons,
            }],
            total_lessons: 1,
            total_hours: "4".to_string(),
            labels: sample_labels(),
        };

        let bytes_grouped =
            generate_course_schedule_pdf(&data_grouped).expect("Grouped PDF generation should succeed");
        assert!(bytes_grouped.starts_with(b"%PDF-1."));

        // Verify all 4 column-hiding specs sum exactly to CONTENT_W (190.0 mm)
        for &grp in &[false, true] {
            for &hide_subj in &[false, true] {
                for &hide_staff in &[false, true] {
                    let spec = PdfColumnSpec::for_mode(grp, hide_subj, hide_staff);
                    let total_w: f32 = spec.cols.iter().map(|(_, _, w)| *w).sum();
                    assert!(
                        (total_w - CONTENT_W).abs() < 0.01,
                        "Column sum mismatch for grp={grp}, hide_subj={hide_subj}, hide_staff={hide_staff}: {total_w}"
                    );
                    assert_eq!(spec.width_of(PdfColKind::Subject).is_none(), hide_subj);
                    assert_eq!(spec.width_of(PdfColKind::Staff).is_none(), hide_staff);
                }
            }
        }

        // Verify generating with BOTH Subject and Staff hidden + single-month All mode
        let data_both_hidden = CourseSchedulePdfData {
            date_range_label: "Gennaio 2027".to_string(),
            filtered_subject_name: "Economia verde, sostenibilità e dematerializzazione dell'ufficio".to_string(),
            filtered_staff_name: "Francesco Altamura".to_string(),
            hide_subject_col: true,
            hide_staff_col: true,
            is_single_month: true,
            group_by_month: false,
            ..data_grouped
        };
        let bytes_both = generate_course_schedule_pdf(&data_both_hidden)
            .expect("Both-hidden single-month All PDF generation should succeed");
        assert!(bytes_both.starts_with(b"%PDF-1."));
    }

    #[test]
    fn generates_teacher_monthly_schedule_pdf_in_memory() {
        let mut lessons = Vec::new();
        for i in 1..=40usize {
            lessons.push(TeacherPdfLessonRow {
                index: i,
                date: format!("{:02}-01-2027", (i % 28) + 1),
                weekday: "Mar".to_string(),
                time_window: "08:30–12:30".to_string(),
                hours: "4".to_string(),
                course_name: "ADDETTO AMMINISTRATIVO".to_string(),
                subject_name: "Contabilità Generale e Bilancio".to_string(),
                classroom_name: "Aula Magna".to_string(),
            });
        }

        let data = TeacherSchedulePdfData {
            school_name: "DIDATTICAWEB Soc. Coop. Soc.".to_string(),
            school_accreditation: "GYABE45".to_string(),
            school_address: "Corato (BA)".to_string(),
            teacher_name: "Maria Rossi".to_string(),
            teacher_role: "Docente".to_string(),
            month_label: "Gennaio 2027".to_string(),
            active_filters_label: String::new(),
            generated_at: "24-12-2026 14:15".to_string(),
            lessons,
            total_lessons: 40,
            total_hours: "160".to_string(),
            active_days: 20,
            labels: TeacherPdfLabels {
                doc_title: "Calendario Docente".to_string(),
                col_num: "#".to_string(),
                col_date: "Data".to_string(),
                col_day: "Giorno".to_string(),
                col_time: "Orario".to_string(),
                col_hours: "Ore".to_string(),
                col_course: "Corso".to_string(),
                col_subject: "Materia".to_string(),
                col_classroom: "Aula".to_string(),
                month_label_key: "Mese".to_string(),
                filters: "Filtri".to_string(),
                total_lessons: "Totale Lezioni Pianificate".to_string(),
                active_days_word: "giorni attivi".to_string(),
                generated: "Generato il".to_string(),
                page_word: "Pagina".to_string(),
                no_lessons: "Nessuna lezione".to_string(),
            },
        };

        let bytes = generate_teacher_schedule_pdf(&data).expect("Teacher PDF should generate");
        assert!(bytes.starts_with(b"%PDF-1."));
        assert!(bytes.len() > 2000);
    }
}
