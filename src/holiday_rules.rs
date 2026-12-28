use chrono::{Datelike, Duration, NaiveDate, Weekday};

use crate::i18n::{I18n, Lang};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HolidayRule {
    Easter(i32),
    NthWeekday {
        n: u8,
        weekday: Weekday,
        month: u32,
        offset: i32,
    },
    FullweekWeekday {
        n: u8,
        weekday: Weekday,
        month: u32,
        offset: i32,
    },
    LastWeekday {
        weekday: Weekday,
        month: u32,
        offset: i32,
    },
}

/// Anonymous Gregorian Computus algorithm (Meeus/Jones/Butcher) for Easter Sunday.
pub fn easter_sunday(year: i32) -> Option<NaiveDate> {
    let a = year.rem_euclid(19);
    let b = year.div_euclid(100);
    let c = year.rem_euclid(100);
    let d = b.div_euclid(4);
    let e = b.rem_euclid(4);
    let f = (b + 8).div_euclid(25);
    let g = (b - f + 1).div_euclid(3);
    let h = (19 * a + b - d - g + 15).rem_euclid(30);
    let i = c.div_euclid(4);
    let k = c.rem_euclid(4);
    let l = (32 + 2 * e + 2 * i - h - k).rem_euclid(7);
    let m = (a + 11 * h + 22 * l).div_euclid(451);
    let month = (h + l - 7 * m + 114).div_euclid(31) as u32;
    let day = ((h + l - 7 * m + 114).rem_euclid(31) + 1) as u32;
    NaiveDate::from_ymd_opt(year, month, day)
}

fn parse_weekday(s: &str) -> Option<Weekday> {
    match s {
        "mon" => Some(Weekday::Mon),
        "tue" => Some(Weekday::Tue),
        "wed" => Some(Weekday::Wed),
        "thu" => Some(Weekday::Thu),
        "fri" => Some(Weekday::Fri),
        "sat" => Some(Weekday::Sat),
        "sun" => Some(Weekday::Sun),
        _ => None,
    }
}

fn weekday_code(w: Weekday) -> &'static str {
    match w {
        Weekday::Mon => "mon",
        Weekday::Tue => "tue",
        Weekday::Wed => "wed",
        Weekday::Thu => "thu",
        Weekday::Fri => "fri",
        Weekday::Sat => "sat",
        Weekday::Sun => "sun",
    }
}

fn weekday_short_label(w: Weekday, lang: Lang) -> &'static str {
    match (lang, w) {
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

fn month_short_label(month: u32, lang: Lang) -> &'static str {
    match (lang, month) {
        (Lang::It, 1) => "Gen",
        (Lang::It, 2) => "Feb",
        (Lang::It, 3) => "Mar",
        (Lang::It, 4) => "Apr",
        (Lang::It, 5) => "Mag",
        (Lang::It, 6) => "Giu",
        (Lang::It, 7) => "Lug",
        (Lang::It, 8) => "Ago",
        (Lang::It, 9) => "Set",
        (Lang::It, 10) => "Ott",
        (Lang::It, 11) => "Nov",
        (Lang::It, 12) => "Dic",
        (Lang::En, 1) => "Jan",
        (Lang::En, 2) => "Feb",
        (Lang::En, 3) => "Mar",
        (Lang::En, 4) => "Apr",
        (Lang::En, 5) => "May",
        (Lang::En, 6) => "Jun",
        (Lang::En, 7) => "Jul",
        (Lang::En, 8) => "Aug",
        (Lang::En, 9) => "Sep",
        (Lang::En, 10) => "Oct",
        (Lang::En, 11) => "Nov",
        (Lang::En, 12) => "Dec",
        _ => "",
    }
}

fn en_ordinal(n: u8) -> &'static str {
    match n {
        1 => "1st",
        2 => "2nd",
        3 => "3rd",
        4 => "4th",
        _ => "5th",
    }
}

fn parse_offset(off_str: &str) -> Result<i32, String> {
    let offset = off_str
        .parse::<i32>()
        .map_err(|_| format!("Invalid day offset '{off_str}'."))?;
    if !(-180..=180).contains(&offset) {
        return Err("Day offset must be between -180 and +180 days.".to_string());
    }
    Ok(offset)
}

fn format_canonical_offset(offset: i32) -> String {
    if offset == 0 {
        String::new()
    } else if offset > 0 {
        format!(":+{offset}")
    } else {
        format!(":{offset}")
    }
}

