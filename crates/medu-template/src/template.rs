//! Templates: data is filled into a document before the document is checked.
//!
//! This is deliberately not a programming language. There are values looked
//! up by path, a little arithmetic and comparison, a few functions over
//! lists, formats, repetition over a list, a condition and named components.
//! Nothing loops on its own, nothing recurses, and all work is counted
//! against a budget, so that a template cannot run away.
//!
//! Data is never read as a template: what a value contains is put into the
//! document as it is.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::{Deref, Range};
use std::rc::Rc;
use std::time::Instant;

use serde_json::{Map, Value};

use crate::format::{Date, Decimal, Locale};
use crate::problem::{Problem, suggest};

/// Bounds on what filling a template may cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// The most values the filled document may consist of.
    pub max_nodes: usize,
    /// The most bytes of text the filled document may hold.
    pub max_bytes: usize,
    /// The most steps spent on looking up and calculating.
    pub max_work: usize,
    /// How deep the document and the components it uses may be nested
    /// together. Each level takes room on the stack; the default is safe on
    /// a thread with 2 MB.
    pub max_depth: usize,
    /// When the work has to be done, for callers that share one deadline
    /// among all their steps. It is looked at now and then.
    pub deadline: Option<Instant>,
    /// Properties whose value may come from the data although it holds
    /// objects with a `type`, such as a list of sources. Anywhere else such an
    /// object would be an element, and data brings no elements.
    pub typed: Vec<String>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_nodes: 2_000_000,
            max_bytes: 64 * 1024 * 1024,
            max_work: 50_000_000,
            max_depth: 160,
            deadline: None,
            typed: Vec::new(),
        }
    }
}

/// The longest expression, in bytes.
const MAX_EXPR_BYTES: usize = 1000;
/// How deep an expression may be nested.
const MAX_EXPR_DEPTH: usize = 32;
/// How deep components may use components.
const MAX_COMPONENT_DEPTH: usize = 8;
/// The longest text an expression may make.
const MAX_TEXT: usize = 1024 * 1024;
/// How many problems are listed. After that many the work ends.
const MAX_PROBLEMS: usize = 100;

// What things cost in steps besides calculating, about as long as they take:
// a repetition, a condition or the use of a component, a round of a
// repetition, and reading an expression.
const DIRECTIVE_COST: usize = 20;
const ROUND_COST: usize = 10;
const READING_COST: usize = 8;

// ---------------------------------------------------------------- values

/// A value that stands in the data or the document, or one that was
/// calculated and is shared by all who use it, so that looking at it copies
/// nothing.
#[derive(Debug, Clone)]
enum Held<'a> {
    Ref(&'a Value),
    Own(Rc<Value>),
}

impl Held<'_> {
    fn into_value(self) -> Value {
        match self {
            Self::Ref(v) => v.clone(),
            Self::Own(v) => Rc::try_unwrap(v).unwrap_or_else(|v| (*v).clone()),
        }
    }
}

impl Deref for Held<'_> {
    type Target = Value;

    fn deref(&self) -> &Value {
        match self {
            Self::Ref(v) => v,
            Self::Own(v) => v,
        }
    }
}

#[derive(Debug, Clone)]
enum Val<'a> {
    Null,
    Bool(bool),
    Num(Decimal),
    Str(Cow<'a, str>),
    /// A list, an object, or a number that calculating would round or that
    /// is too large for it.
    Json(Held<'a>),
}

impl<'a> Val<'a> {
    fn from_json(v: &'a Value) -> Self {
        match v {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Number(n) => match number_of(n) {
                Some(d) if d.to_json() == *v => Self::Num(d),
                _ => Self::Json(Held::Ref(v)),
            },
            Value::String(s) => Self::Str(Cow::Borrowed(s)),
            other => Self::Json(Held::Ref(other)),
        }
    }

    fn list(items: Vec<Value>) -> Self {
        Self::Json(Held::Own(Rc::new(Value::Array(items))))
    }

    fn truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(b) => *b,
            Self::Num(n) => !n.is_zero(),
            Self::Str(s) => !s.is_empty(),
            Self::Json(v) => match &**v {
                Value::Array(a) => !a.is_empty(),
                Value::Object(o) => !o.is_empty(),
                _ => true,
            },
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Null => "nothing",
            Self::Bool(_) => "true or false",
            Self::Num(_) => "a number",
            Self::Str(_) => "text",
            Self::Json(v) if v.is_array() => "a list",
            Self::Json(v) if v.is_number() => "a number",
            Self::Json(_) => "an object",
        }
    }

    fn number(&self) -> Result<Decimal, String> {
        match self {
            Self::Num(n) => Ok(*n),
            Self::Str(s) => {
                Decimal::parse(s).ok_or_else(|| format!("\"{}\" is not a number", clip(s)))
            }
            Self::Json(v) if let Value::Number(n) = &**v => {
                number_of(n).ok_or_else(|| format!("{n} is too large to calculate with"))
            }
            other => Err(format!("expected a number, found {}", other.kind())),
        }
    }

    fn into_json(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(b),
            Self::Num(n) => n.to_json(),
            Self::Str(s) => Value::String(s.into_owned()),
            Self::Json(v) => v.into_value(),
        }
    }

    fn into_held(self) -> Held<'a> {
        match self {
            Self::Json(v) => v,
            other => Held::Own(Rc::new(other.into_json())),
        }
    }

    /// The value on its own, no longer part of what it was found in.
    fn detached(self) -> Val<'static> {
        match self {
            Self::Null => Val::Null,
            Self::Bool(b) => Val::Bool(b),
            Self::Num(n) => Val::Num(n),
            Self::Str(s) => Val::Str(Cow::Owned(s.into_owned())),
            Self::Json(v) => Val::Json(Held::Own(match v {
                Held::Ref(v) => Rc::new(v.clone()),
                Held::Own(v) => v,
            })),
        }
    }

    /// What copying the value costs in steps.
    fn weight(&self) -> usize {
        match self {
            Self::Str(s) => text_cost(s),
            Self::Json(v) => weight(v),
            _ => 1,
        }
    }
}

/// What going through a text costs in steps.
fn text_cost(s: &str) -> usize {
    1 + s.len() / 16
}

/// How much there is to a value, in steps: its parts, and its text.
fn weight(v: &Value) -> usize {
    let mut total = 0;
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        total += match v {
            Value::String(s) => text_cost(s),
            Value::Array(a) => {
                stack.extend(a);
                1
            }
            Value::Object(o) => {
                stack.extend(o.values());
                o.keys().map(|k| text_cost(k)).sum::<usize>() + 1
            }
            _ => 1,
        };
    }
    total
}

/// What it costs to go through the entries of a list and their texts.
fn list_cost(items: &[Value]) -> usize {
    let one = |v: &Value| v.as_str().map_or(1, text_cost);
    items.iter().map(one).sum()
}

fn number_of(n: &serde_json::Number) -> Option<Decimal> {
    if let Some(i) = n.as_i64() {
        Some(Decimal::from_int(i))
    } else if let Some(u) = n.as_u64() {
        Decimal::parse(&u.to_string())
    } else {
        Decimal::from_f64(n.as_f64()?).ok()
    }
}

fn clip(s: &str) -> String {
    if s.chars().count() > 40 {
        let cut: String = s.chars().take(40).collect();
        format!("{cut}...")
    } else {
        s.to_owned()
    }
}

// ----------------------------------------------------------- expressions

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(Decimal),
    Str(String),
    Ident(String),
    Op(&'static str),
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            // A point belongs to the number only if a digit follows, and not
            // in a path such as `items.1.0`, where each is a position.
            let position = out.last() == Some(&Tok::Op("."));
            if !position && i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit()
            {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let text: String = chars[start..i].iter().collect();
            let n = Decimal::parse(&text).ok_or_else(|| format!("\"{text}\" is not a number"))?;
            out.push(Tok::Num(n));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect()));
        } else if c == '\'' || c == '"' {
            let mut text = String::new();
            i += 1;
            loop {
                match chars.get(i) {
                    None => return Err("a text in quotes is not closed".into()),
                    Some(&q) if q == c => break,
                    // A quotation mark or another backslash. A letter says
                    // that a command was meant, such as \alpha of a formula.
                    Some('\\') if chars.get(i + 1).is_some_and(|c| c.is_alphanumeric()) => {
                        return Err(format!(
                            "\"\\{}\" means nothing in a text in quotes; write the backslash twice",
                            chars[i + 1]
                        ));
                    }
                    Some('\\') if i + 1 < chars.len() => {
                        text.push(chars[i + 1]);
                        i += 2;
                    }
                    Some(&other) => {
                        text.push(other);
                        i += 1;
                    }
                }
            }
            i += 1;
            out.push(Tok::Str(text));
        } else {
            let two: String = chars[i..chars.len().min(i + 2)].iter().collect();
            let op = match two.as_str() {
                "==" => "==",
                "!=" => "!=",
                "<=" => "<=",
                ">=" => ">=",
                _ => match c {
                    '+' => "+",
                    '-' => "-",
                    '*' => "*",
                    '/' => "/",
                    '<' => "<",
                    '>' => ">",
                    '(' => "(",
                    ')' => ")",
                    ',' => ",",
                    '.' => ".",
                    '|' => "|",
                    ':' => ":",
                    _ => return Err(format!("\"{c}\" has no meaning here")),
                },
            };
            i += op.len();
            out.push(Tok::Op(op));
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Key(String),
    Index(usize),
    All,
}

#[derive(Debug, Clone)]
enum Expr {
    Num(Decimal),
    Str(String),
    Bool(bool),
    Null,
    Path(Vec<Seg>),
    Call(String, Vec<Expr>),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
}

