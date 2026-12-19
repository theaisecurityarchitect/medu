//! Themes: what the documents of one house have in common, kept in one place.

use serde_json::{Map, Value};

use crate::{Error, Limits, Problem};

/// Lays a document over a theme and returns the document that results.
///
/// A theme is an object like a document, without `content`: text properties
/// such as `font`, and `page`, `styles`, `components`, `data`, `let`, `info`
/// and `pdf`. What the document says itself always wins: in `styles` one
/// property at a time, in the other objects one entry at a time.
///
/// The paths of problems found later refer to the document this returns.
pub fn apply(json: &str, theme: &Value, limits: &Limits) -> Result<String, Error> {
    let problem = |path: &str, message: String, hint: &str| {
        Error::Invalid(vec![Problem {
            path: path.into(),
            message,
            hint: Some(hint.into()),
        }])
    };
    let Value::Object(theme) = theme else {
        return Err(problem(
            "",
            format!(
                "expected a theme as an object, found {}",
                crate::decode::describe(theme)
            ),
            "write { \"font\": ..., \"styles\": { ... } }",
        ));
    };
    if theme.contains_key("content") {
        return Err(problem(
            "/content",
            "a theme has no content".into(),
            "content that returns goes into \"components\", or into header and footer of \"page\"",
        ));
    }
    let Value::Object(mut doc) = crate::read_json(json, limits)? else {
        // What is wrong with it is said when it is read as a document.
        return Ok(json.to_owned());
    };
    for (key, below) in theme {
        // A version the document does not say is an error of the document.
        if key == "medu" {
            continue;
        }
        let levels = match key.as_str() {
            "styles" => 2,
            "page" | "components" | "data" | "let" | "info" | "pdf" => 1,
            _ => 0,
        };
        put_under(&mut doc, key, below, levels, true);
    }
    serde_json::to_string(&Value::Object(doc)).map_err(|e| Error::Output(e.to_string()))
}

/// Puts a value under a name, unless there is one; objects are filled up
/// `levels` deep. `property` is set where "par-spacing" and "par_spacing" are
/// the same; names that an author chose are taken as they are.
fn put_under(
    map: &mut Map<String, Value>,
    key: &str,
    below: &Value,
    levels: usize,
    property: bool,
) {
    let name = |k: &str| k.replace('-', "_");
    let there = if map.contains_key(key) {
        Some(key.to_owned())
    } else if property {
        map.keys().find(|k| name(k) == name(key)).cloned()
    } else {
        None
    };
    let Some(there) = there else {
        map.insert(key.to_owned(), below.clone());
        return;
    };
    if levels > 0
        && let (Some(Value::Object(above)), Value::Object(below)) = (map.get_mut(&there), below)
    {
        let property = match key {
            "styles" | "components" | "data" | "let" => !property,
            _ => true,
        };
        for (key, value) in below {
            put_under(above, key, value, levels - 1, property);
        }
    }
}
