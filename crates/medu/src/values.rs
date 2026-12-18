//! How lengths, colours, strokes and similar values are written in JSON.

use serde_json::{Value, json};

use crate::decode::{Cx, Decode, Defs, suggest};
use crate::geom::{
    Align, Angle, Color, Corners, Dir, HAlign, Length, LineCap, LineJoin, MAX_ABS, PT_PER_CM,
    PT_PER_IN, PT_PER_MM, Rel, Sides, Sizing, Spacing, VAlign,
};

/// One term of a length expression.
enum Term {
    Abs(f64),
    Em(f64),
    Ratio(f64),
    Fr(f64),
}

fn parse_term(s: &str) -> Result<Term, String> {
    let s = s.trim();
    let split = s
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .map_or(s.len(), |(i, _)| i);
    // "1e" would swallow the unit "em": back off if the number does not parse.
    let (mut num, mut unit) = s.split_at(split);
    if num.ends_with(['e', 'E']) {
        let cut = num.len() - 1;
        num = &s[..cut];
        unit = &s[cut..];
    }
    let n: f64 = num
        .parse()
        .map_err(|_| format!("\"{s}\" does not start with a number"))?;
    if !n.is_finite() {
        return Err(format!("\"{s}\" is not a finite number"));
    }
    let term = match unit.trim() {
        "pt" | "" => Term::Abs(n),
        "mm" => Term::Abs(n * PT_PER_MM),
        "cm" => Term::Abs(n * PT_PER_CM),
        "in" => Term::Abs(n * PT_PER_IN),
        "px" => Term::Abs(n * 0.75),
        "em" => Term::Em(n),
        "%" => Term::Ratio(n / 100.0),
        "fr" if n < 0.0 => return Err("a fraction (fr) cannot be negative".into()),
        "fr" => Term::Fr(n.abs()),
        other => {
            return Err(format!(
                "\"{other}\" is not a unit; use pt, mm, cm, in, px, em, % or fr"
            ));
        }
    };
    Ok(term)
}

/// Splits `"50% - 1cm + 2pt"` into signed terms.
fn split_terms(s: &str) -> Vec<(f64, &str)> {
    let mut out = Vec::new();
    let mut sign = 1.0;
    let mut start = 0;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        // An operator is a + or - with a space before it, so that "-1cm" and
        // "1e-3pt" stay whole.
        if (c == b'+' || c == b'-') && i > 0 && bytes[i - 1] == b' ' {
            out.push((sign, s[start..i].trim()));
            sign = if c == b'+' { 1.0 } else { -1.0 };
            start = i + 1;
        }
        i += 1;
    }
    out.push((sign, s[start..].trim()));
    out
}

/// Parses a relative length such as `"2cm"`, `"1.5em"`, `"50%"` or
/// `"100% - 2cm"`. `Ok(Err(fr))` is returned for a fraction such as `"1fr"`.
fn parse_rel_or_fr(s: &str) -> Result<Result<Rel, f64>, String> {
    let terms = split_terms(s);
    if s.trim().is_empty() {
        return Err("the length is empty".into());
    }
    let mut rel = Rel::ZERO;
    for (sign, part) in &terms {
        match parse_term(part)? {
            Term::Abs(v) => rel.length.abs += sign * v,
            Term::Em(v) => rel.length.em += sign * v,
            Term::Ratio(v) => rel.ratio += sign * v,
            Term::Fr(v) => {
                if terms.len() > 1 {
                    return Err("a fraction (fr) cannot be combined with other lengths".into());
                }
                if v < 0.0 {
                    return Err("a fraction (fr) cannot be negative".into());
                }
                return Ok(Err(v));
            }
        }
    }
    if rel.length.abs.abs() > MAX_ABS || rel.length.em.abs() > 1.0e5 || rel.ratio.abs() > 1.0e4 {
        return Err("the length is too large".into());
    }
    Ok(Ok(rel))
}

const LENGTH_HINT: &str =
    "write a number of points or a string such as \"12pt\", \"2.5cm\", \"1.2em\" or \"50%\"";

