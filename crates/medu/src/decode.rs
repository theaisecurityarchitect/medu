//! Turns checked JSON into the document model and describes the model as a
//! JSON Schema.
//!
//! The model types are declared once with the macros in this module. Each
//! declaration yields the Rust type, the decoder and the schema, so the three
//! cannot drift apart. Decoding collects every problem it finds, each with the
//! path to the value, the reason and, where one can be guessed, a suggestion.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use serde_json::{Map, Value};

/// One thing that is wrong with a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Where the value is, as a JSON Pointer such as `/content/3/columns`.
    /// Empty for the document itself.
    pub path: String,
    /// What is wrong.
    pub message: String,
    /// How to put it right, if Medu can tell.
    pub hint: Option<String>,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = if self.path.is_empty() {
            "(document)"
        } else {
            &self.path
        };
        write!(f, "{path}: {}", self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, " ({hint})")?;
        }
        Ok(())
    }
}

/// The most problems reported for one document. A document that is wrong in
/// more places is cut off with a note.
pub const MAX_PROBLEMS: usize = 100;

enum Seg {
    Key(String),
    Index(usize),
}

/// The state of a decoding run: where we are and what went wrong so far.
pub struct Cx<'a> {
    path: Vec<Seg>,
    problems: Vec<Problem>,
    dropped: usize,
    /// Style objects by name, merged under elements before they are decoded.
    pub styles: Option<&'a Map<String, Value>>,
    /// The title of the document, for where it is shown.
    pub title: Option<&'a str>,
    /// Whether a bibliography was read already.
    pub has_sources: bool,
    /// The deepest nesting of elements allowed.
    pub max_depth: usize,
    depth: usize,
    /// How much more the styles may add to the elements, in bytes and
    /// values. Without it a small document with a large style on many
    /// elements would grow without bound.
    pub style_room: usize,
    /// How many more colours the gradients may be made of. A gradient takes
    /// far more room in a PDF than in the document.
    pub gradient_room: usize,
    /// How many more modules the codes to scan may have, for the same reason.
    /// `None` once it was said that there are too many.
    pub barcode_room: Option<usize>,
    serial: u32,
}

impl<'a> Cx<'a> {
    /// A fresh context.
    pub fn new(max_depth: usize) -> Self {
        Self {
            path: Vec::new(),
            problems: Vec::new(),
            dropped: 0,
            styles: None,
            title: None,
            has_sources: false,
            max_depth,
            depth: 0,
            style_room: 64 << 20,
            gradient_room: 1 << 20,
            barcode_room: Some(3 << 20),
            serial: 0,
        }
    }

    /// The path to the current value as a JSON Pointer.
    pub fn pointer(&self) -> String {
        let mut out = String::new();
        for seg in &self.path {
            out.push('/');
            match seg {
                Seg::Key(k) => {
                    for c in k.chars() {
                        match c {
                            '~' => out.push_str("~0"),
                            '/' => out.push_str("~1"),
                            c => out.push(c),
                        }
                    }
                }
                Seg::Index(i) => {
                    let _ = write!(out, "{i}");
                }
            }
        }
        out
    }

    /// Records a problem at the current path.
    pub fn error(&mut self, message: impl Into<String>, hint: Option<String>) {
        if self.problems.len() >= MAX_PROBLEMS {
            self.dropped += 1;
            return;
        }
        self.problems.push(Problem {
            path: self.pointer(),
            message: message.into(),
            hint,
        });
    }

    /// Records that a value has the wrong JSON type.
    pub fn expected(&mut self, what: &str, got: &Value) {
        self.error(format!("expected {what}, found {}", describe(got)), None);
    }

    /// Runs `f` one object key deeper.
    pub fn key<T>(&mut self, key: &str, f: impl FnOnce(&mut Self) -> T) -> T {
        self.path.push(Seg::Key(key.to_owned()));
        let out = f(self);
        self.path.pop();
        out
    }

    /// Runs `f` one array index deeper.
    pub fn index<T>(&mut self, index: usize, f: impl FnOnce(&mut Self) -> T) -> T {
        self.path.push(Seg::Index(index));
        let out = f(self);
        self.path.pop();
        out
    }

