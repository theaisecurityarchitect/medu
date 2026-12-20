//! Numbers, money and dates as people write them in their language.
//!
//! Numbers are kept as decimals, not as binary fractions: `1.005` is exactly
//! that, sums of money do not drift, and rounding is the commercial kind
//! (half away from zero).

use std::cmp::Ordering;
use std::fmt;

use serde_json::Value;

/// The most decimal places a number keeps.
const MAX_SCALE: u32 = 12;

/// A decimal number: `mantissa / 10^scale`.
#[derive(Debug, Clone, Copy)]
pub struct Decimal {
    mantissa: i128,
    scale: u32,
}

/// Why a calculation has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathError {
    /// The number is too large to work with.
    Overflow,
    /// A division by zero.
    DivisionByZero,
    /// Not a finite number.
    NotFinite,
}

impl fmt::Display for MathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Overflow => "the number is too large",
            Self::DivisionByZero => "division by zero",
            Self::NotFinite => "not a finite number",
        })
    }
}

fn pow10(n: u32) -> Option<i128> {
    10i128.checked_pow(n)
}

/// Divides and rounds half away from zero.
fn div_round(a: i128, b: i128) -> Option<i128> {
    if b == 0 {
        return None;
    }
    let q = a.checked_div(b)?;
    let r = a.checked_rem(b)?;
    if r.unsigned_abs().checked_mul(2)? >= b.unsigned_abs() {
        let up = (a < 0) == (b < 0);
        if up {
            q.checked_add(1)
        } else {
            q.checked_sub(1)
        }
    } else {
        Some(q)
    }
}

impl Decimal {
    /// Zero.
    pub const ZERO: Self = Self {
        mantissa: 0,
        scale: 0,
    };

    /// A whole number.
    pub fn from_int(n: i64) -> Self {
        Self {
            mantissa: i128::from(n),
            scale: 0,
        }
    }

    /// The decimal a floating point number stands for: the shortest one
    /// that reads back as the same number, which is what was written in the
    /// JSON.
    pub fn from_f64(v: f64) -> Result<Self, MathError> {
        if !v.is_finite() {
            return Err(MathError::NotFinite);
        }
        if v.abs() >= 1e24 {
            return Err(MathError::Overflow);
        }
        // `{}` prints the shortest digits that round-trip, never with an
        // exponent.
        let text = format!("{v}");
        // Very small numbers have more digits than are kept anyway.
        let text = match text.find('.') {
            Some(dot) => text.get(..dot + 2 + MAX_SCALE as usize).unwrap_or(&text),
            None => &text,
        };
        Self::parse(text).ok_or(MathError::Overflow)
    }