fn format_offset_label_suffix(offset: i32, lang: Lang) -> String {
    match (lang, offset) {
        (_, 0) => String::new(),
        (Lang::It, 1) => " (+1 giorno)".to_string(),
        (Lang::It, -1) => " (-1 giorno)".to_string(),
        (Lang::It, n) if n > 1 => format!(" (+{n} giorni)"),
        (Lang::It, n) => format!(" ({n} giorni)"),
        (Lang::En, 1) => " (+1 day)".to_string(),
        (Lang::En, -1) => " (-1 day)".to_string(),
        (Lang::En, n) if n > 1 => format!(" (+{n} days)"),
        (Lang::En, n) => format!(" ({n} days)"),
    }
}

impl HolidayRule {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let s = raw.trim().to_ascii_lowercase();
        let parts: Vec<&str> = s.split(':').collect();
        match parts.as_slice() {
            ["easter", off_str] => {
                let offset = parse_offset(off_str)?;
                Ok(Self::Easter(offset))
            }
            ["nth_weekday", n_str, day_str, month_str]
            | ["nth_weekday", n_str, day_str, month_str, _] => {
                let n = n_str
                    .parse::<u8>()
                    .map_err(|_| format!("Invalid ordinal '{n_str}'."))?;
                if !(1..=5).contains(&n) {
                    return Err("Ordinal must be between 1 and 5.".to_string());
                }
                let weekday = parse_weekday(day_str)
                    .ok_or_else(|| format!("Invalid weekday '{day_str}'."))?;
                let month = month_str
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid month '{month_str}'."))?;
                if !(1..=12).contains(&month) {
                    return Err("Month must be between 1 and 12.".to_string());
                }
                let offset = if parts.len() == 5 {
                    parse_offset(parts[4])?
                } else {
                    0
                };
                Ok(Self::NthWeekday {
                    n,
                    weekday,
                    month,
                    offset,
                })
            }
            ["fullweek_weekday", n_str, day_str, month_str]
            | ["fullweek_weekday", n_str, day_str, month_str, _] => {
                let n = n_str
                    .parse::<u8>()
                    .map_err(|_| format!("Invalid ordinal '{n_str}'."))?;
                if !(1..=4).contains(&n) {
                    return Err("Full-week ordinal must be between 1 and 4.".to_string());
                }
                let weekday = parse_weekday(day_str)
                    .ok_or_else(|| format!("Invalid weekday '{day_str}'."))?;
                let month = month_str
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid month '{month_str}'."))?;
                if !(1..=12).contains(&month) {
                    return Err("Month must be between 1 and 12.".to_string());
                }
                let offset = if parts.len() == 5 {
                    parse_offset(parts[4])?
                } else {
                    0
                };
                Ok(Self::FullweekWeekday {
                    n,
                    weekday,
                    month,
                    offset,
                })
            }
            ["last_weekday", day_str, month_str] | ["last_weekday", day_str, month_str, _] => {
                let weekday = parse_weekday(day_str)
                    .ok_or_else(|| format!("Invalid weekday '{day_str}'."))?;
                let month = month_str
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid month '{month_str}'."))?;
                if !(1..=12).contains(&month) {
                    return Err("Month must be between 1 and 12.".to_string());
                }
                let offset = if parts.len() == 4 {
                    parse_offset(parts[3])?
                } else {
                    0
                };
                Ok(Self::LastWeekday {
                    weekday,
                    month,
                    offset,
                })
            }
            _ => Err(format!(
                "Invalid holiday rule '{raw}'. Expected 'easter:<offset>', 'nth_weekday:<1-5>:<day>:<month>[:<offset>]', 'fullweek_weekday:<1-4>:<day>:<month>[:<offset>]', or 'last_weekday:<day>:<month>[:<offset>]'."
            )),
        }
    }

    pub fn canonical(&self) -> String {
        match *self {
            Self::Easter(0) => "easter:0".to_string(),
            Self::Easter(n) if n > 0 => format!("easter:+{n}"),
            Self::Easter(n) => format!("easter:{n}"),
            Self::NthWeekday {
                n,
                weekday,
                month,
                offset,
            } => {
                format!(
                    "nth_weekday:{n}:{}:{month}{}",
                    weekday_code(weekday),
                    format_canonical_offset(offset)
                )
            }
            Self::FullweekWeekday {
                n,
                weekday,
                month,
                offset,
            } => {
                format!(
                    "fullweek_weekday:{n}:{}:{month}{}",
                    weekday_code(weekday),
                    format_canonical_offset(offset)
                )
            }
            Self::LastWeekday {
                weekday,
                month,
                offset,
            } => {
                format!(
                    "last_weekday:{}:{month}{}",
                    weekday_code(weekday),
                    format_canonical_offset(offset)
                )
            }
        }
    }

    pub fn resolve(&self, year: i32) -> Option<NaiveDate> {
        match *self {
            Self::Easter(offset) => {
                easter_sunday(year)?.checked_add_signed(Duration::days(offset as i64))
            }
            Self::NthWeekday {
                n,
                weekday,
                month,
                offset,
            } => {
                let first = NaiveDate::from_ymd_opt(year, month, 1)?;
                let diff = (weekday.num_days_from_monday() as i32
                    - first.weekday().num_days_from_monday() as i32)
                    .rem_euclid(7);
                let day = 1 + diff + (n as i32 - 1) * 7;
                NaiveDate::from_ymd_opt(year, month, day as u32)?
                    .checked_add_signed(Duration::days(offset as i64))
            }
            Self::FullweekWeekday {
                n,
                weekday,
                month,
                offset,
            } => {
                let first = NaiveDate::from_ymd_opt(year, month, 1)?;
                let first_weekday = first.weekday().number_from_monday(); // Mon=1..Sun=7
                let days_in_first_week = 8 - first_weekday;
                let eff_n = if days_in_first_week > 3 { n } else { n + 1 };
                let diff = (weekday.num_days_from_monday() as i32
                    - first.weekday().num_days_from_monday() as i32)
                    .rem_euclid(7);
                let day = 1 + diff + (eff_n as i32 - 1) * 7;
                NaiveDate::from_ymd_opt(year, month, day as u32)?
                    .checked_add_signed(Duration::days(offset as i64))
            }
            Self::LastWeekday {
                weekday,
                month,
                offset,
            } => {
                let next_first = if month == 12 {
                    NaiveDate::from_ymd_opt(year + 1, 1, 1)?
                } else {
                    NaiveDate::from_ymd_opt(year, month + 1, 1)?
                };
                let last = next_first.pred_opt()?;
                let diff = (last.weekday().num_days_from_monday() as i32
                    - weekday.num_days_from_monday() as i32)
                    .rem_euclid(7);
                last.checked_sub_signed(Duration::days(diff as i64))?
                    .checked_add_signed(Duration::days(offset as i64))
            }
        }
    }

    pub fn format_label(&self, tr: &I18n) -> String {
        let lang = tr.lang;
        match *self {
            Self::Easter(0) => match lang {
                Lang::It => "Domenica di Pasqua".to_string(),
                Lang::En => "Easter Sunday".to_string(),
            },
            Self::Easter(1) => match lang {
                Lang::It => "Pasqua +1 giorno".to_string(),
                Lang::En => "Easter +1 day".to_string(),
            },
            Self::Easter(-1) => match lang {
                Lang::It => "Pasqua -1 giorno".to_string(),
                Lang::En => "Easter -1 day".to_string(),
            },
            Self::Easter(n) if n > 1 => match lang {
                Lang::It => format!("Pasqua +{n} giorni"),
                Lang::En => format!("Easter +{n} days"),
            },
            Self::Easter(n) => match lang {
                Lang::It => format!("Pasqua {n} giorni"),
                Lang::En => format!("Easter {n} days"),
            },
            Self::NthWeekday {
                n,
                weekday,
                month,
                offset,
            } => {
                let wd = weekday_short_label(weekday, lang);
                let mo = tr.month_name(month);
                let off_suffix = format_offset_label_suffix(offset, lang);
                match lang {
                    Lang::It => {
                        let suffix = if weekday == Weekday::Sun { "ª" } else { "°" };
                        format!("{n}{suffix} {wd} di {mo}{off_suffix}")
                    }
                    Lang::En => {
                        format!("{} {wd} of {mo}{off_suffix}", en_ordinal(n))
                    }
                }
            }
            Self::FullweekWeekday {
                n,
                weekday,
                month,
                offset,
            } => {
                let wd = weekday_short_label(weekday, lang);
                let mo_short = month_short_label(month, lang);
                let next_n = n + 1;
                let off_suffix = format_offset_label_suffix(offset, lang);
                match lang {
                    Lang::It => {
                        let suffix = if weekday == Weekday::Sun { "ª" } else { "°" };
                        format!(
                            "{n}{suffix}/{next_n}{suffix} {wd} di {mo_short} (1ª sett. >3g){off_suffix}"
                        )
                    }
                    Lang::En => {
                        format!(
                            "{}/{} {wd} of {mo_short} (1st wk >3d){off_suffix}",
                            en_ordinal(n),
                            en_ordinal(next_n)
                        )
                    }
                }
            }
            Self::LastWeekday {
                weekday,
                month,
                offset,
            } => {
                let wd = weekday_short_label(weekday, lang);
                let mo = tr.month_name(month);
                let off_suffix = format_offset_label_suffix(offset, lang);
                match lang {
                    Lang::It => {
                        let word = if weekday == Weekday::Sun {
                            "Ultima"
                        } else {
                            "Ultimo"
                        };
                        format!("{word} {wd} di {mo}{off_suffix}")
                    }
                    Lang::En => format!("Last {wd} of {mo}{off_suffix}"),
                }
            }
        }
    }
}

