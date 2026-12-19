//! Fills data into documents that are written as JSON.
//!
//! A document carries `data`, `let` and `components`, and its strings hold
//! placeholders such as `{{ total | currency:EUR }}`. [`expand`] puts the
//! data in and resolves `each`, `if` and `use`; what comes out is plain JSON.
//! What the document means is of no concern here, so programs for different
//! kinds of documents share the same words. They are described in
//! `docs/TEMPLATES.md`.
//!
//! ```
//! use medu_template::{Limits, expand};
//! use serde_json::json;
//!
//! let doc = json!({ "lang": "de", "content": ["Summe: {{ sum(prices) | currency:EUR }}"] });
//! let data = json!({ "prices": [1200, 34.5] });
//! let filled = expand(&doc, Some(&data), &Limits::default()).expect("a sound template");
//! assert_eq!(filled["content"][0], "Summe: 1.234,50\u{a0}€");
//! ```
//!
//! Documents and data may be hostile: nothing loops or recurses on its own,
//! and all work is held to [`Limits`].

pub mod csv;
pub mod format;
mod problem;
mod template;

pub use problem::{Problem, closest, suggest};
pub use template::{
    Asked, Filler, Guard, Insertion, Limits, Place, Placeholder, Rules, expand, expand_by,
    expand_with, is_name, is_template, locale_of, placeholders,
};
