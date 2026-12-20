# Roadmap

The goal: everything the typesetting system Typst can put on a page, at the
same quality, described in JSON instead of a programming language; plus what
business documents need beyond that. An item is ticked when it works, has been
compared page by page with Typst's output where Typst has it, and is documented.

## 1. Foundation
- [x] JSON format with a version, a JSON Schema generated from the Rust types, and errors with the path, the reason and a suggestion
- [x] Library API and command line program: `render`, `check`, `schema`
- [x] Limits for input size, depth, pages, images, layout rounds and time; hostile input tests and fuzzing
- [x] The same input gives the same bytes
- [x] Lengths (absolute, em, percent, fractions), angles, alignment, directions
- [x] Styles: defaults by element type, named styles, inheritance, themes
- [x] Comparison tool: the same document set by Medu and by Typst, as pictures and as numbers (development only)
- [x] A stable core of the format that other programs can share ([CORE.md](CORE.md)), held by a test

## 2. Text
- [x] Font discovery from given files and bundled fonts, fallback per character, weights, widths, styles, variable fonts
- [x] Shaping with ligatures, kerning, OpenType features, stylistic sets, number styles, small capitals
- [x] Paragraphs with optimised line breaking, justification, hyphenation by language, widow, orphan and runt costs
- [x] First line indent, hanging indent, leading, spacing, tracking, character-level justification
- [x] Right-to-left and mixed text; Chinese, Japanese and Korean text with their spacing rules; complex scripts
- [x] Lines that end between words in Thai, Lao, Khmer and Burmese, which write no spaces
- [x] Smart quotes by language, dashes, non-breaking and soft characters, explicit line breaks
- [x] Emphasis, strong, underline, overline, strike, highlight, sub- and superscript, upper and lower case
- [x] Fill and stroke of text, gradients on text, baseline shift, colour emoji
- [x] Code in lines and blocks with line numbers, marked lines and colours for about twenty languages
- [x] Paragraph line numbers

## 3. Page and layout
- [x] Paper sizes, orientation, margins (also inside and outside), binding, background and foreground, fill, automatic height
- [x] Headers, footers, page numbers and their patterns; changes of the page setup within a document
- [x] Page breaks (also to odd or even), column breaks, weak spacing
- [x] Blocks and boxes: size, inset, outset, radius, stroke, fill, clipping, keeping together, sticky
- [x] Columns, also within blocks, and balancing
- [x] Stack, grid, alignment, padding, horizontal and vertical space, repeat
- [x] Placement and floating elements, page-wide floats in columns
- [x] Move, rotate, scale, skew, hide
- [x] Sizes that depend on the available space: shares, percentages, content that shrinks or grows to fit, the first of several versions that fits

## 4. Document elements
- [x] Title, headings with numbering and outline control
- [x] Bulleted, numbered and term lists: nesting, markers, patterns, tight and wide
- [x] Tables: automatic, fixed and fractional columns, row and column spans, strokes per edge, striping, repeated header and footer, headers of several levels, breaking rows over pages
- [x] Figures with captions, kinds, supplements, placement
- [x] Footnotes, also across pages, columns and in tables
- [x] Table of contents, lists of figures and tables
- [x] Labels, references, links inside and outside the document
- [x] Quotes, dividers
- [x] Counters, numbering patterns in many number systems, numbers within chapters, texts and sums carried to headers and footers
- [x] Metadata and document information
- [x] Bibliography and citations: BibTeX and CSL-JSON sources, works in the document, four own styles, CSL files

## 5. Drawing and pictures
- [x] PNG, JPEG, GIF, WebP and SVG as pictures; fit, scaling, alternative text
- [x] Pages of PDF files as pictures, drawn anew, with their letters as text; 280 files of many programs were compared with their originals, and the results pass veraPDF
- [x] Colour profiles of pictures, also those of printing colours: kept in the PDF, turned into sRGB elsewhere
- [x] Line, rectangle, square, circle, ellipse, polygon, curves
- [x] Strokes: dashes, caps, joins
- [x] Colours: RGB, CMYK, grey, Oklab, Oklch, HSL, HSV, linear RGB
- [x] Gradients: linear, radial, conic
- [x] Tilings: stripes, grid, dots and checks, and content of one's own
- [x] Charts: bar, stacked, line, area, pie, scatter, with axes, legends and accessible descriptions
- [x] Diagrams of nodes and connections, sequences, time plans and the other kinds of Mermaid, drawn by the sister project Iteru; as text or JSON
- [x] QR codes, Data Matrix, Aztec and PDF417; bar codes Code 128, Code 39, EAN-13, EAN-8, UPC-A, ITF, ITF-14 and GS1-128, with their digits; all kinds and sizes were read back by the scanner of macOS