fn rel_or_fr(v: &Value, cx: &mut Cx) -> Option<Result<Rel, f64>> {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.is_finite() && f.abs() <= MAX_ABS => Some(Ok(Rel::pt(f))),
            _ => {
                cx.error("the length is too large", None);
                None
            }
        },
        Value::String(s) => match parse_rel_or_fr(s) {
            Ok(r) => Some(r),
            Err(e) => {
                cx.error(e, Some(LENGTH_HINT.into()));
                None
            }
        },
        _ => {
            cx.expected("a length", v);
            None
        }
    }
}

fn length_schema(desc: &str) -> Value {
    json!({ "description": desc, "anyOf": [{ "type": "number" }, { "type": "string" }] })
}

impl Decode for Rel {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match rel_or_fr(v, cx)? {
            Ok(rel) => Some(rel),
            Err(_) => {
                cx.error(
                    "a fraction (fr) is not allowed here",
                    Some(LENGTH_HINT.into()),
                );
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        length_schema(
            "A length: a number of points, or a string such as \"12pt\", \"2.5cm\", \"10mm\", \"1in\", \"1.2em\", \"50%\" or \"100% - 2cm\".",
        )
    }
}

impl Decode for Length {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match rel_or_fr(v, cx)? {
            Ok(rel) if rel.ratio == 0.0 => Some(rel.length),
            _ => {
                cx.error(
                    "a percentage or fraction is not allowed here",
                    Some("write a number of points or a string such as \"12pt\", \"2.5cm\" or \"1.2em\"".into()),
                );
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        length_schema(
            "A length: a number of points, or a string such as \"12pt\", \"2.5cm\", \"10mm\", \"1in\" or \"1.2em\".",
        )
    }
}

impl Decode for Sizing {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        if v.as_str() == Some("auto") {
            return Some(Self::Auto);
        }
        Some(match rel_or_fr(v, cx)? {
            Ok(rel) => Self::Rel(rel),
            Err(fr) => Self::Fr(fr),
        })
    }

    fn schema(_: &mut Defs) -> Value {
        length_schema(
            "A size: \"auto\" (as large as the content), a length such as \"3cm\" or \"40%\", or a share of the remaining space such as \"1fr\".",
        )
    }
}

impl Decode for Spacing {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        Some(match rel_or_fr(v, cx)? {
            Ok(rel) => Self::Rel(rel),
            Err(fr) => Self::Fr(fr),
        })
    }

    fn schema(_: &mut Defs) -> Value {
        length_schema(
            "An amount of space: a length such as \"12pt\" or \"1em\", or a share of the remaining space such as \"1fr\".",
        )
    }
}

impl Decode for Angle {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let deg = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => {
                let s = s.trim();
                if let Some(d) = s.strip_suffix("deg") {
                    d.trim().parse().ok()
                } else if let Some(r) = s.strip_suffix("rad") {
                    r.trim().parse::<f64>().ok().map(f64::to_degrees)
                } else if let Some(t) = s.strip_suffix("turn") {
                    t.trim().parse::<f64>().ok().map(|t| t * 360.0)
                } else {
                    s.parse().ok()
                }
            }
            _ => None,
        };
        match deg {
            Some(d) if d.is_finite() && d.abs() <= 1.0e6 => Some(Self(d)),
            _ => {
                cx.error(
                    format!("expected an angle, found {}", crate::decode::describe(v)),
                    Some("write degrees as a number, or a string such as \"90deg\", \"1.5rad\" or \"0.25turn\"".into()),
                );
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        length_schema(
            "An angle: degrees as a number, or a string such as \"90deg\", \"1.5rad\" or \"0.25turn\".",
        )
    }
}

