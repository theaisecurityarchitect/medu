//! Diagrams of nodes and connections. Iteru reads and draws them; what it
//! draws is taken in as a drawing, so that the text stays text.

use serde_json::{Value, json};

use crate::decode::{Cx, Decode, Defs};

/// What a diagram is made from: the Mermaid notation, or the same as JSON.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiagramSource(pub String);

impl Decode for DiagramSource {
    fn decode(v: &Value, cx: &mut Cx) -> Option<Self> {
        match v {
            Value::String(s) => Some(Self(s.clone())),
            Value::Object(map) => {
                // Inside a document the version need not be said again.
                let mut map = map.clone();
                map.entry("iteru").or_insert(json!(1));
                Some(Self(Value::Object(map).to_string()))
            }
            other => {
                cx.expected("a diagram: Mermaid text, or an object", other);
                None
            }
        }
    }

    fn schema(defs: &mut Defs) -> Value {
        defs.named("DiagramSource", |_| {
            json!({
                "description": "A diagram in the Mermaid notation, such as \"flowchart LR\\n  A[Order] --> B{In stock?}\", or as the JSON of Iteru.",
                "type": ["string", "object"]
            })
        })
    }
}

/// A diagram that was read, and the picture once it is drawn.
#[derive(Debug, Default)]
pub struct Parsed {
    /// Tells this diagram from all others of the program.
    pub(crate) number: u64,
    #[cfg(feature = "diagrams")]
    document: Option<iteru::Document>,
    /// A title and a description the diagram has itself.
    pub words: Option<String>,
    #[cfg(feature = "diagrams")]
    drawn: std::sync::OnceLock<std::sync::Arc<Vec<u8>>>,
}

impl PartialEq for Parsed {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(feature = "diagrams")]
        if self.document != other.document {
            return false;
        }
        self.words == other.words
    }
}

#[cfg(feature = "diagrams")]
fn plain(error: &iteru::Error) -> String {
    match error.problems() {
        [] => error.to_string(),
        problems => {
            let mut all: Vec<String> = problems.iter().take(5).map(ToString::to_string).collect();
            if problems.len() > 5 {
                all.push(format!("and {} more", problems.len() - 5));
            }
            all.join("; ")
        }
    }
}

/// What a diagram may cost: Iteru's own bounds, and no more time than the
/// document has left.
#[cfg(feature = "diagrams")]
fn within(until: Option<std::time::Instant>) -> Result<iteru::Limits, String> {
    let mut limits = iteru::Limits::default();
    if let Some(until) = until {
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(OUT_OF_TIME.into());
        }
        limits.max_time = limits.max_time.min(left);
    }
    Ok(limits)
}

/// Said when the time of the document ran out while a diagram was made.
#[cfg(feature = "diagrams")]
const OUT_OF_TIME: &str = "the time for the document (max_time) ran out while a diagram was made";

/// Iteru's error, or that the time of the document ran out: Iteru would name
/// only what was left of it.
#[cfg(feature = "diagrams")]
fn told(e: &iteru::Error, until: Option<std::time::Instant>) -> String {
    if until.is_some_and(|u| std::time::Instant::now() >= u) {
        return OUT_OF_TIME.into();
    }
    plain(e)
}

#[cfg(feature = "diagrams")]
impl Parsed {
    /// Reads a diagram, by `until` if it is given. The error says what is
    /// wrong with it, and where.
    pub fn read(source: &DiagramSource, until: Option<std::time::Instant>) -> Result<Self, String> {
        let limits = within(until)?;
        let document = iteru::read(&source.0, &limits).map_err(|e| told(&e, until))?;
        let meta = &document.meta;
        let words: Vec<&str> = [
            meta.acc_title.as_ref().or(meta.title.as_ref()),
            meta.acc_descr.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(|w| w.trim())
        .filter(|w| !w.is_empty())
        .collect();
        let words = (!words.is_empty()).then(|| words.join(". "));
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Ok(Self {
            number: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            document: Some(document),
            words,
            drawn: std::sync::OnceLock::new(),
        })
    }

    /// The diagram as an SVG. It is drawn once.
    pub fn svg(
        &self,
        until: Option<std::time::Instant>,
        warn: &mut dyn FnMut(String),
    ) -> Result<std::sync::Arc<Vec<u8>>, String> {
        if let Some(svg) = self.drawn.get() {
            return Ok(svg.clone());
        }
        provide_math();
        let limits = within(until)?;
        let Some(document) = &self.document else {
            return Err("there is no diagram".into());
        };
        let drawn = iteru::render_with(document, &[], &limits).map_err(|e| told(&e, until))?;
        for name in drawn.missing.iter().take(5) {
            let name: String = name.chars().take(60).collect();
            warn(format!("a diagram asks for \"{name}\", which is not there"));
        }
        let svg = std::sync::Arc::new(drawn.scene.to_svg().into_bytes());
        Ok(self.drawn.get_or_init(|| svg).clone())
    }
}

#[cfg(not(feature = "diagrams"))]
impl Parsed {
    /// This build cannot read diagrams.
    pub fn read(_: &DiagramSource, _: Option<std::time::Instant>) -> Result<Self, String> {
        Err("this build of Medu draws no diagrams; they need the feature \"diagrams\"".into())
    }

    /// This build cannot draw diagrams.
    pub fn svg(
        &self,
        _: Option<std::time::Instant>,
        _: &mut dyn FnMut(String),
    ) -> Result<std::sync::Arc<Vec<u8>>, String> {
        Err("this build of Medu draws no diagrams".into())
    }
}

/// Lends Iteru the font for formulas that Medu brings along.
#[cfg(feature = "diagrams")]
fn provide_math() {
    #[cfg(feature = "bundled-fonts")]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            iteru::formula::MathFont::provide(crate::font::math());
        });
    }
}
