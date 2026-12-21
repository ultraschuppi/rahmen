//! German public holidays, nationwide and per state. Used to put holidays on the weekend plan.

use chrono::{Datelike, Duration, NaiveDate, Weekday};

use crate::i18n::Lang;

fn easter(year: i32) -> NaiveDate {
    // Anonymous Gregorian algorithm (Meeus/Jones/Butcher)
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = (h + l - 7 * m + 114) / 31;
    let day = ((h + l - 7 * m + 114) % 31) + 1;
    NaiveDate::from_ymd_opt(year, month as u32, day as u32).unwrap()
}

/// The holiday's name, if `date` is a public holiday in `state` (two-letter code), in the
/// language of the request (or the household's).
pub fn holiday(date: NaiveDate, state: &str) -> Option<String> {
    holiday_in(date, state, crate::i18n::lang())
}

/// As `holiday`, in the given language.
pub fn holiday_in(date: NaiveDate, state: &str, l: Lang) -> Option<String> {
    let de = holiday_de(date, state)?;
    Some(match l {
        Lang::De => de.to_string(),
        Lang::En => english(de).to_string(),
    })
}

/// The English name of a holiday by its German one.
fn english(de: &str) -> &str {
    match de {
        "Neujahr" => "New Year's Day",
        "Heilige Drei Könige" => "Epiphany",
        "Frauentag" => "Women's Day",
        "Tag der Arbeit" => "Labour Day",
        "Mariä Himmelfahrt" => "Assumption Day",
        "Weltkindertag" => "Children's Day",
        "Tag der Deutschen Einheit" => "German Unity Day",
        "Reformationstag" => "Reformation Day",
        "Allerheiligen" => "All Saints' Day",
        "1. Weihnachtstag" => "Christmas Day",
        "2. Weihnachtstag" => "Boxing Day",
        "Karfreitag" => "Good Friday",
        "Ostersonntag" => "Easter Sunday",
        "Ostermontag" => "Easter Monday",
        "Christi Himmelfahrt" => "Ascension Day",
        "Pfingstsonntag" => "Whit Sunday",
        "Pfingstmontag" => "Whit Monday",
        "Fronleichnam" => "Corpus Christi",
        "Buß- und Bettag" => "Day of Repentance and Prayer",
        other => other,
    }
}

/// The holiday's German name, which also serves as its key.
fn holiday_de(date: NaiveDate, state: &str) -> Option<&'static str> {
    let y = date.year();
    let e = easter(y);
    let is = |s: &[&str]| s.contains(&state);
    let md = (date.month(), date.day());
    let fixed: Option<&'static str> = match md {
        (1, 1) => Some("Neujahr"),
        (1, 6) if is(&["BW", "BY", "ST"]) => Some("Heilige Drei Könige"),
        (3, 8) if is(&["BE", "MV"]) => Some("Frauentag"),
        (5, 1) => Some("Tag der Arbeit"),
        (8, 15) if is(&["SL"]) => Some("Mariä Himmelfahrt"),
        (9, 20) if is(&["TH"]) => Some("Weltkindertag"),
        (10, 3) => Some("Tag der Deutschen Einheit"),
        (10, 31) if is(&["BB", "MV", "SN", "ST", "TH", "HB", "HH", "NI", "SH"]) => Some("Reformationstag"),
        (11, 1) if is(&["BW", "BY", "NW", "RP", "SL"]) => Some("Allerheiligen"),
        (12, 25) => Some("1. Weihnachtstag"),
        (12, 26) => Some("2. Weihnachtstag"),
        _ => None,
    };
    if fixed.is_some() {
        return fixed;
    }
    let off = (date - e).num_days();
    let moving = match off {
        -2 => Some("Karfreitag"),
        0 => Some("Ostersonntag"),
        1 => Some("Ostermontag"),
        39 => Some("Christi Himmelfahrt"),
        49 => Some("Pfingstsonntag"),
        50 => Some("Pfingstmontag"),
        60 if is(&["BW", "BY", "HE", "NW", "RP", "SL"]) => Some("Fronleichnam"),
        _ => None,
    };
    if moving.is_some() {
        return moving;
    }
    // Buß- und Bettag: the Wednesday before 23 November (Saxony)
    if is(&["SN"]) && date.month() == 11 && date.weekday() == Weekday::Wed {
        let nov23 = NaiveDate::from_ymd_opt(y, 11, 23).unwrap();
        if nov23 - date > Duration::zero() && nov23 - date <= Duration::days(7) {
            return Some("Buß- und Bettag");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_dates() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(easter(2027), d(2027, 3, 28));
        assert_eq!(holiday_in(d(2027, 3, 26), "BY", Lang::De).as_deref(), Some("Karfreitag"));
        assert_eq!(holiday_in(d(2027, 3, 26), "BY", Lang::En).as_deref(), Some("Good Friday"));
        assert_eq!(holiday_de(d(2027, 5, 27), "BY"), Some("Fronleichnam"));
        assert_eq!(holiday_de(d(2027, 5, 27), "HH"), None);
        assert_eq!(holiday_de(d(2026, 11, 18), "SN"), Some("Buß- und Bettag"));
        assert_eq!(holiday_de(d(2026, 12, 21), "BY"), None);
    }
}