/// The colour names that are understood.
const NAMED_COLORS: &[(&str, u32)] = &[
    ("black", 0x000000),
    ("gray", 0xaaaaaa),
    ("grey", 0xaaaaaa),
    ("silver", 0xdddddd),
    ("white", 0xffffff),
    ("navy", 0x001f3f),
    ("blue", 0x0074d9),
    ("aqua", 0x7fdbff),
    ("teal", 0x239dad),
    ("eastern", 0x239dad),
    ("purple", 0xb10dc9),
    ("fuchsia", 0xf012be),
    ("maroon", 0x85144b),
    ("red", 0xff4136),
    ("orange", 0xff851b),
    ("yellow", 0xffdc00),
    ("olive", 0x3d9970),
    ("green", 0x2ecc40),
    ("lime", 0x01ff70),
];

fn component(s: &str, scale: f64) -> Option<f32> {
    let s = s.trim();
    let v = if let Some(p) = s.strip_suffix('%') {
        p.trim().parse::<f64>().ok()? / 100.0
    } else {
        s.parse::<f64>().ok()? / scale
    };
    v.is_finite().then(|| v.clamp(0.0, 1.0) as f32)
}

fn hue(s: &str) -> Option<f64> {
    let s = s.trim();
    let s = s.strip_suffix("deg").unwrap_or(s).trim();
    let v: f64 = s.parse().ok()?;
    v.is_finite().then(|| v.rem_euclid(360.0))
}

pub(crate) fn linear_to_srgb(c: f64) -> f32 {
    let c = c.clamp(0.0, 1.0);
    let v = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    v as f32
}

pub(crate) fn oklab_to_rgb(l: f64, a: f64, b: f64, alpha: f32) -> Color {
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3;
    let g = -1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3;
    let bl = -0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701_0 * s3;
    Color::Rgb(
        linear_to_srgb(r),
        linear_to_srgb(g),
        linear_to_srgb(bl),
        alpha,
    )
}

fn hsv_to_rgb(h: f64, s: f64, v: f64, alpha: f32) -> Color {
    let c = v * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    Color::Rgb((r + m) as f32, (g + m) as f32, (b + m) as f32, alpha)
}

pub(crate) fn hsl_to_rgb(h: f64, s: f64, l: f64, alpha: f32) -> Color {
    let v = l + s * l.min(1.0 - l);
    let sv = if v == 0.0 { 0.0 } else { 2.0 * (1.0 - l / v) };
    hsv_to_rgb(h, sv, v, alpha)
}