    /// Runs `f` one element level deeper, refusing documents nested deeper
    /// than the limit.
    pub fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        if self.depth >= self.max_depth {
            self.error(
                format!("elements are nested deeper than {} levels", self.max_depth),
                Some("flatten the document".into()),
            );
            return None;
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    /// The next number for an element that has to be told apart from
    /// others of its kind even when it is copied.
    pub fn serial(&mut self) -> u32 {
        self.serial = self.serial.saturating_add(1);
        self.serial
    }

    /// Whether no further problem will be kept, so that the work of
    /// describing one can be saved.
    pub fn is_full(&self) -> bool {
        self.problems.len() >= MAX_PROBLEMS
    }

    /// Whether nothing went wrong so far.
    pub fn is_ok(&self) -> bool {
        self.problems.is_empty()
    }

    /// Ends the run and hands out the problems.
    pub fn finish(mut self) -> Vec<Problem> {
        if self.dropped > 0 {
            self.problems.push(Problem {
                path: String::new(),
                message: format!("{} more problems are not shown", self.dropped),
                hint: None,
            });
        }
        self.problems
    }
}

/// A short description of a JSON value for error messages.
pub fn describe(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => format!("the boolean {b}"),
        Value::Number(n) => format!("the number {n}"),
        Value::String(s) => {
            let short: String = s.chars().take(40).collect();
            if short.len() < s.len() {
                format!("the string \"{short}…\"")
            } else {
                format!("the string \"{short}\"")
            }
        }
        Value::Array(_) => "an array".into(),
        Value::Object(_) => "an object".into(),
    }
}

/// The closest of `options` to `word`, if one is close enough to be a likely
/// misspelling.
pub fn closest<'s>(word: &str, options: impl IntoIterator<Item = &'s str>) -> Option<&'s str> {
    let word_l = word.to_ascii_lowercase();
    let mut best: Option<(usize, &str)> = None;
    for opt in options {
        let d = distance(&word_l, &opt.to_ascii_lowercase());
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, opt));
        }
    }
    let (d, opt) = best?;
    let limit = (word.chars().count().max(opt.chars().count()) / 3).max(1);
    (d <= limit).then_some(opt)
}

/// Edit distance with transpositions, bounded to short inputs.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().take(64).collect();
    let b: Vec<char> = b.chars().take(64).collect();
    let mut prev2: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(prev2[j - 2] + 1);
            }
            cur[j] = d;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// A hint listing what would have been accepted, leading with the best guess.
pub fn suggest(word: &str, options: &[&str]) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    // A document may define thousands of names.
    const SHOWN: usize = 100;
    let mut list = String::new();
    for (i, option) in options.iter().enumerate() {
        if i == SHOWN || list.len() + option.len() > 4000 {
            list.push_str(", …");
            break;
        }
        if i > 0 {
            list.push_str(", ");
        }
        list.push_str(option);
    }
    Some(match closest(word, options.iter().copied()) {
        Some(c) => format!("did you mean \"{c}\"? allowed: {list}"),
        None => format!("allowed: {list}"),
    })
}

/// Collects the named schemas of a schema document.
#[derive(Default)]
pub struct Defs {
    defs: BTreeMap<String, Value>,
}

impl Defs {
    /// Registers a named schema once and returns a reference to it. The name
    /// is reserved before `build` runs, so recursive types terminate.
    pub fn named(&mut self, name: &str, build: impl FnOnce(&mut Self) -> Value) -> Value {
        if !self.defs.contains_key(name) {
            self.defs.insert(name.to_owned(), Value::Null);
            let schema = build(self);
            self.defs.insert(name.to_owned(), schema);
        }
        serde_json::json!({ "$ref": format!("#/$defs/{name}") })
    }

    /// The collected schemas.
    pub fn into_map(self) -> Map<String, Value> {
        self.defs.into_iter().collect()
    }
}

/// A type that can be read from JSON and described as a schema.
pub trait Decode: Sized {
    /// Reads the value. On failure the problem has been recorded in `cx`.
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self>;
    /// The JSON Schema of the accepted values.
    fn schema(defs: &mut Defs) -> Value;
}