/// A format applied to a value: `| currency:EUR`.
#[derive(Debug, Clone)]
struct Filter {
    name: String,
    args: Vec<Tok>,
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn eat(&mut self, op: &str) -> bool {
        if self.peek() == Some(&Tok::Op(match_op(op))) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat_word(&mut self, word: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Ident(w)) if w == word) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        if self.depth >= MAX_EXPR_DEPTH {
            return Err("the expression is nested too deeply".into());
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.eat_word("or") {
            left = Expr::Binary("or", Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.not()?;
        while self.eat_word("and") {
            left = Expr::Binary("and", Box::new(left), Box::new(self.not()?));
        }
        Ok(left)
    }

    fn not(&mut self) -> Result<Expr, String> {
        if self.eat_word("not") {
            return self.nested(|p| Ok(Expr::Not(Box::new(p.not()?))));
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Result<Expr, String> {
        let left = self.sum()?;
        for op in ["==", "!=", "<=", ">=", "<", ">"] {
            if self.eat(op) {
                return Ok(Expr::Binary(
                    match_op(op),
                    Box::new(left),
                    Box::new(self.sum()?),
                ));
            }
        }
        Ok(left)
    }

    fn sum(&mut self) -> Result<Expr, String> {
        let mut left = self.product()?;
        loop {
            let op = if self.eat("+") {
                "+"
            } else if self.eat("-") {
                "-"
            } else {
                return Ok(left);
            };
            left = Expr::Binary(op, Box::new(left), Box::new(self.product()?));
        }
    }

    fn product(&mut self) -> Result<Expr, String> {
        let mut left = self.unary()?;
        loop {
            let op = if self.eat("*") {
                "*"
            } else if self.eat("/") {
                "/"
            } else {
                return Ok(left);
            };
            left = Expr::Binary(op, Box::new(left), Box::new(self.unary()?));
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat("-") {
            return self.nested(|p| Ok(Expr::Neg(Box::new(p.unary()?))));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let tok = self.peek().cloned();
        self.pos += 1;
        match tok {
            Some(Tok::Num(n)) => Ok(Expr::Num(n)),
            Some(Tok::Str(s)) => Ok(Expr::Str(s)),
            Some(Tok::Op("(")) => {
                let inner = self.nested(Self::or)?;
                if !self.eat(")") {
                    return Err("a bracket is not closed".into());
                }
                Ok(inner)
            }
            Some(Tok::Ident(word)) => match word.as_str() {
                "true" => Ok(Expr::Bool(true)),
                "false" => Ok(Expr::Bool(false)),
                "null" => Ok(Expr::Null),
                _ if self.eat("(") => {
                    let mut args = Vec::new();
                    if !self.eat(")") {
                        loop {
                            args.push(self.nested(Self::or)?);
                            if self.eat(")") {
                                break;
                            }
                            if !self.eat(",") {
                                return Err(format!("the arguments of {word}() are not closed"));
                            }
                            if args.len() > 8 {
                                return Err(format!("{word}() has too many arguments"));
                            }
                        }
                    }
                    Ok(Expr::Call(word, args))
                }
                _ => {
                    let mut segs = vec![Seg::Key(word)];
                    while self.eat(".") {
                        let tok = self.peek().cloned();
                        self.pos += 1;
                        match tok {
                            Some(Tok::Ident(key)) => segs.push(Seg::Key(key)),
                            Some(Tok::Op("*")) => segs.push(Seg::All),
                            Some(Tok::Num(n)) => {
                                let index = n
                                    .to_string()
                                    .parse::<usize>()
                                    .map_err(|_| "a position in a list is a whole number")?;
                                segs.push(Seg::Index(index));
                            }
                            _ => return Err("a name is missing after \".\"".into()),
                        }
                        if segs.len() > 32 {
                            return Err("the path is too long".into());
                        }
                    }
                    Ok(Expr::Path(segs))
                }
            },
            Some(Tok::Op(op)) => Err(format!("\"{op}\" is not expected here")),
            None => Err("the expression ends too early".into()),
        }
    }

    fn filters(&mut self) -> Result<Vec<Filter>, String> {
        let mut out = Vec::new();
        while self.eat("|") {
            let name = match self.peek().cloned() {
                Some(Tok::Ident(name)) => name,
                _ => return Err("the name of a format is missing after \"|\"".into()),
            };
            self.pos += 1;
            let mut args = Vec::new();
            while self.eat(":") {
                match self.peek().cloned() {
                    Some(tok @ (Tok::Num(_) | Tok::Str(_) | Tok::Ident(_))) => {
                        self.pos += 1;
                        args.push(tok);
                    }
                    _ => return Err(format!("a value is missing after \"{name}:\"")),
                }
            }
            if out.len() >= 8 {
                return Err("too many formats in a row".into());
            }
            out.push(Filter { name, args });
        }
        Ok(out)
    }
}

/// Gives an operator its `'static` spelling.
fn match_op(op: &str) -> &'static str {
    const OPS: [&str; 16] = [
        "==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "(", ")", ",", ".", "|", ":",
    ];
    OPS.iter().copied().find(|o| *o == op).unwrap_or("")
}

fn parse(src: &str) -> Result<(Expr, Vec<Filter>), String> {
    if src.len() > MAX_EXPR_BYTES {
        return Err(format!(
            "the expression is longer than {MAX_EXPR_BYTES} bytes"
        ));
    }
    let toks = tokenize(src)?;
    if toks.is_empty() {
        return Err("the expression is empty".into());
    }
    let mut p = Parser {
        toks,
        pos: 0,
        depth: 0,
    };
    let expr = p.or()?;
    let filters = p.filters()?;
    match p.peek() {
        None => Ok((expr, filters)),
        Some(Tok::Ident(w)) => Err(format!("\"{w}\" is not expected here")),
        Some(Tok::Op(o)) => Err(format!("\"{o}\" is not expected here")),
        Some(_) => Err("a value is not expected here".into()),
    }
}

const UNCLOSED: &str = "a placeholder is opened with {{ but not closed with }}";
const WRITE_BRACES: &str =
    r#"write \{{ for two braces that are meant as text, which is "\\{{" in JSON"#;

/// A piece of a text with placeholders.
enum Piece<'s> {
    Text(&'s str),
    /// A placeholder with its place in the text, and what is inside.
    Placeholder(Range<usize>, &'s str),
    /// Where a placeholder begins that does not end.
    Unclosed(usize),
}

/// Cuts a text into its pieces.
struct Pieces<'s> {
    text: &'s str,
    at: usize,
    /// Whether two braces meant as text come next.
    braces: bool,
}

impl<'s> Pieces<'s> {
    fn of(text: &'s str) -> Self {
        Self {
            text,
            at: 0,
            braces: false,
        }
    }
}

impl<'s> Iterator for Pieces<'s> {
    type Item = Piece<'s>;

    fn next(&mut self) -> Option<Piece<'s>> {
        let rest = &self.text[self.at..];
        if rest.is_empty() {
            return None;
        }
        if self.braces {
            self.braces = false;
            self.at += 2;
            return Some(Piece::Text(&rest[..2]));
        }
        match rest.find("{{") {
            None => {
                self.at = self.text.len();
                Some(Piece::Text(rest))
            }
            Some(0) => match rest.find("}}") {
                None => {
                    let from = self.at;
                    self.at = self.text.len();
                    Some(Piece::Unclosed(from))
                }
                Some(end) => {
                    let from = self.at;
                    self.at += end + 2;
                    Some(Piece::Placeholder(from..self.at, &rest[2..end]))
                }
            },
            Some(open) => {
                // `\{{` is two braces, not a placeholder. Of several
                // backslashes each two belong together, as in a formula,
                // where `\\` ends a line.
                let slashes = rest[..open].bytes().rev().take_while(|b| *b == b'\\');
                self.braces = slashes.count() % 2 == 1;
                self.at += open;
                let end = open - usize::from(self.braces);
                Some(Piece::Text(&rest[..end]))
            }
        }
    }
}

/// A placeholder found in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    /// Where it stands in the text, in bytes, with its braces.
    pub range: Range<usize>,
    /// What stands between the braces.
    pub expression: String,
    /// The paths of the values it uses, such as `items.*.price`, each once.
    pub paths: Vec<String>,
    /// The names of the formats it applies, in their order.
    pub formats: Vec<String>,
    /// Why it cannot be read, if so. It then has no paths and no formats.
    pub problem: Option<String>,
}

/// Lists the placeholders of a text without looking for their values.
pub fn placeholders(text: &str) -> Vec<Placeholder> {
    let mut out = Vec::new();
    for piece in Pieces::of(text) {
        let (range, inner, read) = match piece {
            Piece::Text(_) => continue,
            Piece::Unclosed(from) => (from..text.len(), &text[from + 2..], Err(UNCLOSED.into())),
            Piece::Placeholder(range, inner) => (range, inner, parse(inner)),
        };
        let mut found = Placeholder {
            range,
            expression: inner.trim().to_owned(),
            paths: Vec::new(),
            formats: Vec::new(),
            problem: None,
        };
        match read {
            Ok((expr, filters)) => {
                paths(&expr, &mut |segs| {
                    let path = written(segs);
                    if !found.paths.contains(&path) {
                        found.paths.push(path);
                    }
                });
                found.formats = filters.into_iter().map(|f| f.name).collect();
            }
            Err(why) => found.problem = Some(why),
        }
        out.push(found);
    }
    out
}

/// Calls `f` with every path in an expression.
fn paths(expr: &Expr, f: &mut impl FnMut(&[Seg])) {
    match expr {
        Expr::Path(segs) => f(segs),
        Expr::Call(_, args) => args.iter().for_each(|a| paths(a, f)),
        Expr::Not(inner) | Expr::Neg(inner) => paths(inner, f),
        Expr::Binary(_, a, b) => {
            paths(a, f);
            paths(b, f);
        }
        _ => {}
    }
}

/// Whether an expression asks every entry of a list for a part of it.
fn of_every(expr: &Expr) -> bool {
    matches!(expr, Expr::Path(segs) if segs.contains(&Seg::All) && segs.last() != Some(&Seg::All))
}

/// A path as it is written in an expression.
fn written(segs: &[Seg]) -> String {
    let parts: Vec<String> = segs
        .iter()
        .map(|seg| match seg {
            Seg::Key(key) => key.clone(),
            Seg::Index(i) => i.to_string(),
            Seg::All => "*".to_owned(),
        })
        .collect();
    parts.join(".")
}

// -------------------------------------------------------------- expander

/// Why a value could not be found: told apart from other errors because a
/// default may stand in for it.
enum Fail {
    Missing(String, Option<String>),
    Other(String),
    /// A limit was reached, which is reported already.
    Stopped,
}

impl From<String> for Fail {
    fn from(s: String) -> Self {
        Self::Other(s)
    }
}

/// A text that is about to be put in the place of a placeholder.
#[derive(Debug, Clone, Copy)]
pub struct Insertion<'i> {
    /// The name of the property the text belongs to, such as `formula`. In a
    /// list it is the property that holds the list. Empty for single texts.
    pub key: &'i str,
    /// What stands in front of it in the same text, filled in already.
    pub before: &'i str,
    /// The text itself.
    pub text: &'i str,
    /// Where in the document the text belongs: names of properties, and
    /// positions in lists. Within a component it begins with `components`.
    pub path: &'i [String],
    /// The `type` of the object the text is in.
    pub kind: Option<&'i str>,
    /// Whether the placeholder is the whole text, or the text lies inside a
    /// list or an object that comes from the data.
    pub whole: bool,
    /// Whether it is no text made from the data, but a plain number, or a text
    /// of the document itself, such as what it hands to a component.
    /// These are shown only where [`Rules::every`] asks for them.
    pub own: bool,
    /// Whether the text was put together with a text of the data, in an
    /// expression or before it was handed to a component. If the place has a
    /// language of its own, nobody can tell any more which words are whose.
    pub mixed: bool,
}

/// Looks at the texts that data puts into a document, for places that have a
/// language of their own, such as formulas. It gives back what to put in, or
/// says why the text is refused.
pub type Guard<'g> = dyn for<'i> Fn(&Insertion<'i>) -> Result<Cow<'i, str>, String> + 'g;

/// A place in a document that is being filled in.
#[derive(Debug, Clone, Copy)]
pub struct Place<'p> {
    /// The name of the property. In a list it is the property that holds the
    /// list.
    pub key: &'p str,
    /// Names of properties and positions in lists, down to this place. Within
    /// a component it begins with `components`.
    pub path: &'p [String],
    /// The `type` of the object the property belongs to.
    pub kind: Option<&'p str>,
}

/// Answers a question about a place.
pub type Asked<'q> = dyn for<'p> Fn(&Place<'p>) -> bool + 'q;

/// What a kind of document has to say about its filling.
#[derive(Clone, Copy, Default)]
pub struct Rules<'r> {
    /// Sees the texts of the data before they are put in.
    pub guard: Option<&'r Guard<'r>>,
    /// Whether texts of the document are taken as they are, because braces
    /// have a meaning of their own there, as in the source of a diagram. A text
    /// that is nothing but one placeholder is filled in all the same.
    pub raw: Option<&'r Asked<'r>>,
    /// Whether the data may put an object in here, or a list that holds
    /// objects. Without this question an object may stand anywhere, unless it
    /// has a `type`, which only the properties in [`Limits::typed`] take. A
    /// document in which objects without a `type` are elements as well has to
    /// answer it.
    pub objects: Option<&'r Asked<'r>>,
    /// Whether the guard sees everything that is put into the middle of a text
    /// here, also numbers and texts of the document itself: `x^{{n}}` with 12
    /// is another formula than one with 1. Without this question it sees only
    /// the texts of the data.
    pub every: Option<&'r Asked<'r>>,
}

/// Who made a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Maker {
    /// The document itself says what it is.
    Document,
    /// The document put it together and handed it over, and data is in it.
    /// Objects of the data have been looked at then.
    Both,
    /// It comes from the data, so it may not hold elements.
    Data,
}

/// Where a value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Origin {
    maker: Maker,
    /// Whether a text in it was put together from words of the document and
    /// of the data, where it was not known yet what it will be used for.
    mixed: bool,
}

impl Origin {
    const OWN: Self = Self {
        maker: Maker::Document,
        mixed: false,
    };
    const DATA: Self = Self {
        maker: Maker::Data,
        mixed: false,
    };
    const MIXED: Self = Self {
        maker: Maker::Both,
        mixed: true,
    };

    /// Of two values that become one.
    fn and(self, other: Self) -> Self {
        Self {
            maker: self.maker.max(other.maker),
            mixed: self.mixed || other.mixed,
        }
    }
}

/// Where data lies within a value that the document hands over: the way down
/// to it, or to the directive that holds it.
type Traces = Vec<(Vec<Seg>, Origin)>;

/// More than these are taken together, so that looking for one stays quick.
const MAX_TRACES: usize = 512;

/// What an expression gave.
struct Found<'a> {
    value: Val<'a>,
    origin: Origin,
    /// Where data lies in it.
    traces: Traces,
    /// Whether it is nothing but a number written out.
    number: bool,
}

/// What is known of a value while it is being put together.
#[derive(Default)]
struct Handing {
    at: Vec<Seg>,
    /// Whether the entries of a list with directives are being put together.
    /// Their places in it are not known before.
    shifts: bool,
    traces: Traces,
}

/// A name that is known in a part of the document.
struct Var<'a> {
    name: String,
    value: Held<'a>,
    /// Where data lies in it. One with an empty path counts for all of it.
    traces: Rc<Traces>,
    /// What it holds that was calculated and is kept in memory.
    kept: usize,
}

impl Var<'_> {
    /// Where data lies in the part that a path leads to.
    fn below(&self, rest: &[Seg]) -> Traces {
        let mut out = Traces::new();
        for (path, from) in self.traces.iter() {
            let same = |(seg, at): (&Seg, &Seg)| match (seg, at) {
                (Seg::Key(a), Seg::Key(b)) => a == b,
                (Seg::Index(a), Seg::Index(b)) => a == b,
                _ => true,
            };
            if rest.iter().zip(path).all(same) {
                // The parts of every entry are a list of their own.
                let left = if rest.contains(&Seg::All) {
                    &[]
                } else {
                    path.get(rest.len()..).unwrap_or_default()
                };
                out.push((left.to_vec(), *from));
            }
        }
        out
    }

    /// Where the part comes from that a path leads to.
    fn origin(&self, rest: &[Seg]) -> Origin {
        together(&self.below(rest))
    }
}

/// Where a value comes from, taken as one.
fn together(traces: &Traces) -> Origin {
    traces.iter().fold(Origin::OWN, |all, t| all.and(t.1))
}

/// The traces of a value that comes from one place as a whole.
fn whole(origin: Origin) -> Traces {
    if origin == Origin::OWN {
        Vec::new()
    } else {
        vec![(Vec::new(), origin)]
    }
}

struct Expander<'a> {
    data: &'a Value,
    /// The values among the data that were calculated by joining texts.
    joined: &'a BTreeSet<String>,
    /// Whether the expression at hand joined a text of the data with another.
    joining: bool,
    components: Option<&'a Map<String, Value>>,
    locale: Locale,
    limits: &'a Limits,
    scope: Vec<Var<'a>>,
    /// Where the innermost component's variables begin: outer loop
    /// variables are not visible inside a component.
    scope_floor: usize,
    using: Vec<String>,
    nodes: usize,
    bytes: usize,
    work: usize,
    /// How much the calculated values that have a name hold together.
    kept: usize,
    /// How often work was counted.
    ticks: u32,
    depth: usize,
    /// Where the caller's text stands, in front of the path.
    base: &'a str,
    path: Vec<String>,
    problems: Vec<Problem>,
    stopped: bool,
    rules: Rules<'a>,
    /// The type of the object that is being filled in.
    kind: Option<&'a str>,
    /// Above zero where a value that is missing is no problem.
    quiet: usize,
    /// Whether one placeholder alone is a text like any other.
    flat: bool,
    /// Whether texts are being handed to a component, so that it is not known
    /// yet where they will stand.
    handing: bool,
    /// What is being put together to be handed over.
    handed: Option<Handing>,
}

impl<'a> Expander<'a> {
    fn new(
        data: &'a Value,
        joined: &'a BTreeSet<String>,
        locale: Locale,
        limits: &'a Limits,
    ) -> Self {
        Self {
            data,
            joined,
            joining: false,
            components: None,
            locale,
            limits,
            scope: Vec::new(),
            scope_floor: 0,
            using: Vec::new(),
            nodes: 0,
            bytes: 0,
            work: 0,
            kept: 0,
            ticks: 0,
            depth: 0,
            base: "",
            path: Vec::new(),
            problems: Vec::new(),
            stopped: false,
            rules: Rules::default(),
            kind: None,
            quiet: 0,
            flat: false,
            handing: false,
            handed: None,
        }
    }