pub(crate) fn srgb_to_linear(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Parses a colour: `#rgb`, `#rrggbb`, `#rrggbbaa`, a name, or a function
/// such as `rgb(255, 0, 0)`, `cmyk(0%, 50%, 100%, 0%)`, `luma(40%)`,
/// `oklch(60% 0.15 250)`, `oklab(...)`, `hsl(...)`, `hsv(...)` or
/// `linear-rgb(...)`.
pub fn parse_color(input: &str) -> Result<Color, String> {
    let s = input.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("\"{s}\" is not a hexadecimal colour"));
        }
        let digit = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok();
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        let parsed = match hex.len() {
            3 | 4 => (|| {
                let a = if hex.len() == 4 { digit(3)? * 17 } else { 255 };
                Some((digit(0)? * 17, digit(1)? * 17, digit(2)? * 17, a))
            })(),
            6 | 8 => (|| {
                let a = if hex.len() == 8 { byte(6)? } else { 255 };
                Some((byte(0)?, byte(2)?, byte(4)?, a))
            })(),
            _ => None,
        };
        return parsed
            .map(|(r, g, b, a)| Color::rgb8(r, g, b).with_alpha(f32::from(a) / 255.0))
            .ok_or_else(|| format!("\"{s}\" is not a hexadecimal colour such as #1a2b3c"));
    }
    let lower = s.to_ascii_lowercase();
    if let Some((_, hex)) = NAMED_COLORS.iter().find(|(n, _)| *n == lower) {
        return Ok(Color::rgb8((hex >> 16) as u8, (hex >> 8) as u8, *hex as u8));
    }
    if lower == "transparent" {
        return Ok(Color::Rgb(0.0, 0.0, 0.0, 0.0));
    }
    if let Some(open) = lower.find('(')
        && lower.ends_with(')')
    {
        let name = lower[..open].trim();
        let args: Vec<&str> = lower[open + 1..lower.len() - 1]
            .split([',', ' ', '/'])
            .filter(|a| !a.is_empty())
            .collect();
        let bad = || format!("\"{s}\" has wrong arguments for {name}()");
        let alpha = |i: usize| -> Option<f32> {
            match args.get(i) {
                Some(a) => component(a, 1.0),
                None => Some(1.0),
            }
        };
        let color = match (name, args.len()) {
            ("rgb" | "rgba", 3 | 4) => (|| {
                Some(Color::Rgb(
                    component(args[0], 255.0)?,
                    component(args[1], 255.0)?,
                    component(args[2], 255.0)?,
                    alpha(3)?,
                ))
            })(),
            ("linear-rgb", 3 | 4) => (|| {
                Some(Color::Rgb(
                    linear_to_srgb(f64::from(component(args[0], 1.0)?)),
                    linear_to_srgb(f64::from(component(args[1], 1.0)?)),
                    linear_to_srgb(f64::from(component(args[2], 1.0)?)),
                    alpha(3)?,
                ))
            })(),
            ("luma" | "gray" | "grey", 1 | 2) => {
                (|| Some(Color::Luma(component(args[0], 255.0)?, alpha(1)?)))()
            }
            ("cmyk", 4) => (|| {
                Some(Color::Cmyk(
                    component(args[0], 1.0)?,
                    component(args[1], 1.0)?,
                    component(args[2], 1.0)?,
                    component(args[3], 1.0)?,
                ))
            })(),
            ("oklab", 3 | 4) => (|| {
                let l = f64::from(component(args[0], 1.0)?);
                let a: f64 = args[1].parse().ok()?;
                let b: f64 = args[2].parse().ok()?;
                (a.abs() <= 1.0 && b.abs() <= 1.0).then_some(())?;
                Some(oklab_to_rgb(l, a, b, alpha(3)?))
            })(),
            ("oklch", 3 | 4) => (|| {
                let l = f64::from(component(args[0], 1.0)?);
                let c: f64 = args[1].parse().ok()?;
                (0.0..=1.0).contains(&c).then_some(())?;
                let h = hue(args[2])?.to_radians();
                Some(oklab_to_rgb(l, c * h.cos(), c * h.sin(), alpha(3)?))
            })(),
            ("hsv", 3 | 4) => (|| {
                Some(hsv_to_rgb(
                    hue(args[0])?,
                    f64::from(component(args[1], 1.0)?),
                    f64::from(component(args[2], 1.0)?),
                    alpha(3)?,
                ))
            })(),
            ("hsl" | "hsla", 3 | 4) => (|| {
                let h = hue(args[0])?;
                let s = f64::from(component(args[1], 1.0)?);
                let l = f64::from(component(args[2], 1.0)?);
                Some(hsl_to_rgb(h, s, l, alpha(3)?))
            })(),
            _ => {
                return Err(format!(
                    "\"{name}\" is not a colour function; use rgb, luma, cmyk, oklab, oklch, hsl, hsv or linear-rgb"
                ));
            }
        };
        return color.ok_or_else(bad);
    }
    let names: Vec<&str> = NAMED_COLORS.iter().map(|(n, _)| *n).collect();
    Err(
        match crate::decode::closest(&lower, names.iter().copied()) {
            Some(c) => format!("\"{s}\" is not a colour; did you mean \"{c}\"?"),
            None => format!("\"{s}\" is not a colour"),
        },
    )
}

