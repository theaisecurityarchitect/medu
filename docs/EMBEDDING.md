# Embedding Medu

How a program uses Medu as a Rust library, without the command line. Everything
goes in as values and bytes and comes out as bytes; the library never takes a
file path.

## Dependency

```toml
medu = { git = "https://github.com/theaisecurityarchitect/medu.git", rev = "<commit>", default-features = false, features = ["bundled-fonts"] }
```

Medu fetches Iteru by itself, also pinned to a commit, in
`crates/medu/Cargo.toml`. While a repository is not public, git needs read
access to it.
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
| `medu::parse_with_data`, then `if let Some(EInvoice::Data(invoice)) = &doc.pdf.e_invoice` → `invoice.xml(doc.info.date.as_deref())` | the XML of an e-invoice alone |
| `medu::sign::{sign, sign_encrypted, time_request, add_time, verify}` | signatures; keys and certificates come in as PEM text, PDFs as bytes; `sign_encrypted` needs the features `signatures` and `encryption` |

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
come at once, not only the first. Pictures that are missing, damaged or too
large are such problems too (`"path": "/content/1/src"`). Damage within the
pixels is found where they are read, that is for PDF and PNG, and not for
HTML. A `layout` or `output` error has no path: it is about a limit for the
whole document, a font, a source of literature, an attachment that is missing
or the writing itself. Warnings are plain sentences (`Vec<String>`):
the file was made, but something is probably not as meant.

## Schema and examples

| Function | Returns |
|---|---|
| `medu::schema()` | the whole JSON Schema (draft 2020-12) as `serde_json::Value` |
| `medu::topics()` | the names that have a schema and an example of their own: parts of a document, then every element |
| `medu::parts()` | the same names, each with one line that says what it is, for an overview; it builds no schema, so it takes no time |
| `medu::schema_of(topic)` | the schema of one of them, small enough to read at once; `None` for an unknown name |
| `medu::example(topic)` | a short complete document that shows it, as JSON text; `None` for an unknown name |
| `medu::topics_like(name)` | for a name that is no topic, the topics it probably means, best first: `formula` gives `math`, `equation`; `each` gives `data`; `heading-numbering` gives `heading`, ... |
| `medu::unknown_topic(name)` | the sentence to answer such a name with: what it probably means, and all topics there are |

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
| `max_time` | wall-clock time of one call of `render`, `check`, `render_pages` or `render_html`, shared by its steps: filling in data, reading diagrams, layout and writing the file (30 s); `None` for none, though Iteru still gives one diagram at most 20 s. If `template.deadline` is set as well, the earlier end counts for all steps. `render_pdf` and `render_pdf_with_data` share one budget as well. The clock is looked at now and then, so a call ends a little after the time, not to the microsecond |
| `template.max_nodes`, `max_bytes`, `max_work`, `max_depth` | what filling in data may produce and cost (2 million values, 64 MiB, 50 million steps, nesting 160) |
| `max_image_pixels` | one picture (40 million) |
| `max_total_image_pixels` | all different pictures of a document together (250 million) |
| `max_page_pixels` | one page as PNG (100 million) |

Fixed bounds: one file in `Files` 64 MiB, 4096 files, 512 MiB together, names
of 1 to 1024 bytes (`insert` returns `false` otherwise); one font 256 MiB.
Reaching any bound is an error, never a crash.

`expand` and `parse*` take `max_time` from the moment they are called, for
filling in data and reading diagrams. `theme::apply` is bounded by the size of
the document and the theme (`max_input_bytes`), `csv::read` by the size of the
table, and `sign::*` by the size of the PDF; they have no clock. A caller that
needs a hard end bounds the process from outside, which a sandbox does anyway.

Memory is not bounded by a number of bytes; it follows from the bounds above.
A program that has to be sure should also bound its process (for example with
`RLIMIT_AS` or a cgroup), which a sandbox does anyway.

## What the library touches

- **Files**: none. It opens no file and reads no folder; fonts and files come
  only from what is handed over.
- **Network**: none.
- **Environment variables**: none.
- **Threads**: each call that reads or sets a document (`parse*`, `layout*`,
  `render*`, `check`, `check_literature`) runs on one thread of its own with a
  64 MiB stack, started and joined within the call, so that deep documents
  cannot overflow the caller's stack. A call made on that thread does not start
  another. A panic inside becomes an `Error::Output` (for `check_literature`, a
  sentence in the list it returns), provided the program is not built with
  `panic = "abort"`. `expand`, `theme::apply`, `csv::read` and
  `sign::*` run on the caller's thread, and a panic in them is not caught.
  Nothing runs in the background, and nothing is left behind.
- **Clock**: the monotonic clock (`Instant::now`), for `max_time`. The date in a
  document is what the document says; Medu does not read the time of day.
  (Only the command line fills in today's date for a signature that has
  none.) One dependency does: `moxcms`, which reads colour profiles, asks for
  the time of day while it builds a profile and throws it away; it reaches no
  output.
- **Random bytes**: only for PDFs with passwords (feature `encryption`), from
  the operating system through `getrandom`: on Linux the `getrandom` system
  call, and if the kernel lacks it or a filter (seccomp) refuses it, the files `/dev/random` (to wait until the
  system has enough chance) and `/dev/urandom`.
- **Global state**: the thread-local flag above; a thread-local colour profile
  for print while a document that has one is set, and the usual profile, read
  once; a counter that numbers diagrams; with `diagrams`, Iteru's fonts and its
  memory of the widths of up to 20,000 short words (at most 48 bytes each) for
  each of normal and bold,
  which outlives the call, so words of one document's diagrams stay in the
  memory of the process; and, with `diagrams` and `bundled-fonts`, the formula
  font that is lent to Iteru once per process. None of it changes what another
  document looks like.

In a sandbox the library therefore needs: memory, starting a thread
(`clone`, `mmap` for its stack), the clock, and `getrandom` (or `/dev/random`
and `/dev/urandom`) if documents may have passwords. A process that sets documents
for several people one after another keeps the remembered diagram words above;
start a fresh process per person if that matters.

## Features

| Feature | On by default | What it brings | Leave it out when |
|---|---|---|---|
| `bundled-fonts` | yes | Libertinus Serif, DejaVu Sans Mono, New Computer Modern Math (about 3 MB, packed; unpacked once for the whole program into 4.4 MB of memory) | the program hands in fonts of its own; without any font no text can be set |
| `diagrams` | yes | the `diagram` element, drawn by Iteru, with Liberation Sans (about 820 KB) | no diagrams of nodes and connections are needed |
| `encryption` | yes | PDFs with passwords (AES, random bytes) | passwords are not needed, or there is no source of random bytes |
| `signatures` | yes | `medu::sign` (RSA, P-256, P-384, SHA-1 only to check what others signed) | no PDFs are signed or verified |
| `pdf-pages` | yes | PDF files as pictures in a document and as PNG, with the fonts of PDFium | PDFs are never put into documents |

A document that uses diagrams, passwords or PDFs as pictures while the feature
is off gets an `invalid` error that names the feature; it does not fail
silently. `medu::font::math()` is the font for formulas as bytes, there with
`bundled-fonts`: a program that has other libraries set formulas can lend it to
them instead of carrying it twice. Without `bundled-fonts` and
without fonts handed over, text cannot be set: a `layout` error says that no
fonts are available. Without `signatures` there is no `medu::sign`.