    fn error(&mut self, message: impl Into<String>, hint: Option<String>) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(Problem {
                path: self.pointer(),
                message: message.into(),
                hint,
            });
        } else {
            self.stopped = true;
        }
    }

    fn pointer(&self) -> String {
        let mut out = self.base.to_owned();
        for part in &self.path {
            out.push('/');
            out.push_str(&escaped(part));
        }
        out
    }

    fn at<T>(&mut self, key: &str, f: impl FnOnce(&mut Self) -> T) -> T {
        self.path.push(key.to_owned());
        let out = f(self);
        self.path.pop();
        out
    }

    fn stop(&mut self, message: String) {
        if !self.stopped {
            self.stopped = true;
            self.error(message, None);
        }
    }

    fn spent(&self) -> Spent {
        Spent {
            nodes: self.nodes,
            bytes: self.bytes,
            work: self.work,
        }
    }

    fn too_much_text(&mut self) {
        self.stop(format!(
            "the filled document holds more than {} bytes of text",
            self.limits.max_bytes
        ));
    }

    fn spend(&mut self, steps: usize) -> Result<(), Fail> {
        if self.stopped {
            return Err(Fail::Stopped);
        }
        self.work = self.work.saturating_add(steps);
        if self.work > self.limits.max_work {
            self.stop("the template needs too much calculation".into());
            return Err(Fail::Stopped);
        }
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks.is_multiple_of(256)
            && let Some(deadline) = self.limits.deadline
            && Instant::now() > deadline
        {
            self.stop("filling in the data took longer than allowed".into());
            return Err(Fail::Stopped);
        }
        Ok(())
    }

    /// Gives a value a name. Those that were calculated stay in memory, and
    /// together they hold no more than the filled document may.
    fn keep(&mut self, name: &str, value: Held<'a>, traces: Traces) -> Result<(), Fail> {
        let kept = match &value {
            // What others hold as well is counted there.
            Held::Own(v) if Rc::strong_count(v) == 1 => weight(v),
            _ => 0,
        };
        self.spend(kept)?;
        self.kept = self.kept.saturating_add(kept);
        self.scope.push(Var {
            name: name.to_owned(),
            value,
            traces: Rc::new(traces),
            kept,
        });
        self.check_kept()
    }

    fn check_kept(&mut self) -> Result<(), Fail> {
        if self.kept > self.limits.max_nodes {
            self.stop("the calculated values hold more than a document may".into());
            return Err(Fail::Stopped);
        }
        Ok(())
    }

    /// Takes back the names given since there were `len` of them.
    fn forget(&mut self, len: usize) {
        for var in self.scope.drain(len..) {
            self.kept = self.kept.saturating_sub(var.kept);
        }
    }

    /// Stops when the filled document has grown beyond its limits.
    fn check_size(&mut self) {
        if self.nodes > self.limits.max_nodes {
            self.stop(format!(
                "the filled document has more than {} values",
                self.limits.max_nodes
            ));
        } else if self.bytes > self.limits.max_bytes {
            self.too_much_text();
        }
    }

    /// Counts a value of the result against the budget.
    fn count(&mut self, v: &Value) {
        let mut stack = vec![v];
        while let Some(v) = stack.pop() {
            self.nodes += 1;
            match v {
                Value::String(s) => self.bytes += s.len(),
                Value::Array(a) => stack.extend(a),
                Value::Object(o) => {
                    for (k, v) in o {
                        self.bytes += k.len();
                        stack.push(v);
                    }
                }
                _ => {}
            }
            self.check_size();
            if self.stopped {
                return;
            }
        }
    }

    // ---- looking up

    /// What looking a name up among the others costs.
    fn looking(&self) -> usize {
        1 + (self.scope.len() - self.scope_floor) / 16
    }

    fn var(&self, name: &str) -> Option<&Var<'a>> {
        self.scope[self.scope_floor..]
            .iter()
            .rev()
            .find(|v| v.name == name)
    }

    /// Where the value of an expression comes from.
    fn origin(&self, expr: &Expr) -> Origin {
        let mut origin = Origin::OWN;
        paths(expr, &mut |segs| {
            if let Some(Seg::Key(name)) = segs.first() {
                let of = self.var(name).map(|v| v.origin(&segs[1..]));
                origin = origin.and(of.unwrap_or_else(|| self.of_data(name)));
            }
        });
        origin
    }

    /// Where a value comes from that is no variable.
    fn of_data(&self, name: &str) -> Origin {
        Origin {
            mixed: self.joined.contains(name),
            ..Origin::DATA
        }
    }

    /// Remembers that data is in what is being handed over.
    fn trace(&mut self, traces: &Traces) {
        let Some(handing) = &mut self.handed else {
            return;
        };
        for (below, origin) in traces {
            if *origin == Origin::OWN {
                continue;
            }
            // Objects of the data have just been looked at.
            let origin = Origin {
                maker: Maker::Both,
                ..*origin
            };
            let mut at = handing.at.clone();
            at.extend(below.iter().cloned());
            let found = (at, origin);
            if handing.traces.iter().rev().any(|t| *t == found) {
                continue;
            }
            handing.traces.push(found);
            if handing.traces.len() > MAX_TRACES {
                // First the entries of a list are taken together, then all.
                let mut fewer = Traces::new();
                for (mut path, origin) in std::mem::take(&mut handing.traces) {
                    for seg in &mut path {
                        if matches!(seg, Seg::Index(_)) {
                            *seg = Seg::All;
                        }
                    }
                    if !fewer.iter().any(|(p, o)| *p == path && *o == origin) {
                        fewer.push((path, origin));
                    }
                }
                if fewer.len() > MAX_TRACES / 2 {
                    fewer = whole(together(&fewer));
                }
                handing.traces = fewer;
            }
        }
    }

    /// Goes into a part of what is being handed over.
    fn traced<T>(&mut self, name: &str, seg: Seg, f: impl FnOnce(&mut Self) -> T) -> T {
        let named = self.handed.as_mut().is_some_and(|h| {
            let known = !(h.shifts && matches!(seg, Seg::Index(_)));
            if known {
                h.at.push(seg);
            }
            known
        });
        let out = self.at(name, f);
        if named && let Some(h) = &mut self.handed {
            h.at.pop();
        }
        out
    }

    /// Goes into a directive, or a list with one, of what is being handed over.
    /// What comes of it lies somewhere in one list.
    fn shifted<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        if let Some(h) = &mut self.handed {
            h.at.push(Seg::All);
            h.shifts = true;
        }
        let out = f(self);
        if let Some(h) = &mut self.handed {
            h.at.pop();
            h.shifts = false;
        }
        out
    }

    /// The property that is being filled in.
    fn key(&self) -> String {
        self.path
            .iter()
            .rev()
            .find(|p| !p.bytes().all(|b| b.is_ascii_digit()))
            .cloned()
            .unwrap_or_default()
    }

    /// Shows a text to the guard. `None` if it is refused.
    fn guarded(&mut self, insertion: &Insertion) -> Option<String> {
        let Some(guard) = self.rules.guard else {
            return Some(insertion.text.to_owned());
        };
        match guard(insertion) {
            Ok(text) => Some(text.into_owned()),
            Err(why) => {
                self.error(why, None);
                None
            }
        }
    }

    /// Shows the texts in a value to the guard: those inside objects, those
    /// outside of them, or both.
    fn screen(
        &mut self,
        value: &mut Value,
        key: &str,
        kind: Option<&str>,
        [inside, outside]: [bool; 2],
        mixed: bool,
    ) {
        match value {
            Value::String(text) if outside => {
                let insertion = Insertion {
                    key,
                    before: "",
                    text,
                    path: &self.path.clone(),
                    kind,
                    whole: true,
                    own: false,
                    mixed,
                };
                if let Some(safe) = self.guarded(&insertion) {
                    *text = safe;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.screen(item, key, kind, [inside, outside], mixed);
                }
            }
            Value::Object(map) if inside => {
                let kind = map.get("type").and_then(Value::as_str).map(str::to_owned);
                for (key, value) in map {
                    self.screen(value, key, kind.as_deref(), [true, true], mixed);
                }
            }
            _ => {}
        }
    }

    /// Asks about the place that is being filled in.
    fn ask(&self, question: &Asked) -> bool {
        question(&Place {
            key: &self.key(),
            path: &self.path,
            kind: self.kind,
        })
    }

    /// Whether a value of the data may become part of the document.
    fn admit(&mut self, value: &Value) -> bool {
        let refused = match self.rules.objects {
            Some(asked) => holds_object(value) && !self.ask(asked),
            None => {
                element_in(value).is_some()
                    && !self.path.iter().any(|p| self.limits.typed.contains(p))
            }
        };
        if !refused {
            return true;
        }
        let what = match element_in(value) {
            Some(kind) => format!("an element (\"type\": \"{}\")", clip(kind)),
            None => "an object, which could be an element".to_owned(),
        };
        self.error(
            format!("the data holds {what}, and data may not bring elements into a document"),
            Some("write the element in the document and put only its texts and numbers into the data, or name one part, as in {{item.name}}".into()),
        );
        false
    }

    fn root(&self, name: &str) -> Option<Held<'a>> {
        match self.var(name) {
            Some(var) => Some(var.value.clone()),
            None => self.data.get(name).map(Held::Ref),
        }
    }

    /// Looks for a name like one that does not exist, if somebody will read
    /// the hint: not where a missing value counts as false or has a default.
    fn hint(&mut self, name: &str, known: Vec<&str>) -> Result<Option<String>, Fail> {
        self.spend(known.len())?;
        Ok(suggest(name, &known))
    }

    fn known_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.scope[self.scope_floor..]
            .iter()
            .map(|v| v.name.as_str())
            .collect();
        if let Value::Object(o) = self.data {
            names.extend(o.keys().map(String::as_str));
        }
        names
    }

    fn lookup(&mut self, segs: &[Seg]) -> Result<Val<'a>, Fail> {
        let Some(Seg::Key(first)) = segs.first() else {
            return Err(Fail::Other("a path starts with a name".into()));
        };
        self.spend(self.looking())?;
        let Some(start) = self.root(first) else {
            let hint = if self.quiet == 0 {
                self.spend(self.data.as_object().map_or(0, Map::len) + self.scope.len())?;
                suggest(first, &self.known_names())
            } else {
                None
            };
            return Err(Fail::Missing(
                format!("there is no value named \"{first}\""),
                hint,
            ));
        };
        self.spend(segs.len())?;
        let found = match start {
            Held::Ref(v) => self.walk(v, &segs[1..], first)?,
            // All of it is shared, a part of it is copied out.
            Held::Own(v) if segs.len() == 1 && (v.is_array() || v.is_object()) => {
                Val::Json(Held::Own(v))
            }
            Held::Own(v) => {
                let found = self.walk(&v, &segs[1..], first)?;
                if let Val::Json(part) = &found {
                    self.spend(weight(part))?;
                }
                found.detached()
            }
        };
        // Whatever is done with a text, it is gone through once.
        if let Val::Str(s) = &found {
            self.spend(text_cost(s))?;
        }
        Ok(found)
    }

    fn walk<'v>(&mut self, mut v: &'v Value, segs: &[Seg], name: &str) -> Result<Val<'v>, Fail> {
        for (i, seg) in segs.iter().enumerate() {
            match (seg, v) {
                (Seg::Key(key), Value::Object(o)) => match o.get(key) {
                    Some(next) => v = next,
                    None => {
                        let hint = if self.quiet == 0 {
                            self.hint(key, o.keys().map(String::as_str).collect())?
                        } else {
                            None
                        };
                        return Err(Fail::Missing(format!("\"{name}\" has no \"{key}\""), hint));
                    }
                },
                (Seg::Index(index), Value::Array(a)) => match a.get(*index) {
                    Some(next) => v = next,
                    None => {
                        return Err(Fail::Missing(
                            format!(
                                "\"{name}\" has {} entries; there is no entry {index}",
                                a.len()
                            ),
                            Some("the first entry is 0".into()),
                        ));
                    }
                },
                (Seg::All, Value::Array(a)) => {
                    self.spend(a.len())?;
                    let rest = &segs[i + 1..];
                    let mut out = Vec::with_capacity(a.len().min(1024));
                    let (mut found, mut missing) = (false, None);
                    for item in a {
                        match self.walk(item, rest, name) {
                            Ok(part) => {
                                self.spend(part.weight())?;
                                found = true;
                                out.push(part.into_json());
                            }
                            // Where a value may be missing, as in a test, an
                            // entry without it says nothing about the others.
                            Err(fail @ Fail::Missing(..)) if self.quiet > 0 => {
                                missing.get_or_insert(fail);
                                out.push(Value::Null);
                            }
                            Err(fail) => return Err(fail),
                        }
                    }
                    return match missing {
                        Some(fail) if !found => Err(fail),
                        _ => Ok(Val::list(out)),
                    };
                }
                (Seg::All, _) => {
                    return Err(Fail::Other(format!(
                        "\"*\" stands for every entry of a list, but this part of \"{name}\" is not a list"
                    )));
                }
                (Seg::Key(key), _) => {
                    return Err(Fail::Missing(
                        format!("\"{name}\" has no \"{key}\": that part is not an object"),
                        None,
                    ));
                }
                (Seg::Index(_), _) => {
                    return Err(Fail::Missing(
                        format!("that part of \"{name}\" is not a list"),
                        None,
                    ));
                }
            }
        }
        Ok(Val::from_json(v))
    }

    // ---- calculating

    fn eval(&mut self, expr: &Expr) -> Result<Val<'a>, Fail> {
        self.spend(1)?;
        Ok(match expr {
            Expr::Num(n) => Val::Num(*n),
            Expr::Str(s) => Val::Str(Cow::Owned(s.clone())),
            Expr::Bool(b) => Val::Bool(*b),
            Expr::Null => Val::Null,
            Expr::Path(segs) => self.lookup(segs)?,
            Expr::Not(inner) => Val::Bool(!self.truth(inner)?),
            Expr::Neg(inner) => Val::Num(self.eval(inner)?.number()?.negated()),
            Expr::Binary(..) => self.chain(expr)?,
            Expr::Call(name, args) => self.call(name, args)?,
        })
    }

    /// Calculates `a + b + c` and the like. Such a chain is read as
    /// `(a + b) + c`, with the chain before on the left; it is gone along, not
    /// into, so that a long one needs no deep stack.
    fn chain(&mut self, expr: &Expr) -> Result<Val<'a>, Fail> {
        let mut steps: Vec<(&'static str, &Expr)> = Vec::new();
        let mut first = expr;
        while let Expr::Binary(op, left, right) = first {
            steps.push((op, right));
            first = left;
        }
        self.spend(steps.len())?;
        // Left of "and" and "or" a value that does not exist is false.
        let last = steps.iter().position(|(op, _)| matches!(*op, "and" | "or"));
        self.quiet += usize::from(last.is_some());
        let joins = steps.iter().any(|(op, _)| *op == "+");
        let mut own = !joins || self.origin(first) == Origin::OWN;
        let mut left = self.eval(first);
        while let Some((op, right)) = steps.pop() {
            if last == Some(steps.len()) {
                self.quiet -= 1;
            }
            own = own && (!joins || self.origin(right) == Origin::OWN);
            left = match (op, left) {
                (_, Err(fail @ (Fail::Other(_) | Fail::Stopped))) => Err(fail),
                ("and" | "or", left) => {
                    let truth = left.is_ok_and(|v| v.truthy());
                    if truth == (op == "or") {
                        Ok(Val::Bool(truth))
                    } else {
                        self.truth(right).map(Val::Bool)
                    }
                }
                (_, Err(missing)) => Err(missing),
                (op, Ok(left)) => self.binary(op, &left, right, own),
            };
        }
        left
    }

    /// One step of a chain: the value so far, a sign, and what follows it.
    /// `own` says that no data is in either.
    fn binary(
        &mut self,
        op: &str,
        left: &Val<'a>,
        right: &Expr,
        own: bool,
    ) -> Result<Val<'a>, Fail> {
        let right = self.eval(right)?;
        match op {
            "+" | "-" | "*" | "/" => {
                // Text can be joined with "+".
                if op == "+"
                    && let (Val::Str(x), Val::Str(y)) = (left, &right)
                {
                    if x.len() + y.len() > MAX_TEXT {
                        return Err(Fail::Other("the text gets longer than 1 MB".into()));
                    }
                    self.spend(text_cost(x) + text_cost(y))?;
                    self.joining |= !own;
                    return Ok(Val::Str(Cow::Owned(format!("{x}{y}"))));
                }
                self.arithmetic(op, left, &right)
            }
            _ => Ok(Val::Bool(compare(op, left, &right)?)),
        }
    }

    /// Calculates with two numbers, or entry by entry with lists: a list
    /// and a number, or two lists of the same length.
    fn arithmetic(&mut self, op: &str, left: &Val, right: &Val) -> Result<Val<'a>, Fail> {
        let one = |x: Decimal, y: Decimal| -> Result<Decimal, Fail> {
            match op {
                "+" => x.plus(y),
                "-" => x.minus(y),
                "*" => x.times(y),
                _ => x.over(y),
            }
            .map_err(|e| Fail::Other(e.to_string()))
        };
        fn list<'v>(v: &'v Val) -> Option<&'v [Value]> {
            match v {
                Val::Json(j) => j.as_array().map(Vec::as_slice),
                _ => None,
            }
        }
        let entry = |v: &Value| -> Result<Decimal, Fail> { Ok(Val::from_json(v).number()?) };
        let out = match (list(left), list(right)) {
            (None, None) => return Ok(Val::Num(one(left.number()?, right.number()?)?)),
            (Some(xs), None) => {
                self.spend(list_cost(xs))?;
                let y = right.number()?;
                let mut out = Vec::with_capacity(xs.len());
                for x in xs {
                    out.push(one(entry(x)?, y)?.to_json());
                }
                out
            }
            (None, Some(ys)) => {
                self.spend(list_cost(ys))?;
                let x = left.number()?;
                let mut out = Vec::with_capacity(ys.len());
                for y in ys {
                    out.push(one(x, entry(y)?)?.to_json());
                }
                out
            }
            (Some(xs), Some(ys)) => {
                if xs.len() != ys.len() {
                    return Err(Fail::Other(format!(
                        "the lists have {} and {} entries; they must be equally long",
                        xs.len(),
                        ys.len()
                    )));
                }
                self.spend(list_cost(xs) + list_cost(ys))?;
                let mut out = Vec::with_capacity(xs.len());
                for (x, y) in xs.iter().zip(ys) {
                    out.push(one(entry(x)?, entry(y)?)?.to_json());
                }
                out
            }
        };
        Ok(Val::list(out))
    }

    /// The truth of an expression; a value that does not exist is false.
    fn truth(&mut self, expr: &Expr) -> Result<bool, Fail> {
        self.quiet += 1;
        let found = self.eval(expr);
        self.quiet -= 1;
        match found {
            Ok(v) => Ok(v.truthy()),
            Err(Fail::Missing(..)) => Ok(false),
            Err(other) => Err(other),
        }
    }

    fn numbers(&mut self, name: &str, args: &[Expr]) -> Result<Vec<Decimal>, Fail> {
        let mut out = Vec::new();
        for arg in args {
            match self.eval(arg)? {
                Val::Json(list) => match &*list {
                    Value::Array(items) => {
                        self.spend(list_cost(items))?;
                        for item in items {
                            // Entries without a value do not count.
                            if !item.is_null() {
                                out.push(Val::from_json(item).number()?);
                            }
                        }
                    }
                    Value::Number(_) => out.push(Val::Json(list).number()?),
                    _ => {
                        return Err(Fail::Other(format!(
                            "{name}() needs numbers or a list of numbers"
                        )));
                    }
                },
                Val::Null => {}
                other => out.push(other.number()?),
            }
        }
        Ok(out)
    }

    fn call(&mut self, name: &str, args: &[Expr]) -> Result<Val<'a>, Fail> {
        let math = |e: crate::format::MathError| Fail::Other(e.to_string());
        match name {
            "sum" | "avg" | "min" | "max" => {
                let numbers = self.numbers(name, args)?;
                let mut acc: Option<Decimal> = None;
                for n in &numbers {
                    acc = Some(match (name, acc) {
                        (_, None) => *n,
                        ("sum" | "avg", Some(a)) => a.plus(*n).map_err(math)?,
                        ("min", Some(a)) => {
                            if n.cmp_value(&a) == Some(std::cmp::Ordering::Less) {
                                *n
                            } else {
                                a
                            }
                        }
                        (_, Some(a)) => {
                            if n.cmp_value(&a) == Some(std::cmp::Ordering::Greater) {
                                *n
                            } else {
                                a
                            }
                        }
                    });
                }
                Ok(match (name, acc) {
                    ("sum", None) => Val::Num(Decimal::ZERO),
                    (_, None) => Val::Null,
                    ("avg", Some(total)) => {
                        let count = Decimal::from_int(i64::try_from(numbers.len()).unwrap_or(1));
                        Val::Num(total.over(count).map_err(math)?)
                    }
                    (_, Some(v)) => Val::Num(v),
                })
            }
            "count" => {
                let [arg] = args else {
                    return Err(Fail::Other("count() takes one list".into()));
                };
                self.quiet += 1;
                let found = self.eval(arg);
                self.quiet -= 1;
                let n = match found {
                    Ok(Val::Json(v)) => match &*v {
                        // The number of those that have one.
                        Value::Array(a) if of_every(arg) => {
                            a.iter().filter(|v| !v.is_null()).count()
                        }
                        Value::Array(a) => a.len(),
                        Value::Object(o) => o.len(),
                        _ => 0,
                    },
                    Ok(Val::Str(s)) => s.chars().count(),
                    Ok(Val::Null) | Err(Fail::Missing(..)) => 0,
                    Ok(other) => {
                        return Err(Fail::Other(format!(
                            "count() needs a list, found {}",
                            other.kind()
                        )));
                    }
                    Err(e) => return Err(e),
                };
                Ok(Val::Num(Decimal::from_int(
                    i64::try_from(n).unwrap_or(i64::MAX),
                )))
            }
            "round" => {
                let (value, places) = match args {
                    [v] => (self.eval(v)?, 0),
                    [v, p] => {
                        let places = self.eval(p)?.number()?.to_f64();
                        if !(0.0..=12.0).contains(&places) {
                            return Err(Fail::Other("round() takes 0 to 12 places".into()));
                        }
                        (self.eval(v)?, places as u32)
                    }
                    _ => return Err(Fail::Other("round() takes a number and places".into())),
                };
                if let Val::Json(list) = &value
                    && let Value::Array(items) = &**list
                {
                    self.spend(list_cost(items))?;
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        out.push(Val::from_json(item).number()?.round(places).to_json());
                    }
                    return Ok(Val::list(out));
                }
                Ok(Val::Num(value.number()?.round(places)))
            }
            "abs" => {
                let [arg] = args else {
                    return Err(Fail::Other("abs() takes one number".into()));
                };
                let n = self.eval(arg)?.number()?;
                Ok(Val::Num(if n.is_negative() { n.negated() } else { n }))
            }
            "join" => {
                let (list, sep) = match args {
                    [l] => (self.eval(l)?, ", ".to_owned()),
                    [l, s] => {
                        let sep = match self.eval(s)? {
                            Val::Str(s) => s.into_owned(),
                            _ => return Err(Fail::Other("join() separates with a text".into())),
                        };
                        (self.eval(l)?, sep)
                    }
                    _ => return Err(Fail::Other("join() takes a list and a separator".into())),
                };
                let Val::Json(list) = list else {
                    return Err(Fail::Other("join() needs a list".into()));
                };
                let Value::Array(items) = &*list else {
                    return Err(Fail::Other("join() needs a list".into()));
                };
                self.spend(list_cost(items))?;
                // Numbers cannot be more than they seem.
                let texts = items.iter().any(Value::is_string);
                let of_data = |e: &Expr| self.origin(e) != Origin::OWN;
                let joining = texts && of_data(&args[0]) || args.get(1).is_some_and(of_data);
                self.joining |= joining;
                let mut out = String::new();
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(&sep);
                    }
                    out.push_str(&self.display(&Val::from_json(item))?);
                    if out.len() > MAX_TEXT {
                        return Err(Fail::Other("join() gives more than 1 MB of text".into()));
                    }
                }
                self.spend(text_cost(&out))?;
                Ok(Val::Str(Cow::Owned(out)))
            }
            other => Err(Fail::Other(format!(
                "there is no function {other}(){}",
                suggest(
                    other,
                    &["sum", "avg", "min", "max", "count", "round", "abs", "join"]
                )
                .map_or(String::new(), |h| format!("; {h}"))
            ))),
        }
    }

    /// A value as text in a sentence.
    fn display(&self, v: &Val) -> Result<String, Fail> {
        Ok(match v {
            Val::Null => String::new(),
            Val::Bool(b) => b.to_string(),
            Val::Num(n) => n.to_string(),
            Val::Str(s) => s.to_string(),
            Val::Json(v) if let Value::Number(n) = &**v => match number_of(n) {
                Some(n) => n.to_string(),
                // As it was written.
                None => n.to_string(),
            },
            Val::Json(_) => {
                return Err(Fail::Other(format!(
                    "{} cannot stand in a text; use join() for a list, or name one of its parts",
                    v.kind()
                )));
            }
        })
    }

    /// The currency a word after `currency:` stands for, if it is not a code
    /// itself but the name of a value that holds one.
    fn named_currency(&self, word: &str) -> Option<String> {
        if word.len() == 3 && word.bytes().all(|b| b.is_ascii_uppercase()) {
            return None;
        }
        let value = self.root(word)?;
        let code = value.as_str()?;
        Locale::is_currency(code).then(|| code.to_owned())
    }

    /// Applies a format. `absent` says that a value may be missing: what does
    /// not exist then stays that, so that a default can stand in for it.
    fn filter(&mut self, value: Val<'a>, filter: &Filter, absent: bool) -> Result<Val<'a>, Fail> {
        let arg_number = |i: usize| -> Result<Option<u32>, Fail> {
            match filter.args.get(i) {
                None => Ok(None),
                Some(Tok::Num(n)) => {
                    let places = n.to_f64();
                    if (0.0..=12.0).contains(&places) && places.fract() == 0.0 {
                        Ok(Some(places as u32))
                    } else {
                        Err(Fail::Other(format!(
                            "{} takes 0 to 12 decimal places",
                            filter.name
                        )))
                    }
                }
                Some(_) => Err(Fail::Other(format!(
                    "{} takes a number of decimal places",
                    filter.name
                ))),
            }
        };
        let arg_text = |i: usize| -> Option<String> {
            match filter.args.get(i) {
                Some(Tok::Str(s) | Tok::Ident(s)) => Some(s.clone()),
                Some(Tok::Num(n)) => Some(n.to_string()),
                _ => None,
            }
        };
        let text = |s: String| Val::Str(Cow::Owned(s));
        let takes = match filter.name.as_str() {
            "upper" | "lower" => 0,
            "currency" => 2,
            _ => 1,
        };
        if filter.args.len() > takes {
            return Err(Fail::Other(format!(
                "{} takes {}",
                filter.name,
                [
                    "nothing after it",
                    "one value after it",
                    "two values after it"
                ][takes]
            )));
        }
        let empty = matches!(&value, Val::Null) || matches!(&value, Val::Str(s) if s.is_empty());
        if absent
            && empty
            && matches!(
                filter.name.as_str(),
                "number" | "currency" | "percent" | "date"
            )
        {
            return Ok(value);
        }
        Ok(match filter.name.as_str() {
            "default" => {
                if matches!(value, Val::Null) || matches!(&value, Val::Str(s) if s.is_empty()) {
                    match filter.args.first() {
                        Some(Tok::Num(n)) => Val::Num(*n),
                        Some(Tok::Str(s) | Tok::Ident(s)) => text(s.clone()),
                        _ => text(String::new()),
                    }
                } else {
                    value
                }
            }
            "number" => {
                let n = value.number()?;
                text(match arg_number(0)? {
                    Some(places) => self.locale.number(n, places),
                    None => self.locale.number_auto(n, 6),
                })
            }
            "currency" => {
                let n = value.number()?;
                let named = match filter.args.first() {
                    Some(Tok::Ident(word)) => self.named_currency(word),
                    _ => None,
                };
                let Some(code) = named.or_else(|| arg_text(0)) else {
                    return Err(Fail::Other(
                        "currency needs a code, as in \"| currency:EUR\"".into(),
                    ));
                };
                if !Locale::is_currency(&code) {
                    return Err(Fail::Other(format!(
                        "\"{}\" is not a currency; write its code, as in \"| currency:EUR\"",
                        clip(&code)
                    )));
                }
                let places = match filter.args.get(1) {
                    Some(Tok::Ident(word)) if word == "auto" => {
                        Some(n.round(6).places().max(Locale::currency_places(&code)))
                    }
                    _ => arg_number(1)?,
                };
                text(self.locale.currency(n, &code, places))
            }
            "percent" => {
                let n = value.number()?;
                let written = match arg_number(0)? {
                    Some(places) => self.locale.percent(n, places),
                    None => self.locale.percent_auto(n),
                };
                text(written.map_err(|e| e.to_string())?)
            }
            "date" => {
                let Val::Str(raw) = &value else {
                    return Err(Fail::Other(format!(
                        "date needs a date such as \"2026-12-18\", found {}",
                        value.kind()
                    )));
                };
                let Some(date) = Date::parse(raw) else {
                    return Err(Fail::Other(format!(
                        "\"{}\" is not a date; write it as \"2026-12-18\"",
                        clip(raw)
                    )));
                };
                let style = arg_text(0).unwrap_or_else(|| "long".into());
                if !Locale::is_date_style(&style) {
                    return Err(Fail::Other(format!(
                        "there is no way to write a date named \"{}\"; there are short, medium, long, full, iso, and patterns such as 'DD.MM.YYYY'",
                        clip(&style)
                    )));
                }
                text(self.locale.date(date, &style))
            }
            "upper" => text(self.display(&value)?.to_uppercase()),
            "lower" => text(self.display(&value)?.to_lowercase()),
            other => {
                return Err(Fail::Other(format!(
                    "there is no format \"{other}\"{}",
                    suggest(
                        other,
                        &[
                            "number", "currency", "percent", "date", "upper", "lower", "default"
                        ]
                    )
                    .map_or(String::new(), |h| format!("; {h}"))
                )));
            }
        })
    }

    /// Evaluates `expr | filters` as written between `{{` and `}}`, and says
    /// where the value comes from.
    fn evaluate(&mut self, src: &str) -> Result<Found<'a>, Fail> {
        self.spend(READING_COST + src.len() / 4)?;
        let (expr, filters) = parse(src)?;
        // A value that is only handed on keeps what is known of its parts.
        let traces = match &expr {
            Expr::Path(segs) if filters.is_empty() => match segs.first() {
                Some(Seg::Key(name)) => self.var(name).map(|v| v.below(&segs[1..])),
                _ => None,
            },
            _ => None,
        };
        self.spend(traces.as_ref().map_or(0, Vec::len))?;
        let mut origin = self.origin(&expr);
        for filter in &filters {
            // The sign of a currency may come from the data as well.
            if let ("currency", Some(Tok::Ident(word))) = (&*filter.name, filter.args.first())
                && self.named_currency(word).is_some()
            {
                let of = self.var(word).map(|v| v.origin(&[]));
                origin = origin.and(of.unwrap_or_else(|| self.of_data(word)));
            }
        }
        let has_default = filters.iter().any(|f| f.name == "default");
        self.quiet += usize::from(has_default);
        self.joining = false;
        let found = self.eval(&expr);
        self.quiet -= usize::from(has_default);
        let mut value = match found {
            Ok(v) => v,
            // A default stands in for a value that does not exist.
            Err(Fail::Missing(..)) if has_default => Val::Null,
            Err(e) => return Err(e),
        };
        for filter in &filters {
            value = self.filter(value, filter, has_default)?;
        }
        let number = filters.iter().any(|f| f.name == "number");
        origin.mixed |= self.joining;
        // Of several texts together a number can be calculated, or a test.
        origin.mixed &= matches!(value, Val::Str(_) | Val::Json(_)) && !number;
        Ok(Found {
            value,
            origin,
            traces: traces.unwrap_or_else(|| whole(origin)),
            number,
        })
    }

    fn report(&mut self, fail: Fail) {
        match fail {
            Fail::Missing(message, hint) => {
                let hint = hint
                    .or_else(|| Some("add \"| default:''\" if the value may be absent".to_owned()));
                self.error(message, hint);
            }
            Fail::Other(message) => self.error(message, None),
            Fail::Stopped => {}
        }
    }

    // ---- filling in

    fn string(&mut self, s: &str) -> Value {
        if !s.contains("{{") {
            return Value::String(s.to_owned());
        }
        let mut out = String::new();
        for piece in Pieces::of(s) {
            match piece {
                Piece::Text(text) => out.push_str(text),
                Piece::Unclosed(_) => {
                    self.error(UNCLOSED, Some(WRITE_BRACES.into()));
                    return Value::String(out);
                }
                // One placeholder and nothing else, not even a space, keeps
                // the kind of its value: a number stays a number, a list a
                // list.
                Piece::Placeholder(range, inner) if range == (0..s.len()) && !self.flat => {
                    return match self.evaluate(inner) {
                        Ok(Found {
                            value,
                            origin,
                            traces,
                            ..
                        }) => {
                            if let Val::Json(found) = &value
                                && (self.spend(weight(found)).is_err()
                                    || origin.maker == Maker::Data && !self.admit(found))
                            {
                                return Value::Null;
                            }
                            let mut value = value.into_json();
                            self.trace(&traces);
                            if self.rules.guard.is_some() && origin != Origin::OWN {
                                let key = self.key();
                                let inside = origin.maker == Maker::Data;
                                let parts = [inside, !self.handing];
                                self.screen(&mut value, &key, self.kind, parts, origin.mixed);
                            }
                            value
                        }
                        Err(fail) => {
                            self.report(fail);
                            Value::Null
                        }
                    };
                }
                Piece::Placeholder(_, inner) => {
                    let found = self.evaluate(inner).and_then(|found| {
                        let (value, origin) = (found.value, found.origin);
                        // Only a text can be more than it seems.
                        let own = origin == Origin::OWN || !matches!(value, Val::Str(_));
                        if !own && !found.number {
                            self.trace(&whole(Origin::MIXED));
                        }
                        Ok((self.display(&value)?, own, origin.mixed))
                    });
                    match found {
                        Ok((text, true, _))
                            if self.handing
                                || self.rules.guard.is_none()
                                || !self.rules.every.is_some_and(|every| self.ask(every)) =>
                        {
                            out.push_str(&text);
                        }
                        Ok((text, false, _)) if self.handing => out.push_str(&text),
                        Ok((text, own, mixed)) => {
                            let insertion = Insertion {
                                key: &self.key(),
                                before: &out,
                                text: &text,
                                path: &self.path.clone(),
                                kind: self.kind,
                                whole: false,
                                own,
                                mixed,
                            };
                            if let Some(safe) = self.guarded(&insertion) {
                                out.push_str(&safe);
                            }
                        }
                        Err(fail) => self.report(fail),
                    }
                }
            }
            if out.len() > self.limits.max_bytes.saturating_sub(self.bytes) {
                self.too_much_text();
                return Value::Null;
            }
        }
        Value::String(out)
    }

    /// Fills a value that is handed to a component. One that is a single
    /// placeholder is no part of the document yet, so it may hold anything;
    /// where it comes from is remembered.
    fn handed(&mut self, v: &'a Value) -> (Held<'a>, Traces) {
        if let Value::String(s) = v
            && let Some(Piece::Placeholder(range, inner)) = Pieces::of(s).next()
            && range == (0..s.len())
        {
            return match self.evaluate(inner) {
                Ok(found) => (found.value.into_held(), found.traces),
                Err(fail) => {
                    self.report(fail);
                    (Held::Ref(&Value::Null), Vec::new())
                }
            };
        }
        let handing = std::mem::replace(&mut self.handing, true);
        let outer = self.handed.replace(Handing::default());
        let value = self.value(v);
        self.handing = handing;
        let traces = std::mem::replace(&mut self.handed, outer)
            .map(|h| h.traces)
            .unwrap_or_default();
        // What is put together here may be a part of something larger.
        self.trace(&whole(together(&traces)));
        (Held::Own(Rc::new(value)), traces)
    }

    fn value(&mut self, v: &'a Value) -> Value {
        if self.stopped {
            return Value::Null;
        }
        if self.depth >= self.limits.max_depth {
            self.stop("the document is nested too deeply".into());
            return Value::Null;
        }
        if self.spend(1).is_err() {
            return Value::Null;
        }
        self.depth += 1;
        let shifts = self.handed.as_mut().map(|h| std::mem::take(&mut h.shifts));
        let out = match v {
            Value::String(s) => {
                let out = match self.rules.raw {
                    Some(raw) if s.contains("{{") && !is_lone(s) && self.ask(raw) => v.clone(),
                    _ => self.string(s),
                };
                self.count(&out);
                out
            }
            Value::Array(items) => {
                self.nodes += 1;
                let shifts = items
                    .iter()
                    .any(|i| i.as_object().is_some_and(is_directive));
                Value::Array(if shifts {
                    self.shifted(|e| e.items(items))
                } else {
                    self.items(items)
                })
            }
            Value::Object(map) if is_directive(map) => {
                // A directive that is not inside a list gives a list.
                let mut out = Vec::new();
                self.shifted(|e| e.directive(map, &mut out));
                self.nodes += 1;
                Value::Array(out)
            }
            Value::Object(map) => {
                self.nodes += 1;
                let mut out = Map::new();
                // From here on the property is known.
                let handing = std::mem::replace(&mut self.handing, false);
                let kind = map.get("type").and_then(Value::as_str);
                let kind = std::mem::replace(&mut self.kind, kind);
                for (key, value) in map {
                    self.bytes += key.len();
                    self.check_size();
                    if self.stopped {
                        break;
                    }
                    let seg = Seg::Key(key.clone());
                    let filled = self.traced(key, seg, |e| e.value(value));
                    out.insert(key.clone(), filled);
                }
                self.kind = kind;
                self.handing = handing;
                Value::Object(out)
            }
            other => {
                self.nodes += 1;
                other.clone()
            }
        };
        if let (Some(h), Some(shifts)) = (&mut self.handed, shifts) {
            h.shifts = shifts;
        }
        self.depth -= 1;
        self.check_size();
        out
    }

    fn items(&mut self, items: &'a [Value]) -> Vec<Value> {
        let mut out = Vec::with_capacity(items.len().min(4096));
        for (i, item) in items.iter().enumerate() {
            if self.stopped {
                break;
            }
            self.traced(&i.to_string(), Seg::Index(i), |e| match item {
                Value::Object(map) if is_directive(map) => e.directive(map, &mut out),
                other => {
                    let filled = e.value(other);
                    out.push(filled);
                }
            });
        }
        out
    }

    /// The content of a directive as a list, whatever way it was written.
    fn body(&mut self, key: &str, v: Option<&'a Value>, out: &mut Vec<Value>) {
        match v {
            None | Some(Value::Null) => {}
            Some(Value::Array(items)) => {
                let filled = self.at(key, |e| e.items(items));
                out.extend(filled);
            }
            Some(other) => {
                let filled = self.at(key, |e| e.value(other));
                out.push(filled);
            }
        }
    }

    fn directive(&mut self, map: &'a Map<String, Value>, out: &mut Vec<Value>) {
        // Those that give nothing cost as well.
        if self.spend(DIRECTIVE_COST).is_err() {
            return;
        }
        if self.depth >= self.limits.max_depth {
            self.stop("the document is nested too deeply".into());
            return;
        }
        self.depth += 1;
        match map.get("type").and_then(Value::as_str) {
            Some("each") => self.each(map, out),
            Some("if") => self.condition(map, out),
            _ => self.component(map, out),
        }
        self.depth -= 1;
    }

    fn known_keys(&mut self, map: &Map<String, Value>, allowed: &[&str]) {
        for key in map.keys() {
            if key != "type" && !allowed.contains(&key.as_str()) {
                let hint = suggest(key, allowed);
                self.at(key, |e| {
                    e.error(
                        format!(
                            "unknown property \"{key}\" (allowed: {})",
                            allowed.join(", ")
                        ),
                        hint,
                    );
                });
            }
        }
    }

    fn each(&mut self, map: &'a Map<String, Value>, out: &mut Vec<Value>) {
        self.known_keys(map, &["in", "as", "index", "let", "content", "empty"]);
        let lets: Vec<(&'a String, &'a String)> = match map.get("let") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Object(o)) if o.len() <= MAX_LETS => {
                let mut lets = Vec::new();
                for (key, value) in o {
                    match value {
                        Value::String(expr) if is_name(key) => lets.push((key, expr)),
                        _ => {
                            self.at("let", |e| {
                                e.at(key, |e| {
                                    e.error(
                                        "a value in \"let\" is a name with an expression",
                                        None,
                                    );
                                });
                            });
                            return;
                        }
                    }
                }
                // To put them in order they are all read.
                let reading = lets
                    .iter()
                    .map(|(_, e)| READING_COST + e.len())
                    .sum::<usize>();
                if self.spend(reading + lets.len() * lets.len()).is_err() {
                    return;
                }
                match order_lets(&lets) {
                    Ok(ordered) => ordered,
                    Err(name) => {
                        self.at("let", |e| {
                            e.error(format!("\"{name}\" is calculated from itself"), None);
                        });
                        return;
                    }
                }
            }
            Some(_) => {
                self.at("let", |e| {
                    e.error(
                        format!("\"let\" is an object of at most {MAX_LETS} named expressions"),
                        None,
                    );
                });
                return;
            }
        };
        let Some(Value::String(source)) = map.get("in") else {
            self.error(
                "\"each\" needs \"in\": the list to go through",
                Some("for example \"in\": \"items\"".into()),
            );
            return;
        };
        let name = match map.get("as") {
            None => "item",
            Some(Value::String(name)) if is_name(name) => name.as_str(),
            Some(_) => {
                self.at("as", |e| {
                    e.error("\"as\" is a name of letters, digits and _", None);
                });
                return;
            }
        };
        let index = match map.get("index") {
            None => None,
            Some(Value::String(name)) if is_name(name) => Some(name.as_str()),
            Some(_) => {
                self.at("index", |e| {
                    e.error("\"index\" is a name of letters, digits and _", None);
                });
                return;
            }
        };
        let Found {
            value: list,
            traces,
            ..
        } = match self.at("in", |e| e.evaluate(source)) {
            Ok(found) => found,
            Err(fail) => {
                self.at("in", |e| e.report(fail));
                return;
            }
        };
        let count = match &list {
            Val::Json(v) if let Value::Array(items) = &**v => items.len(),
            Val::Null => 0,
            Val::Str(text) if text.is_empty() => 0,
            other => {
                let kind = other.kind();
                self.at("in", |e| {
                    e.error(format!("\"each\" goes through a list, found {kind}"), None);
                });
                return;
            }
        };
        if count == 0 {
            self.body("empty", map.get("empty"), out);
            return;
        }
        // What is known of the list, to be asked for its entries.
        let known = Var {
            name: String::new(),
            value: Held::Ref(&Value::Null),
            traces: Rc::new(traces),
            kept: 0,
        };
        for i in 0..count {
            if self.spend(ROUND_COST + known.traces.len()).is_err() {
                return;
            }
            // An entry of a list that was calculated is copied out of it.
            let entry = match &list {
                Val::Json(Held::Ref(Value::Array(items))) => items.get(i).map(Held::Ref),
                Val::Json(Held::Own(v)) => v.get(i).map(|v| Held::Own(Rc::new(v.clone()))),
                _ => None,
            };
            let Some(entry) = entry else { return };
            let before = self.scope.len();
            let mut named = self.keep(name, entry, known.below(&[Seg::Index(i)]));
            if let Some(index) = index
                && named.is_ok()
            {
                let number = Held::Own(Rc::new(Value::from(i as u64 + 1)));
                named = self.keep(index, number, Vec::new());
            }
            if named.is_err() {
                self.forget(before);
                return;
            }
            let mut failed = false;
            for (key, expr) in &lets {
                let done = self.at("let", |e| {
                    e.at(key, |e| {
                        let found = e.evaluate(expr)?;
                        e.keep(key, found.value.into_held(), found.traces)
                    })
                });
                if let Err(fail) = done {
                    self.at("let", |e| e.at(key, |e| e.report(fail)));
                    failed = true;
                    break;
                }
            }
            if failed {
                self.forget(before);
                return;
            }
            self.body("content", map.get("content"), out);
            self.forget(before);
        }
    }

    /// Whether a test holds.
    fn holds(&mut self, test: &str) -> Result<bool, Fail> {
        self.spend(READING_COST + test.len() / 4)?;
        match parse(test)? {
            (expr, filters) if filters.is_empty() => self.truth(&expr),
            _ => Err(Fail::Other("a test takes no format".into())),
        }
    }

    fn condition(&mut self, map: &'a Map<String, Value>, out: &mut Vec<Value>) {
        self.known_keys(map, &["test", "content", "else"]);
        let Some(Value::String(test)) = map.get("test") else {
            self.error(
                "\"if\" needs \"test\": what has to be true",
                Some("for example \"test\": \"total > 1000\"".into()),
            );
            return;
        };
        let truth = self.at("test", |e| e.holds(test));
        match truth {
            Ok(true) => self.body("content", map.get("content"), out),
            Ok(false) => self.body("else", map.get("else"), out),
            Err(fail) => self.at("test", |e| e.report(fail)),
        }
    }

    /// Runs `f` with the path of a component, where its problems are reported.
    fn path_of_component<T>(&mut self, name: &str, f: impl FnOnce(&mut Self) -> T) -> T {
        let own = vec!["components".to_owned(), name.to_owned()];
        let path = std::mem::replace(&mut self.path, own);
        let out = f(self);
        self.path = path;
        out
    }

    fn component(&mut self, map: &'a Map<String, Value>, out: &mut Vec<Value>) {
        self.known_keys(map, &["component", "with"]);
        let Some(Value::String(name)) = map.get("component") else {
            self.error(
                "\"use\" needs \"component\": the name of the component",
                None,
            );
            return;
        };
        let Some(Value::Object(component)) = self.components.and_then(|c| c.get(name)) else {
            let names: Vec<&str> = self
                .components
                .map(|c| c.keys().map(String::as_str).collect())
                .unwrap_or_default();
            let hint = suggest(name, &names);
            self.at("component", |e| {
                e.error(format!("there is no component named \"{name}\""), hint);
            });
            return;
        };
        if self.using.iter().any(|u| u == name) {
            self.error(format!("the component \"{name}\" uses itself"), None);
            return;
        }
        if self.using.len() >= MAX_COMPONENT_DEPTH {
            self.error(
                format!("components are nested more than {MAX_COMPONENT_DEPTH} deep"),
                None,
            );
            return;
        }
        let params: Option<&'a Map<String, Value>> = match component.get("params") {
            Some(Value::Object(params)) => Some(params),
            _ => None,
        };
        if params.is_some_and(|p| p.len() > MAX_PARAMS) {
            self.path_of_component(name, |e| {
                e.error(
                    format!("a component has at most {MAX_PARAMS} parameters"),
                    Some("hand over a list or an object with all of it".into()),
                );
            });
            return;
        }
        let has_param = |key: &str| params.is_some_and(|p| p.contains_key(key));
        // What the caller hands over is filled in where the caller stands.
        let mut given: Vec<(&'a String, Held<'a>, Traces)> = Vec::new();
        match map.get("with") {
            None | Some(Value::Null) => {}
            Some(Value::Object(with)) => {
                for (key, value) in with {
                    if !has_param(key) {
                        let names: Vec<&str> = params
                            .map(|p| p.keys().map(String::as_str).collect())
                            .unwrap_or_default();
                        let hint = suggest(key, &names);
                        self.at("with", |e| {
                            e.at(key, |e| {
                                e.error(
                                    format!("the component \"{name}\" has no parameter \"{key}\""),
                                    hint,
                                );
                            });
                        });
                        continue;
                    }
                    let (filled, traces) = self.at("with", |e| e.at(key, |e| e.handed(value)));
                    given.push((key, filled, traces));
                }
            }
            Some(_) => {
                self.at("with", |e| {
                    e.error("\"with\" is an object of parameters", None)
                });
                return;
            }
        }
        let floor = self.scope_floor;
        let before = self.scope.len();
        self.scope_floor = before;
        for (key, default) in params.into_iter().flatten() {
            if given.iter().any(|(name, ..)| *name == key) {
                continue;
            }
            if self.spend(weight(default)).is_err() {
                break;
            }
            // A default may use the data, as the content of the component may.
            let (value, traces) = if holds_braces(default) {
                self.path_of_component(name, |e| {
                    e.at("params", |e| e.at(key, |e| e.handed(default)))
                })
            } else {
                (Held::Ref(default), Vec::new())
            };
            given.push((key, value, traces));
        }
        for (key, value, traces) in given {
            if self.keep(key, value, traces).is_err() {
                self.forget(before);
                self.scope_floor = floor;
                return;
            }
        }
        self.using.push(name.clone());
        // Problems inside a component are reported where it is defined.
        let path = std::mem::replace(&mut self.path, vec!["components".to_owned(), name.clone()]);
        let kind = self.kind.take();
        self.body("content", component.get("content"), out);
        self.kind = kind;
        self.path = path;
        self.using.pop();
        self.forget(before);
        self.scope_floor = floor;
    }
}

