# Embedding Medu

How a program uses Medu as a Rust library, without the command line. Everything
goes in as values and bytes and comes out as bytes; the library never takes a
file path.

## Dependency

```toml
medu = { git = "https://github.com/theaisecurityarchitect/medu.git", rev = "<commit>", default-features = false, features = ["bundled-fonts"] }
```

The repository is private: git needs read access to it and to Iteru, which
Medu fetches by itself (also pinned to a commit, in `crates/medu/Cargo.toml`).
A program that uses Iteru as well should name the same commit of Iteru, or
patch both to one source; otherwise Cargo builds two copies of it.

`medu-template`, the part that fills data into documents, lives in the same
repository and is fetched with the same `git` and `rev`.

## Making a file

```rust
let fonts = medu::FontBook::new();          // the bundled fonts, if the feature is on
let mut files = medu::Files::new();         // pictures, attachments, CSL styles ...
files.insert("logo.png", logo_bytes);       // false if too large: refuse, do not go on
let limits = medu::Limits::default();
let input = medu::Input {
    json: &document_text,                   // the document as JSON text
    data: Some(&data_value),                // serde_json::Value, laid over the document's own data
    fonts: &fonts,
    files: &files,
    limits: &limits,
};
let made = medu::render(&input)?;           // PDF: made.pdf: Vec<u8>, made.pages, made.warnings
let html = medu::render_html(&input)?;      // HTML: html.html: String, html.warnings
```

Pictures of pages, PNG or SVG, come one by one to a closure, so that a large
document is never held as pictures all at once:

```rust
let options = medu::PageOptions {
    format: medu::PageFormat::Png { ppi: 144.0 },
    transparent: false,
    pages: vec![(1, 3)],                    // ranges from 1, ends included; empty for all
};
medu::render_pages(&input, &options, &mut |number, count, bytes| {
    // keep or send `bytes`; an Err(String) here ends the work
    Ok(())
})?;
```

More fonts are added as bytes: `FontBook::add(bytes)` returns how many faces it
took; 0 means the data was not a usable font. `FontBook::empty()` starts
without the bundled ones.

The names a document uses for files (`"src": "logo.png"`) are only looked up
in `Files`. A `data:` address in the document works as well. Nothing else is
reachable.

Other steps, all from text and bytes:

| Function | What it does |
|---|---|
| `medu::expand(json, data, &limits)` | fills in the data and returns the document as JSON, without setting it |
| `medu::theme::apply(json, &theme, &limits)` | lays a theme (JSON value) over a document; returns the new JSON text |
| `medu::csv::read(bytes, CsvOptions::default())` | reads a CSV table as data |
| `medu::templates::get(name)` | ready documents (invoice, letter, ...) by name |
| `medu::parse_with_data` and then `doc.pdf.e_invoice` → `invoice.xml(date)` | the XML of an e-invoice alone |
| `medu::sign::{sign, sign_encrypted, time_request, add_time, verify}` | signatures; keys and certificates come in as PEM text, PDFs as bytes |

## Checking

`medu::check(&input)` sets the document as `render` does but keeps no file:
`Ok(RenderedPages { pages, warnings })`, or the error.

Every error has `Error::to_json()`, made for a program that corrects its own
documents:

```json
{ "error": "syntax",  "message": "...", "line": 3, "column": 14 }
{ "error": "invalid", "problems": [ { "path": "/content/2/rows/0", "message": "...", "hint": "did you mean \"cells\"?" } ] }
{ "error": "layout",  "message": "..." }
{ "error": "output",  "message": "..." }
{ "error": "options", "message": "..." }
```

`path` is a JSON Pointer into the document; after data was filled in, it points
into what `expand` returns. `hint` may be `null`. All problems of a document
come at once, not only the first. Warnings are plain sentences (`Vec<String>`):
the file was made, but something is probably not as meant.

## Schema and examples