    /// Reads `-12.50`, `12`, `.5`; no exponent, no separators.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        if digits.is_empty() || digits.len() > 40 {
            return None;
        }
        let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
        if whole.is_empty() && frac.is_empty() {
            return None;
        }
        if !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut mantissa: i128 = 0;
        for b in whole.bytes().chain(frac.bytes()) {
            mantissa = mantissa
                .checked_mul(10)?
                .checked_add(i128::from(b - b'0'))?;
        }
        if negative {
            mantissa = -mantissa;
        }
        let value = Self {
            mantissa,
            scale: u32::try_from(frac.len()).ok()?,
        };
        value.limited()
    }

    /// Keeps at most [`MAX_SCALE`] decimal places and refuses numbers that
    /// leave no room to calculate.
    fn limited(mut self) -> Option<Self> {
        if self.scale > MAX_SCALE {
            self.mantissa = div_round(self.mantissa, pow10(self.scale - MAX_SCALE)?)?;
            self.scale = MAX_SCALE;
        }
        // Trailing zeros carry no information.
        while self.scale > 0 && self.mantissa % 10 == 0 {
            self.mantissa /= 10;
            self.scale -= 1;
        }
        if self.mantissa.unsigned_abs() >= 10u128.pow(36) {
            return None;
        }
        Some(self)
    }

    fn aligned(self, other: Self) -> Option<(i128, i128, u32)> {
        let scale = self.scale.max(other.scale);
        let a = self.mantissa.checked_mul(pow10(scale - self.scale)?)?;
        let b = other.mantissa.checked_mul(pow10(scale - other.scale)?)?;
        Some((a, b, scale))
    }

    /// The sum.
    pub fn plus(self, other: Self) -> Result<Self, MathError> {
        let (a, b, scale) = self.aligned(other).ok_or(MathError::Overflow)?;
        Self {
            mantissa: a.checked_add(b).ok_or(MathError::Overflow)?,
            scale,
        }
        .limited()
        .ok_or(MathError::Overflow)
    }

    /// The difference.
    pub fn minus(self, other: Self) -> Result<Self, MathError> {
        self.plus(other.negated())
    }

    /// The negated number.
    pub fn negated(self) -> Self {
        Self {
            mantissa: -self.mantissa,
            scale: self.scale,
        }
    }

    /// The product.
    pub fn times(self, other: Self) -> Result<Self, MathError> {
        Self {
            mantissa: self
                .mantissa
                .checked_mul(other.mantissa)
                .ok_or(MathError::Overflow)?,
            scale: self.scale + other.scale,
        }
        .limited()
        .ok_or(MathError::Overflow)
    }

    /// The product rounded once, from all its digits.
    pub fn times_rounded(self, other: Self, places: u32) -> Result<Self, MathError> {
        let exact = Self {
            mantissa: self
                .mantissa
                .checked_mul(other.mantissa)
                .ok_or(MathError::Overflow)?,
            scale: self.scale + other.scale,
        };
        exact.round(places).limited().ok_or(MathError::Overflow)
    }

    /// The quotient, to twelve decimal places.
    pub fn over(self, other: Self) -> Result<Self, MathError> {
        if other.mantissa == 0 {
            return Err(MathError::DivisionByZero);
        }
        self.long_division(other).ok_or(MathError::Overflow)
    }

    /// Divides digit by digit, as by hand, so that only a result that is
    /// too large is too large, not a step on the way to it.
    fn long_division(self, other: Self) -> Option<Self> {
        let power = |n: u32| 10u128.checked_pow(n);
        let common = self.scale.min(other.scale);
        let above = self
            .mantissa
            .unsigned_abs()
            .checked_mul(power(other.scale - common)?)?;
        let below = other
            .mantissa
            .unsigned_abs()
            .checked_mul(power(self.scale - common)?)?;
        let mut digits = above.checked_div(below)?;
        let mut rest = above.checked_rem(below)?;
        for _ in 0..MAX_SCALE {
            rest = rest.checked_mul(10)?;
            digits = digits.checked_mul(10)?.checked_add(rest / below)?;
            rest %= below;
        }
        if rest >= below - rest {
            digits = digits.checked_add(1)?;
        }
        let size = i128::try_from(digits).ok()?;
        let negative = self.is_negative() != other.is_negative();
        Self {
            mantissa: if negative { -size } else { size },
            scale: MAX_SCALE,
        }
        .limited()
    }

    /// How many decimal places it has, without zeros at the end.
    pub fn places(self) -> u32 {
        self.limited().map_or(0, |d| d.scale)
    }

    /// Rounded to a number of decimal places, half away from zero.
    pub fn round(self, places: u32) -> Self {
        if places >= self.scale {
            return self;
        }
        let divisor = pow10(self.scale - places).unwrap_or(i128::MAX);
        Self {
            mantissa: div_round(self.mantissa, divisor).unwrap_or(0),
            scale: places,
        }
    }

    /// Whether the number is zero.
    pub fn is_zero(self) -> bool {
        self.mantissa == 0
    }

    /// Whether the number is below zero.
    pub fn is_negative(self) -> bool {
        self.mantissa < 0
    }

    /// The number as JSON writes it: whole numbers as such, others as the
    /// nearest binary fraction.
    pub fn to_json(self) -> Value {
        if let Ok(i) = self.to_string().parse::<i64>() {
            return Value::from(i);
        }
        serde_json::Number::from_f64(self.to_f64()).map_or(Value::Null, Value::Number)
    }

    /// The nearest floating point number.
    pub fn to_f64(self) -> f64 {
        self.mantissa as f64 / 10f64.powi(self.scale as i32)
    }

    /// Plain digits with a point and exactly `places` decimal places.
    pub fn fixed(self, places: u32) -> String {
        let (whole, frac) = self.digits(places);
        let sign = if self.round(places).mantissa < 0 {
            "-"
        } else {
            ""
        };
        let point = if places > 0 { "." } else { "" };
        format!("{sign}{whole}{point}{frac}")
    }

    /// The digits before and after the decimal point, without a sign, with
    /// exactly `places` decimal places.
    fn digits(self, places: u32) -> (String, String) {
        let rounded = self.round(places);
        let text = rounded.mantissa.unsigned_abs().to_string();
        let scale = rounded.scale as usize;
        let (whole, mut frac) = if text.len() > scale {
            let (w, f) = text.split_at(text.len() - scale);
            (w.to_owned(), f.to_owned())
        } else {
            ("0".to_owned(), format!("{text:0>scale$}"))
        };
        while frac.len() < places as usize {
            frac.push('0');
        }
        (whole, frac)
    }
}

impl PartialEq for Decimal {
    fn eq(&self, other: &Self) -> bool {
        self.cmp_value(other) == Some(Ordering::Equal)
    }
}

impl Decimal {
    /// Compares two numbers.
    pub fn cmp_value(&self, other: &Self) -> Option<Ordering> {
        let (a, b, _) = self.aligned(*other)?;
        Some(a.cmp(&b))
    }
}

impl fmt::Display for Decimal {
    /// Plain digits with a point, as many places as the number has.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (whole, frac) = self.digits(self.scale);
        if self.mantissa < 0 {
            f.write_str("-")?;
        }
        f.write_str(&whole)?;
        if !frac.is_empty() {
            write!(f, ".{frac}")?;
        }
        Ok(())
    }
}

/// How a language writes numbers and dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Locale {
    decimal: &'static str,
    group: &'static str,
    /// Four-digit numbers are not grouped (Spanish, Polish, ...).
    group_from_five: bool,
    /// The currency sign stands in front of the number.
    currency_first: bool,
    /// Signs in front stand apart from the number, also those that are no
    /// letters.
    currency_gap: bool,
    /// The currency of the region and the sign it has there.
    own_currency: Option<(&'static str, &'static str)>,
    /// What separates the percent sign from the number.
    percent_gap: &'static str,
    /// The order of a short date: `b'd'`, `b'm'`, `b'y'`.
    short_date: (&'static str, [u8; 3]),
    /// The pattern of a long date.
    long_date: &'static str,
    /// What stands between the day of the week and the date.
    after_weekday: &'static str,
    months: &'static [&'static str; 12],
    months_short: &'static [&'static str; 12],
    weekdays: &'static [&'static str; 7],
    weekdays_short: &'static [&'static str; 7],
}

const NBSP: &str = "\u{a0}";
const NNBSP: &str = "\u{202f}";