/// A type declared with [`object!`]: a JSON object with known keys.
pub trait Object: Default {
    /// The name used in messages and in the schema.
    const NAME: &'static str;
    /// Adds the accepted keys to `out`.
    fn field_names(out: &mut Vec<&'static str>);
    /// Sets one field. Returns `false` if the key is not known.
    fn set_field(&mut self, key: &str, v: &Value, cx: &mut Cx) -> bool;
    /// Adds the schema of each field to `props`.
    fn field_schemas(defs: &mut Defs, props: &mut Map<String, Value>);
    /// The keys that must be present.
    fn required() -> &'static [&'static str] {
        &[]
    }
}

/// Decodes an [`Object`] from a JSON object, reporting unknown and missing
/// keys. The key `type` is the tag of the element and always allowed.
pub fn decode_object<T: Object>(v: &Value, cx: &mut Cx) -> Option<T> {
    let Value::Object(map) = v else {
        cx.expected(&format!("an object ({})", T::NAME), v);
        return None;
    };
    Some(decode_map(map, cx))
}

/// Decodes an [`Object`] from the entries of a JSON object.
pub fn decode_map<T: Object>(map: &Map<String, Value>, cx: &mut Cx) -> T {
    let mut out = T::default();
    for (key, fv) in map {
        if key == "type" || key == "style" {
            continue;
        }
        let norm;
        let k: &str = if key.contains('-') {
            norm = key.replace('-', "_");
            &norm
        } else {
            key
        };
        let known = cx.key(key, |cx| out.set_field(k, fv, cx));
        if !known {
            if cx.is_full() {
                cx.error("", None);
                continue;
            }
            let mut names = Vec::new();
            T::field_names(&mut names);
            // A name far longer than any property is no misspelling.
            let hint = if k.len() <= 64 {
                suggest(k, &names)
            } else {
                None
            };
            let shown: String = key.chars().take(64).collect();
            cx.key(&shown, |cx| {
                cx.error(format!("unknown property \"{shown}\" in {}", T::NAME), hint);
            });
        }
    }
    for req in T::required() {
        if !map.contains_key(*req) && !map.contains_key(&req.replace('_', "-")) {
            cx.error(format!("{} needs the property \"{req}\"", T::NAME), None);
        }
    }
    out
}

/// The schema of an [`Object`].
pub fn object_schema<T: Object>(defs: &mut Defs, doc: &str) -> Value {
    defs.named(T::NAME, |defs| {
        let mut props = Map::new();
        T::field_schemas(defs, &mut props);
        let mut schema = Map::new();
        schema.insert("type".into(), "object".into());
        if !doc.is_empty() {
            schema.insert("description".into(), doc.trim().into());
        }
        schema.insert("properties".into(), Value::Object(props));
        let req = T::required();
        if !req.is_empty() {
            schema.insert("required".into(), req.to_vec().into());
        }
        Value::Object(schema)
    })
}

/// Adds a description to a schema. References are wrapped so the description
/// is not lost.
pub fn described(schema: Value, doc: &str) -> Value {
    let doc = doc.trim();
    if doc.is_empty() {
        return schema;
    }
    match schema {
        Value::Object(mut m) if !m.contains_key("$ref") => {
            m.insert("description".into(), doc.into());
            Value::Object(m)
        }
        other => serde_json::json!({ "description": doc, "allOf": [other] }),
    }
}

