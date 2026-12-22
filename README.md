# Medu

Typeset documents from JSON.

*Medu netjer*, "the god's words", is what the Egyptians called their
hieroglyphs. Djehuti is said to have invented them.

An AI agent, or any other program, describes a document as JSON: headings,
text, tables, figures, formulas, a template. Medu checks it, says exactly what
is wrong, and sets it as a PDF, as SVG or PNG pictures of its pages, or as a web page, with the
typography of a professional typesetting system. The JSON is data: nothing in it is executed.

- **Rust only.** A library and a small command line program. No browser, no
  JavaScript, no external program.
- **Few dependencies.** The layout is Medu's own.
- **Safe with hostile input.** No network, no files beyond those handed over,
  and limits on size, depth, pages and time.

Medu is at its beginning. What works is ticked in the
[roadmap](docs/ROADMAP.md); the format is described in
[docs/FORMAT.md](docs/FORMAT.md).

## Use

```sh
medu render invoice.json -o invoice.pdf     # set a document
medu render in.json -o out.pdf --font Brand.ttf --json
medu render in.json -o page.png --pages 1-3 --ppi 200    # page-1.png and on
medu render in.json -o page.html            # one web page, without scripts
medu template invoice --lang de -o invoice.json   # a ready-made one to start from
medu render letter.json --theme house.json --data customer.json -o letter.pdf
medu check invoice.json                     # only say what is wrong
medu schema > medu.schema.json              # the JSON Schema of the format
medu schema table                           # the same for one element, in short
medu example table                          # a short document that shows it
medu fonts                                  # the fonts Medu knows
```

`render` and `check` end with 0 if all is well, 1 if the document is not
valid or cannot be set, and 2 if the command itself was wrong. With `--json`
problems are printed as data: each with its place in the document, the
reason, and a hint.

```json
{ "medu": 1, "content": [{ "type": "heading", "text": "Hello" }, "A first paragraph."] }
```

From Rust:

```rust
let fonts = medu::font::FontBook::new();
let out = medu::render_pdf(json, &fonts, &medu::Limits::default())?;
std::fs::write("out.pdf", out.pdf)?;
// medu::render_pages makes SVG or PNG pictures of the pages,
// medu::render_html one web page.
```

## Examples

`examples/` holds an invoice, a report and a contract, each as Medu JSON and
as a Typst source that describes the same pages. Typst is the yardstick
during development: `tools/compare` renders both PDFs and counts the pixels
that differ. Typst is not part of Medu and is not shipped with it.

## Building

Medu fetches its sister project Iteru, which draws the diagrams, from its
repository on GitHub, pinned to one commit in `crates/medu/Cargo.toml`.
`.cargo/config.toml` has git itself fetch it, with the credentials it already
has, should the repository not be public. Cargo asks for Iteru even when the feature `diagrams` is off.
To embed Medu in a program, see `docs/EMBEDDING.md`; what it guards against,
and what not, is in `docs/THREAT-MODEL.md`.

## Fonts

Medu carries Libertinus Serif (SIL Open Font License), DejaVu Sans Mono
(Bitstream Vera and DejaVu licence) and New Computer Modern Math (GUST Font
License), about 4.4 MB together and 3 MB in the program, where they are packed; see `crates/medu/fonts`. Building without
the `bundled-fonts` feature leaves them out. Diagrams bring Liberation Sans
along (SIL Open Font License, about 820 KB); it belongs to the feature
`diagrams`. Pages of PDF files whose
fonts are missing are shown with fonts from PDFium (BSD licence); they belong
to the feature `pdf-pages`, which can be left out like the others. Further fonts are handed over as
files; Medu never looks for fonts on the system.