const EN_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const EN_DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const DE_MONTHS: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];
const DE_DAYS: [&str; 7] = [
    "Montag",
    "Dienstag",
    "Mittwoch",
    "Donnerstag",
    "Freitag",
    "Samstag",
    "Sonntag",
];
const FR_MONTHS: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];
const FR_DAYS: [&str; 7] = [
    "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche",
];
const ES_MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];
const ES_DAYS: [&str; 7] = [
    "lunes",
    "martes",
    "miércoles",
    "jueves",
    "viernes",
    "sábado",
    "domingo",
];
const IT_MONTHS: [&str; 12] = [
    "gennaio",
    "febbraio",
    "marzo",
    "aprile",
    "maggio",
    "giugno",
    "luglio",
    "agosto",
    "settembre",
    "ottobre",
    "novembre",
    "dicembre",
];
const IT_DAYS: [&str; 7] = [
    "lunedì",
    "martedì",
    "mercoledì",
    "giovedì",
    "venerdì",
    "sabato",
    "domenica",
];
const NL_MONTHS: [&str; 12] = [
    "januari",
    "februari",
    "maart",
    "april",
    "mei",
    "juni",
    "juli",
    "augustus",
    "september",
    "oktober",
    "november",
    "december",
];
const NL_DAYS: [&str; 7] = [
    "maandag",
    "dinsdag",
    "woensdag",
    "donderdag",
    "vrijdag",
    "zaterdag",
    "zondag",
];
const PT_MONTHS: [&str; 12] = [
    "janeiro",
    "fevereiro",
    "março",
    "abril",
    "maio",
    "junho",
    "julho",
    "agosto",
    "setembro",
    "outubro",
    "novembro",
    "dezembro",
];
const PT_DAYS: [&str; 7] = [
    "segunda-feira",
    "terça-feira",
    "quarta-feira",
    "quinta-feira",
    "sexta-feira",
    "sábado",
    "domingo",
];
const PL_MONTHS: [&str; 12] = [
    "stycznia",
    "lutego",
    "marca",
    "kwietnia",
    "maja",
    "czerwca",
    "lipca",
    "sierpnia",
    "września",
    "października",
    "listopada",
    "grudnia",
];
const PL_DAYS: [&str; 7] = [
    "poniedziałek",
    "wtorek",
    "środa",
    "czwartek",
    "piątek",
    "sobota",
    "niedziela",
];
const SV_MONTHS: [&str; 12] = [
    "januari",
    "februari",
    "mars",
    "april",
    "maj",
    "juni",
    "juli",
    "augusti",
    "september",
    "oktober",
    "november",
    "december",
];
const SV_DAYS: [&str; 7] = [
    "måndag", "tisdag", "onsdag", "torsdag", "fredag", "lördag", "söndag",
];
const DA_MONTHS: [&str; 12] = [
    "januar",
    "februar",
    "marts",
    "april",
    "maj",
    "juni",
    "juli",
    "august",
    "september",
    "oktober",
    "november",
    "december",
];
const NB_MONTHS: [&str; 12] = [
    "januar",
    "februar",
    "mars",
    "april",
    "mai",
    "juni",
    "juli",
    "august",
    "september",
    "oktober",
    "november",
    "desember",
];
const DA_DAYS: [&str; 7] = [
    "mandag", "tirsdag", "onsdag", "torsdag", "fredag", "lørdag", "søndag",
];

const EN_MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const EN_DAYS_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DE_MONTHS_SHORT: [&str; 12] = [
    "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez.",
];
const DE_DAYS_SHORT: [&str; 7] = ["Mo.", "Di.", "Mi.", "Do.", "Fr.", "Sa.", "So."];
const FR_MONTHS_SHORT: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
    "déc.",
];
const FR_DAYS_SHORT: [&str; 7] = ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."];
const ES_MONTHS_SHORT: [&str; 12] = [
    "ene.", "feb.", "mar.", "abr.", "may.", "jun.", "jul.", "ago.", "sept.", "oct.", "nov.", "dic.",
];
const ES_DAYS_SHORT: [&str; 7] = ["lun.", "mar.", "mié.", "jue.", "vie.", "sáb.", "dom."];
const IT_MONTHS_SHORT: [&str; 12] = [
    "gen.", "feb.", "mar.", "apr.", "mag.", "giu.", "lug.", "ago.", "set.", "ott.", "nov.", "dic.",
];
const IT_DAYS_SHORT: [&str; 7] = ["lun.", "mar.", "mer.", "gio.", "ven.", "sab.", "dom."];
const NL_MONTHS_SHORT: [&str; 12] = [
    "jan.", "feb.", "mrt.", "apr.", "mei", "jun.", "jul.", "aug.", "sep.", "okt.", "nov.", "dec.",
];
const NL_DAYS_SHORT: [&str; 7] = ["ma", "di", "wo", "do", "vr", "za", "zo"];
const PT_MONTHS_SHORT: [&str; 12] = [
    "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.", "dez.",
];
const PT_DAYS_SHORT: [&str; 7] = ["seg.", "ter.", "qua.", "qui.", "sex.", "sáb.", "dom."];
const PL_MONTHS_SHORT: [&str; 12] = [
    "sty.", "lut.", "mar.", "kwi.", "maj", "cze.", "lip.", "sie.", "wrz.", "paź.", "lis.", "gru.",
];
const PL_DAYS_SHORT: [&str; 7] = ["pon.", "wt.", "śr.", "czw.", "pt.", "sob.", "niedz."];
const SV_MONTHS_SHORT: [&str; 12] = [
    "jan.", "feb.", "mars", "apr.", "maj", "juni", "juli", "aug.", "sep.", "okt.", "nov.", "dec.",
];
const SV_DAYS_SHORT: [&str; 7] = ["mån", "tis", "ons", "tors", "fre", "lör", "sön"];
const DA_MONTHS_SHORT: [&str; 12] = [
    "jan.", "feb.", "mar.", "apr.", "maj", "jun.", "jul.", "aug.", "sep.", "okt.", "nov.", "dec.",
];
const DA_DAYS_SHORT: [&str; 7] = ["man.", "tirs.", "ons.", "tors.", "fre.", "lør.", "søn."];
const NB_MONTHS_SHORT: [&str; 12] = [
    "jan.", "feb.", "mars", "apr.", "mai", "juni", "juli", "aug.", "sep.", "okt.", "nov.", "des.",
];
const NB_DAYS_SHORT: [&str; 7] = ["man.", "tir.", "ons.", "tor.", "fre.", "lør.", "søn."];