/// Declares a model type that is a JSON object.
///
/// ```ignore
/// object! {
///     /// What the type is.
///     pub struct Name {
///         /// What the field is.
///         pub field: Type,
///         pub other: Type = default_expression,
///     }
///     flatten(style: StyleProps)
///     required(field)
/// }
/// ```
#[macro_export]
macro_rules! object {
    (
        $(#[doc = $sdoc:literal])*
        pub struct $name:ident {
            $(
                $(#[doc = $fdoc:literal])*
                pub $field:ident : $ty:ty $(= $def:expr)? ,
            )*
        }
        $(flatten($($flat:ident : $flatty:ty),* $(,)?))?
        $(required($($req:ident),* $(,)?))?
    ) => {
        $(#[doc = $sdoc])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            $(
                $(#[doc = $fdoc])*
                pub $field: $ty,
            )*
            $($(
                /// Properties shared with other elements.
                pub $flat: $flatty,
            )*)?
        }

        impl Default for $name {
            fn default() -> Self {
                Self {
                    $( $field: $crate::object!(@def $ty $(, $def)?), )*
                    $($( $flat: <$flatty as Default>::default(), )*)?
                }
            }
        }

        impl $crate::decode::Object for $name {
            const NAME: &'static str = stringify!($name);

            fn field_names(out: &mut Vec<&'static str>) {
                // An element may have no properties.
                let _ = &out;
                $( out.push(stringify!($field)); )*
                $($( <$flatty as $crate::decode::Object>::field_names(out); )*)?
            }

            #[allow(unused_variables)]
            fn set_field(
                &mut self,
                key: &str,
                v: &serde_json::Value,
                cx: &mut $crate::decode::Cx,
            ) -> bool {
                $(
                    if key == stringify!($field) {
                        if let Some(x) = <$ty as $crate::decode::Decode>::decode(v, cx) {
                            self.$field = x;
                        }
                        return true;
                    }
                )*
                $($(
                    if <$flatty as $crate::decode::Object>::set_field(&mut self.$flat, key, v, cx) {
                        return true;
                    }
                )*)?
                false
            }

            #[allow(unused_variables)]
            fn field_schemas(
                defs: &mut $crate::decode::Defs,
                props: &mut serde_json::Map<String, serde_json::Value>,
            ) {
                $(
                    props.insert(
                        stringify!($field).into(),
                        $crate::decode::described(
                            <$ty as $crate::decode::Decode>::schema(defs),
                            concat!($($fdoc, "\n",)* ""),
                        ),
                    );
                )*
                $($( <$flatty as $crate::decode::Object>::field_schemas(defs, props); )*)?
            }

            fn required() -> &'static [&'static str] {
                &[$($(stringify!($req)),*)?]
            }
        }

        impl $crate::decode::Decode for $name {
            fn decode(v: &serde_json::Value, cx: &mut $crate::decode::Cx) -> Option<Self> {
                $crate::decode::decode_object(v, cx)
            }

            fn schema(defs: &mut $crate::decode::Defs) -> serde_json::Value {
                $crate::decode::object_schema::<Self>(defs, concat!($($sdoc, "\n",)* ""))
            }
        }
    };
    (@def $ty:ty) => { <$ty as Default>::default() };
    (@def $ty:ty, $def:expr) => { $def };
}

/// Declares an enumeration written as a string in JSON.
///
/// ```ignore
/// keyword! {
///     /// What the type is.
///     pub enum Name { First = "first", Second = "second" }
/// }
/// ```
/// The first variant is the default.
#[macro_export]
macro_rules! keyword {
    (
        $(#[doc = $sdoc:literal])*
        pub enum $name:ident {
            $first:ident = $firsts:literal
            $(, $variant:ident = $s:literal)* $(,)?
        }
    ) => {
        $(#[doc = $sdoc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
        #[allow(missing_docs)]
        pub enum $name {
            #[default]
            $first,
            $($variant,)*
        }

        impl $name {
            /// All accepted spellings.
            pub const NAMES: &'static [&'static str] = &[$firsts $(, $s)*];

            /// The spelling in JSON.
            pub fn as_str(self) -> &'static str {
                match self {
                    Self::$first => $firsts,
                    $(Self::$variant => $s,)*
                }
            }

            /// Reads the spelling.
            pub fn parse(s: &str) -> Option<Self> {
                match s {
                    $firsts => Some(Self::$first),
                    $($s => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }

        impl $crate::decode::Decode for $name {
            fn decode(v: &serde_json::Value, cx: &mut $crate::decode::Cx) -> Option<Self> {
                let serde_json::Value::String(s) = v else {
                    cx.expected(concat!("a string (", stringify!($name), ")"), v);
                    return None;
                };
                let found = Self::parse(s).or_else(|| Self::parse(&s.to_ascii_lowercase().replace('_', "-")));
                if found.is_none() {
                    cx.error(
                        format!("\"{s}\" is not a known value here"),
                        $crate::decode::suggest(s, Self::NAMES),
                    );
                }
                found
            }

            fn schema(_: &mut $crate::decode::Defs) -> serde_json::Value {
                serde_json::json!({
                    "description": concat!($($sdoc, "\n",)* "").trim(),
                    "enum": Self::NAMES,
                })
            }
        }
    };
}

impl Decode for bool {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Bool(b) => Some(*b),
            _ => {
                cx.expected("true or false", v);
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        serde_json::json!({ "type": "boolean" })
    }
}

impl Decode for String {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => {
                cx.expected("a string", v);
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        serde_json::json!({ "type": "string" })
    }
}

impl Decode for f64 {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v.as_f64() {
            Some(f) if f.is_finite() => Some(f),
            _ => {
                cx.expected("a number", v);
                None
            }
        }
    }

    fn schema(_: &mut Defs) -> Value {
        serde_json::json!({ "type": "number" })
    }
}

macro_rules! decode_int {
    ($($ty:ty),*) => {$(
        impl Decode for $ty {
            fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
                let n = match v {
                    Value::Number(n) => n
                        .as_i64()
                        .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9.0e15).map(|f| f as i64)),
                    _ => None,
                };
                match n.and_then(|n| <$ty>::try_from(n).ok()) {
                    Some(n) => Some(n),
                    None => {
                        cx.expected(
                            &format!("a whole number from {} to {}", <$ty>::MIN, <$ty>::MAX),
                            v,
                        );
                        None
                    }
                }
            }

            fn schema(_: &mut Defs) -> Value {
                serde_json::json!({ "type": "integer", "minimum": <$ty>::MIN, "maximum": <$ty>::MAX })
            }
        }
    )*};
}