/// The most parameters of a component.
const MAX_PARAMS: usize = 200;

/// The most calculated values in one `let`.
const MAX_LETS: usize = 100;

/// Puts calculated values in an order in which each one comes after those
/// it is calculated from. Gives the name of one that depends on itself.
fn order_lets<'a>(
    lets: &[(&'a String, &'a String)],
) -> Result<Vec<(&'a String, &'a String)>, String> {
    let needs: Vec<Vec<usize>> = lets
        .iter()
        .map(|(_, expr)| {
            let mut names = Vec::new();
            // An expression that cannot be read is reported when it is
            // calculated.
            if let Ok((parsed, _)) = parse(expr) {
                paths(&parsed, &mut |segs| {
                    if let Some(Seg::Key(name)) = segs.first() {
                        names.push(name.clone());
                    }
                });
            }
            lets.iter()
                .enumerate()
                .filter(|(_, (name, _))| names.iter().any(|n| n == *name))
                .map(|(i, _)| i)
                .collect()
        })
        .collect();
    let mut done = vec![false; lets.len()];
    let mut ordered = Vec::with_capacity(lets.len());
    while ordered.len() < lets.len() {
        let before = ordered.len();
        for i in 0..lets.len() {
            if !done[i] && needs[i].iter().all(|&n| done[n] && n != i) {
                done[i] = true;
                ordered.push(lets[i]);
            }
        }
        if ordered.len() == before {
            let stuck = done.iter().position(|d| !d).unwrap_or(0);
            return Err(lets[stuck].0.clone());
        }
    }
    Ok(ordered)
}