## 6. Mathematics
- [x] The formula notation of LaTeX in a string
- [x] Formulas as structured JSON
- [x] Inline and block equations, numbering, references, alignment over lines
- [x] Equations of several lines that break over pages, with a number for each line
- [x] OpenType math fonts: attachments, limits, fractions, roots, primes, accents, stretched brackets
- [x] Matrices, vectors, cases, binomials, cancel, under- and overbraces
- [x] Styles and alphabets, operators, spacing classes, symbols by name

## 7. Templates and data
- [x] Reusable components with parameters
- [x] Bounded repetition and conditions over supplied data; no general programming language
- [x] Data from CSV and JSON handed over by the caller; formats for numbers, dates and currencies by language
- [x] Calculated totals
- [x] Company templates: logo, colours, fonts, letterhead; ready-made ones for invoice, electronic invoice, offer, contract, report, letter, minutes, CV and slides, in German and English

## 8. Output
- [x] PDF 1.4 to 2.0 with subset fonts, bookmarks, named destinations, page labels
- [x] PDF/A-1 to PDF/A-4 in all levels; the examples pass veraPDF in each of them
- [x] PDF/UA-1 and tagged PDF: structure, table headers, alternative text, artifacts and language; the examples pass veraPDF, which cannot judge what only a person can
- [x] File attachments
- [x] Electronic invoices (ZUGFeRD, Factur-X, XRechnung): from data, calculated and checked, or from XML handed over; samples of every kind of tax pass the validator of KoSIT (XRechnung 3.0.2, EN 16931) and the PDFs pass veraPDF
- [x] PNG and SVG pages: every kind of content, gradients, patterns, pictures and colour glyphs; without the colour profiles of pictures, and text in SVG as outlines
- [x] HTML: one file without scripts whose text finds its own lines; structure, links, notes, tables, fields, pictures and formulas as drawings. Layout that belongs to a page (headers, free placing) is not kept

## 9. Beyond typesetting
- [x] Form fields to fill in: text, boxes, buttons, choices, lists and room for signatures; also in PDF/A and PDF/UA
- [x] Digital signatures (PAdES B-B with RSA, P-256 and P-384, several in one file)
- [x] Signatures with a time from a trusted source, whose question and answer are files, and in files that are encrypted in the same step
- [x] Encryption with passwords and permissions (AES with keys of 256 bits)
- [x] Watermarks
- [x] Redaction before output: what is blacked out never reaches the file

## 10. What the first nine left open
- [x] Data Matrix as a rectangle, in the six sizes of ISO/IEC 16022
- [x] HTML: columns and grids for layout keep their form where the screen is wide enough; shapes without text; radio buttons with equal values
- [x] CMYK colours in PNG, SVG and HTML as a printing profile shows them, also one handed over, which goes into the PDF and allows them in PDF/A
- [x] Signatures: whether a certificate is trusted or was revoked, with anchors, lists and answers handed over by the caller; a check of signed files
- [x] Form fields of a foreign PDF are shown on request; those whose look differs from their value are found and reported
- [x] CSL: styles that refer to another one, gender of ordinals, `line-spacing` and `entry-spacing`, `second-field-align` in the margin
- [x] Large and deeply nested documents: less time and less memory (a table of 40000 rows on 1026 pages: 1.4 s and 0.7 GB, before 2.2 s and 3.1 GB)
- [x] Form fields that stand turned; a picture in a signature
- [x] All pages of a PDF, or some of them, shown one after the other
- [x] Charts: histogram and box plot
- [x] `medu check` gives the warnings of the layout too