impl Decode for Color {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::String(s) = v else {
            cx.expected("a colour", v);
            return None;
        };
        match parse_color(s) {
            Ok(c) => Some(c),
            Err(e) => {
                cx.error(
                    e,
                    Some("write a colour such as \"#1a2b3c\", \"navy\", \"rgb(20, 40, 60)\", \"cmyk(0%, 50%, 100%, 0%)\" or \"oklch(60% 0.15 250)\"".into()),
                );
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        json!({
            "type": "string",
            "description": "A colour: \"#rgb\", \"#rrggbb\", \"#rrggbbaa\", a name such as \"navy\", or rgb(), luma(), cmyk(), oklab(), oklch(), hsl(), hsv(), linear-rgb()."
        })
    }
}

fn keyword_decode<T: Copy>(
    v: &Value,
    cx: &mut Cx,
    what: &str,
    table: &[(&'static str, T)],
) -> Option<T> {
    let Value::String(s) = v else {
        cx.expected(what, v);
        return None;
    };
    let lower = s.trim().to_ascii_lowercase();
    if let Some((_, t)) = table.iter().find(|(n, _)| *n == lower) {
        return Some(*t);
    }
    let names: Vec<&str> = table.iter().map(|(n, _)| *n).collect();
    cx.error(format!("\"{s}\" is not {what}"), suggest(&lower, &names));
    None
}

const HALIGNS: &[(&str, HAlign)] = &[
    ("start", HAlign::Start),
    ("left", HAlign::Left),
    ("center", HAlign::Center),
    ("right", HAlign::Right),
    ("end", HAlign::End),
];

const VALIGNS: &[(&str, VAlign)] = &[
    ("top", VAlign::Top),
    ("horizon", VAlign::Horizon),
    ("middle", VAlign::Horizon),
    ("bottom", VAlign::Bottom),
];

impl Decode for HAlign {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        keyword_decode(v, cx, "a horizontal alignment", HALIGNS)
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "enum": ["start", "left", "center", "right", "end"] })
    }
}

impl Decode for VAlign {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        keyword_decode(v, cx, "a vertical alignment", VALIGNS)
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "enum": ["top", "horizon", "bottom"] })
    }
}

impl Decode for Align {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::String(s) = v else {
            cx.expected("an alignment", v);
            return None;
        };
        let mut out = Self::default();
        for word in s.split([' ', '+']).filter(|w| !w.is_empty()) {
            let lower = word.to_ascii_lowercase();
            if let Some((_, h)) = HALIGNS.iter().find(|(n, _)| *n == lower) {
                out.h = Some(*h);
            } else if let Some((_, a)) = VALIGNS.iter().find(|(n, _)| *n == lower) {
                out.v = Some(*a);
            } else {
                let names: Vec<&str> = HALIGNS
                    .iter()
                    .map(|(n, _)| *n)
                    .chain(VALIGNS.iter().map(|(n, _)| *n))
                    .collect();
                cx.error(
                    format!("\"{word}\" is not an alignment"),
                    suggest(&lower, &names),
                );
                return None;
            }
        }
        Some(out)
    }

    fn schema(_: &mut Defs) -> Value {
        json!({
            "type": "string",
            "description": "An alignment: start, left, center, right, end, top, horizon or bottom; one horizontal and one vertical may be combined, as in \"right bottom\"."
        })
    }
}

impl Decode for Dir {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        keyword_decode(
            v,
            cx,
            "a direction",
            &[
                ("ltr", Dir::Ltr),
                ("rtl", Dir::Rtl),
                ("ttb", Dir::Ttb),
                ("btt", Dir::Btt),
            ],
        )
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "enum": ["ltr", "rtl", "ttb", "btt"] })
    }
}

impl Decode for LineCap {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        keyword_decode(
            v,
            cx,
            "a line cap",
            &[
                ("butt", LineCap::Butt),
                ("round", LineCap::Round),
                ("square", LineCap::Square),
            ],
        )
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "enum": ["butt", "round", "square"] })
    }
}

impl Decode for LineJoin {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        keyword_decode(
            v,
            cx,
            "a line join",
            &[
                ("miter", LineJoin::Miter),
                ("round", LineJoin::Round),
                ("bevel", LineJoin::Bevel),
            ],
        )
    }

    fn schema(_: &mut Defs) -> Value {
        json!({ "enum": ["miter", "round", "bevel"] })
    }
}