/// The kind of the first element in a value, if it holds one.
fn element_in(value: &Value) -> Option<&str> {
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(items) => stack.extend(items),
            Value::Object(map) => {
                if let Some(Value::String(kind)) = map.get("type") {
                    return Some(kind);
                }
                stack.extend(map.values());
            }
            _ => {}
        }
    }
    None
}

/// Whether a text in a value may have a placeholder.
fn holds_braces(value: &Value) -> bool {
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            Value::String(s) if s.contains("{{") => return true,
            Value::Array(items) => stack.extend(items),
            Value::Object(map) => stack.extend(map.values()),
            _ => {}
        }
    }
    false
}

/// Whether a value is or holds an object.
fn holds_object(value: &Value) -> bool {
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(items) => stack.extend(items),
            Value::Object(_) => return true,
            _ => {}
        }
    }
    false
}

/// Whether a text is one placeholder and nothing else.
fn is_lone(s: &str) -> bool {
    matches!(Pieces::of(s).next(), Some(Piece::Placeholder(range, _)) if range == (0..s.len()))
}

/// A key as it stands in a JSON Pointer.
fn escaped(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// Whether a word can name a value: letters, digits and `_`, at most 64, and no
/// digit in front.
pub fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !s.starts_with(|c: char| c.is_ascii_digit())
}