/// The months in Austria, where January has a name of its own.
const AT_MONTHS: [&str; 12] = {
    let mut months = DE_MONTHS;
    months[0] = "Jänner";
    months
};
const AT_MONTHS_SHORT: [&str; 12] = {
    let mut months = DE_MONTHS_SHORT;
    months[0] = "Jän.";
    months
};

impl Locale {
    /// The conventions of a language and region; English for languages
    /// is not known here.
    pub fn of(lang: &str, region: Option<&str>) -> Self {
        let lang = lang.to_ascii_lowercase();
        let region = region.map(str::to_ascii_uppercase);
        let region = region.as_deref();
        let en = Self {
            decimal: ".",
            group: ",",
            group_from_five: false,
            currency_first: true,
            currency_gap: false,
            own_currency: None,
            percent_gap: "",
            short_date: ("/", *b"mdy"),
            after_weekday: ", ",
            long_date: "MMMM D, YYYY",
            months: &EN_MONTHS,
            months_short: &EN_MONTHS_SHORT,
            weekdays: &EN_DAYS,
            weekdays_short: &EN_DAYS_SHORT,
        };
        let continental = Self {
            decimal: ",",
            group: ".",
            currency_first: false,
            percent_gap: NBSP,
            short_date: (".", *b"dmy"),
            long_date: "D. MMMM YYYY",
            ..en
        };
        match lang.as_str() {
            "en" => match region {
                Some("US") | None => en,
                Some("CA") => Self {
                    short_date: ("-", *b"ymd"),
                    ..en
                },
                _ => Self {
                    short_date: ("/", *b"dmy"),
                    long_date: "D MMMM YYYY",
                    after_weekday: " ",
                    ..en
                },
            },
            "de" => match region {
                Some("CH" | "LI") => Self {
                    decimal: ".",
                    group: "\u{2019}",
                    currency_first: true,
                    percent_gap: "",
                    months: &DE_MONTHS,
                    months_short: &DE_MONTHS_SHORT,
                    weekdays: &DE_DAYS,
                    weekdays_short: &DE_DAYS_SHORT,
                    ..continental
                },
                Some("AT") => Self {
                    currency_first: true,
                    currency_gap: true,
                    months: &AT_MONTHS,
                    months_short: &AT_MONTHS_SHORT,
                    weekdays: &DE_DAYS,
                    weekdays_short: &DE_DAYS_SHORT,
                    ..continental
                },
                _ => Self {
                    months: &DE_MONTHS,
                    months_short: &DE_MONTHS_SHORT,
                    weekdays: &DE_DAYS,
                    weekdays_short: &DE_DAYS_SHORT,
                    ..continental
                },
            },
            "fr" => Self {
                group: NNBSP,
                percent_gap: NNBSP,
                short_date: match region {
                    Some("CH") => (".", *b"dmy"),
                    Some("CA") => ("-", *b"ymd"),
                    _ => ("/", *b"dmy"),
                },
                long_date: "D MMMM YYYY",
                after_weekday: " ",
                months: &FR_MONTHS,
                months_short: &FR_MONTHS_SHORT,
                weekdays: &FR_DAYS,
                weekdays_short: &FR_DAYS_SHORT,
                ..continental
            },
            "es" => {
                let es = Self {
                    group_from_five: true,
                    short_date: ("/", *b"dmy"),
                    long_date: "D 'de' MMMM 'de' YYYY",
                    months: &ES_MONTHS,
                    months_short: &ES_MONTHS_SHORT,
                    weekdays: &ES_DAYS,
                    weekdays_short: &ES_DAYS_SHORT,
                    ..continental
                };
                match region {
                    // Here numbers are written as in the United States.
                    Some("MX" | "US" | "PR" | "GT" | "HN" | "NI" | "SV" | "PA" | "PE" | "DO") => {
                        Self {
                            decimal: ".",
                            group: ",",
                            group_from_five: false,
                            currency_first: true,
                            own_currency: (region == Some("MX")).then_some(("MXN", "$")),
                            ..es
                        }
                    }
                    _ => es,
                }
            }
            "it" => {
                let it = Self {
                    percent_gap: "",
                    short_date: ("/", *b"dmy"),
                    long_date: "D MMMM YYYY",
                    after_weekday: " ",
                    months: &IT_MONTHS,
                    months_short: &IT_MONTHS_SHORT,
                    weekdays: &IT_DAYS,
                    weekdays_short: &IT_DAYS_SHORT,
                    ..continental
                };
                match region {
                    Some("CH") => Self {
                        decimal: ".",
                        group: "\u{2019}",
                        currency_first: true,
                        short_date: (".", *b"dmy"),
                        ..it
                    },
                    _ => it,
                }
            }
            "nl" => Self {
                currency_first: true,
                currency_gap: true,
                percent_gap: "",
                short_date: match region {
                    Some("BE") => ("/", *b"dmy"),
                    _ => ("-", *b"dmy"),
                },
                long_date: "D MMMM YYYY",
                after_weekday: " ",
                months: &NL_MONTHS,
                months_short: &NL_MONTHS_SHORT,
                weekdays: &NL_DAYS,
                weekdays_short: &NL_DAYS_SHORT,
                ..continental
            },
            "pt" => Self {
                currency_first: region == Some("BR"),
                currency_gap: true,
                own_currency: (region == Some("BR")).then_some(("BRL", "R$")),
                percent_gap: "",
                short_date: ("/", *b"dmy"),
                long_date: "D 'de' MMMM 'de' YYYY",
                months: &PT_MONTHS,
                months_short: &PT_MONTHS_SHORT,
                weekdays: &PT_DAYS,
                weekdays_short: &PT_DAYS_SHORT,
                ..continental
            },
            "pl" => Self {
                group: NBSP,
                group_from_five: true,
                percent_gap: "",
                long_date: "D MMMM YYYY",
                months: &PL_MONTHS,
                months_short: &PL_MONTHS_SHORT,
                weekdays: &PL_DAYS,
                weekdays_short: &PL_DAYS_SHORT,
                ..continental
            },
            "sv" => Self {
                group: NBSP,
                short_date: ("-", *b"ymd"),
                long_date: "D MMMM YYYY",
                after_weekday: " ",
                months: &SV_MONTHS,
                months_short: &SV_MONTHS_SHORT,
                weekdays: &SV_DAYS,
                weekdays_short: &SV_DAYS_SHORT,
                ..continental
            },
            "da" => Self {
                after_weekday: " den ",
                months: &DA_MONTHS,
                months_short: &DA_MONTHS_SHORT,
                weekdays: &DA_DAYS,
                weekdays_short: &DA_DAYS_SHORT,
                ..continental
            },
            "nb" | "no" => Self {
                after_weekday: " ",
                group: NBSP,
                months: &NB_MONTHS,
                months_short: &NB_MONTHS_SHORT,
                weekdays: &DA_DAYS,
                weekdays_short: &NB_DAYS_SHORT,
                ..continental
            },
            _ => en,
        }
    }