| Function | Returns |
|---|---|
| `medu::schema()` | the whole JSON Schema (draft 2020-12) as `serde_json::Value` |
| `medu::topics()` | the names that have a schema and an example of their own: parts of a document, then every element |
| `medu::schema_of(topic)` | the schema of one of them, small enough to read at once; `None` for an unknown name |
| `medu::example(topic)` | a short complete document that shows it, as JSON text; `None` for an unknown name |

`docs/FORMAT.md` describes the same in words.

## Limits

`medu::Limits` (all fields public; the defaults in brackets):

| Field | Bounds |
|---|---|
| `max_input_bytes` | the document text (16 MiB) |
| `max_depth` | the nesting of elements (48) |
| `max_pages` | pages (2000) |
| `max_paragraph_bytes` | one paragraph (256 KiB) |
| `max_rounds` | layouts until page numbers settle (5) |
| `max_time` | wall-clock time of the whole call, including filling in data and writing the file (30 s); `None` for none |
| `template.max_nodes`, `max_bytes`, `max_work`, `max_depth` | what filling in data may produce and cost (2 million values, 64 MiB, 50 million steps, nesting) |
| `max_image_pixels` | one picture (40 million) |
| `max_total_image_pixels` | all different pictures of a document together (250 million) |
| `max_page_pixels` | one page as PNG (100 million) |

Fixed bounds: one file in `Files` 64 MiB, 4096 files, 512 MiB together; one
font 256 MiB. Reaching any bound is an error, never a crash.

Memory is not bounded by a number of bytes; it follows from the bounds above.
A program that has to be sure should also bound its process (for example with
`RLIMIT_AS` or a cgroup), which a sandbox does anyway.

## What the library touches

- **Files**: none. It opens no file and reads no folder; fonts and files come
  only from what is handed over.
- **Network**: none.
- **Environment variables**: none.
- **Threads**: each call that reads or sets a document runs on one thread of
  its own with a 64 MiB stack, started and joined within the call, so that
  deep documents cannot overflow the caller's stack. A call made on that thread
  does not start another. A panic inside becomes an `Error::Output`, provided
  the program is not built with `panic = "abort"`. Nothing runs in the
  background, and nothing is left behind.
- **Clock**: the monotonic clock (`Instant::now`), for `max_time`. The date in a
  document is what the document says; the library does not read the time of
  day. (Only the command line fills in today's date for a signature that has
  none.)
- **Random bytes**: only for PDFs with passwords (feature `encryption`), from
  the operating system (`getrandom`; on Linux the `getrandom` system call).
- **Global state**: the thread-local flag above, a counter that numbers
  diagrams, and, with `diagrams` and `bundled-fonts`, the formula font that is
  lent to Iteru once per process. Nothing of one document reaches another.

In a sandbox the library therefore needs: memory, starting a thread
(`clone`, `mmap` for its stack), the clock, and `getrandom` if documents may
have passwords.

## Features

| Feature | On by default | What it brings | Leave it out when |
|---|---|---|---|
| `bundled-fonts` | yes | Libertinus Serif, DejaVu Sans Mono, New Computer Modern Math (about 4.4 MB) | the program hands in fonts of its own; without any font no text can be set |
| `diagrams` | yes | the `diagram` element, drawn by Iteru, with Liberation Sans (about 820 KB) | no diagrams of nodes and connections are needed |
| `encryption` | yes | PDFs with passwords (AES, random bytes) | passwords are not needed, or there is no source of random bytes |
| `signatures` | yes | `medu::sign` (RSA, P-256, P-384, SHA-1 only to check what others signed) | no PDFs are signed or verified |
| `pdf-pages` | yes | PDF files as pictures in a document and as PNG, with the fonts of PDFium | PDFs are never put into documents |

A document that uses something whose feature is off gets an error that names
the feature (`invalid`, or `layout` for a PDF used as a picture); it does not
fail silently.