fn is_directive(map: &Map<String, Value>) -> bool {
    matches!(
        map.get("type").and_then(Value::as_str),
        Some("each" | "if" | "use")
    )
}

fn compare(op: &str, left: &Val, right: &Val) -> Result<bool, String> {
    use std::cmp::Ordering;
    let wide = |v: &Val| matches!(v, Val::Json(v) if v.is_number());
    if wide(left) || wide(right) {
        // A number that would be rounded: it is compared as it calculates.
        let plain = |v: &Val<'_>| -> Result<Val<'static>, String> {
            Ok(match v {
                Val::Json(j) if j.is_number() => Val::Num(v.number()?),
                other => other.clone().detached(),
            })
        };
        return compare(op, &plain(left)?, &plain(right)?);
    }
    let ordering = match (left, right) {
        (Val::Num(a), Val::Num(b)) => a.cmp_value(b),
        (Val::Str(a), Val::Str(b)) => Some(a.as_ref().cmp(b.as_ref())),
        (Val::Bool(a), Val::Bool(b)) => Some(a.cmp(b)),
        (Val::Null, Val::Null) => Some(Ordering::Equal),
        // A number written as text, as it comes from a table of data.
        (Val::Num(a), Val::Str(b)) => Decimal::parse(b).and_then(|b| a.cmp_value(&b)),
        (Val::Str(a), Val::Num(b)) => Decimal::parse(a).and_then(|a| a.cmp_value(b)),
        _ => None,
    };
    match (op, ordering) {
        ("==", o) => Ok(o == Some(Ordering::Equal)),
        ("!=", o) => Ok(o != Some(Ordering::Equal)),
        (_, None) => Err(format!(
            "{} and {} cannot be compared with {op}",
            left.kind(),
            right.kind()
        )),
        ("<", Some(o)) => Ok(o == Ordering::Less),
        ("<=", Some(o)) => Ok(o != Ordering::Greater),
        (">", Some(o)) => Ok(o == Ordering::Greater),
        (_, Some(o)) => Ok(o != Ordering::Less),
    }
}

/// Whether a document asks for data to be filled in.
pub fn is_template(doc: &Value) -> bool {
    ["data", "components", "let"]
        .iter()
        .any(|key| doc.get(key).is_some())
}

/// Fills the data into a document and resolves repetition, conditions and
/// components. `data` given by the caller is laid over the document's own
/// `data`, key by key. The result has no `data`, `let` and `components` left.
/// `lang` and `region` of the document choose how numbers and dates look.
///
/// # Errors
///
/// Everything that is wrong with the template, each with its place in the
/// document.
pub fn expand(doc: &Value, data: Option<&Value>, limits: &Limits) -> Result<Value, Vec<Problem>> {
    expand_by(doc, data, limits, Rules::default()).map(|(filled, _)| filled)
}

/// Like [`expand`], but shows every text that comes from the data to `guard`
/// before it is put in. Numbers, and what the document itself says, are not
/// shown. A text handed to a component is shown where the component puts it.
///
/// ```
/// use medu_template::{Limits, expand_with};
/// use serde_json::json;
///
/// let doc = json!({ "data": { "name": "a\" & b" }, "formula": "=LEN(\"{{name}}\")" });
/// let filled = expand_with(&doc, None, &Limits::default(), &|at| match at.key {
///     "formula" if at.before.matches('"').count() % 2 == 1 => Ok(at.text.replace('"', "\"\"").into()),
///     "formula" => Err("a text from the data stands in a formula only in quotes".into()),
///     _ => Ok(at.text.into()),
/// });
/// assert_eq!(filled.expect("sound")["formula"], "=LEN(\"a\"\" & b\")");
/// ```
///
/// # Errors
///
/// As [`expand`], and what the guard refuses.
pub fn expand_with(
    doc: &Value,
    data: Option<&Value>,
    limits: &Limits,
    guard: &Guard<'_>,
) -> Result<Value, Vec<Problem>> {
    let rules = Rules {
        guard: Some(guard),
        ..Rules::default()
    };
    expand_by(doc, data, limits, rules).map(|(filled, _)| filled)
}

/// Like [`expand`], with rules for what may stand where. Besides the filled
/// document it gives a [`Filler`] with the same values, for texts that stand
/// outside the document, such as those of a file that is changed. What the
/// document has cost counts there as well.
///
/// ```
/// use medu_template::{Limits, Rules, expand_by};
/// use serde_json::json;
///
/// let doc = json!({ "data": { "name": "Ada" }, "let": { "who": "'Dr. ' + name" },
///     "title": "{{who}}", "diagram": "A{{Start}} --> B" });
/// let rules = Rules { raw: Some(&|at| at.key == "diagram"), ..Rules::default() };
/// let (filled, mut more) = expand_by(&doc, None, &Limits::default(), rules).expect("sound");
/// assert_eq!(filled, json!({ "title": "Dr. Ada", "diagram": "A{{Start}} --> B" }));
/// assert_eq!(more.sentence("{{who}}", "/form", &[]).expect("sound"), "Dr. Ada");
/// ```
///
/// # Errors
///
/// As [`expand`], and what the rules refuse.
pub fn expand_by(
    doc: &Value,
    data: Option<&Value>,
    limits: &Limits,
    rules: Rules<'_>,
) -> Result<(Value, Filler), Vec<Problem>> {
    let Value::Object(doc) = doc else {
        return Err(vec![not_an_object()]);
    };
    let mut problems = Vec::new();
    let merged = merge(doc, data, &mut problems);
    let components = match doc.get("components") {
        None | Some(Value::Null) => None,
        Some(Value::Object(o)) => {
            for (name, component) in o {
                let ok = match component {
                    Value::Object(c) => c.keys().all(|k| k == "params" || k == "content"),
                    _ => false,
                };
                if !ok {
                    problems.push(Problem {
                        path: format!("/components/{}", escaped(name)),
                        message: "a component is an object with \"params\" and \"content\"".into(),
                        hint: None,
                    });
                }
            }
            Some(o)
        }
        Some(_) => {
            problems.push(Problem {
                path: "/components".into(),
                message: "\"components\" is an object of named components".into(),
                hint: None,
            });
            None
        }
    };
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut filler = Filler::over(doc, merged, limits)?;
    let mut expander = Expander::new(&filler.data, &filler.joined, filler.locale, &filler.limits);
    expander.work = filler.spent.work;
    expander.components = components;
    expander.rules = rules;
    let mut out = Map::new();
    for (key, value) in doc {
        if key == "data" || key == "components" || key == "let" {
            continue;
        }
        let filled = expander.at(key, |e| e.value(value));
        out.insert(key.clone(), filled);
    }
    let spent = expander.spent();
    if !expander.problems.is_empty() {
        return Err(expander.problems);
    }
    drop(expander);
    filler.spent = spent;
    Ok((Value::Object(out), filler))
}

/// The data of a document with what the caller hands over laid over it.
fn merge(
    doc: &Map<String, Value>,
    data: Option<&Value>,
    problems: &mut Vec<Problem>,
) -> Map<String, Value> {
    let mut merged = match doc.get("data") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(o)) => o.clone(),
        Some(_) => {
            problems.push(Problem {
                path: "/data".into(),
                message: "\"data\" is an object of named values".into(),
                hint: None,
            });
            Map::new()
        }
    };
    match data {
        None | Some(Value::Null) => {}
        Some(Value::Object(o)) => {
            for (k, v) in o {
                merged.insert(k.clone(), v.clone());
            }
        }
        Some(_) => problems.push(Problem {
            path: String::new(),
            message: "the data handed over is not an object of named values".into(),
            hint: None,
        }),
    }
    merged
}

/// How numbers and dates look, after the `lang` and `region` of a document.
/// The language is known before anything is calculated, so it is written out, or
/// is one text of the data, as in `"lang": "{{lang}}"`.
fn locale(doc: &Map<String, Value>, data: &Map<String, Value>) -> Result<Locale, Vec<Problem>> {
    let mut found = [None, None];
    for (slot, key) in found.iter_mut().zip(["lang", "region"]) {
        let Some(text) = doc.get(key).and_then(Value::as_str) else {
            continue;
        };
        if !text.contains("{{") {
            *slot = Some(text);
            continue;
        }
        let name = text.strip_prefix("{{").and_then(|t| t.strip_suffix("}}"));
        *slot = name.and_then(|name| data.get(name.trim())?.as_str());
        if slot.is_none() {
            return Err(vec![Problem {
                path: format!("/{key}"),
                message: format!("\"{key}\" cannot be calculated"),
                hint: Some(format!(
                    "write it out, or name one text of the data, as in \"{key}\": \"{{{{{key}}}}}\""
                )),
            }]);
        }
    }
    Ok(locale_of(found[0].unwrap_or("en"), found[1]))
}

/// The formats of a language as `lang` names it: `de`, `de-CH`, `sr-Latn-RS`.
/// `region` goes before the one in the language.
pub fn locale_of(lang: &str, region: Option<&str>) -> Locale {
    let mut parts = lang.split(['-', '_']);
    let language = parts.next().unwrap_or("en");
    // A script such as "Latn" stands in front of the region.
    let own = parts.find(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic()));
    Locale::of(language, region.or(own))
}

/// The data with the calculated values, the names of those that were put
/// together with texts of the data, and the steps it took.
type Calculated = (Map<String, Value>, BTreeSet<String>, usize);

/// Adds the values of `let` to the data.
fn calculate(
    doc: &Map<String, Value>,
    mut merged: Map<String, Value>,
    locale: Locale,
    limits: &Limits,
) -> Result<Calculated, Vec<Problem>> {
    let mut joined = BTreeSet::new();
    let mut work = 0;
    let mut kept = 0;
    // Calculated values join the data, one after the other.
    match doc.get("let") {
        None | Some(Value::Null) => {}
        Some(Value::Object(o))
            if o.len() <= MAX_LETS && o.iter().all(|(k, v)| is_name(k) && v.is_string()) =>
        {
            let lets: Vec<(&String, &String)> = o
                .iter()
                .filter_map(|(k, v)| match v {
                    Value::String(expr) => Some((k, expr)),
                    _ => None,
                })
                .collect();
            let ordered = order_lets(&lets).map_err(|name| {
                vec![Problem {
                    path: format!("/let/{name}"),
                    message: format!("\"{name}\" is calculated from itself"),
                    hint: None,
                }]
            })?;
            for (name, expr) in ordered {
                let data = Value::Object(std::mem::take(&mut merged));
                let mut expander = Expander::new(&data, &joined, locale, limits);
                (expander.work, expander.kept) = (work, kept);
                expander.path = vec!["let".to_owned(), name.clone()];
                let result = expander.evaluate(expr).and_then(|found| {
                    let value = found.value;
                    let weight = value.weight();
                    expander.spend(weight)?;
                    expander.kept = expander.kept.saturating_add(weight);
                    expander.check_kept()?;
                    Ok((value.into_json(), found.origin.mixed))
                });
                if let Err(fail) = result {
                    expander.report(fail);
                    return Err(expander.problems);
                }
                (work, kept) = (expander.work, expander.kept);
                let Value::Object(map) = data else {
                    unreachable!("built as an object above")
                };
                merged = map;
                if let Ok((value, mixed)) = result {
                    if mixed {
                        joined.insert(name.clone());
                    }
                    merged.insert(name.clone(), value);
                }
            }
        }
        Some(_) => {
            return Err(vec![Problem {
                path: "/let".into(),
                message: format!("\"let\" is an object of at most {MAX_LETS} named expressions"),
                hint: Some("for example \"let\": {\"net\": \"sum(items.*.amount)\"}".into()),
            }]);
        }
    }
    Ok((merged, joined, work))
}

