# Medu

Typeset documents from JSON.

*Medu netjer*, "the god's words", is what the Egyptians called their
hieroglyphs. Djehuti is said to have invented them.

An AI agent, or any other program, describes a document as JSON: headings,
text, tables, figures, formulas, a template. Medu checks it, says exactly what
is wrong, and sets it as a PDF with the typography of a professional
typesetting system. The JSON is data: nothing in it is executed.

- **Rust only.** A library and a small command line program. No browser, no
  JavaScript, no external program.
- **Few dependencies.** The layout is Medu's own.
- **Safe with hostile input.** No network, no files beyond those handed over,
  and limits on size, depth, pages and time.

Medu is at its very beginning. What works is ticked in the
[roadmap](docs/ROADMAP.md).