#[allow(dead_code)]
pub fn resolve_rule(rule: &str, year: i32) -> Option<NaiveDate> {
    HolidayRule::parse(rule).ok()?.resolve(year)
}

pub fn matches_rule(rule: &str, date: NaiveDate) -> bool {
    let Ok(parsed) = HolidayRule::parse(rule) else {
        return false;
    };
    let y = date.year();
    if parsed.resolve(y) == Some(date) {
        return true;
    }
    let has_offset = match parsed {
        HolidayRule::Easter(_) => true,
        HolidayRule::NthWeekday { offset, .. }
        | HolidayRule::FullweekWeekday { offset, .. }
        | HolidayRule::LastWeekday { offset, .. } => offset != 0,
    };
    has_offset && (parsed.resolve(y - 1) == Some(date) || parsed.resolve(y + 1) == Some(date))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_easter_and_pasquetta_correctly() {
        assert_eq!(
            resolve_rule("easter:0", 2026),
            NaiveDate::from_ymd_opt(2026, 4, 5)
        );
        assert_eq!(
            resolve_rule("easter:+1", 2026),
            NaiveDate::from_ymd_opt(2026, 4, 6)
        );
        assert_eq!(
            resolve_rule("easter:+1", 2027),
            NaiveDate::from_ymd_opt(2027, 3, 29)
        );
        assert_eq!(
            resolve_rule("easter:+1", 2028),
            NaiveDate::from_ymd_opt(2028, 4, 17)
        );
        assert_eq!(
            resolve_rule("easter:-46", 2026),
            NaiveDate::from_ymd_opt(2026, 2, 18)
        );
        assert_eq!(
            resolve_rule("easter:+60", 2026),
            NaiveDate::from_ymd_opt(2026, 6, 4)
        );
    }

    #[test]
    fn computes_festa_patronale_and_last_weekday() {
        assert_eq!(
            resolve_rule("nth_weekday:3:sun:8", 2026),
            NaiveDate::from_ymd_opt(2026, 8, 16)
        );
        assert_eq!(
            resolve_rule("nth_weekday:3:sun:8", 2027),
            NaiveDate::from_ymd_opt(2027, 8, 15)
        );
        assert_eq!(
            resolve_rule("nth_weekday:3:sun:8", 2028),
            NaiveDate::from_ymd_opt(2028, 8, 20)
        );
        assert_eq!(
            resolve_rule("last_weekday:sun:8", 2026),
            NaiveDate::from_ymd_opt(2026, 8, 30)
        );
        assert_eq!(
            resolve_rule("last_weekday:sun:8", 2027),
            NaiveDate::from_ymd_opt(2027, 8, 29)
        );
    }

    #[test]
    fn formats_bilingual_labels() {
        let en = I18n::new(Lang::En);
        let it = I18n::new(Lang::It);
        let pasquetta = HolidayRule::parse("easter:+1").unwrap();
        assert_eq!(pasquetta.format_label(&en), "Easter +1 day");
        assert_eq!(pasquetta.format_label(&it), "Pasqua +1 giorno");

        let patronale = HolidayRule::parse("nth_weekday:3:sun:8").unwrap();
        assert_eq!(patronale.format_label(&en), "3rd Sun of August");
        assert_eq!(patronale.format_label(&it), "3ª Dom di Agosto");
    }

    #[test]
    fn computes_corato_fullweek_weekday_rule() {
        // 2026: Aug 1 is Sat (6) -> 2 days in week 1 (<=3) -> 4th Sunday = 2026-08-23
        assert_eq!(
            resolve_rule("fullweek_weekday:3:sun:8", 2026),
            NaiveDate::from_ymd_opt(2026, 8, 23)
        );
        // 2027: Aug 1 is Sun (7) -> 1 day in week 1 (<=3) -> 4th Sunday = 2027-08-22
        assert_eq!(
            resolve_rule("fullweek_weekday:3:sun:8", 2027),
            NaiveDate::from_ymd_opt(2027, 8, 22)
        );
        // 2028: Aug 1 is Tue (2) -> 6 days in week 1 (>3) -> 3rd Sunday = 2028-08-20
        assert_eq!(
            resolve_rule("fullweek_weekday:3:sun:8", 2028),
            NaiveDate::from_ymd_opt(2028, 8, 20)
        );
        // Canonical & bilingual labels
        let parsed = HolidayRule::parse("fullweek_weekday:3:sun:8").unwrap();
        assert_eq!(parsed.canonical(), "fullweek_weekday:3:sun:8");
        assert_eq!(
            parsed.format_label(&I18n::new(Lang::En)),
            "3rd/4th Sun of Aug (1st wk >3d)"
        );
        assert_eq!(
            parsed.format_label(&I18n::new(Lang::It)),
            "3ª/4ª Dom di Ago (1ª sett. >3g)"
        );
        assert!(HolidayRule::parse("fullweek_weekday:0:sun:8").is_err());
        assert!(HolidayRule::parse("fullweek_weekday:5:sun:8").is_err());

        // Optional +1 day offset (Monday after San Cataldo)
        assert_eq!(
            resolve_rule("fullweek_weekday:3:sun:8:+1", 2026),
            NaiveDate::from_ymd_opt(2026, 8, 24)
        );
        assert_eq!(
            resolve_rule("fullweek_weekday:3:sun:8:+1", 2027),
            NaiveDate::from_ymd_opt(2027, 8, 23)
        );
        assert_eq!(
            resolve_rule("fullweek_weekday:3:sun:8:+1", 2028),
            NaiveDate::from_ymd_opt(2028, 8, 21)
        );
        let mon_after = HolidayRule::parse("fullweek_weekday:3:sun:8:+1").unwrap();
        assert_eq!(mon_after.canonical(), "fullweek_weekday:3:sun:8:+1");
        assert_eq!(
            mon_after.format_label(&I18n::new(Lang::En)),
            "3rd/4th Sun of Aug (1st wk >3d) (+1 day)"
        );
        assert_eq!(
            mon_after.format_label(&I18n::new(Lang::It)),
            "3ª/4ª Dom di Ago (1ª sett. >3g) (+1 giorno)"
        );

        // Optional +1 day offset on nth_weekday & last_weekday
        assert_eq!(
            resolve_rule("nth_weekday:3:sun:8:+1", 2026),
            NaiveDate::from_ymd_opt(2026, 8, 17)
        );
        assert_eq!(
            resolve_rule("nth_weekday:3:sun:8:+1", 2027),
            NaiveDate::from_ymd_opt(2027, 8, 16)
        );
        assert_eq!(
            resolve_rule("nth_weekday:3:sun:8:+1", 2028),
            NaiveDate::from_ymd_opt(2028, 8, 21)
        );
        assert_eq!(
            resolve_rule("last_weekday:sun:8:+1", 2026),
            NaiveDate::from_ymd_opt(2026, 8, 31)
        );
        // Zero offset canonicalizes cleanly without suffix
        assert_eq!(
            HolidayRule::parse("fullweek_weekday:3:sun:8:0").unwrap().canonical(),
            "fullweek_weekday:3:sun:8"
        );
    }

    #[test]
    fn rejects_invalid_rules() {
        assert!(HolidayRule::parse("easter:abc").is_err());
        assert!(HolidayRule::parse("nth_weekday:6:sun:8").is_err());
        assert!(HolidayRule::parse("nth_weekday:3:funday:8").is_err());
        assert!(HolidayRule::parse("last_weekday:sun:13").is_err());
        assert!(HolidayRule::parse("bogus").is_err());
    }
}