/// Fills single texts, for documents that are not JSON, such as the cells of
/// a finished spreadsheet.
///
/// ```
/// use medu_template::{Filler, Limits};
/// use serde_json::json;
///
/// let words = json!({ "lang": "de", "data": { "qty": 3, "price": 1.5 }, "let": { "sum": "qty * price" } });
/// let mut filler = Filler::new(&words, None, &Limits::default()).expect("sound data");
/// assert_eq!(filler.text("{{sum}}", "/Offer/B2"), Ok(json!(4.5)));
/// assert_eq!(filler.text("{{sum | currency:EUR}}", "/Offer/B3"), Ok(json!("4,50\u{a0}€")));
/// assert_eq!(filler.text("{{som}}", "/Offer/B4").unwrap_err()[0].path, "/Offer/B4");
/// ```
#[derive(Debug, Clone)]
pub struct Filler {
    data: Value,
    /// The calculated values that were put together with texts of the data.
    joined: BTreeSet<String>,
    locale: Locale,
    limits: Limits,
    spent: Spent,
}

/// What has been used of the limits so far.
#[derive(Debug, Clone, Copy, Default)]
struct Spent {
    nodes: usize,
    bytes: usize,
    work: usize,
}

impl Filler {
    /// Reads `data`, `let`, `lang` and `region` of an object; anything else in
    /// it is left alone. `data` given here is laid over the object's own.
    ///
    /// # Errors
    ///
    /// What is wrong with the data or the calculated values.
    pub fn new(words: &Value, data: Option<&Value>, limits: &Limits) -> Result<Self, Vec<Problem>> {
        let Value::Object(words) = words else {
            return Err(vec![not_an_object()]);
        };
        let mut problems = Vec::new();
        let merged = merge(words, data, &mut problems);
        if !problems.is_empty() {
            return Err(problems);
        }
        Self::over(words, merged, limits)
    }

    /// Calculates the values of `let` from the data.
    fn over(
        words: &Map<String, Value>,
        data: Map<String, Value>,
        limits: &Limits,
    ) -> Result<Self, Vec<Problem>> {
        let locale = locale(words, &data)?;
        let (data, joined, work) = calculate(words, data, locale, limits)?;
        Ok(Self {
            data: Value::Object(data),
            joined,
            locale,
            limits: limits.clone(),
            spent: Spent {
                work,
                ..Spent::default()
            },
        })
    }

    /// The values it fills in: the data, and what `let` calculated from them.
    pub fn values(&self) -> &Value {
        &self.data
    }

    /// How it writes numbers and dates.
    pub fn locale(&self) -> Locale {
        self.locale
    }

    /// Fills a text. A text that is nothing but one placeholder gives the
    /// value with its kind; a format makes it a text. `path` says in problems
    /// where the text stands. All texts together are held to the limits.
    ///
    /// # Errors
    ///
    /// What is wrong with the placeholders of this text.
    pub fn text(&mut self, text: &str, path: &str) -> Result<Value, Vec<Problem>> {
        self.run(path, &[], None, |e| e.string(text))
    }

    /// Like [`text`](Self::text), with names that hold for this text only,
    /// such as the entry and the number of a repeated row. They go before
    /// those of the data.
    ///
    /// # Errors
    ///
    /// What is wrong with the placeholders of this text.
    pub fn text_with(
        &mut self,
        text: &str,
        path: &str,
        names: &[(&str, &Value)],
    ) -> Result<Value, Vec<Problem>> {
        self.run(path, names, None, |e| e.string(text))
    }

    /// Like [`text_with`](Self::text_with), and shows the texts to `guard`
    /// before they are put in, as [`expand_with`] does.
    ///
    /// # Errors
    ///
    /// What is wrong with the placeholders of this text, and what the guard
    /// refuses.
    pub fn text_guarded(
        &mut self,
        text: &str,
        path: &str,
        names: &[(&str, &Value)],
        guard: &Guard<'_>,
    ) -> Result<Value, Vec<Problem>> {
        self.run(path, names, Some(guard), |e| e.string(text))
    }

    /// Like [`text_with`](Self::text_with), but always gives a text, also for
    /// one placeholder alone: what would stand there in a sentence.
    ///
    /// # Errors
    ///
    /// What is wrong with the placeholders of this text.
    pub fn sentence(
        &mut self,
        text: &str,
        path: &str,
        names: &[(&str, &Value)],
    ) -> Result<String, Vec<Problem>> {
        let filled = self.run(path, names, None, |e| {
            e.flat = true;
            e.string(text)
        })?;
        Ok(match filled {
            Value::String(text) => text,
            _ => String::new(),
        })
    }

    /// Whether a test holds, written as in `test` of `if`. A value that does
    /// not exist counts as false.
    ///
    /// # Errors
    ///
    /// What is wrong with the test.
    pub fn test(
        &mut self,
        test: &str,
        path: &str,
        names: &[(&str, &Value)],
    ) -> Result<bool, Vec<Problem>> {
        self.run(path, names, None, |e| match e.holds(test) {
            Ok(truth) => Value::Bool(truth),
            Err(fail) => {
                e.report(fail);
                Value::Null
            }
        })
        .map(|truth| truth == Value::Bool(true))
    }

    /// The value of an expression, written without braces as in `in` of
    /// `each`: `items`, or `count(items) > 3`.
    ///
    /// # Errors
    ///
    /// What is wrong with the expression.
    pub fn value(
        &mut self,
        expression: &str,
        path: &str,
        names: &[(&str, &Value)],
    ) -> Result<Value, Vec<Problem>> {
        self.run(path, names, None, |e| match e.evaluate(expression) {
            Ok(found) => found.value.into_json(),
            Err(fail) => {
                e.report(fail);
                Value::Null
            }
        })
    }