    /// The name of a month from 1 to 12.
    pub fn month(&self, n: usize) -> Option<&'static str> {
        self.months.get(n.checked_sub(1)?).copied()
    }

    /// A number with a fixed count of decimal places, grouped.
    pub fn number(&self, value: Decimal, places: u32) -> String {
        let places = places.min(MAX_SCALE);
        let rounded = value.round(places);
        let (whole, frac) = rounded.digits(places);
        let mut out = String::new();
        if rounded.is_negative() {
            // A real minus sign, not a hyphen.
            out.push('\u{2212}');
        }
        let group = whole.len() > 4 || (whole.len() == 4 && !self.group_from_five);
        for (i, c) in whole.chars().enumerate() {
            if group && i > 0 && (whole.len() - i) % 3 == 0 {
                out.push_str(self.group);
            }
            out.push(c);
        }
        if !frac.is_empty() {
            out.push_str(self.decimal);
            out.push_str(&frac);
        }
        out
    }

    /// A number with as many decimal places as it has, at most `max`.
    pub fn number_auto(&self, value: Decimal, max: u32) -> String {
        let rounded = value.round(max.min(MAX_SCALE));
        let places = rounded.limited().map_or(0, |d| d.scale);
        self.number(rounded, places)
    }

    /// Whether a text can stand for a currency: a code such as `EUR`, or a
    /// sign such as `€` or `Fr.`.
    pub fn is_currency(text: &str) -> bool {
        let sign = |c: char| {
            c.is_alphabetic()
                || matches!(c, '$' | '\u{a2}'..='\u{a5}' | '\u{e3f}' | '\u{20a0}'..='\u{20cf}')
        };
        text.len() <= 8 && text.starts_with(sign) && text.chars().all(|c| sign(c) || c == '.')
    }

    /// The decimal places amounts of a currency have.
    pub fn currency_places(currency: &str) -> u32 {
        match currency.to_ascii_uppercase().as_str() {
            "JPY" | "KRW" | "HUF" | "ISK" | "CLP" | "VND" | "XOF" | "XAF" | "XPF" | "PYG"
            | "UGX" | "RWF" | "BIF" | "DJF" | "GNF" | "KMF" | "VUV" => 0,
            "BHD" | "KWD" | "OMR" | "TND" | "JOD" | "LYD" | "IQD" => 3,
            _ => 2,
        }
    }

    /// An amount of money. `currency` is an ISO code such as `EUR`; known
    /// codes are written as their sign.
    pub fn currency(&self, value: Decimal, currency: &str, places: Option<u32>) -> String {
        let code = currency.to_ascii_uppercase();
        let sign = match code.as_str() {
            own if let Some((code, sign)) = self.own_currency
                && own == code =>
            {
                sign
            }
            // "$" means the currency of the region there.
            "USD" if self.own_currency.is_some_and(|(_, sign)| sign == "$") => "USD",
            "EUR" => "\u{20ac}",
            "USD" => "$",
            "GBP" => "\u{a3}",
            "JPY" => "\u{a5}",
            "INR" => "\u{20b9}",
            "CHF" => "CHF",
            // A code is written in capitals, however it was given.
            _ if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) => &code,
            _ => currency,
        };
        let number = self.number(
            value,
            places.unwrap_or_else(|| Self::currency_places(currency)),
        );
        // A sign of letters is always set apart from the number.
        let letters = sign.ends_with(|c: char| c.is_alphabetic() || c == '.');
        if self.currency_first {
            let (minus, digits) = match number.strip_prefix('\u{2212}') {
                Some(rest) => ("\u{2212}", rest),
                None => ("", number.as_str()),
            };
            let gap = if letters || self.currency_gap {
                NBSP
            } else {
                ""
            };
            format!("{minus}{sign}{gap}{digits}")
        } else {
            format!("{number}{NBSP}{sign}")
        }
    }

    /// A share as a percentage: `0.125` is 12.5 %.
    pub fn percent(&self, value: Decimal, places: u32) -> Result<String, MathError> {
        let scaled = value.times(Decimal::from_int(100))?;
        Ok(format!(
            "{}{}%",
            self.number(scaled, places),
            self.percent_gap
        ))
    }

    /// A share as a percentage with the places it has: `0.081` is 8.1 %. One
    /// that has more than four, such as a third, is rounded to a whole one.
    pub fn percent_auto(&self, value: Decimal) -> Result<String, MathError> {
        let places = value.times(Decimal::from_int(100))?.places();
        self.percent(value, if places > 4 { 0 } else { places })
    }

    /// A date in a named style (`short`, `medium`, `long`, `full`, `iso`)
    /// or by a pattern of `D`, `DD`, `M`, `MM`, `MMM`, `MMMM`, `YY`, `YYYY`,
    /// `ddd`, `dddd`; text in single quotes is kept as it is.
    pub fn date(&self, date: Date, style: &str) -> String {
        match style {
            "iso" => format!("{:04}-{:02}-{:02}", date.year, date.month, date.day),
            "short" => {
                let (sep, order) = self.short_date;
                let part = |c: u8| match c {
                    b'd' => format!("{:02}", date.day),
                    b'm' => format!("{:02}", date.month),
                    _ => format!("{:04}", date.year),
                };
                format!(
                    "{}{sep}{}{sep}{}",
                    part(order[0]),
                    part(order[1]),
                    part(order[2])
                )
            }
            "medium" => self.pattern(date, &self.long_date.replace("MMMM", "MMM")),
            "long" | "" => self.pattern(date, self.long_date),
            "full" => format!(
                "{}{}{}",
                self.weekdays[date.weekday()],
                self.after_weekday,
                self.pattern(date, self.long_date)
            ),
            pattern => self.pattern(date, pattern),
        }
    }

    /// Whether a style says how a date is written: one of the names, or a
    /// pattern with a part of a date in it.
    pub fn is_date_style(style: &str) -> bool {
        if matches!(style, "iso" | "short" | "medium" | "long" | "" | "full") {
            return true;
        }
        let mut quoted = false;
        let mut found = false;
        let mut rest = style;
        while let Some(c) = rest.chars().next() {
            let run = rest.chars().take_while(|d| *d == c).count();
            rest = &rest[run * c.len_utf8()..];
            if c == '\'' {
                quoted ^= run % 2 == 1;
            } else if !quoted {
                match (c, run) {
                    ('D', 1 | 2) | ('M', 1..=4) | ('Y', 2 | 4) | ('d', 3 | 4) => found = true,
                    // Too many or too few letters are no part of a date.
                    ('D' | 'M' | 'Y', _) | ('d', 5..) => return false,
                    _ => {}
                }
            }
        }
        found && style.chars().count() <= 200
    }

    fn pattern(&self, date: Date, pattern: &str) -> String {
        let mut out = String::new();
        let chars: Vec<char> = pattern.chars().take(200).collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '\'' {
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    out.push(chars[i]);
                    i += 1;
                }
                i += 1;
                continue;
            }
            let mut run = 1;
            while i + run < chars.len() && chars[i + run] == c {
                run += 1;
            }
            let month = self.months[usize::from(date.month - 1)];
            let weekday = self.weekdays[date.weekday()];
            match (c, run) {
                ('D', 1) => out.push_str(&date.day.to_string()),
                ('D', 2) => out.push_str(&format!("{:02}", date.day)),
                ('M', 1) => out.push_str(&date.month.to_string()),
                ('M', 2) => out.push_str(&format!("{:02}", date.month)),
                ('M', 3) => out.push_str(self.months_short[usize::from(date.month - 1)]),
                ('M', 4) => out.push_str(month),
                ('Y', 2) => out.push_str(&format!("{:02}", date.year.rem_euclid(100))),
                ('Y', 4) => out.push_str(&format!("{:04}", date.year)),
                ('d', 3) => out.push_str(self.weekdays_short[date.weekday()]),
                ('d', 4) => out.push_str(weekday),
                _ => {
                    for _ in 0..run {
                        out.push(c);
                    }
                }
            }
            i += run;
        }
        out
    }
}