/// Reads a value for four sides: one value for all, or an object with
/// `left`, `top`, `right`, `bottom`, `x` (left and right), `y` (top and
/// bottom) and `rest`.
impl<T: Decode + Clone + Default> Decode for Sides<T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::Object(map) = v else {
            return T::decode(v, cx).map(Sides::splat);
        };
        const KEYS: &[&str] = &["rest", "x", "y", "left", "top", "right", "bottom"];
        // An object that names no side is one value written as an object,
        // such as a stroke with thickness and paint.
        if !map.is_empty() && !map.keys().any(|k| KEYS.contains(&k.as_str())) {
            return T::decode(v, cx).map(Sides::splat);
        }
        let mut out = Sides::<T>::default();
        // Apply the general keys before the specific ones.
        for key in KEYS {
            let Some(fv) = map.get(*key) else { continue };
            let Some(x) = cx.key(key, |cx| T::decode(fv, cx)) else {
                continue;
            };
            match *key {
                "rest" => out = Sides::splat(x),
                "x" => {
                    out.left = x.clone();
                    out.right = x;
                }
                "y" => {
                    out.top = x.clone();
                    out.bottom = x;
                }
                "left" => out.left = x,
                "top" => out.top = x,
                "right" => out.right = x,
                _ => out.bottom = x,
            }
        }
        for key in map.keys() {
            if !KEYS.contains(&key.as_str()) {
                cx.key(key, |cx| {
                    cx.error(format!("unknown side \"{key}\""), suggest(key, KEYS));
                });
            }
        }
        Some(out)
    }

    fn schema(defs: &mut Defs) -> Value {
        let item = T::schema(defs);
        json!({
            "description": "One value for all four sides, or an object with left, top, right, bottom, x (left and right), y (top and bottom) and rest.",
            "anyOf": [item, {
                "type": "object",
                "properties": {
                    "left": item, "top": item, "right": item, "bottom": item,
                    "x": item, "y": item, "rest": item
                },
                "additionalProperties": false
            }]
        })
    }
}

/// Reads a value for four corners: one value for all, or an object with
/// `top_left`, `top_right`, `bottom_right`, `bottom_left`, `top`, `bottom`,
/// `left`, `right` and `rest`.
impl<T: Decode + Clone + Default> Decode for Corners<T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::Object(map) = v else {
            return T::decode(v, cx).map(Corners::splat);
        };
        let mut out = Corners::<T>::default();
        const KEYS: &[&str] = &[
            "rest",
            "top",
            "bottom",
            "left",
            "right",
            "top_left",
            "top_right",
            "bottom_right",
            "bottom_left",
        ];
        for key in KEYS {
            let dashed = key.replace('_', "-");
            let Some(fv) = map.get(*key).or_else(|| map.get(&dashed)) else {
                continue;
            };
            let Some(x) = cx.key(key, |cx| T::decode(fv, cx)) else {
                continue;
            };
            match *key {
                "rest" => out = Corners::splat(x),
                "top" => {
                    out.top_left = x.clone();
                    out.top_right = x;
                }
                "bottom" => {
                    out.bottom_left = x.clone();
                    out.bottom_right = x;
                }
                "left" => {
                    out.top_left = x.clone();
                    out.bottom_left = x;
                }
                "right" => {
                    out.top_right = x.clone();
                    out.bottom_right = x;
                }
                "top_left" => out.top_left = x,
                "top_right" => out.top_right = x,
                "bottom_right" => out.bottom_right = x,
                _ => out.bottom_left = x,
            }
        }
        for key in map.keys() {
            if !KEYS.contains(&key.replace('-', "_").as_str()) {
                cx.key(key, |cx| {
                    cx.error(format!("unknown corner \"{key}\""), suggest(key, KEYS));
                });
            }
        }
        Some(out)
    }

    fn schema(defs: &mut Defs) -> Value {
        let item = T::schema(defs);
        json!({
            "description": "One value for all four corners, or an object with top_left, top_right, bottom_right, bottom_left, top, bottom, left, right and rest.",
            "anyOf": [item, { "type": "object" }]
        })
    }
}