decode_int!(u8, u16, u32, i32, i64, usize);

impl<T: Decode> Decode for Option<T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Null => Some(None),
            _ => T::decode(v, cx).map(Some),
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        serde_json::json!({ "anyOf": [T::schema(defs), { "type": "null" }] })
    }
}

impl<T: Decode> Decode for Box<T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        T::decode(v, cx).map(Box::new)
    }

    fn schema(defs: &mut Defs) -> Value {
        T::schema(defs)
    }
}

impl<T: Decode> Decode for Vec<T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::Array(items) = v else {
            cx.expected("an array", v);
            return None;
        };
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            if let Some(x) = cx.index(i, |cx| T::decode(item, cx)) {
                out.push(x);
            }
        }
        Some(out)
    }

    fn schema(defs: &mut Defs) -> Value {
        serde_json::json!({ "type": "array", "items": T::schema(defs) })
    }
}

impl<T: Decode> Decode for BTreeMap<String, T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        let Value::Object(map) = v else {
            cx.expected("an object", v);
            return None;
        };
        if map.len() > MAX_ENTRIES {
            cx.error(format!("more than {MAX_ENTRIES} entries"), None);
            return None;
        }
        let mut out = BTreeMap::new();
        for (k, item) in map {
            if let Some(x) = cx.key(k, |cx| T::decode(item, cx)) {
                out.insert(k.clone(), x);
            }
        }
        Some(out)
    }

    fn schema(defs: &mut Defs) -> Value {
        serde_json::json!({ "type": "object", "additionalProperties": T::schema(defs) })
    }
}

impl Decode for Value {
    fn decode(v: &Value, _: &mut Cx) -> Option<Self> {
        Some(v.clone())
    }

    fn schema(_: &mut Defs) -> Value {
        serde_json::json!({})
    }
}

/// A list that may also be written as a single value.
#[derive(Debug, Clone, PartialEq)]
pub struct OneOrMany<T>(pub Vec<T>);

/// How many entries short lists and maps of settings may have: fonts to
/// try, font features, authors, keywords.
pub const MAX_ENTRIES: usize = 256;

impl<T> Default for OneOrMany<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Decode> Decode for OneOrMany<T> {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::Array(items) if items.len() > MAX_ENTRIES => {
                cx.error(format!("more than {MAX_ENTRIES} entries"), None);
                None
            }
            Value::Array(_) => Vec::<T>::decode(v, cx).map(Self),
            _ => T::decode(v, cx).map(|x| Self(vec![x])),
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        let item = T::schema(defs);
        serde_json::json!({ "anyOf": [item, { "type": "array", "items": item }] })
    }
}