/// A day in the calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    /// The year, 1 to 9999.
    pub year: i32,
    /// The month, 1 to 12.
    pub month: u8,
    /// The day of the month.
    pub day: u8,
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        _ => 28,
    }
}

impl Date {
    /// A date, if it exists.
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
            return None;
        }
        if day == 0 || day > days_in_month(year, month) {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// Reads `2026-12-18`, also when a time follows (`2026-12-18T09:30:00Z`).
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let date = text.get(..10)?;
        let rest = &text[10..];
        if !(rest.is_empty()
            || rest.starts_with(['T', ' ']) && Self::is_time(rest.get(1..).unwrap_or_default()))
        {
            return None;
        }
        let bytes = date.as_bytes();
        if bytes[4] != b'-' || bytes[7] != b'-' {
            return None;
        }
        let number = |s: &str| -> Option<u32> {
            if s.bytes().all(|b| b.is_ascii_digit()) {
                s.parse().ok()
            } else {
                None
            }
        };
        let year = number(&date[..4])?;
        let month = number(&date[5..7])?;
        let day = number(&date[8..10])?;
        Self::new(
            i32::try_from(year).ok()?,
            u8::try_from(month).ok()?,
            u8::try_from(day).ok()?,
        )
    }

    /// Whether this is a time such as `09:30`, `09:30:00.5Z` or
    /// `09:30:00+01:00`.
    fn is_time(text: &str) -> bool {
        let (time, zone) = match text.find(['Z', '+', '-']) {
            Some(at) => text.split_at(at),
            None => (text, ""),
        };
        let part = |s: &str, below: u8| {
            s.len() == 2 && !s.starts_with('+') && s.parse::<u8>().is_ok_and(|n| n < below)
        };
        let zone_ok = match zone.strip_prefix(['+', '-']) {
            None => zone.is_empty() || zone == "Z",
            Some(offset) => match offset.split_once(':') {
                Some((h, m)) => part(h, 15) && part(m, 60),
                None if offset.len() == 4 && offset.is_ascii() => {
                    part(&offset[..2], 15) && part(&offset[2..], 60)
                }
                None => part(offset, 15),
            },
        };
        let mut parts = time.split(':');
        let hour = parts.next().is_some_and(|h| part(h, 24));
        let minute = parts.next().is_some_and(|m| part(m, 60));
        let second = parts.next().is_none_or(|s| {
            let (whole, frac) = s.split_once('.').unwrap_or((s, "0"));
            part(whole, 61)
                && !frac.is_empty()
                && frac.len() <= 9
                && frac.bytes().all(|b| b.is_ascii_digit())
        });
        hour && minute && second && parts.next().is_none() && zone_ok
    }

    /// The day of the week: 0 for Monday to 6 for Sunday.
    pub fn weekday(self) -> usize {
        // Days since a fixed Monday, by the civil calendar formula.
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let m = i64::from(self.month);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468; // days since 1970-01-01, a Thursday
        usize::try_from((days + 3).rem_euclid(7)).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).expect("decimal")
    }

    #[test]
    fn decimals_are_exact() {
        let sum = d("0.1").plus(d("0.2")).expect("sum");
        assert_eq!(sum, d("0.3"));
        assert_eq!(sum.to_string(), "0.3");
        assert_eq!(
            Decimal::from_f64(1.005).expect("number").to_string(),
            "1.005"
        );
        assert_eq!(
            d("19.99").times(d("3")).expect("product").to_string(),
            "59.97"
        );
        assert_eq!(d("10").over(d("4")).expect("quotient").to_string(), "2.5");
        assert_eq!(
            d("1").over(d("3")).expect("quotient").to_string(),
            "0.333333333333"
        );
        assert_eq!(
            d("-5").minus(d("-7.5")).expect("difference").to_string(),
            "2.5"
        );
    }

    #[test]
    fn rounding_is_commercial() {
        let en = Locale::of("en", None);
        assert_eq!(en.number(d("1.005"), 2), "1.01");
        assert_eq!(en.number(d("2.675"), 2), "2.68");
        assert_eq!(en.number(d("2.5"), 0), "3");
        assert_eq!(en.number(d("-2.5"), 0), "\u{2212}3");
        assert_eq!(en.number(d("0.004"), 2), "0.00");
        assert_eq!(en.number(d("-0.004"), 2), "0.00");
    }

    #[test]
    fn numbers_by_language() {
        let n = d("1234567.891");
        assert_eq!(Locale::of("en", None).number(n, 2), "1,234,567.89");
        assert_eq!(Locale::of("de", None).number(n, 2), "1.234.567,89");
        assert_eq!(
            Locale::of("de", Some("CH")).number(n, 2),
            "1\u{2019}234\u{2019}567.89"
        );
        assert_eq!(
            Locale::of("fr", None).number(n, 2),
            "1\u{202f}234\u{202f}567,89"
        );
        assert_eq!(Locale::of("es", None).number(d("1234"), 0), "1234");
        assert_eq!(Locale::of("es", None).number(d("12345"), 0), "12.345");
        assert_eq!(Locale::of("en", None).number_auto(d("12.500"), 4), "12.5");
        assert_eq!(Locale::of("en", None).number(d("999"), 0), "999");
    }

    #[test]
    fn money() {
        let v = d("1234.5");
        assert_eq!(
            Locale::of("de", None).currency(v, "EUR", None),
            "1.234,50\u{a0}\u{20ac}"
        );
        assert_eq!(Locale::of("en", None).currency(v, "USD", None), "$1,234.50");
        assert_eq!(
            Locale::of("en", None).currency(v.negated(), "USD", None),
            "\u{2212}$1,234.50"
        );
        assert_eq!(
            Locale::of("en", Some("GB")).currency(v, "gbp", None),
            "\u{a3}1,234.50"
        );
        assert_eq!(
            Locale::of("de", Some("CH")).currency(v, "CHF", None),
            "CHF\u{a0}1\u{2019}234.50"
        );
        assert_eq!(
            Locale::of("en", None).currency(v, "JPY", None),
            "\u{a5}1,235"
        );
        assert_eq!(
            Locale::of("de", None).currency(v, "SEK", None),
            "1.234,50\u{a0}SEK"
        );
    }

    #[test]
    fn percentages() {
        assert_eq!(
            Locale::of("en", None)
                .percent(d("0.125"), 1)
                .expect("percent"),
            "12.5%"
        );
        assert_eq!(
            Locale::of("de", None)
                .percent(d("0.19"), 0)
                .expect("percent"),
            "19\u{a0}%"
        );
    }

    #[test]
    fn dates() {
        let date = Date::parse("2026-12-18").expect("date");
        assert_eq!(date.weekday(), 4); // a Friday
        assert_eq!(
            Locale::of("de", None).date(date, "long"),
            "18. Dezember 2026"
        );
        assert_eq!(
            Locale::of("en", None).date(date, "long"),
            "December 18, 2026"
        );
        assert_eq!(
            Locale::of("en", Some("GB")).date(date, "long"),
            "18 December 2026"
        );
        assert_eq!(
            Locale::of("fr", None).date(date, "long"),
            "18 décembre 2026"
        );
        assert_eq!(
            Locale::of("es", None).date(date, "long"),
            "18 de diciembre de 2026"
        );
        assert_eq!(Locale::of("de", None).date(date, "short"), "18.12.2026");
        assert_eq!(Locale::of("en", None).date(date, "short"), "12/18/2026");
        assert_eq!(Locale::of("sv", None).date(date, "short"), "2026-12-18");
        assert_eq!(
            Locale::of("de", None).date(date, "full"),
            "Freitag, 18. Dezember 2026"
        );
        assert_eq!(Locale::of("de", None).date(date, "iso"), "2026-12-18");
        assert_eq!(
            Locale::of("en", None).date(date, "DD.MM.YY 'at' dddd"),
            "18.12.26 at Friday"
        );
        assert_eq!(Locale::of("en", None).date(date, "medium"), "Dec 18, 2026");
        assert_eq!(Date::parse("1970-01-01").expect("date").weekday(), 3);
        assert_eq!(Date::parse("2024-02-29T10:00:00Z").expect("date").day, 29);
    }

    #[test]
    fn percent_has_the_places_it_needs() {
        let de = Locale::of("de", None);
        for (value, text) in [
            ("0.19", "19"),
            ("0.081", "8,1"),
            ("0.08875", "8,875"),
            ("0.333333333333", "33"),
        ] {
            let written = de.percent_auto(d(value)).expect("percent");
            assert_eq!(written, format!("{text}\u{a0}%"));
        }
    }

    #[test]
    fn languages_and_regions_have_their_ways() {
        let day = |y, m, d| Date::new(y, m, d).expect("a date");
        for (lang, region, date, style, text) in [
            (
                "fr",
                None,
                day(2026, 7, 1),
                "full",
                "mercredi 1 juillet 2026",
            ),
            ("fr", None, day(2026, 6, 1), "medium", "1 juin 2026"),
            ("fr", None, day(2026, 7, 1), "medium", "1 juil. 2026"),
            ("de", None, day(2026, 3, 6), "ddd D. MMM", "Fr. 6. März"),
            ("de", Some("AT"), day(2026, 1, 6), "long", "6. Jänner 2026"),
            ("nl", None, day(2026, 3, 6), "ddd D MMM", "vr 6 mrt."),
            (
                "it",
                None,
                day(2026, 7, 1),
                "full",
                "mercoledì 1 luglio 2026",
            ),
            ("sv", None, day(2026, 7, 1), "full", "onsdag 1 juli 2026"),
            ("nb", None, day(2026, 7, 1), "full", "onsdag 1. juli 2026"),
            (
                "da",
                None,
                day(2026, 7, 1),
                "full",
                "onsdag den 1. juli 2026",
            ),
            (
                "en",
                Some("GB"),
                day(2026, 7, 1),
                "full",
                "Wednesday 1 July 2026",
            ),
            (
                "en",
                None,
                day(2026, 7, 1),
                "full",
                "Wednesday, July 1, 2026",
            ),
        ] {
            assert_eq!(Locale::of(lang, region).date(date, style), text, "{lang}");
        }
        for (lang, region, currency, text) in [
            ("nl", None, "EUR", "€\u{a0}1.234,50"),
            ("de", Some("AT"), "EUR", "€\u{a0}1.234,50"),
            ("pt", Some("BR"), "BRL", "R$\u{a0}1.234,50"),
            ("es", Some("MX"), "MXN", "$1,234.50"),
            ("es", Some("MX"), "USD", "USD\u{a0}1,234.50"),
            ("it", Some("CH"), "CHF", "CHF\u{a0}1’234.50"),
            ("en", None, "XOF", "XOF\u{a0}1,235"),
            ("en", None, "LYD", "LYD\u{a0}1,234.500"),
        ] {
            let written = Locale::of(lang, region).currency(d("1234.5"), currency, None);
            assert_eq!(written, text, "{lang}");
        }
    }

    #[test]
    fn patterns_of_dates_have_known_parts() {
        for good in [
            "DD.MM.YYYY",
            "ddd D MMM",
            "D. MMMM 'am DDD'",
            "dddd",
            "D 'de' MMMM",
        ] {
            assert!(Locale::is_date_style(good), "{good}");
        }
        for bad in ["DDD", "MMMMM YYYYY", "D.M.Y", "'DD'", "day", "ddddd"] {
            assert!(!Locale::is_date_style(bad), "{bad}");
        }
    }

    #[test]
    fn bad_input_is_refused() {
        for text in ["", "abc", "1e5", "1,5", "--1", "1.2.3", "٣"] {
            assert!(Decimal::parse(text).is_none(), "{text}");
        }
        for text in [
            "2026-02-30",
            "2025-02-29",
            "2026-13-01",
            "0000-01-01",
            "2026-1-1",
            "2026-12-18x",
            "２０２６-12-18",
        ] {
            assert!(Date::parse(text).is_none(), "{text}");
        }
        assert!(Decimal::from_f64(f64::NAN).is_err());
        assert!(Decimal::from_f64(1e300).is_err());
        assert_eq!(d("1").over(Decimal::ZERO), Err(MathError::DivisionByZero));
    }

    #[test]
    fn huge_numbers_do_not_overflow() {
        let big = d("999999999999999999999999");
        let mut v = big;
        for _ in 0..10 {
            match v.times(big) {
                Ok(next) => v = next,
                Err(e) => {
                    assert_eq!(e, MathError::Overflow);
                    return;
                }
            }
        }
        panic!("expected an overflow");
    }

    #[test]
    fn norwegian_is_not_danish() {
        let day = Date::new(2026, 5, 17).expect("a date");
        assert_eq!(Locale::of("nb", None).date(day, "long"), "17. mai 2026");
        assert_eq!(Locale::of("da", None).date(day, "long"), "17. maj 2026");
    }
}
