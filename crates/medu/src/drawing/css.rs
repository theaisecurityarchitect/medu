//! What drawings need of CSS: rules with simple selectors, lengths, colours.

use roxmltree::Node;

use crate::geom::{Angle, Color, Transform};

/// The most rules of all style sheets of a drawing.
const MAX_RULES: usize = 5_000;
/// The most parts of one selector.
const MAX_PARTS: usize = 8;

/// One condition of a selector.
#[derive(Debug, Clone, PartialEq)]
enum Test {
    Class(String),
    Id(String),
    Attribute(String, Option<String>),
    FirstChild,
    Never,
}

/// What one element has to be.
#[derive(Debug, Clone, Default, PartialEq)]
struct Part {
    name: Option<String>,
    tests: Vec<Test>,
    /// Whether the part before it is its parent, not any element above.
    child: bool,
}

#[derive(Debug, Clone)]
struct Rule {
    parts: Vec<Part>,
    weight: (usize, usize, usize),
    declarations: std::rc::Rc<[(String, String)]>,
}

/// The style sheets of a drawing.
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    rules: Vec<Rule>,
}

/// Declarations such as `fill: red; stroke: none`.
pub fn declarations(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.split(';').filter_map(|d| {
        let (name, value) = d.split_once(':')?;
        let value = value.trim();
        let value = value.strip_suffix("!important").unwrap_or(value).trim_end();
        let name = name.trim();
        (!name.is_empty() && !value.is_empty()).then_some((name, value))
    })
}

fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        match rest[at + 2..].find("*/") {
            Some(end) => rest = &rest[at + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The place of the bracket that closes the block `text` begins within.
fn block_end(text: &str) -> usize {
    let mut depth = 0_usize;
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 0 => return i,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    text.len()
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii()
}

fn selector(text: &str) -> Option<Vec<Part>> {
    let mut parts = vec![Part::default()];
    let mut empty = true;
    let mut rest = text.trim();
    let name_of = |text: &str| -> usize {
        text.char_indices()
            .find(|(_, c)| !is_name(*c))
            .map_or(text.len(), |(i, _)| i)
    };
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() || c == '>' {
            let trimmed = rest.trim_start();
            let child = trimmed.starts_with('>');
            rest = trimmed.trim_start_matches('>').trim_start();
            if empty || parts.len() >= MAX_PARTS {
                return None;
            }
            parts.push(Part {
                child,
                ..Part::default()
            });
            empty = true;
            continue;
        }
        let part = parts.last_mut()?;
        let after = &rest[c.len_utf8()..];
        match c {
            '*' => rest = after,
            '.' | '#' => {
                let n = name_of(after);
                let name = after[..n].to_owned();
                part.tests.push(if n == 0 {
                    return None;
                } else if c == '.' {
                    Test::Class(name)
                } else {
                    Test::Id(name)
                });
                rest = &after[n..];
            }
            '[' => {
                let end = after.find(']')?;
                let inner = &after[..end];
                let (name, value) = match inner.split_once('=') {
                    Some((n, v)) => (
                        n.trim(),
                        Some(v.trim().trim_matches(['"', '\'']).to_owned()),
                    ),
                    None => (inner.trim(), None),
                };
                part.tests.push(if name.chars().all(is_name) {
                    Test::Attribute(name.to_owned(), value)
                } else {
                    Test::Never
                });
                rest = &after[end + 1..];
            }
            ':' => {
                let after = after.trim_start_matches(':');
                let n = name_of(after);
                part.tests.push(if &after[..n] == "first-child" {
                    Test::FirstChild
                } else {
                    Test::Never
                });
                rest = &after[n..];
                if rest.starts_with('(') {
                    rest = &rest[rest.find(')')? + 1..];
                }
            }
            _ if is_name(c) => {
                let n = name_of(rest);
                part.name = Some(rest[..n].to_owned());
                rest = &rest[n..];
            }
            _ => return None,
        }
        empty = false;
    }
    (!empty).then_some(parts)
}

impl Sheet {
    /// Adds the rules of a style sheet. What is not understood is left out.
    pub fn add(&mut self, text: &str) {
        let text = without_comments(text);
        let mut rest = text.trim();
        while !rest.is_empty() && self.rules.len() < MAX_RULES {
            if rest.starts_with('@') {
                // A rule such as @import ends with a semicolon, one such as
                // @media or @font-face with its block.
                let block = rest.find('{').unwrap_or(rest.len());
                let line = rest.find(';').unwrap_or(rest.len());
                let end = if block < line {
                    block + 1 + block_end(&rest[block + 1..])
                } else {
                    line
                };
                rest = rest.get(end + 1..).unwrap_or("").trim_start();
                continue;
            }
            let Some(open) = rest.find('{') else { break };
            let body = &rest[open + 1..];
            let end = block_end(body);
            let found: std::rc::Rc<[(String, String)]> = declarations(&body[..end])
                .map(|(n, v)| (n.to_ascii_lowercase(), v.to_owned()))
                .collect();
            for one in rest[..open].split(',') {
                let Some(parts) = selector(one) else { continue };
                let count = |f: &dyn Fn(&Test) -> bool| {
                    parts.iter().flat_map(|p| &p.tests).filter(|t| f(t)).count()
                };
                let ids = count(&|t| matches!(t, Test::Id(_)));
                let weight = (
                    ids,
                    count(&|_| true) - ids,
                    parts.iter().filter(|p| p.name.is_some()).count(),
                );
                if self.rules.len() < MAX_RULES {
                    self.rules.push(Rule {
                        parts,
                        weight,
                        declarations: found.clone(),
                    });
                }
            }
            rest = body.get(end + 1..).unwrap_or("").trim_start();
        }
        self.rules.sort_by_key(|r| r.weight);
    }

    /// What the rules say about an element, the weightiest last.
    pub fn of(&self, node: Node, mut f: impl FnMut(&str, &str)) {
        for rule in &self.rules {
            if fits(&rule.parts, node) {
                for (name, value) in rule.declarations.iter() {
                    f(name, value);
                }
            }
        }
    }
}

fn fits(parts: &[Part], node: Node) -> bool {
    let Some((last, before)) = parts.split_last() else {
        return true;
    };
    if !fits_one(last, node) {
        return false;
    }
    if before.is_empty() {
        return true;
    }
    if last.child {
        return node.parent_element().is_some_and(|p| fits(before, p));
    }
    // The nearest element that fits is enough unless a parent is asked for
    // further up, which is tried for a few.
    node.ancestors()
        .skip(1)
        .filter(Node::is_element)
        .filter(|a| before.last().is_some_and(|p| fits_one(p, *a)))
        .take(if before.iter().any(|p| p.child) { 4 } else { 1 })
        .any(|a| fits(before, a))
}

fn fits_one(part: &Part, node: Node) -> bool {
    part.name
        .as_ref()
        .is_none_or(|n| n == node.tag_name().name())
        && part.tests.iter().all(|t| match t {
            Test::Class(c) => node
                .attribute("class")
                .is_some_and(|all| all.split_ascii_whitespace().any(|one| one == c)),
            Test::Id(id) => node.attribute("id") == Some(id),
            Test::Attribute(name, value) => node
                .attribute(name.as_str())
                .is_some_and(|v| value.as_ref().is_none_or(|w| v == w)),
            Test::FirstChild => node.prev_sibling_element().is_none(),
            Test::Never => false,
        })
}

/// A number at the start of a text, and what follows it.
pub fn number(text: &str) -> Option<(f64, &str)> {
    let text = text.trim_start();
    let b = text.as_bytes();
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let mut end = digits(start);
    let mut some = end > start;
    if b.get(end) == Some(&b'.') {
        let more = digits(end + 1);
        some |= more > end + 1;
        end = more;
    }
    if !some {
        return None;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        let more = digits(end + 1 + sign);
        if more > end + 1 + sign {
            end = more;
        }
    }
    let v: f64 = text[..end].parse().ok()?;
    (v.is_finite() && v.abs() <= 1.0e7).then_some((v, &text[end..]))
}

/// A list of numbers, with commas or spaces between them.
pub fn numbers(text: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((v, after)) = number(rest.trim_start_matches([',', ' ', '\t', '\n', '\r'])) {
        out.push(v);
        rest = after;
    }
    out
}

/// A length in the units of the drawing and what follows it. `em` is the font
/// size and `whole` what a percentage is taken of.
pub fn length_at(text: &str, em: f64, whole: f64) -> Option<(f64, &str)> {
    let (v, rest) = number(text)?;
    if let Some(rest) = rest.strip_prefix('%') {
        return Some((v / 100.0 * whole, rest));
    }
    let n = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    let by = match rest[..n].to_ascii_lowercase().as_str() {
        "" | "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "mm" => 96.0 / 25.4,
        "cm" => 96.0 / 2.54,
        "q" => 96.0 / 101.6,
        "in" => 96.0,
        "em" => em,
        "ex" | "ch" => em / 2.0,
        "rem" => 16.0,
        _ => return None,
    };
    Some((v * by, &rest[n..]))
}

/// A single length.
pub fn length(text: &str, em: f64, whole: f64) -> Option<f64> {
    let (v, rest) = length_at(text, em, whole)?;
    (rest.trim().is_empty() && v.abs() <= 1.0e7).then_some(v)
}

/// A share written as a number or in percent, from 0 to 1.
pub fn share(text: &str) -> Option<f64> {
    let (v, rest) = number(text)?;
    let v = match rest.trim() {
        "" => v,
        "%" => v / 100.0,
        _ => return None,
    };
    Some(v.clamp(0.0, 1.0))
}

/// A list of transformations such as `translate(10 5) rotate(45)`. `None` if
/// one of them is not understood.
pub fn transform(text: &str, em: f64) -> Option<Transform> {
    let mut all = Transform::IDENTITY;
    let mut rest = text.trim();
    let mut count = 0;
    while !rest.is_empty() && rest != "none" {
        count += 1;
        if count > 256 {
            return None;
        }
        let open = rest.find('(')?;
        let close = rest.find(')')?;
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let mut values: Vec<f64> = Vec::new();
        let mut inner = rest.get(open + 1..close)?.trim();
        while !inner.is_empty() {
            let (v, after) = number(inner)?;
            let n = after
                .bytes()
                .take_while(|b| b.is_ascii_alphabetic() || *b == b'%')
                .count();
            values.push(match &after[..n] {
                "" | "deg" => v,
                "rad" => v.to_degrees(),
                "grad" => v * 0.9,
                "turn" => v * 360.0,
                _ => length_at(inner, em, 0.0)?.0,
            });
            inner = after[n..].trim_start_matches([',', ' ', '\t', '\n', '\r']);
        }
        rest = rest[close + 1..].trim_start_matches([',', ' ', '\t', '\n', '\r']);
        let v = |i: usize| values.get(i).copied();
        let turn = |a: f64| Transform::rotate(Angle(a));
        let one = match (name, values.len()) {
            ("matrix", 6) => Transform {
                sx: values[0],
                ky: values[1],
                kx: values[2],
                sy: values[3],
                tx: values[4],
                ty: values[5],
            },
            ("translate", 1 | 2) => Transform::translate(values[0], v(1).unwrap_or(0.0)),
            ("translateX", 1) => Transform::translate(values[0], 0.0),
            ("translateY", 1) => Transform::translate(0.0, values[0]),
            ("scale", 1 | 2) => Transform::scale(values[0], v(1).unwrap_or(values[0])),
            ("scaleX", 1) => Transform::scale(values[0], 1.0),
            ("scaleY", 1) => Transform::scale(1.0, values[0]),
            ("rotate", 1) => turn(values[0]),
            ("rotate", 3) => Transform::translate(values[1], values[2])
                .pre_concat(turn(values[0]))
                .pre_concat(Transform::translate(-values[1], -values[2])),
            ("skewX", 1) => Transform::skew(Angle(values[0]), Angle(0.0)),
            ("skewY", 1) => Transform::skew(Angle(0.0), Angle(values[0])),
            _ => return None,
        };
        all = all.pre_concat(one);
    }
    Some(all)
}

/// A colour as CSS writes it.
pub fn color(text: &str) -> Option<Color> {
    let text = text.trim();
    if text.starts_with('#') || text.contains('(') {
        return crate::values::parse_color(text).ok();
    }
    let lower = text.to_ascii_lowercase();
    if lower == "transparent" {
        return Some(Color::Rgb(0.0, 0.0, 0.0, 0.0));
    }
    let lower = lower.replace("grey", "gray");
    NAMES
        .binary_search_by(|(n, _)| (*n).cmp(lower.as_str()))
        .ok()
        .map(|i| {
            let hex = NAMES[i].1;
            Color::rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
        })
}

/// The names of colours in CSS, sorted.
const NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_known() {
        assert!(NAMES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(color("DarkSlateGrey"), Some(Color::rgb8(0x2f, 0x4f, 0x4f)));
        assert_eq!(color(" #f00 "), Some(Color::rgb8(255, 0, 0)));
        assert_eq!(color("rgb(0, 100%, 0)"), Some(Color::rgb8(0, 255, 0)));
        assert_eq!(color("reddish"), None);
    }

    #[test]
    fn lengths_and_transformations() {
        assert_eq!(length("1in", 10.0, 0.0), Some(96.0));
        assert_eq!(length("1.5em", 10.0, 0.0), Some(15.0));
        assert_eq!(length("50%", 10.0, 80.0), Some(40.0));
        assert_eq!(length("5 5", 10.0, 80.0), None);
        assert_eq!(length("1e2", 10.0, 80.0), Some(100.0));
        assert_eq!(numbers("1,2 -3.5-4e1,"), [1.0, 2.0, -3.5, -40.0]);
        let t = transform("translate(10,20)scale(2)", 1.0).expect("known");
        assert_eq!((t.tx, t.ty, t.sx, t.sy), (10.0, 20.0, 2.0, 2.0));
        let t = transform("rotate(90 10 10)", 1.0).expect("known");
        assert!((t.apply(crate::geom::Point::new(10.0, 0.0)).x - 20.0).abs() < 1e-9);
        assert!(transform("turn(5)", 1.0).is_none() && transform("scale(", 1.0).is_none());
        assert!(transform(")(", 1.0).is_none());
    }

    #[test]
    fn rules_find_their_elements() {
        let xml = roxmltree::Document::parse(
            "<svg><g class='a b'><rect id='r'/><rect class='c'/></g></svg>",
        )
        .expect("XML");
        let of = |css: &str, id: &str| {
            let mut sheet = Sheet::default();
            sheet.add(css);
            let is = |n: &Node| n.attribute("id") == Some(id) || n.attribute("class") == Some(id);
            let node = xml.descendants().find(is).expect("an element");
            let mut out = String::new();
            sheet.of(node, |_, v| out = v.to_owned());
            out
        };
        assert_eq!(of("rect{x:1} #r{x:2} .b rect{x:3}", "r"), "2");
        assert_eq!(
            of("/* } */ @media print{rect{x:9}} g > .c, p{x:4;;y}", "c"),
            "4"
        );
        assert_eq!(
            of("@import 'a'; svg > rect{x:1} rect:first-child{x:5}", "r"),
            "5"
        );
        assert_eq!(of("rect:hover{x:1} rect[id=r]{x:6} [", "r"), "6");
        for odd in [
            "",
            "{",
            "}",
            "a{",
            "@",
            "@x{",
            "..{}",
            "a>{}",
            "é{é:é}",
            "[=]{a:b}",
        ] {
            of(odd, "r");
        }
    }
}
