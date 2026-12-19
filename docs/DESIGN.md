# Design

Decisions that hold until there is a good reason to change them.

1. **JSON is data.** No expressions, no functions. Repetition and conditions
   over supplied data are bounded. This keeps documents safe to render and
   errors easy to explain to the program that wrote them.
2. **One pipeline.** JSON, checked model, styled tree, layout into frames,
   output. Frames know nothing of PDF; PDF, SVG, PNG and HTML are ways to
   draw the same frames.
3. **The layout is ours.** Line breaking, pages, columns, tables, floats,
   footnotes, charts and mathematics live here. Writing the PDF format, shaping
   glyphs and hyphenation patterns come from established pure-Rust crates
   (`krilla`, `harfrust`, `hypher`). SVG is written and PNG pages are drawn by
   Medu itself; crates only read and write the picture files.
4. **Simple by default, complete on demand.** A heading, a paragraph and a
   table need a few words of JSON and look good. Everything can be adjusted.
5. **Typst is the yardstick**, as a tool in development only. It is never a
   dependency of a shipped crate. Its source is Apache-2.0: where adapting a
   part is better than writing it, the notice is kept and `NOTICE` says so.
6. **Heavy features are switches**: syntax highlighting, bibliography styles,
   large fonts.