    fn run<'s>(
        &'s mut self,
        path: &'s str,
        names: &[(&str, &'s Value)],
        guard: Option<&'s Guard<'s>>,
        fill: impl FnOnce(&mut Expander<'s>) -> Value,
    ) -> Result<Value, Vec<Problem>> {
        let mut e = Expander::new(&self.data, &self.joined, self.locale, &self.limits);
        (e.nodes, e.bytes, e.work) = (self.spent.nodes, self.spent.bytes, self.spent.work);
        e.base = path;
        e.rules.guard = guard;
        // The later of two names holds, as in a loop in a loop.
        e.scope = names
            .iter()
            .map(|(name, value)| Var {
                name: (*name).to_owned(),
                value: Held::Ref(value),
                traces: Rc::new(whole(Origin::DATA)),
                kept: 0,
            })
            .collect();
        let out = fill(&mut e);
        e.count(&out);
        let (spent, problems) = (e.spent(), e.problems);
        self.spent = spent;
        if problems.is_empty() {
            Ok(out)
        } else {
            Err(problems)
        }
    }
}

fn not_an_object() -> Problem {
    Problem {
        path: String::new(),
        message: "the document is not an object".into(),
        hint: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fill(doc: Value) -> Result<Value, Vec<Problem>> {
        expand(&doc, None, &Limits::default())
    }

    fn ok(doc: Value) -> Value {
        fill(doc).unwrap_or_else(|p| panic!("{p:?}"))
    }

    fn first_problem(doc: Value) -> Problem {
        fill(doc).expect_err("problems").remove(0)
    }

    #[test]
    fn values_in_text() {
        let out = ok(json!({
            "data": {"name": "Ada", "order": {"id": 42}, "tags": ["a", "b"]},
            "content": ["Dear {{name}}, order {{ order.id }}: {{join(tags, ' and ')}}. \\{{not}}"]
        }));
        assert_eq!(out["content"][0], "Dear Ada, order 42: a and b. {{not}}");
        assert!(out.get("data").is_none());
    }

    #[test]
    fn a_lone_placeholder_keeps_its_kind() {
        let out = ok(json!({
            "data": {"n": 3, "cols": ["1fr", "auto"], "flag": true},
            "content": [{"columns": "{{cols}}", "count": "{{n}}", "on": "{{flag}}", "sum": "{{n + 0.5}}"}]
        }));
        assert_eq!(out["content"][0]["columns"], json!(["1fr", "auto"]));
        assert_eq!(out["content"][0]["count"], json!(3));
        assert_eq!(out["content"][0]["on"], json!(true));
        assert_eq!(out["content"][0]["sum"], json!(3.5));
    }

    #[test]
    fn data_is_not_read_as_a_template() {
        let out = ok(json!({
            "data": {"evil": "{{secret}}", "secret": "x"},
            "content": ["{{evil}}", "say {{evil}}"]
        }));
        assert_eq!(out["content"][0], "{{secret}}");
        assert_eq!(out["content"][1], "say {{secret}}");
    }

    #[test]
    fn arithmetic_is_decimal() {
        let out = ok(json!({
            "data": {"items": [{"qty": 3, "price": 19.99}, {"qty": 1, "price": 0.01}], "rate": 0.19},
            "lang": "de",
            "content": [
                "{{ sum(items.*.price) }}",
                "{{ items.0.qty * items.0.price | currency:EUR }}",
                "{{ (0.1 + 0.2) == 0.3 }}",
                "{{ rate | percent }}",
                "{{ 1234567.891 | number:2 }}",
                "{{ round(2.675, 2) }} {{ avg(items.*.qty) }} {{ max(items.*.price) }} {{ count(items) }}",
                "{{ -items.0.qty + 10 / 4 }}"
            ]
        }));
        assert_eq!(out["content"][0], json!(20));
        assert_eq!(out["content"][1], "59,97\u{a0}\u{20ac}");
        assert_eq!(out["content"][2], json!(true));
        assert_eq!(out["content"][3], "19\u{a0}%");
        assert_eq!(out["content"][4], "1.234.567,89");
        assert_eq!(out["content"][5], "2.68 2 19.99 2");
        assert_eq!(out["content"][6], json!(-0.5));
    }

    #[test]
    fn repetition() {
        let out = ok(json!({
            "data": {"items": [{"name": "A", "price": 1}, {"name": "B", "price": 2}]},
            "content": [
                "before",
                {"type": "each", "in": "items", "as": "it", "index": "n",
                 "content": ["{{n}}. {{it.name}}", {"type": "space"}]},
                {"type": "table", "rows": [
                    {"type": "each", "in": "items", "content": [["{{item.name}}", "{{item.price | number:2}}"]]},
                    ["Total", "{{sum(items.*.price)}}"]
                ]},
                {"type": "each", "in": "nothing | default:''", "content": ["x"], "empty": ["none"]}
            ]
        }));
        let content = out["content"].as_array().expect("content");
        assert_eq!(content[0], "before");
        assert_eq!(content[1], "1. A");
        assert_eq!(content[3], "2. B");
        assert_eq!(
            content[5]["rows"],
            json!([["A", "1.00"], ["B", "2.00"], ["Total", 3]])
        );
        assert_eq!(content[6], "none");
    }

    #[test]
    fn conditions() {
        let out = ok(json!({
            "data": {"total": 1500, "customer": {"vat": ""}, "paid": false},
            "content": [
                {"type": "if", "test": "total > 1000 and not paid", "content": ["big"], "else": ["small"]},
                {"type": "if", "test": "customer.vat", "content": ["has vat"], "else": ["no vat"]},
                {"type": "if", "test": "customer.missing.deep", "content": ["yes"]},
                {"type": "if", "test": "total == '1500'", "content": "same"}
            ]
        }));
        assert_eq!(out["content"], json!(["big", "no vat", "same"]));
    }

    #[test]
    fn components() {
        let out = ok(json!({
            "data": {"company": "Example Ltd", "people": [{"n": "Ada"}, {"n": "Bob"}]},
            "components": {
                "badge": {
                    "params": {"label": "?", "color": "#ccc"},
                    "content": [{"type": "block", "fill": "{{color}}", "content": "{{label}} at {{company}}"}]
                },
                "pair": {"content": [{"type": "use", "component": "badge"}, {"type": "use", "component": "badge", "with": {"label": "two"}}]}
            },
            "content": [
                {"type": "each", "in": "people", "as": "p", "content": [
                    {"type": "use", "component": "badge", "with": {"label": "{{p.n}}"}}
                ]},
                {"type": "use", "component": "pair"}
            ]
        }));
        let content = out["content"].as_array().expect("content");
        assert_eq!(content[0]["content"], "Ada at Example Ltd");
        assert_eq!(content[0]["fill"], "#ccc");
        assert_eq!(content[1]["content"], "Bob at Example Ltd");
        assert_eq!(content[2]["content"], "? at Example Ltd");
        assert_eq!(content[3]["content"], "two at Example Ltd");
        assert!(out.get("components").is_none());
    }

    #[test]
    fn loop_variables_stay_outside_components() {
        let p = first_problem(json!({
            "data": {"people": [1]},
            "components": {"c": {"content": ["{{p}}"]}},
            "content": [{"type": "each", "in": "people", "as": "p", "content": [{"type": "use", "component": "c"}]}]
        }));
        assert_eq!(p.path, "/components/c/content/0");
    }

    #[test]
    fn dates_and_defaults() {
        let out = ok(json!({
            "data": {"due": "2026-12-18"},
            "lang": "de",
            "content": ["{{due | date}}", "{{due | date:short}}", "{{due | date:'DD/MM/YY'}}",
                        "{{missing | default:'n/a'}}", "{{missing.deep | default:0}}", "{{'abc' | upper}}"]
        }));
        assert_eq!(
            out["content"],
            json!([
                "18. Dezember 2026",
                "18.12.2026",
                "18/12/26",
                "n/a",
                0,
                "ABC"
            ])
        );
    }

    #[test]
    fn calculated_values() {
        let out = ok(json!({
            "data": {"rate": 0.19, "items": [{"qty": 6.5, "price": 96}, {"qty": 620, "price": 0.42}, {"qty": 2, "price": 329}]},
            "let": {
                "total": "net + tax",
                "tax": "round(net * rate, 2)",
                "net": "sum(amounts)",
                "amounts": "round(items.*.qty * items.*.price, 2)"
            },
            "content": [
                "{{amounts}}", "{{net}}", "{{tax}}", "{{total}}",
                {"type": "each", "in": "items", "as": "it", "let": {"amount": "it.qty * it.price", "double": "amount * 2"},
                 "content": ["{{it.qty}} x {{it.price}} = {{amount}} ({{double}})"]},
                "{{sum(items.*.qty * 2)}} {{join(10 - items.*.qty, ' ')}}"
            ]
        }));
        let c = out["content"].as_array().expect("content");
        assert_eq!(c[0], json!([624, 260.4, 658]));
        assert_eq!(c[1], json!(1542.4));
        assert_eq!(c[2], json!(293.06));
        assert_eq!(c[3], json!(1835.46));
        assert_eq!(c[4], "6.5 x 96 = 624 (1248)");
        assert_eq!(c[7], "1257 3.5 -610 8");
        assert!(out.get("let").is_none());

        let p = first_problem(json!({"let": {"a": "b + 1", "b": "a + 1"}, "content": []}));
        assert!(p.message.contains("from itself"));
        let p = first_problem(json!({"let": {"a": "nope + 1"}, "content": []}));
        assert_eq!(p.path, "/let/a");
        let p =
            first_problem(json!({"data": {"x": [1, 2], "y": [1]}, "content": ["{{sum(x * y)}}"]}));
        assert!(p.message.contains("equally long"));
    }

    #[test]
    fn caller_data_wins() {
        let doc = json!({"data": {"a": 1, "b": 2}, "content": ["{{a}}{{b}}"]});
        let out = expand(&doc, Some(&json!({"a": 9})), &Limits::default()).expect("ok");
        assert_eq!(out["content"][0], "92");
    }

    #[test]
    fn problems_say_where_and_why() {
        let p = first_problem(json!({"data": {"total": 1}, "content": ["a", "{{totl}}"]}));
        assert_eq!(p.path, "/content/1");
        assert!(p.message.contains("totl"));
        assert!(p.hint.expect("hint").contains("total"));

        let p = first_problem(json!({"data": {"a": {"bc": 1}}, "content": ["{{a.bd}}"]}));
        assert!(p.hint.expect("hint").contains("bc"));

        let p = first_problem(json!({"data": {}, "content": ["{{1 +}}"]}));
        assert!(p.message.contains("ends too early"), "{}", p.message);

        let p = first_problem(json!({"data": {}, "content": ["{{1 / 0}}"]}));
        assert!(p.message.contains("zero"));

        let p = first_problem(json!({"data": {}, "content": ["text {{ open"]}));
        assert!(p.message.contains("not closed"));

        let p = first_problem(json!({"data": {"x": 1}, "content": ["{{x | curency:EUR}}"]}));
        assert!(p.message.contains("currency"), "{}", p.message);

        let p = first_problem(json!({"data": {"x": "abc"}, "content": ["{{x * 2}}"]}));
        assert!(p.message.contains("not a number"));

        let p = first_problem(json!({"data": {"l": [1]}, "content": ["list: {{l}}"]}));
        assert!(p.message.contains("join()"));

        let p = first_problem(json!({"data": {}, "content": [{"type": "each", "inn": "x"}]}));
        assert_eq!(p.path, "/content/0/inn");

        let p =
            first_problem(json!({"data": {}, "content": [{"type": "use", "component": "nope"}]}));
        assert!(p.message.contains("nope"));

        let p = first_problem(
            json!({"data": {}, "components": {"a": {"content": [{"type": "use", "component": "a"}]}},
            "content": [{"type": "use", "component": "a"}]}),
        );
        assert!(p.message.contains("uses itself"));
    }

    #[test]
    fn output_is_bounded() {
        // Every level multiplies by a hundred: 100^5 values if nothing stops it.
        let list: Vec<u32> = (0..100).collect();
        let mut body = json!(["x"]);
        for _ in 0..5 {
            body = json!([{"type": "each", "in": "l", "content": body}]);
        }
        let doc = json!({"data": {"l": list}, "content": body});
        let limits = Limits {
            max_nodes: 50_000,
            ..Limits::default()
        };
        let started = std::time::Instant::now();
        let problems = expand(&doc, None, &limits).expect_err("too large");
        assert!(problems[0].message.contains("more than 50000 values"));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn work_is_bounded() {
        let list: Vec<u32> = (0..10_000).collect();
        let many: Vec<Value> = (0..2000).map(|_| json!("{{sum(l)}}")).collect();
        let doc = json!({"data": {"l": list}, "content": many});
        let limits = Limits {
            max_work: 100_000,
            ..Limits::default()
        };
        let problems = expand(&doc, None, &limits).expect_err("too much work");
        assert!(problems[0].message.contains("too much calculation"));
    }

    #[test]
    fn hostile_expressions() {
        let deep = format!("{}1{}", "(".repeat(500), ")".repeat(500));
        let negs = format!("{}1", "-".repeat(900));
        let nots = format!("{}1", "not ".repeat(240));
        let long = "1+".repeat(2000);
        for expr in [
            deep.as_str(),
            negs.as_str(),
            nots.as_str(),
            long.as_str(),
            "a.b.",
            "|",
            "((",
            "'",
            "1 2",
            "sum(",
            "x | number:99",
            "x.*.*.*",
            "9999999999999999999999999999999999999999 * 9",
        ] {
            let doc = json!({"data": {"x": [[1]]}, "content": [format!("{{{{{expr}}}}}")]});
            assert!(fill(doc).is_err(), "{expr}");
        }
    }

    #[test]
    fn depth_is_for_the_caller_to_choose() {
        let nested = |n: usize| {
            let mut v = json!("{{a}}");
            for _ in 0..n {
                v = Value::Array(vec![v]);
            }
            json!({ "data": { "a": 1 }, "content": v })
        };
        let limits = |max_depth| Limits {
            max_depth,
            ..Limits::default()
        };
        assert!(expand(&nested(5), None, &limits(10)).is_ok());
        let problems = expand(&nested(15), None, &limits(10)).expect_err("too deep");
        assert!(problems[0].message.contains("nested too deeply"));
        // Tests run on threads with 2 MB, where the default has to hold.
        assert!(expand(&nested(150), None, &Limits::default()).is_ok());
        assert!(expand(&nested(300), None, &Limits::default()).is_err());
    }

    #[test]
    fn only_objects_are_documents() {
        let problems = expand(&json!([1]), None, &Limits::default()).expect_err("a list");
        assert!(problems[0].path.is_empty());
        assert!(!is_template(&json!(["data"])));
        let p = first_problem(json!({ "components": { "a/b": 1 } }));
        assert_eq!(p.path, "/components/a~1b");
    }

    #[test]
    fn single_texts() {
        let words = json!({ "lang": "de", "data": { "n": 2, "d": "2026-12-18", "l": [1, 2] },
            "let": { "twice": "n * 2" }, "other": "{{nope}}" });
        let mut f = Filler::new(&words, Some(&json!({ "n": 5 })), &Limits::default()).expect("ok");
        for (text, value) in [
            ("{{twice}}", json!(10)),
            ("{{ n > 1 }}", json!(true)),
            ("{{l}}", json!([1, 2])),
            ("{{d}}", json!("2026-12-18")),
            ("{{d | date}}", json!("18. Dezember 2026")),
            ("{{n}} ", json!("5 ")),
            (r"\{{n}} {{n}}", json!("{{n}} 5")),
            (r"\{{", json!("{{")),
            ("", json!("")),
            ("ä{{n}}ö", json!("ä5ö")),
        ] {
            assert_eq!(f.text(text, ""), Ok(value), "{text}");
        }
        let p = f
            .text("a {{x}} {{n | nope}}", "/Sheet/A1")
            .expect_err("bad");
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|p| p.path == "/Sheet/A1"));
        assert!(f.text("{{n", "").is_err());
        // A mistake in one text does not harm the next one.
        assert_eq!(f.text("{{n}}", ""), Ok(json!(5)));
        let bad = json!({ "let": { "a": "b" } });
        assert_eq!(
            Filler::new(&bad, None, &Limits::default()).expect_err("bad")[0].path,
            "/let/a"
        );
    }

    #[test]
    fn texts_share_the_limits() {
        let words = json!({ "data": { "x": "y".repeat(1000) } });
        let limits = Limits {
            max_bytes: 10_000,
            ..Limits::default()
        };
        let mut f = Filler::new(&words, None, &limits).expect("ok");
        assert_eq!((0..20).filter(|_| f.text("{{x}}", "").is_ok()).count(), 10);
        // One text of many placeholders stops early as well.
        let doc = json!({ "data": { "x": "y".repeat(1_000_000) }, "content": "{{x}} ".repeat(1_000_000) });
        let p = expand(&doc, None, &Limits::default()).expect_err("large");
        assert!(p[0].message.contains("bytes of text"), "{p:?}");
    }

    #[test]
    fn placeholders_are_listed() {
        let text = r"ü {{ a.b | currency:EUR }} \{{no}} {{sum(l.*.p) + a.b * l.0.p}}{{ 1 + }} {{x";
        let found = placeholders(text);
        assert_eq!(found.len(), 4);
        assert_eq!(&text[found[0].range.clone()], "{{ a.b | currency:EUR }}");
        assert_eq!(found[0].expression, "a.b | currency:EUR");
        assert_eq!(found[0].paths, ["a.b"]);
        assert_eq!(found[0].formats, ["currency"]);
        assert_eq!(found[1].paths, ["l.*.p", "a.b", "l.0.p"]);
        assert!(found[1].problem.is_none());
        assert!(found[2].problem.is_some());
        assert_eq!(&text[found[3].range.clone()], "{{x");
        assert!(found[3].problem.is_some());
        assert!(placeholders("no } { braces").is_empty());
    }

    #[test]
    fn data_brings_no_elements() {
        let link = json!({ "type": "link", "to": "https://example.org" });
        let refused = |content: Value| {
            let doc = json!({
                "data": { "bad": link, "list": [{ "a": [link] }], "n": 1 },
                "let": { "copy": "bad" },
                "components": { "c": { "params": { "p": "" }, "content": ["{{p}}"] } },
                "content": content
            });
            let p = first_problem(doc);
            assert!(p.message.contains("\"link\""), "{p}");
        };
        refused(json!(["{{bad}}"]));
        refused(json!(["{{copy}}"]));
        refused(json!([{ "x": "{{list}}" }]));
        refused(json!(["{{missing | default:''}}", "{{ list.*.a }}"]));
        refused(json!([{ "type": "each", "in": "list", "content": ["{{item}}"] }]));
        refused(
            json!([{ "type": "each", "in": "list", "let": { "y": "item.a" }, "content": ["{{y}}"] }]),
        );
        refused(json!([{ "type": "use", "component": "c", "with": { "p": "{{bad}}" } }]));
        refused(json!([{ "type": "use", "component": "c", "with": { "p": ["{{bad}}"] } }]));
        // The document itself may hand over elements, and data with a type
        // may be looked into.
        let out = ok(json!({
            "data": { "offer": { "type": "standard", "price": 5 } },
            "components": {
                "c": { "params": { "p": "", "q": [link] }, "content": ["{{p}}", "{{q}}"] },
                "d": { "params": { "o": "" }, "content": ["{{o.type}} {{o.price}}"] }
            },
            "content": [
                { "type": "use", "component": "c", "with": { "p": [link] } },
                { "type": "use", "component": "d", "with": { "o": "{{offer}}" } }
            ]
        }));
        assert_eq!(out["content"], json!([[link], [link], "standard 5"]));
        let doc = json!({ "data": { "works": [{ "type": "book" }] }, "sources": "{{works}}" });
        let limits = Limits {
            typed: vec!["sources".into()],
            ..Limits::default()
        };
        assert!(expand(&doc, None, &limits).is_ok());
        assert!(expand(&doc, None, &Limits::default()).is_err());
    }

    #[test]
    fn deadlines_hold() {
        let list: Vec<u32> = (0..2000).collect();
        let doc = json!({ "data": { "l": list },
            "content": [{ "type": "each", "in": "l", "content": ["{{item}}"] }] });
        let limits = Limits {
            deadline: Some(Instant::now()),
            ..Limits::default()
        };
        let p = expand(&doc, None, &limits).expect_err("late");
        assert!(p[0].message.contains("longer than allowed"), "{p:?}");
    }

    #[test]
    fn guards_see_each_text_once() {
        fn mark<'i>(at: &Insertion<'i>) -> Result<Cow<'i, str>, String> {
            match at.key {
                "no" => Err("refused".into()),
                "f" => Ok(format!("<{}{}>", at.text, if at.whole { "!" } else { "" }).into()),
                _ => Ok(at.text.to_owned().into()),
            }
        }
        let run = |content: Value| {
            let doc = json!({
                "data": { "t": "t", "n": 2, "l": ["a", "b"], "o": { "f": "x", "g": "y" } },
                "components": {
                    "f": { "params": { "p": "own" }, "content": [{ "f": "={{p}}" }] },
                    "whole": { "params": { "p": "" }, "content": [{ "f": "{{p}}" }] },
                    "each": { "params": { "p": [] }, "content": [
                        { "type": "each", "in": "p", "content": [{ "f": "={{item}}" }] }] }
                },
                "content": content
            });
            expand_with(&doc, None, &Limits::default(), &mark)
        };
        let gives = |content: Value, wanted: Value| {
            assert_eq!(run(content).expect("sound")["content"], wanted);
        };
        gives(
            json!([{ "f": "{{t}}+{{n}}" }, { "g": "{{t}}" }]),
            json!([{ "f": "<t>+2" }, { "g": "t" }]),
        );
        gives(
            json!([{ "f": "{{n}}" }, { "f": "{{n | number:1}} " }]),
            json!([{ "f": 2 }, { "f": "<2.0> " }]),
        );
        gives(
            json!([{ "f": ["{{t}}", "{{l}}"] }]),
            json!([{ "f": ["<t!>", ["<a!>", "<b!>"]] }]),
        );
        gives(
            json!([{ "x": "{{o}}" }]),
            json!([{ "x": { "f": "<x!>", "g": "y" } }]),
        );
        // Through a component, whatever way it takes.
        let used = |name: &str, p: Value| json!([{ "type": "use", "component": name, "with": { "p": p } }]);
        gives(
            json!([{ "type": "use", "component": "f" }]),
            json!([{ "f": "=own" }]),
        );
        gives(used("f", json!("{{t}}")), json!([{ "f": "=<t>" }]));
        gives(used("f", json!("a{{t}}")), json!([{ "f": "=<at>" }]));
        gives(used("f", json!("a{{n}}")), json!([{ "f": "=a2" }]));
        gives(
            used("whole", json!(["{{t}}", "{{o}}"])),
            json!([{ "f": ["<t!>", { "f": "<x!>", "g": "y" }] }]),
        );
        gives(
            used("whole", json!([{ "f": "{{t}}", "g": ["{{o}}"] }, "{{t}}"])),
            json!([{ "f": [{ "f": "<t!>", "g": [{ "f": "<x!>", "g": "y" }] }, "<t!>"] }]),
        );
        gives(
            used("each", json!("{{l}}")),
            json!([{ "f": "=<a>" }, { "f": "=<b>" }]),
        );
        gives(
            used("each", json!(["{{t}}", "c"])),
            json!([{ "f": "=<t>" }, { "f": "=c" }]),
        );
        let p = run(json!([{ "no": "a{{t}}" }])).expect_err("refused");
        assert_eq!(
            (p[0].path.as_str(), p[0].message.as_str()),
            ("/content/0/no", "refused")
        );
    }

    #[test]
    fn backslashes_come_in_pairs() {
        let out = |text: &str| ok(json!({ "data": { "x": 1 }, "t": text }))["t"].clone();
        assert_eq!(out(r"\{{x}}"), "{{x}}");
        assert_eq!(out(r"a \\{{x}}"), r"a \\1");
        assert_eq!(out(r"a \\\{{x}}"), r"a \\{{x}}");
    }

    #[test]
    fn fillers_go_through_lists() {
        let words = json!({ "data": { "it": "data", "rows": [{ "t": "a\"" }, { "t": "b" }] } });
        let mut filler = Filler::new(&words, None, &Limits::default()).expect("sound");
        let rows = filler.value("rows", "/B2", &[]).expect("a list");
        for (i, row) in rows.as_array().expect("a list").iter().enumerate() {
            let n = json!(i + 1);
            let names = [("it", row), ("n", &n)];
            let out = filler
                .text_with("{{n}}. {{it.t}}", "/B2", &names)
                .expect("sound");
            assert_eq!(out, ["1. a\"", "2. b"][i]);
            assert_eq!(filler.value("n * 2", "/B2", &names), Ok(json!(i * 2 + 2)));
            let out = filler.text_guarded("={{it.t}}", "/B2", &names, &|at| {
                Ok(at.text.replace('"', "\"\"").into())
            });
            assert_eq!(out, Ok(json!(["=a\"\"", "=b"][i])));
        }
        assert_eq!(filler.text("{{it}}", "/B3"), Ok(json!("data")));
        assert_eq!(
            filler.value("rowz", "/B4", &[]).expect_err("unknown")[0].path,
            "/B4"
        );
    }
}
