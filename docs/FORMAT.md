# The document format

A Medu document is one JSON object. This page is a guide; the complete list of
elements and properties, with a description of each, is the JSON Schema that
`medu schema` prints. Every example on this page is rendered by the tests.

The whole schema is long. `medu schema table` prints that of one element, and
`medu example table` a short document with it; `medu example` lists all
elements, and the parts `document`, `text`, `paint`, `page`, `data`, `pdf`,
`invoice` and `work` (an entry of the literature). A program or a model that
writes documents needs only those it uses, and `medu check` tells it what is
wrong and where.

Only what is described here works today. The [roadmap](ROADMAP.md) says what
is still to come. The part that will not change any more is in
[CORE.md](CORE.md).

Three things that are easily overlooked:

- **Electronic invoices** (ZUGFeRD, Factur-X, XRechnung) are ready to use: give
  the invoice as data in `pdf.e_invoice`, and Medu calculates it, writes the
  XML and puts it into the PDF. See
  [Electronic invoices](#electronic-invoices).
- **What counts itself prints its own words.** A `ref` prints "Figure 1",
  "Section 2.1" or "Equation 1", a `figure` with a caption "Figure 1: ...", a
  numbered heading its number. Write "see ", not "see Equation ", in front of a
  `ref`.
- **`medu check` tells what is wrong**, with the place, and warns of what is
  probably not meant.

## The smallest document

```json
{ "medu": 1, "content": ["Hello."] }
```

`medu` is the version of the format and must be `1`. `content` is what stands
on the pages. If `medu` is missing, a document with `content` is read as version
1, with a warning.

A few names that can mean only one thing are understood as well, with a warning
that says the right one: `size` or `height` for the `amount` of a `space`, and
a form of chart such as `"bar"` as the `type` of an element with `series`.

## Content

Content is an array of blocks. Inside it,

- a string is a paragraph,
- an object with a `"type"` is an element,
- an array is one paragraph made of several pieces of text.

```json
{
  "medu": 1,
  "content": [
    { "type": "heading", "text": "Report" },
    "A paragraph is just a string.",
    ["A paragraph with ", { "type": "strong", "text": "bold" }, " and ",
     { "type": "emph", "text": "italic" }, " words."],
    { "type": "paragraph", "text": "The long form of a paragraph.", "align": "center" }
  ]
}
```

A line break inside a string (`\n`) ends the line. Property names may be
written with `_` or `-`: `par_spacing` and `par-spacing` are the same.

## Values

| Value | Written as |
|---|---|
| Length | a number of points, or `"12pt"`, `"2.5cm"`, `"10mm"`, `"1in"`, `"1.2em"` |
| Relative length | a length, `"50%"`, or both: `"100% - 2cm"` |
| Track or space size | a relative length, `"auto"`, or a share of what is left: `"1fr"` |
| Colour | `"#1a2b3c"`, `"#abc"`, a name such as `"navy"`, `"rgb(20, 40, 60)"`, `"luma(40%)"`, `"cmyk(0%, 50%, 100%, 0%)"`, `"oklab(...)"`, `"oklch(60% 0.15 250)"`, `"hsl(...)"`, `"hsv(...)"`, `"linear-rgb(...)"` |
| Alignment | `"left"`, `"center"`, `"right"`, `"start"`, `"end"`, `"top"`, `"horizon"`, `"bottom"`, or one of each: `"right bottom"` |
| Stroke | `"0.5pt + #999"`, a length, a colour, `"none"`, or an object with `thickness`, `paint`, `dash`, `cap`, `join`: see [Shapes, gradients, patterns](#shapes-gradients-patterns) |
| Fill, text colour | a colour, a gradient or a pattern: see [Shapes, gradients, patterns](#shapes-gradients-patterns) |
| Sides | one value for all, or an object with `left`, `right`, `top`, `bottom`, `x`, `y`, `rest` |

`em` is the current font size.

## Text properties

These may be set on the document, on any element that holds text, and in a
style. They are inherited by everything inside.

`font`, `size`, `weight` (100 to 900, or `"bold"`), `italic`, `color`,
`text-stroke` (an outline around the letters),
`tracking`, `word-spacing`, `lang`, `region`, `hyphenate`, `justify`, `align`,
`leading`, `par-spacing`, `first-line-indent`, `hanging-indent`, `linebreaks`
(`auto`, `simple`, `optimized`), `kerning`, `ligatures`, `features`,
`number-type` (`lining`, `old-style`), `number-width` (`proportional`,
`tabular`), `smallcaps`, `case` (`upper`, `lower`), `underline`, `strike`,
`overline`, `highlight`, `baseline-shift`, `dir` (`ltr`, `rtl`), `top-edge`,
`bottom-edge`, `overhang`, `font-width`, `variations`, `costs`,
`justification-limits`, `line-numbers`, `cjk-latin-spacing`, `smart-quotes`.

```json
{
  "medu": 1,
  "lang": "de",
  "justify": true,
  "size": "10pt",
  "content": [
    "Blocksatz mit Silbentrennung nach den Regeln der gewählten Sprache; die Zeilenumbrüche werden für den ganzen Absatz zugleich gewählt.",
    { "type": "paragraph", "text": "1234567890", "number-type": "old-style", "tracking": "0.5pt" }
  ]
}
```

Text within a paragraph: `span` (only carries properties), `strong`, `emph`,
`underline`, `strike`, `overline`, `highlight`, `sub`, `super`, `smallcaps`,
`upper`, `lower`, `link`, `linebreak`, `box`, `page-number`, `page-count`.

```json
{
  "medu": 1,
  "content": [
    ["H", { "type": "sub", "text": "2" }, "O, see ",
     { "type": "link", "to": "https://example.com", "text": "the site" },
     " or ", { "type": "link", "to": "intro", "text": "the introduction" }, "."],
    { "type": "heading", "text": "Introduction", "label": "intro" }
  ]
}
```

`underline`, `strike` and `overline` are `true`, or an object that says how
the line looks: `stroke`, `offset` (below the baseline), `extent` (beyond the
text; negative makes the line shorter), `evade` (gaps where letters cross it;
on for lines under and over the text) and `background`. `highlight` is a
colour or an object with `fill`, `stroke`, `radius`, `extent`, `top-edge` and
`bottom-edge`. A `linebreak` with `"justify": true` stretches the line it ends.

`sub`, `super` and `baseline-shift` (positive is up) move letters without
pushing the lines apart. A `box` in a line has `width`, `height`, `baseline`
(positive is up) and all that a `block` draws; a width such as `"1fr"` takes
its share of the room the line has left.

```json
{
  "medu": 1,
  "content": [
    ["The ", { "type": "span", "underline": { "stroke": "1.5pt + #c33", "offset": "2pt" }, "text": "jury" },
     " said ", { "type": "span", "highlight": { "fill": "#dfd", "stroke": "0.5pt + #393", "radius": "2pt" }, "text": "yes" }, "."]
  ]
}
```

**Lines.** `costs` says how hard line and page breaks try to avoid
`hyphenation`, a `runt` (a word alone in the last line), a `widow` and an
`orphan` (a line alone on a page); 100% is usual, 0% does not care. The first
two need `linebreaks` that are weighed for the whole paragraph: they are with
`justify` or once one of the two is set, unless `linebreaks` is `simple`.
`justification-limits` says how far justified lines may change the `spacing`
between words (66.67% to 150% of it, as percentages) and what they may add between letters as
`tracking` (nothing). Web addresses break between their parts, without a
hyphen. `line-numbers` sets numbers beside the lines: `true`, a pattern, or an
object with `pattern`, `count` (`document`, `page`), `every`, `distance`,
`side`, `align` and `style`. Headers, footers, notes and the headings a table
repeats are not counted, and lines beside each other in a table share a number.

```json
{
  "medu": 1,
  "justify": true,
  "line-numbers": { "pattern": "1", "every": 5, "style": { "size": "8pt", "color": "#777" } },
  "content": [
    { "type": "paragraph",
      "costs": { "hyphenation": "300%", "widow": "0%" },
      "justification-limits": { "tracking": { "min": "-0.01em", "max": "0.02em" } },
      "text": "Counsel often refer to a passage by the number of its line." }
  ]
}
```

**Fonts.** Other fonts than those that come along are handed over by the
caller. Of a family the face nearest to `weight`, `italic` and `font-width`
(50% to 200%) is taken. In a variable font these and the optical size set its
axes; `variations` sets others, such as `{ "GRAD": 50 }`. A warning says so if
no font has a feature or an axis that was asked for, or no italic letters. If a
font or a letter is missing, the warning names the fonts there are.

**From right to left.** In Arabic, Hebrew and other languages written that way,
or with `"dir": "rtl"`, lines, lists, columns of tables and pages begin on the
right. `left` and `right` stay what they say; `start` and `end` turn around.

**Chinese and Japanese.** Punctuation marks give away the empty half of their
square where they meet or stand at the ends of a line, after the customs of
`lang` and `region`. A quarter of an em stands between their signs and Latin
letters or digits; `cjk-latin-spacing` switches it off. Text runs in rows, not
in columns from top to bottom.

A link leads to a label in the document, or to an `http`, `https`, `mailto`
or `tel` address. Nothing else leaves the document. An address may hold letters
such as `ü`; in the PDF they are written the way all programs read them
(`xn--mnchen-3ya.de`, `%C3%BC`). A backslash in an `http` or `https` address
is written as a slash, as browsers read it. From outside, the place of
a label is reached by its name, as in `report.pdf#intro`, in readers that know
this.

## Styles

`styles` gives names to sets of properties. A style named like an element type
(`heading`, `heading2`, `table`, `cell`, `block`, ...) applies to every such
element that is written as an object. Other styles are used with `"style": "name"` or a list of names.
A style may build on others with `extends`. What is written on the element
itself wins.

```json
{
  "medu": 1,
  "styles": {
    "heading": { "color": "#1f3a5f" },
    "heading2": { "size": "12pt" },
    "note": { "size": "9pt", "color": "#555" },
    "warning": { "extends": "note", "color": "#a00", "weight": "bold" }
  },
  "content": [
    { "type": "heading", "text": "Terms" },
    { "type": "heading", "level": 2, "text": "Payment" },
    { "type": "paragraph", "style": "note", "text": "Within 14 days." },
    { "type": "paragraph", "style": "warning", "text": "Late fees apply." }
  ]
}
```

## The page

```json
{
  "medu": 1,
  "page": {
    "paper": "a4",
    "margin": { "x": "2.5cm", "top": "3cm", "bottom": "2.5cm" },
    "header": [{ "type": "paragraph", "align": "right", "size": "9pt", "text": "Example Ltd" }],
    "footer": [{ "type": "paragraph", "align": "center", "size": "9pt",
                 "text": ["Page ", { "type": "page-number" }, " of ", { "type": "page-count" }] }]
  },
  "info": { "title": "Example", "author": "Example Ltd", "keywords": ["one", "two"] },
  "content": ["First page.", { "type": "pagebreak" }, "Second page."]
}
```

`page` also takes `width`, `height`, `landscape`, `columns`, `column-gutter`,
`fill`, `background`, `foreground`, `watermark`, `numbering` (such as `"1"`, `"i"` or
`"1 / 1"`), `number-align`, `binding`, `header-ascent` and `footer-descent`.
Margins may be given as `inside` and `outside` for double-sided documents.

A page break can change the page setup from there on: `page` names what is to
be different, the rest stays (also the margins of the sides not named), and
`null` takes a header or footer away. With
`number` counting starts anew. References and the table of contents show the
numbers as the pages do.

```json
{
  "medu": 1,
  "page": { "paper": "a4", "numbering": "i", "header": ["Preface"] },
  "content": [
    { "type": "outline" },
    { "type": "pagebreak", "number": 1, "page": { "numbering": "1", "header": null } },
    { "type": "heading", "text": "The report" },
    { "type": "pagebreak", "page": { "landscape": true, "columns": 2 } },
    { "type": "heading", "text": "Wide tables" }
  ]
}
```

`page-number` also works in the text. In the header of a table that repeats
over pages it shows the number of the first one.

A `watermark` lies large across every page: `"watermark": "Draft"`, or an object
with `text`, `angle` (clockwise; by default it rises along the diagonal),
`cover` (how much of the page it fills, 0.7 by default) and text properties
such as `size` and `color`. It lies behind the content, so filled areas cover
it; with `"front": true` it lies over everything and lets it through. It is no
part of the text that is read out, so say it there as well if it matters.

`info` is written into the PDF: `title`, `author`, `subject`, `keywords`,
`date`.

## Blocks

| Element | What it is |
|---|---|
| `paragraph` | A paragraph: `text` |
| `heading` | `text`, `level` 1 to 6, `numbering` such as `"1.1"`, `label`, `outlined`, `bookmarked` |
| `block` | A box around `content`: `width`, `height`, `inset`, `outset`, `fill`, `stroke`, `radius`, `clip`, `breakable`, `sticky`, `spacing` |
| `pad` | `content` with `padding` around it |
| `stack` | `items` one below the other with `spacing`, or side by side with `dir`: `"ltr"`; `above` and `below` in them do nothing. Without `spacing`, text stands as far from its neighbours as the lines of a paragraph, side by side `1em`; shapes and pictures touch each other. `"spacing": 0` lets everything touch |
| `table`, `grid` | See below |
| `list`, `enum`, `terms` | See below |
| `space` | Vertical space: `amount`, `weak` |
| `flush` | Floating content so far comes before what follows |
| `pagebreak`, `colbreak` | A new page (`to`: `odd` or `even`; `page` and `number`, see [The page](#the-page)) or column; `weak` |
| `line`, `divider` | A line: `length`, `angle`, `start`, `end`, `stroke` |
| `image` | A picture, see below |
| `rect`, `ellipse`, `circle` | A shape, optionally with `content` inside |

```json
{
  "medu": 1,
  "content": [
    { "type": "block", "fill": "#f4f6f8", "stroke": { "left": "2pt + #1f3a5f" },
      "inset": "8pt", "radius": "2pt",
      "content": ["A note in a box.", "With two paragraphs."] },
    { "type": "space", "amount": "1cm" },
    { "type": "divider", "stroke": "0.5pt + #999" },
    { "type": "rect", "width": "3cm", "height": "1cm", "fill": "#dde", "radius": "3pt" }
  ]
}
```

`above` and `below` set the space before and after a block; text, lists,
tables, boxes, shapes, pictures and formulas take them. Between two blocks what
is set counts before what is usual, and the larger of two that are set; at the
top of a page or box there is none. An `em` is measured in the text around the block.

A block without a `width` is as wide as the room it has. Its `align` places
what is in it and the block itself, if it is narrower. The `radius` of a corner
is that of the outer edge of its border, and `clip` cuts content off at the
inner edge.

## Columns

`columns` sets content side by side in `count` columns (2 by default) with a
`gutter` between them. The first column is filled before the second, and
content that does not fit goes on over the page; `colbreak` moves to the next
column. With `"balance": true` the columns end at the same height, as long as
the content ends on the page it begins on or on the next one. Where the height
is open, as in a table cell or on a page of automatic height, columns are
always balanced. To set whole
pages in columns use `columns` in `page`.

```json
{
  "medu": 1,
  "content": [
    {
      "type": "columns",
      "count": 2,
      "balance": true,
      "content": ["The first paragraph of the text.", "The second one.", "The third."]
    }
  ]
}
```

## Placing, turning, scaling

- `place` puts content over the page without taking up room. `align` says
  where in the container: `"bottom right"`, or only `"right"` for the height
  the text has come to. `dx` and `dy` move it from there.
- `move` draws content elsewhere by `dx` and `dy`; its room stays.
- `rotate` turns by `angle`, clockwise, around `origin` (the centre by
  default).
- `scale` takes `x` and `y` as a factor (`"150%"`) or as the size to reach
  (`"4cm"`); with one of them the other follows. Negative factors mirror.
- `skew` slants by the angles `ax` and `ay`.
- `hide` keeps the room of its content but shows nothing. The content is not
  in the PDF at all, so it cannot be found there either.

With `"float": true` a `place` takes room after all: it goes to the top or
bottom of the column, whichever `align` names or is nearer, and the text flows
on around it. A `figure` floats when it has a `placement` (`"top"`, `"bottom"`
or `"auto"`). `"scope": "page"` lets both span all columns of the page or of the
`columns` they stand in; `clearance` is the space next to the text. Floating
content keeps its order, and what finds no room waits for the next column or
page. `flush` puts all that still waits before what follows.

```json
{
  "medu": 1,
  "page": { "columns": 2 },
  "content": [
    "The text goes on while the figure stands at the top of the page.",
    {
      "type": "figure",
      "placement": "top",
      "scope": "page",
      "caption": "Over both columns.",
      "content": [{ "type": "rect", "width": "100%", "height": "3cm", "fill": "#dddddd" }]
    },
    { "type": "flush" },
    "This comes after the figure."
  ]
}
```

Turned, scaled and slanted content keeps the room it had before; with
`"reflow": true` it takes the room it covers.

```json
{
  "medu": 1,
  "content": [
    { "type": "place", "align": "top right", "content": ["DRAFT"] },
    { "type": "rotate", "angle": 90, "reflow": true, "content": ["Set upright"] },
    { "type": "scale", "x": "150%", "reflow": true, "content": ["Larger"] },
    ["A word ", { "type": "box", "content": [{ "type": "skew", "ax": "-12deg", "content": ["slanted"] }] }, " in a line."]
  ]
}
```

Content can also follow the room there is:

- `fit` makes its content smaller until it fits `width` and `height`; by default
  all the width there is and the height of the page. Text gets more words in a
  line as it shrinks. With `"grow": true` smaller content is made larger.
  What is too wide for a box or a column of a fixed width inside of it does
  not count, as it would stay so.
- `choose` takes the first of its `options` that fits, or the last one if none
  does. What is counted or referred to cannot stand in it (headings, figures,
  footnotes, citations, numbered equations), because one version is shown.

Both stay on one page, and neither can stand within the other.

```json
{
  "medu": 1,
  "content": [
    { "type": "fit", "height": "2cm", "content": [
        "A long text that has to find room in a small field, such as the back of a card, whatever its length." ] },
    { "type": "choose", "options": [
        [{ "type": "table", "columns": ["12cm", "12cm"], "rows": [["Wide", "table"]] }],
        [{ "type": "table", "columns": 1, "rows": [["Narrow"], ["table"]] }] ] }
  ]
}
```

## Forms

A `field` is filled in by those who open the PDF. It stands in a line of text,
in a cell of a table or on its own.

| `kind` | What it is | Its own properties |
|---|---|---|
| `text` (default) | One or more `lines` | `max_length`, `comb` (a place for each character), `password` |
| `checkbox` | A box to tick | `checked`; `value` is what the form gets, `Yes` by default |
| `radio` | One of several buttons of the same `name` | `value` (needed), `checked` |
| `choice` | A list that folds out | `options`, `editable` |
| `list` | A list that is always open | `options` |
| `signature` | Room for a signature | |

All have a `name`, which a program finds the answer by, a `description` that is
shown and read out, `value`, `required`, `read_only`, `width` (`"1fr"` is the rest of
the line), `height`, `fill` and `stroke`. Fields of the same name show the same
value, on as many pages as they like. Radio buttons of the same name and `value`
are chosen together: if one is `checked`, all of them are.

```json
{
  "medu": 1,
  "content": [
    ["Name ", { "type": "field", "name": "name", "description": "First and last name",
                "required": true, "width": "1fr" }],
    ["Country ", { "type": "field", "name": "country", "kind": "choice", "value": "DE",
                   "options": ["Austria", { "value": "DE", "text": "Germany" }] }],
    ["Payment ", { "type": "field", "name": "pay", "kind": "radio", "value": "card", "checked": true },
     " card ", { "type": "field", "name": "pay", "kind": "radio", "value": "transfer" }, " transfer"],
    [{ "type": "field", "name": "terms", "kind": "checkbox" }, " I accept the terms"]
  ]
}
```

What is typed later is set by the program that shows the PDF, in Helvetica,
Times or Courier, whichever is nearest to the font of the field. Pictures of the
pages show the fields as they are, and so does a PDF with
`"pdf": { "flat_fields": true }`, which nobody can fill in any more. Forms go
together with all standards for archives and with `"ua-1"`. A field that is
turned with what is around it is shown turned. What somebody types into it later
is turned by quarters only, and some programs, such as Preview on a Mac, set it
upright all the same. Programs show fields over everything
else on the page, whatever lies on top in the document. Where a field is cut
off by a block, it is therefore only drawn, and a warning says so. A signature in a header or footer can be signed on the first
page it stands on; on the others it is drawn. The value of a `password` cannot be
given, as everybody could read it in the file. Sending a form, scripts
and sums within a form do not exist here.

## Blacking out

`redact` puts a black bar where `text` would be, or a black box of a `height`
in place of `content`. What is hidden is dropped as soon as the document is
read. It is neither in the PDF nor in its bookmarks or a table of contents, and
a reference to it gives a warning and shows "??". The bar grows in coarse steps, so that its length
does not give a name away; `words` sets it by hand. `reason` is shown on
the bar. Those who have the text read out hear the word "redacted" in the
language of the document.

```json
{
  "medu": 1,
  "data": { "internal": false },
  "content": [
    ["The buyer, ", { "type": "redact", "text": "Jane Example", "shown": "{{internal}}" },
     ", pays ", { "type": "redact", "text": "1,000,000", "reason": "Section 7" }, "."]
  ]
}
```

With `"shown": true` the content is shown after all, so that one template serves
both copies. Keep in mind that the JSON still holds everything, and so does a
file that is attached, or a picture that shows it.

## Shapes, gradients, patterns

`line`, `rect`, `ellipse` and `circle` draw what their names say; `rect`,
`ellipse` and `circle` may hold content. A shape without a fill gets a thin
outline unless `stroke` says otherwise.

- `polygon` takes `points`, each as `[x, y]`, or a number of equal `sides`
  and the `size` of the circle around it.
- `curve` takes a `path`: either steps, or a string in the notation of SVG
  paths with numbers in points. The steps are `move`, `line`, `quad` (with
  `control`), `cubic` (with `from` and `to`) and `close` (`true`, or
  `"smooth"` for a curve back to the start). `"auto"` as `control` or `from`
  continues the last curve without a corner, and `"relative": true` counts
  points from where the last step ended. `width` and `height` stretch the
  outline; `view` names the size of the area it was drawn in, such as
  `[24, 24]` for an icon.
- Where an outline crosses itself, `fill-rule` decides what is inside:
  `"non-zero"` or `"even-odd"`.

Percentages in points refer to the room there is; where the height is open, as
in a table cell or a box, a share of it is zero. Like a line, a polygon or
curve takes the room from its origin to its furthest points.

```json
{
  "medu": 1,
  "content": [
    { "type": "polygon", "points": [["20%", 0], ["60%", 0], ["80%", "2cm"], [0, "2cm"]], "fill": "teal" },
    { "type": "polygon", "sides": 6, "size": "2cm", "stroke": "2pt + navy" },
    { "type": "curve", "stroke": "1.5pt", "path": [
      { "move": [0, 30] }, { "quad": [50, 30], "control": [25, 0] },
      { "quad": [50, 0], "control": "auto", "relative": true } ] },
    { "type": "curve", "width": "1cm", "view": [24, 24], "fill": "#c2185b",
      "path": "M12 2l3.1 6.3L22 9.3l-5 4.9 1.2 6.9L12 17.8l-6.2 3.2L7 14.1 2 9.3l6.9-1z" }
  ]
}
```

The `dash` of a stroke is `solid`, `dotted`, `dashed` or `dash-dotted`; the
last three also with `densely-` or `loosely-` in front. Or it is an array of
the lengths of dashes and gaps in turn, in which `"dot"` is as long as the line
is thick, or an object with such an `array` and the `phase`, the point of the
pattern at which the line begins. `cap` is `butt`, `round` or `square`, `join`
is `miter`, `round` or `bevel`.

```json
{
  "medu": 1,
  "content": [
    { "type": "divider", "stroke": { "thickness": "2pt", "dash": "loosely-dotted", "cap": "round" } },
    { "type": "divider", "stroke": { "dash": { "array": ["6pt", "2pt", "dot", "2pt"], "phase": "3pt" } } },
    ["Name: ", { "type": "box", "width": "1fr", "stroke": { "bottom": "0.5pt" } }, " Date: ",
      { "type": "box", "width": "3cm", "stroke": { "bottom": "0.5pt" } }]
  ]
}
```

A `barcode` is a code to scan. `kind` says which:

| `kind` | holds |
| --- | --- |
| `"qr"` (the default), `"datamatrix"`, `"aztec"`, `"pdf417"` | any text |
| `"code128"` | letters, digits and simple signs |
| `"code39"` | capitals, digits, space and `- . $ / + %` |
| `"itf"` | an even number of digits |
| `"ean13"`, `"ean8"`, `"upca"`, `"itf14"` | a number; its check digit may be left out, but has to be right if it is there |
| `"gs1-128"`, `"gs1-datamatrix"` | parts with their identifiers in brackets, such as `"(01)04012345678901(17)271231(10)AB1"` |

Of the parts of GS1 the length of the identifier, the characters, dates and
check digits are tested, not whether an identifier exists; `"gs1-128"` holds at
most 48 characters. `width` counts with the free space around that scanners
need; `"quiet": false` leaves that space to you, except for digits that stand
beside the bars. `level` says how
much of a `"qr"`, `"aztec"` or `"pdf417"` code may be covered (`"low"`,
`"medium"`, `"quartile"`, `"high"`). With `"shape": "rectangle"` a
`"datamatrix"` or `"gs1-datamatrix"` is two to four times as wide as high, for
narrow places; it holds at most 98 digits or 47 bytes. `show_value` writes below the bars what
they say; `"ean13"`, `"ean8"`, `"upca"` and `"itf14"` do it anyway, unless it is
`false`. An `"itf14"` is as large as it has to be on a box, with a bar above
and below.

```json
{
  "medu": 1,
  "content": [
    { "type": "barcode", "value": "https://example.org/invoice/2026-0001", "width": "3cm" },
    { "type": "barcode", "kind": "ean13", "value": "4006381333931", "height": "1.5cm" },
    { "type": "barcode", "kind": "code128", "value": "PARCEL-0042", "align": "center", "show_value": true },
    { "type": "barcode", "kind": "datamatrix", "shape": "rectangle", "value": "SN 2026-0417" }
  ]
}
```

A QR code for a bank transfer (EPC, "GiroCode") is an ordinary one whose
`value` holds the lines the banks agreed on, with `"level": "medium"`.

Wherever a fill, a text colour or the `paint` of a stroke is asked for, an
object may stand instead of a colour.

A **gradient** has a `gradient` (`"linear"`, `"radial"`, `"conic"`) and 2 to
32 `stops`: colours, or objects with `color` and the place `at` which it
stands.

- `angle` is the direction of a linear gradient and the start of a conic one:
  0 runs to the right, 90 downwards.
- `center`, `radius`, `focus` and `focus-radius` shape a radial gradient, as
  shares of the width and height; a conic one knows `center`.
- `space` is where colours are mixed: `oklab` (the default, even to the eye),
  `oklch`, `rgb`, `linear-rgb`, `hsl` or `cmyk`. CMYK colours stay CMYK,
  except in a conic gradient, which a PDF has in RGB.
- `steps` cuts the gradient into even bands, `repeat` repeats it, and
  `mirror` turns every other repetition around.

A **pattern** has a `pattern` (`"stripes"`, `"grid"`, `"dots"`, `"checks"`),
a `color`, a `background`, the `gap` from one line to the next, the
`thickness` of lines or dots, and an `angle`.

A **tile** is content of your own that is repeated, such as a word, a logo or
a few shapes: `tile` is an array of blocks, as large as it needs to be or as
`width` and `height` say (then the rest is cut off), with a `gap` between
repetitions and an `angle`. It holds nothing that is counted or listed, such as
headings and footnotes, no numbers of pages, and no other tiles; a screen
reader leaves it out. A document has at most 1000 different tiles.

All are fitted to the shape, or on text to the whole paragraph; a box in a
line has paragraphs of its own. With
`"relative": "page"` they are fitted to the page, so that several shapes show
parts of the same gradient. PDF/A does not allow conic gradients.

```json
{
  "medu": 1,
  "page": { "fill": { "gradient": "linear", "stops": ["white", "#eef3fa"], "angle": 90 } },
  "content": [
    { "type": "heading", "text": "From blue to red",
      "color": { "gradient": "linear", "stops": ["#0b3d91", "#c2185b"] } },
    { "type": "circle", "radius": "1cm", "stroke": "none",
      "fill": { "gradient": "radial", "stops": ["white", { "color": "#225588", "at": "90%" }], "focus": ["35%", "35%"] } },
    { "type": "rect", "width": "100%", "height": "1cm",
      "fill": { "pattern": "stripes", "color": "#0b3d91", "angle": 45 } },
    { "type": "rect", "width": "100%", "height": "2cm",
      "fill": { "tile": [{ "type": "paragraph", "text": "DRAFT", "color": "#cccccc" }], "gap": "4mm", "angle": -30 } },
    { "type": "line", "stroke": { "thickness": "3pt", "paint": { "gradient": "linear", "stops": ["navy", "teal"], "steps": 5 } } }
  ]
}
```

## Charts

A `chart` draws numbers. `labels` says what they belong to, and every one of
the `series` gives one number for each label, or `null` where there is none.

```json
{
  "medu": 1,
  "content": [
    {
      "type": "figure",
      "caption": "Revenue by quarter.",
      "content": [{
        "type": "chart",
        "kind": "column",
        "labels": ["Q1", "Q2", "Q3", "Q4"],
        "series": [
          { "name": "2025", "values": [120000, 135000, 128000, 160000] },
          { "name": "2026", "values": [140000, 151000, null, 182000] }
        ],
        "format": "currency:EUR",
        "value-axis": { "title": "Revenue" },
        "height": "5cm"
      }]
    }
  ]
}
```

- `kind`: `column`, `bar` (lying, good for long names), `line`, `area`, `pie`,
  `donut`, `scatter`, `histogram` or `box-plot`. A scatter chart has no labels;
  its series hold `points`, each as `[x, y]`. A pie takes one series.
- `stacked` puts columns, bars or areas on each other.
- `value-axis` and `label-axis` take a `title`, `grid`, and where there are
  numbers `min`, `max`, `step` and a `format` of their own. Columns, bars and
  areas always begin at zero. There is never a second scale: use two charts.
- `format` writes the numbers in the language of the document: `"number:1"`,
  `"percent"`, `"currency:EUR"`. `show-values` puts them at their marks where
  there is room.
- Names under columns that are too long are broken, then turned, then shortened.
  Bars have more room for them.
- `legend` is `top`, `bottom`, `right` or `none`; by default there is one when
  there is something to tell apart. A pie names its shares there.
- `colors`, or the `color` of a series, replace the colours. The built-in ones
  are eight, in an order that people who do not see all colours can follow;
  with more series or slices, combine the small ones.
- `alt` describes the chart for those who cannot see it. Without one, all its
  numbers are the description; of a histogram how many values each range has,
  and of a box the ends and quarters, then in brackets what lies beyond.

Two kinds take values as they were measured, in any order, and work out the
rest; `null` is passed over:

```json
{
  "medu": 1,
  "content": [
    { "type": "chart", "kind": "histogram", "height": "4cm", "bin_width": 10,
      "series": [{ "name": "Colleagues", "values": [23, 31, 34, 35, 38, 41, 42, 42, 47, 58] }],
      "label_axis": { "title": "Age" } },
    { "type": "chart", "kind": "box-plot", "height": "5cm",
      "labels": ["Line A", "Line B"],
      "series": [{ "name": "Weight", "samples": [
        [101.2, 99.8, 100.4, 102.0, 100.9, 107.5],
        [98.1, 99.0, 97.6, 98.8, 98.3, 98.4]
      ] }],
      "value_axis": { "title": "Grams" } }
  ]
}
```

- A `histogram` sorts the `values` of one series into ranges and shows how many
  fall into each. `bins` says how many ranges there are, up to 100, or
  `bin_width` how wide each is; without them it chooses some that suit the
  values, with round ends. A value at an end belongs to the range that begins
  there, and the last range keeps both of its ends. Where each range is one
  whole number, it stands below the middle. Whole numbers that reach an end
  begin a range of their own: 0 to 100 in steps of 10 are 11 ranges, the last
  one from 100 to 109. `format` is for what was measured,
  that of `value_axis` for how many there are; `"percent"` there shows shares of
  all values.
- A `box-plot` shows how the values of each label spread. `samples` has one list
  for each label and takes the place of `values`. The box is the middle half of
  them, the thick line the median, and the thin lines reach to the last values
  within one and a half times the length of the box; what lies beyond is a dot
  of its own. Quarters are counted as `QUARTILE.EXC` does in spreadsheets. Fewer
  than five values say nothing about that and are shown as dots. The axis begins
  near the values, not at zero, unless zero is near the boxes. `show_values` writes the
  median beside the box if there is one series.

## Diagrams

Boxes and arrows, sequences, time plans, mind maps and some thirty other kinds
are drawn by Iteru, the sister project of Medu. `source` takes the notation of
Mermaid:

```json
{
  "medu": 1,
  "content": [
    { "type": "figure", "caption": "How an order is handled", "content": [
      { "type": "diagram",
        "alt": "An order is shipped if the goods are in stock, else they are reordered first.",
        "source": "flowchart LR\n  A[Order] --> B{In stock?}\n  B -->|yes| C[Ship]\n  B -->|no| D[Reorder]\n  D --> C" }
    ]},
    { "type": "diagram", "width": "60%", "align": "center", "alt": "A customer orders, the shop confirms.",
      "source": "sequenceDiagram\n  Customer->>Shop: Order\n  Shop-->>Customer: Confirmation" }
  ]
}
```

or the same as an object, in the JSON of Iteru (`docs/JSON.md` there). Its
`"iteru": 1` may be left out. This form is the one for data, because
placeholders are filled in as everywhere; in the text form nothing is filled
in, as `{{` draws a hexagon there.

```json
{
  "medu": 1,
  "data": { "boss": "A. Example" },
  "content": [
    { "type": "diagram", "alt": "Who reports to whom", "source": {
      "kind": "flowchart", "direction": "TB",
      "nodes": [
        { "id": "boss", "label": "{{boss}}" },
        { "id": "sales", "label": "Sales" },
        { "id": "tech", "label": "Engineering" }
      ],
      "edges": [ { "from": "boss", "to": "sales" }, { "from": "boss", "to": "tech" } ]
    } }
  ]
}
```

A diagram has its own size, 96 units to the inch, and is made smaller where it
does not fit, so that a heading before it and a caption stay on its page.
`width` and `height` are the most it may take; its proportions stay. `align`,
`above` and `below` work as for pictures. `alt` describes it for those who
cannot see it; without it, `accTitle` and `accDescr` of the diagram do, or its
title.

The words are text in the PDF, set in Liberation Sans, which Iteru measures
them with; formulas between `$$` are outlines. A font without italic letters
has its upright ones slanted in a diagram. Links in a diagram do not lead
anywhere, and it loads nothing: icons and pictures have to be written into it.
A mistake is reported with the line and column in `source`. A diagram may have
1 MB of text, 2000 nodes and 4000 edges, and 20 seconds to be drawn within the
time of the document. For numbers, see [Charts](#charts), which take the
fonts and colours of the document.

## Formulas

Formulas are written in the notation of LaTeX. `math` is a formula in a line of
text, `equation` one on a line of its own.

```json
{
  "medu": 1,
  "content": [
    ["The area is ", { "type": "math", "tex": "A = \\pi r^2" }, ", see ",
     { "type": "ref", "to": "gauss" }, "."],
    { "type": "equation", "label": "gauss",
      "tex": "\\int_{-\\infty}^{\\infty} e^{-x^2}\\,dx = \\sqrt{\\pi}" },
    { "type": "equation",
      "tex": "(a+b)^2 &= a^2 + 2ab + b^2 \\\\ &\\ge 4ab" }
  ]
}
```

In JSON every backslash is written twice, so that `\\` at the end of a line of
a formula becomes four.

- `numbering` such as `"(1)"` numbers an equation. One with a `label` has a
  number anyway, unless `numbering` is `"none"`. A `ref` prints "Equation 1" in
  the language of the document, so the text around it reads
  `["as ", { "type": "ref", "to": "gauss" }, " shows"]` and comes out as "as
  Equation 1 shows". `supplement` is another word for it.
- `&` aligns several lines at a sign, also in more than one pair of columns.
- In a line of text a formula may go on in the next line after a sign such as
  `+` or `=`.
- `\\\\[2mm]` adds room below a line or row, as in LaTeX.
- `"number-lines": true` gives every line a number of its own. In a line
  `\\notag` leaves the number out, `\\label{name}` names the line for a
  `ref`, and `\\tag{A}` shows (A) instead of a number.
- An equation stays on one page. With `"breakable": true` its lines may go on
  on the next one; a number of the whole then stands at the last line. An
  equation that is higher than its page, or wider than its column, is reported
  as a warning.
- `alt` says in words what the formula means, for those who cannot see it.
  Without one it is told in plain characters, such as "a^2 + b^2 = c^2",
  "root(3, x)" or "hat(x)".
- `font` is another font for the signs. It needs the measures that fonts for
  formulas have (an OpenType `MATH` table). Words in `\text{}` are in the font
  of the text around.

What is known: fractions and binomials (`\frac`, `\dfrac`, `\tfrac`, `\cfrac`,
`\binom`), roots, `\left … \middle … \right` and `\big` to `\Bigg`, accents,
lines, braces and arrows above and below, `\overset`, `\underset`, `\substack`,
`\limits`, the alphabets `\mathbf`, `\mathbb`, `\mathcal`, `\mathscr`,
`\mathfrak`, `\mathsf`, `\mathtt`, `\mathrm` and `\boldsymbol`, `\text`,
`\operatorname`, `\textcolor`, `\cancel`, `\boxed`, `\phantom`, the sizes
`\displaystyle` to `\scriptscriptstyle`, the environments `matrix` and its
kinds (with a star also `[r]` for the alignment), `cases`, `array`, `aligned`,
`gathered` and `split`, and the usual signs and functions. Letters and matrices
have the size LaTeX gives them; `\emptyset` and `\varnothing` are the same
sign, and signs that the font does not have in bold are made bold with a line
around them. A name that is not known is an error with a suggestion. There
are no definitions of your own (`\newcommand`); a template repeats things
instead. `{{` begins a placeholder of a template, also in a formula; write
`{ {` where two braces are meant.

**From parts.** Instead of `tex` a formula may have `formula`, which puts it
together from JSON. This suits formulas with data in them and formulas a
program writes.

```json
{
  "medu": 1,
  "data": { "rate": 0.19, "steps": [1, 2, 3] },
  "content": [
    { "type": "equation", "formula": [
      "x", "=",
      { "type": "fraction", "above": ["a", "+", "{{rate}}"], "below": "b" }, "+",
      { "type": "root", "of": [{ "type": "scripts", "of": "y", "above": 2 }, "-", "1"] }, "+",
      { "type": "scripts", "of": "∑", "below": "i=1", "above": "n" }, "i"
    ] },
    { "type": "equation", "formula": [
      { "type": "styled", "of": "v", "bold": true }, "=",
      { "type": "matrix", "rows": [[{ "type": "each", "in": "steps", "as": "s", "content": ["{{s}}"] }]] }
    ] },
    { "type": "equation", "number-lines": true, "formula": { "type": "lines", "rows": [
      ["a", "= b + c"],
      { "cells": ["", "= d"], "label": "result" }
    ] } }
  ]
}
```

A string holds plain signs: every letter is a variable, `*` and `-` become the
signs of mathematics, and LaTeX in it is an error. A number is written out, or
with a power of ten if it is very large or small. An array puts parts one
after the other. Words from the data belong in a `text`. The other parts have a
`type`. Numbers, labels and tags belong to the lines of the whole formula, so
`lines` is then the outermost part.

| `type` | |
|---|---|
| `fraction` | `above`, `below`; `line` (on), `brackets` (without a line and with brackets it is a binomial) |
| `root` | `of`, `index` |
| `scripts` | `of`, `above`, `below`; `limits` puts them above and below |
| `fenced` | `of` between `open` and `close`, which grow with it; `null` for none |
| `matrix` | `rows`, `open`, `close`, `align` |
| `cases` | `rows` of what is so and when |
| `lines` | `rows`, each an array of cells that meet at the sign the second one begins with, or an object with `cells`, `label`, `tag` and `number` |
| `accent` | `of`, `mark`: `hat`, `bar`, `vec`, `overbrace`, `underline` and the others of LaTeX |
| `styled` | `of`; `letters` (`double`, `calligraphic`, `script`, `fraktur`, `sans`, `mono`), `bold`, `italic`, `size`, `color` |
| `text`, `operator` | ordinary `text`; the `name` of a function, with `limits` as "lim" has them |
| `cancel`, `boxed` | `of`; `down` turns the line of `cancel` around |
| `tex` | a part in the notation of LaTeX |

## Pictures

```json
{
  "medu": 1,
  "content": [
    { "type": "image", "width": "2cm", "height": "1cm", "fit": "stretch", "alt": "A grey pixel",
      "src": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==" },
    ["Text with a picture ", { "type": "image", "height": "1em",
      "src": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==" },
     " in the line."]
  ]
}
```

`src` is the name of a file that the caller handed over (`--file logo.png` or
`--file logo=path/to/file.png` on the command line, `Files` in the library),
or a `data:` address with base64 content. Medu opens no files and no web
addresses by itself; a name that was not handed over is an error. PNG, JPEG,
GIF (first frame), WebP and SVG are read; the kind is told from the content, not
from the name.

Photos stand upright as the camera says. What else a file tells beside its
pixels does not get into the document: the place and time of a photo, the
camera, comments, and small copies of the picture. Only its resolution and its
colours are kept. Files in `attachments` stay as they are.

The **colour profile** of a PNG, JPEG or WebP file counts: a photo in Adobe RGB
or Display P3, or one in printing colours, looks as it was meant to. The
profile goes into the PDF with the picture; in pages as PNG the pixels are
turned into sRGB, the colours of the web, and so they are in a PDF that could
not hold it, such as PDF 1.4 for newer profiles or PDF/A for printing colours.
A profile that is damaged or made for another kind of colours is left out with
a warning. Without a profile, pixels count as sRGB, also where a PNG file only
names a gamma value.

An **SVG** stays a drawing: it is sharp at every size, and its letters are text
in the PDF. Read are shapes, strokes and markers, groups and `use`, gradients
and patterns, clipping and masks, opacity and the mixing of colours, text with
`tspan` and `textLength`, style sheets with the usual selectors, `!important`
and `@media` (a page counts as a light screen), and the common filters (blur,
shadow, colours, offset, merging; these become pixels). Text uses the fonts
Medu was given, not those of the computer or of the drawing; `sans-serif` is
Liberation Sans, and where a font has no italic letters the upright ones are
slanted. Left out with a
warning are text along a path or from top to bottom, letters turned one by one,
HTML in a drawing, the basic shapes of CSS, variables of CSS, and rarer filters
and selectors; scripts and animations are ignored. A picture in an SVG has to
be written into it as a `data:` address, or be handed over like the others;
nothing is fetched. A width without a unit counts 96 to the inch, as in a
browser. The file may be packed (`.svgz`) and is in UTF-8, UTF-16 or, if it
says so, ISO 8859-1. In a PDF a drawing is written once, however often it is
used, so that a logo on every page costs little.

```json
{
  "medu": 1,
  "content": [
    { "type": "image", "width": "3cm", "alt": "A blue ring",
      "src": "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCA0MCAyMCI+PGNpcmNsZSBjeD0iMjAiIGN5PSIxMCIgcj0iNyIgZmlsbD0ibm9uZSIgc3Ryb2tlPSIjMjU2M2ViIiBzdHJva2Utd2lkdGg9IjMiLz48L3N2Zz4=" }
  ]
}
```

A **PDF** is shown one page at a time: `page` says which, counted from 1 (the
first, if it is left out). Here the second page of a file `offer.pdf` that the
caller handed over:

```jsonc
{ "type": "image", "src": "offer.pdf", "page": 2, "width": "100%", "alt": "Page 2 of our offer" }
```

It stays a drawing, sharp at every size, and its letters stay text that can be
searched and copied, as far as the file says which letters they are. Nothing
is copied from the file as it is; what the page shows is drawn anew. So links,
notes, scripts, hidden layers and words that cannot be seen (such as those a
scanner puts under its picture) are left behind; the last with a warning. Words in patterns, and signs without a meaning of their own, become
outlines. Their description for people who cannot see it is gone as well:
`alt` has to say what matters. Shown is the part of the page a reader shows,
turned as it turns it. Fonts that the file does not bring along are replaced
by similar ones. Encrypted files are refused, even those that open without a
password.

`pages` takes several pages instead, which follow each other as pictures of their
own: `"all"`, or numbers and ranges such as `"1, 3-5, 8-"`. With `"fields": true`
the fields of a form are drawn as they are filled in; otherwise a warning says
that filled ones are missing. A file says twice what is in a field, as a value
for programs and as a look for people, and the two can differ, by mistake or on
purpose. Medu draws the look and warns of every field whose look is not its
value: another text, text that is covered or cut off, also in part, or beside the
field, letters that are turned or lie over each other, lines or pictures instead
of letters, a missing look, a tick that is not there or that
looks like none, another entry marked in a list or none at all, a password that can be read. It
also says how many filled fields the file hides. Where a script of the file
writes the number of a field in its own way, such as `1.234,50` for `1234.5`, that
is the same value, also if it is rounded; a share in percent and telephone
numbers with their signs as well. Dates written in another way are named, and so
are negative numbers that only a red colour marks. Some things it cannot find: a
font whose letters look other than the file says, a drawing that passes as the
frame of a field, and what buttons and the looks of signatures say, for which
there is no value. Text from right to left in several lines is named too, since
the order of its letters is not known there. The warnings help to find what is
wrong; they prove nothing. If it matters, look at the page.

```jsonc
{ "type": "image", "src": "application.pdf", "pages": "all", "fields": true,
  "width": "100%", "alt": "The application as it was sent" }
```

Without a size a picture has its own, by the resolution the file states (72
dpi if it states none), and is made smaller if it does not fit. With `width`
or `height` the other follows. With both, `fit` decides: `cover` (the
default) fills the area and cuts off what is too much, `contain` shows
everything, `stretch` distorts. `align` places a picture that is narrower
than the space; `alt` describes it for those who cannot see it.

A picture may have 40 million pixels, all pictures of a document together
250 million (`Limits::max_image_pixels`, `max_total_image_pixels`). An SVG may
have 32 MB (unpacked), a million nodes, 500 000 drawn things, 10 million
pieces of outlines and 5000 rules of style. With many or large filters they are
drawn coarser and in the end left out, with a warning. A PDF may have 512 MB
once it is unpacked, and a page may draw 32 MB, 500 000 things and 10 million
pieces of outlines. Parts that are used several times count each time, up to
256 MB for a page. Pictures in it count like others. All different drawings
of a PDF together may have 3 million parts.

## Figures, references and contents

A `figure` gives content a number and a caption and keeps both together.
Figures that hold a table are counted as tables, the others as figures; `kind`
names a counter of your own. The word in front of the number follows the
language of the document.

```json
{
  "medu": 1,
  "page": { "numbering": "1" },
  "content": [
    { "type": "outline" },
    { "type": "heading", "text": "Results", "numbering": "1.1", "label": "results" },
    [
      "The share is shown in ",
      { "type": "ref", "to": "fig:share" },
      ", see ",
      { "type": "ref", "to": "results" },
      " on ",
      { "type": "ref", "to": "results", "form": "page" },
      "."
    ],
    {
      "type": "figure",
      "label": "fig:share",
      "caption": "Share by region.",
      "content": [{ "type": "rect", "width": "4cm", "height": "2cm", "fill": "#cccccc" }]
    },
    { "type": "outline", "target": "figure", "title": "Figures" }
  ]
}
```

- `ref` writes "Figure 1", "Table 2" or "Section 1.1" and links to the target.
  The first paragraph above comes out as "The share is shown in Figure 1, see
  Section 1 on page 1." With the word in front it would stand there twice,
  which gives a warning.
  `"form": "page"` writes the page instead. `supplement` replaces the word; an
  empty text leaves it out. A reference to a label that does not exist shows
  `??` and gives a warning.
- `outline` lists the headings with their pages. `target` lists figures of a
  kind instead (`"figure"`, `"table"`), `depth` stops at a heading level,
  `title` replaces the title (empty for none), `fill` replaces the dots.
- `running-heading` in a header or footer shows the heading that is current on
  the page: the first one that starts on it, or else the last one before it.
- `repeat` fills the room a line has left with copies of its content.

```json
{
  "medu": 1,
  "page": {
    "header": [[{ "type": "running-heading" }, { "type": "space", "amount": "1fr" }, "Annual report"]]
  },
  "content": [
    { "type": "heading", "text": "Outlook", "numbering": "1." },
    ["Name ", { "type": "repeat", "content": "_" }]
  ]
}
```

## Footnotes

A `footnote` stands in the text where its number should appear. The note is
set at the foot of the page its number is on. A note that does not fit
continues at the foot of the next page, and the notes after it begin there. A note that is called from inside a table or another
block and finds no room on that page opens the notes of the next one. Headers
and footers have no place for notes; a footnote there gives a warning.

```json
{
  "medu": 1,
  "content": [
    [
      "Revenue grew by 12 %",
      { "type": "footnote", "content": "Adjusted for currency effects." },
      " in the past year."
    ]
  ]
}
```

`numbering` changes the pattern, for example `"a"` or `"i"`. Sub- and
superscripts, and with them the numbers of footnotes, use the small figures
the font brings along when it has them for every character. Otherwise letters
are made as small and moved as far as the font says.

## Literature

Works are cited with `cite`, and one `bibliography` in the document says where
they come from, how they are cited, and where their list stands:

```json
{
  "medu": 1,
  "content": [
    ["The method is old ", { "type": "cite", "to": "knuth84", "locator": "94-98" }, "."],
    { "type": "bibliography", "citation_style": "author-date", "sources": [
      { "key": "knuth84", "type": "book", "title": "The TeXbook",
        "author": "Donald E. Knuth", "publisher": "Addison-Wesley", "issued": "1984" },
      "@book{ct, title={Computers and Typesetting}, author={Knuth, Donald E.}, year=1984}"
    ] }
  ]
}
```

**Sources.** `sources` is one of these, or a list of them: the name of a
BibTeX/BibLaTeX or CSL-JSON file handed over, a text in BibTeX, or a work as an
object. An object uses the names of CSL variables; persons and dates may be
written as texts, such as `"von der Heide, Anna and Jörg Müller"` and
`"2011-05"`.

In a date `"2020/2022"` is a span, `"2020/"` one that goes on, and `"-44"` the
year 44 BC; what is no date, such as `"in press"`, is shown as it is.

In BibTeX, macros, accents, names with "von" and "Jr", "and others", `\url` and
`\href`, and letters protected by braces are understood. An entry takes what it
lacks from the entries named in `xdata` and `crossref`. Other commands of LaTeX
are not run, and their arguments stay as text. Formulas in titles are kept as
plain text. A field longer than 64 KB is left out with a warning, and so is a
value in a CSL-JSON file that cannot be read.

**`cite`.** `to` is a key or a list of keys; works cited at one place belong
into one list, because only then can the style sort and shorten them. In the
list an entry may be an object with `key`, `locator`, `locator_kind`, `prefix`
and `suffix`; for a single work these stand on the `cite` itself.

| `show` | result with "author-date" |
| --- | --- |
| `"normal"` | (Knuth, 1984) |
| `"prose"` | Knuth (1984) |
| `"author"` | Knuth |
| `"year"` | 1984 |
| `"full"` | the entry as in the list |
| `"none"` | nothing; the work is only listed |

`locator_kind` is `"page"` unless said otherwise: `"chapter"`, `"section"`,
`"figure"`, `"volume"` and so on. The word for it comes from the style and the
language.

**Styles.** `citation_style` is `"numeric"` (the default), `"author-date"`,
`"alphanumeric"`, `"notes"` (citations become footnotes, numbered together with
the others), or the name of a file in CSL, the Citation Style Language, handed
over like a picture. The thousands of public CSL styles have their own licence
(CC BY-SA) and do not come with Medu. All of CSL 1.0.2 is read; these things
are good to know:

- Many files only refer to another style. Hand over that one too, under its own
  name, such as `nature.csl`; Medu says which one it is and fetches nothing.
- `entry-spacing` and `line-spacing` count in lines of the text. `spacing` in the
  document wins over the first. A style that says nothing gets the space between
  paragraphs.
- With `second-field-align="margin"` the numbers stand beside the text. If there
  is no room, as with a narrow margin, in columns or within a box, they stand in
  a column of their own inside the text area.
- Ordinal numbers follow the gender of what they count: "1ʳᵉ édition", "1ᵉʳ
  volume". The genders of words are built in, and a style may say others.
- An attribute or term longer than 4096 bytes is refused, as a limit against
  hostile files.

Words are built in for English, German, French, Spanish, Italian, Dutch,
Portuguese, Polish, Swedish and Danish; for other languages the style must
bring them, or English is used.

**The list.** It shows what is cited, in the order of the style; `all: true`
adds the rest. `title` replaces the title, which is otherwise
"Bibliography" in the language of the document, and an empty text leaves it
out; a `label` leads to the title, or without one to the list. `level` is its level as a heading, `spacing` the space between entries.
Every citation is a link to its entry.

A key that no source has is written as `key??`, with a warning that names the
closest one; `medu check` tells this too. A citation in a header or footer is
left out with a warning. The table of contents, the bookmarks and running
headings leave out citations in headings, but keep those that are part of the
sentence (`"prose"`, `"author"`, `"year"` and `"full"`).

## Numbers, counters and running texts

A **numbering pattern** is a text with signs that count, such as `"1."`,
`"(a)"` or `"A.1"`; a number of several levels uses one sign for each, and the
last one again for deeper levels.

| Sign | Counts |
| --- | --- |
| `1` | 1, 2, 3; `001` writes at least three digits |
| `a` `A` | letters |
| `i` `I` | Roman numbers, from 50 000 on digits |
| `*` | `*`, `†`, `‡`, `§` and on |
| `α` `Α` `א` `أ` `ক` | Greek, Hebrew, Arabic and Bengali letters |
| `١` `۱` `१` `১` | Arabic, Persian, Hindi and Bengali digits |
| `一` `壹` | Chinese numbers, and those used on cheques |
| `あ` `い` `ア` `イ` | Japanese letters in both orders |
| `ㄱ` `가` | Korean letters |
| `①` `⓵` | circled numbers, up to 50 and up to 10 |

Every other character stands as it is. Letters in words would count too, so a
word stands between two apostrophes: `"'Annex' A.1"`. A pattern has at most 256
characters. The bundled fonts do not
have the letters of all these scripts.

`within` on a `figure`, `equation`, `footnote` or `counter` counts it anew
under each numbered heading down to that level. Figures, equations and
counters then show the number of the heading first: with `"within": 1` the
figures of chapter 2 are 2.1, 2.2 and so on. To have it for all figures, put it into
the style: `"styles": { "figure": { "within": 1 } }`.

A **`counter`** counts something of your own in a line of text: `name` says
what. It counts on by `step` (1) and shows the number by `numbering`; `set`
gives it a number, `level` counts a deeper level, `hidden` shows nothing (a
`within` said once holds for all counters of that name), and
`total` shows the number at the end of the document instead. With a `label` it can be
referenced. `"heading"`, `"figure"`, `"table"`, `"equation"` and `"footnote"`
are the counters of these elements, so a hidden counter can change what comes
next. A counter in a heading is shown wherever the heading is: in the table of
contents, in bookmarks, references and running headings.

A **`mark`** remembers a `text` at its place without showing it, and
**`running`** shows it in a header or footer: the `"first"` mark of that name
on the page or else the last one before it, the `"last"` up to the end of the
page, or the last one `"before"` the page. Its `prefix` is shown only if there
is a mark. A mark between two blocks belongs to the one that follows. Headers and
footers do not count themselves, but a `counter` in a mark counts at its place. This gives names as in a dictionary, or the sum that is carried to
the next page:

```json
{
  "medu": 1,
  "page": { "width": "12cm", "height": "6cm", "margin": "1.5cm",
    "header": [[{ "type": "running", "name": "sum", "pick": "before", "prefix": "Carried over: " }]] },
  "content": [
    { "type": "table", "columns": ["1fr", "auto"], "rows": [
      ["Paper", ["20", { "type": "mark", "name": "sum", "text": "20" }]],
      ["Ink", ["30", { "type": "mark", "name": "sum", "text": "50" }]],
      ["Glue", ["15", { "type": "mark", "name": "sum", "text": "65" }]],
      ["Tape", ["10", { "type": "mark", "name": "sum", "text": "75" }]],
      ["Wax", ["25", { "type": "mark", "name": "sum", "text": "100" }]]
    ] },
    ["Exhibit ", { "type": "counter", "name": "exhibit", "numbering": "A" }, " of ",
     { "type": "counter", "name": "exhibit", "numbering": "A", "total": true }]
  ]
}
```

`running_heading` does the same with the headings of a `level`.

## Quotes

A `quote` in a line gets the quotation marks of the language. With
`"block": true` it is set apart, and `attribution` names the source.

```json
{
  "medu": 1,
  "content": [
    ["She said ", { "type": "quote", "content": "not yet" }, " and left."],
    {
      "type": "quote",
      "block": true,
      "attribution": "Socrates",
      "content": "I know that I know nothing."
    }
  ]
}
```

## Title and code

`title` shows the title of the document, large and bold; without `text` it is
the one in `info`. It is no heading: it has no number and is not in the
contents.

`code` is program code, or any text in which every space and every line
counts. Alone it is a block, among other text it stands in the line. Known
for its colours are Rust, Python, JavaScript and TypeScript, JSON, Java,
Kotlin, C and C++, C#, Go, Swift, PHP, CSS, Ruby, shell scripts, YAML, TOML,
SQL, XML and HTML; set `language` to the name.

```json
{
  "medu": 1,
  "info": { "title": "Getting started" },
  "content": [
    { "type": "title" },
    ["Call ", { "type": "code", "text": "medu check" }, " first."],
    { "type": "block", "fill": "#f6f8fa", "inset": "8pt", "radius": "4pt", "content":
      { "type": "code", "language": "rust", "line-numbers": true, "marked-lines": [2],
        "text": "fn main() {\n    println!(\"Hello\");\n}" } }
  ]
}
```

Long lines are broken. `first-line` is the number of the first line, `tab` the
columns a tab reaches to. For another look, give `code` the usual text
properties, or set them for all with a style named `"code"`.

## Lists

```json
{
  "medu": 1,
  "content": [
    { "type": "list", "items": ["One", "Two",
        ["Three, with a list inside", { "type": "list", "items": ["Deeper"] }]] },
    { "type": "enum", "numbering": "a)", "start": 3, "items": ["Third", "Fourth"] },
    { "type": "terms", "items": [
        { "term": "Medu", "description": "Sets documents from JSON." },
        { "term": "JSON", "description": "A data format." }] }
  ]
}
```

`list` takes `marker` (one per nesting level), `indent`, `body-indent`,
`spacing` and `tight`; `enum` also `numbering`, `start`, `reversed` and `full`
(1.1, 1.2 in a list inside another); `terms` takes `separator` (a space
by default), `indent`, `hanging-indent` (of all but the first line of an
entry), `spacing` and `tight`. An item is a string, an element, or an
array of blocks. In an `enum` an item may bring its number,
`{ "number": 7, "content": "Seventh" }`; those after it go on from there.

## Tables

`columns` is a count or the size of every column. `rows` is an array of rows;
a row is an array of cells. A cell is a string, an array of content, or a
`cell` object with `content`, `colspan`, `rowspan`, `align`, `fill`, `inset`
and `stroke`. A row with more cells than there are columns is an error; one
with fewer leaves the rest empty. `header` and `footer` rows are repeated on every page the table
covers; `"repeat": "header"` (or `"footer"`, or `false`) repeats only that. The
total of an invoice belongs in a footer that is not repeated.

```json
{
  "medu": 1,
  "content": [
    { "type": "table",
      "columns": ["1fr", "auto", "auto"],
      "column-align": ["left", "right"],
      "header": [["Item", "Qty", "Price"]],
      "rows": [
        ["Consulting", "8", "960.00"],
        ["Travel", "1", "120.00"],
        [{ "type": "cell", "colspan": 2, "content": "Total", "weight": "bold" }, "1,080.00"]
      ],
      "fill": { "even": "#f6f6f6" },
      "stroke": { "rows": "0.3pt + #ccc" } }
  ]
}
```

By default a table has a line at the top and bottom and one under the header,
and its header is bold. `stroke` with an object changes lines by place: `top`,
`bottom`, `header`, `footer`, `rows`, `columns`, `outer`; places that are not
named keep their default, and `"none"` removes a line. One stroke instead of
an object draws every line with it.
`fill` is one colour or an object with `header`, `footer`, `odd`, `even`,
`all`; the stripes `odd` and `even` count the rows between headings. A `grid`
is a table without lines and padding, for arranging things. Its rows stand
`0.65em` apart. Up to 6 columns stand `1em` apart if one of them is as wide as
its content (`auto`) and neither a column nor the grid has a given width.
`row_gutter` and `column_gutter` say it otherwise; `0` lets the cells touch.
A row with large letters gets a little more, so that they do not reach into the
next one. Where all cells hold shapes only, and between rows that all have a
given height, there are no gaps by default. Neither are there where lines, fills
or an `inset` are drawn for the grid or some of its cells: if text would touch
the edges there, the cells without an `inset` have that of a table, `5pt`. A gap
or an `inset` that you give counts instead. Rows with a given height have no
such padding above and below; there is none at the sides with more than 6
columns or with one of a fixed length.

Rows, places and headings can be set one by one:

```json
{
  "medu": 1,
  "content": [
    { "type": "table",
      "columns": ["1fr", "auto", "auto"],
      "header": [["", { "type": "cell", "colspan": 2, "content": "Revenue" }],
                 ["City", "2025", "2026"]],
      "header-columns": 1,
      "rows": [
        { "type": "row", "header": 1, "fill": "#e8eef4",
          "cells": [{ "type": "cell", "colspan": 3, "content": "North" }] },
        ["Kiel", "120", "131"],
        ["Bremen", { "type": "cell", "column": 3, "content": "88" }],
        { "type": "row", "header": 1, "fill": "#e8eef4",
          "cells": [{ "type": "cell", "colspan": 3, "content": "South" }] },
        { "type": "row", "height": "1cm", "cells": ["Ulm", "45", "52"] }
      ],
      "rules": [{ "under": 1, "from": 2, "stroke": "0.5pt" },
                { "after": 1, "from": 3, "stroke": "0.5pt + #999" }] }
  ]
}
```

- A **row** is an array of cells. It may also be a `row` object with `cells`, `height`,
  `fill` and text properties for all its cells, in `header` and `footer` too.
- `header` in a row of `rows` makes it a heading of the rows after it, at a level from
  1 to 6. It stays with the next row, and on further pages it is repeated
  under the header of the table, until a heading of the same or a lower level
  takes its place. Neighbouring rows of one level are one heading. Headings
  that would fill half a page are not repeated.
- `column` in a cell is the column it starts in, counted from 1. Cells after it
  go on from there.
- A cell covers no other cell and ends with its part of the table: the header,
  the body, the footer, a heading. What reaches further is cut, with a
  warning.
- `rules` are lines at single places: `under` a row or `after` a column,
  counted from 1 over the whole table; 0 is the top or the start, and negative
  numbers count from the end, so that -1 is the last one. `from` and `to` limit
  them. They replace the lines of `stroke` and of the cells there, also with
  `"none"`, but do not cut through cells that cover several rows or columns.
- `header-columns` is the number of columns that name their rows. They are bold,
  and a screen reader reads them out as names. Where that does not fit, `heads`
  in a cell says what it names: `"column"`, `"row"`, `"both"` or `"none"`.

## Data and templates

A document may carry `data`, and its strings may hold placeholders. This
turns a document into a template: the layout is written once, the data
changes. A document without `data`, `let` or `components` is never searched
for placeholders.

```json
{
  "medu": 1,
  "lang": "en",
  "data": {
    "customer": "Example Ltd",
    "date": "2026-12-18",
    "rate": 0.2,
    "items": [
      { "text": "Consulting", "hours": 6.5, "price": 96 },
      { "text": "Travel", "hours": 1, "price": 120, "note": "Flat fee" }
    ]
  },
  "let": {
    "net": "sum(round(items.*.hours * items.*.price, 2))",
    "tax": "round(net * rate, 2)",
    "total": "net + tax"
  },
  "content": [
    "Invoice for {{customer}}, {{ date | date:long }}",
    { "type": "table", "columns": ["1fr", "auto", "auto"], "column-align": ["left", "right"],
      "header": [["Item", "Hours", "Amount"]],
      "rows": [
        { "type": "each", "in": "items", "as": "it",
          "let": { "amount": "it.hours * it.price" },
          "content": [[
            [["{{it.text}}", { "type": "if", "test": "it.note", "content": [" ({{it.note}})"] }]],
            "{{it.hours | number:1}}",
            "{{amount | currency:USD}}"
          ]] }
      ],
      "footer": [
        ["Net", "", "{{net | currency:USD}}"],
        ["Tax {{rate | percent}}", "", "{{tax | currency:USD}}"],
        ["Total", "", "{{total | currency:USD}}"]
      ] },
    { "type": "if", "test": "total > 500", "content": ["Payable within 14 days."],
      "else": ["Payable on receipt."] }
  ]
}
```

All the words for this, with the formats and components, are described in
[TEMPLATES.md](TEMPLATES.md). They are the same in Medu's sister programs.

Data can also come from outside: `medu render template.json --data
data.json`, or `render_pdf_with_data` in the library. It is laid over the
document's own `data`. `medu expand` prints the filled document; the places
named in problems of a filled document refer to that.

Tables from a spreadsheet come in as CSV: `--csv items=items.csv` makes the
file the list `items`, with one object for each line. The first line names the
columns; characters that a path cannot hold become `_`, so "Unit price" is
`Unit_price`. Comma, semicolon, tab and bar are told apart by which of them
gives every line as many cells as the first; if two do, `--separator ";"` (or
`tab`) has to say which it is. The text has to be UTF-8. A column is a column of numbers if all its cells
with digits are written like numbers; `007` is always a text. Where `1.234`
could be a little more than one or a thousand and more, and no other cell of
the column settles it, reading stops until `--decimal ,` (or `.`) says how the
numbers are written. A column with such a number and a remark with digits ("2 hrs free") stops it as well.
Signs of currencies and other signs in a cell make the column text. A code such as `1.10` or a date such as `31.10` looks like
a number too: `--csv-text items.code` keeps that column as it is written. An
empty cell is a value that does not exist. The library offers the same as
`medu::csv::read`.

A template cannot run away: there is no loop without a list and no
recursion, and the filled document, its text and the calculation are
limited (`Limits::template`).

### Ready-made documents

`medu template` lists documents to start from: letter, invoice, e-invoice,
offer, contract, minutes, CV, report and slides, each in German and English.
`medu template invoice --lang de` prints one. They are ordinary documents with
the data of an invented company, so there are two ways to use them: change the
JSON, or keep it and hand over data.

```sh
medu template invoice --lang de -o invoice.json
medu render invoice.json --data company.json --data order-417.json --file logo.png -o 417.pdf
```

Data replaces that of the document by its top name: `company.json` holds a
whole `company`, `order-417.json` the `customer`, `invoice`
and `items`. Of several files the later ones win. In `company`, `color` is the
colour of headings and lines, `font` the typeface, and `logo` the name of a
picture handed over with `--file`; without it the name is set instead. What a
company or a customer does not have, such as `web`, `bic` or `register`, may be left out. The
fixed words stand in `words`. Report and slides are different: their text and
headings are the content, written in the document, so only the figures of the report
come from data and the rest is changed in the JSON. From Rust: `medu::templates::get("invoice")`.

### Themes

A theme holds what the documents of a house have in common. It is written like
a document without `content`:

```jsonc
{
  "font": "Example Sans",
  "page": { "paper": "a4", "margin": "2.5cm", "numbering": "1 / 1" },
  "styles": { "heading": { "color": "#0b4f6c" }, "note": { "fill": "#f4f6f8", "inset": "8pt" } },
  "components": { "brand": { "content": [{ "type": "image", "src": "logo.png", "height": "1.2cm" }] } }
}
```

`medu render letter.json --theme house.json -o letter.pdf` lays the document
over it (from Rust: `medu::theme::apply`). What the document says itself always
wins: in `styles` one property at a time; in `page`, `components`, `data`,
`let`, `info` and `pdf` one entry at a time. A document with `paper` takes no width
or height from the theme, and a value in its `data` is not replaced by a `let` of the
theme.

A theme with `data`, `let` or `components` makes every document laid over it a
template, so `{{` is then read as a placeholder in it. The ready-made
documents bring their own typeface, margins and headings, which a theme
does not change: hand over a `company` with `font` and `color` instead.

## The PDF file

`pdf` says how the file is written. `version` is `"1.4"` to `"2.0"` (1.7 by
default). `standard` asks for an archive format: `"a-1b"`,
`"a-1a"`, `"a-2b"`, `"a-2u"`, `"a-2a"`, `"a-3b"`, `"a-3u"`, `"a-3a"`,
`"a-4"`, `"a-4f"` (with attachments) or `"a-4e"` (for engineering). These need a date in `info`. `"ua-1"` asks for an accessible
document, which needs a title. Both may be asked for at once:
`["a-2a", "ua-1"]`. A document that
cannot meet the standard, for example because PDF/A-1 knows no transparency,
is not written, and the error says why.

```json
{
  "medu": 1,
  "info": { "title": "Annual report", "date": "2026-01-31" },
  "pdf": { "standard": "a-2b" },
  "content": ["Kept for the long term."]
}
```

Every file says which text is a heading, a paragraph, a list, a table with its
header cells, a figure, a quotation or a footnote, so that it can be read out
or turned into another form. Headers, footers and repeated table headers are
left out of that. `"tagged": false` writes a smaller file without it. What
Medu cannot know is yours to say: give every picture an `alt`, or an empty one
if it is decoration. A figure drawn with shapes is described by its caption.

```json
{
  "medu": 1,
  "lang": "en",
  "info": { "title": "Open to all", "date": "2026-01-31" },
  "pdf": { "standard": ["a-2a", "ua-1"] },
  "content": [
    { "type": "heading", "text": "Results" },
    { "type": "figure", "caption": "One circle for everyone", "content": [
      { "type": "circle", "radius": "1cm", "fill": "teal" } ] }
  ]
}
```

### Colours for print

What a colour in CMYK looks like depends on the press and its paper. A colour
profile says so. `cmyk_profile` names one that was handed over, as you get it
from the printer:

```jsonc
{
  "medu": 1,
  "info": { "title": "Flyer", "date": "2026-01-31" },
  "pdf": { "standard": "a-2b", "cmyk_profile": "coated.icc" },
  "content": [{ "type": "rect", "width": "4cm", "height": "2cm", "fill": "cmyk(100%, 60%, 0%, 10%)" }]
}
```

The profile goes into the PDF, so that the colours look the same everywhere, and
it is what PDF/A needs to hold such colours. Pages as PNG and SVG and
web pages show them by the same profile. Without one, these show them as on
common coated paper (SWOP), and in a PDF each program decides. A picture keeps the
profile it brings. Gradients between such colours are mixed as amounts of ink.

### Passwords

With `encryption` a file opens only with a `password`, or allows only some uses.

```json
{
  "medu": 1,
  "data": { "secret": "correct horse battery" },
  "pdf": { "encryption": { "password": "{{secret}}", "owner_password": "only for us 7",
                           "allow": ["print", "copy"] } },
  "content": ["For you only."]
}
```

| Property | What it says |
|---|---|
| `password` | Opens the file. Without it everybody can open it, and only `allow` counts |
| `owner_password` | Opens it with all rights. Without one nobody can lift the limits |
| `allow` | What others may do: `print`, `print-draft` (only coarsely), `edit`, `copy`, `comment`, `fill-in` (forms), `assemble` (turn, add and remove pages). All of it by default, nothing but reading with `[]`. Reading aloud is always possible |

Texts, pictures, fonts, attachments and what `info` says are encrypted with AES
and a key of 256 bits (PDF 2.0, or 1.7 with the extension that all common
programs know). That is as safe as the password is hard to guess. What `allow`
leaves out is only a request: whoever can open a file can also copy it with a
program that does not care. Without the password it can still be seen of which
kind the parts of the file are (contents, fonts, pictures with their size in
pixels, attachments with their media type), how many and how large.

A password has at most 127 bytes. Some programs, such as Preview on a Mac, open
a file only if its password is made of plain letters, digits and signs without
accents. Better hand the password over with the data than write it into the
document. The keys are drawn at random each time, so that an encrypted file is
another one with each run, the only case in which the same input does not give
the same bytes. Archives (`a-…`) must not be encrypted, `"ua-1"` may be. Pictures
of the pages are not.

### Signatures

A signature says who signed a file and shows every change made since. It is put
on the finished PDF, since its key does not belong into a document:

```sh
medu sign contract.pdf -o signed.pdf --key key.pem --certificates chain.pem \
     --field buyer --reason "Agreed" --location Berlin
```

From Rust it is `medu::sign::sign`. The document only says where there is room
for it, with a `field` of the kind `signature`; without one the signature is in
the file, but nowhere on the page. Several people sign one after the other, each
the file as they got it, and the earlier signatures stay good. Programs show who
signed in a list of their own.

The field shows what the document puts there, unless you say what it should look
like once it is signed. `--look` takes a picture, such as a scan of a signature,
or a document of its own:

```jsonc
{ "medu": 1, "size": 7, "content": [
  "Signed by {{signer}}", "{{date}}", "{{reason}}"
] }
```

It gets the size of the field as its page, has no margins unless it sets some,
and has to fit on that one page. The placeholders `signer` (the name in the
certificate), `date`, `reason`, `location` and `contact` say what the signature
says. `--file` hands over pictures that it names. Fields in it are drawn as they
are, and links lead nowhere, which a warning says. The look is put over what the
document shows in the field, and is covered by the signature. It proves nothing:
anybody can draw a picture of a signature, so look at it with `medu verify`. In
Rust it is `medu::sign::draw_look`, whose result goes into `look` of `Signing`.

The key is RSA with at least 2048 bits, or one of the curves P-256 and P-384, as
PEM without a password. The certificates are PEM too: that of the signer first,
then those of the offices that vouch for it. Whether others trust them is for
them to say; `medu verify`, further below, does it for you. The signature follows PAdES (level B-B) and goes together
with all standards for archives and with `"ua-1"`. Its time is that of the
computer, or `--date`. Only files can be signed that are just as Medu wrote them,
not ones that another program saved anew, and none that are encrypted: Medu has
a list of all it writes into a PDF and refuses what is not on it. `medu sign`
does not write over the key, the certificates or the files with passwords.
If `-o` names a file that is there already, also the PDF itself, it is replaced
only once the signed one is complete; notes that the system keeps beside the old
file are lost. A run that is stopped halfway may leave a hidden `.part` file.

A time service can prove when a file was signed (level B-T). Medu never uses the
network, so you carry the question there and the answer back; the question holds
only a sum over the signature:

```sh
medu sign contract.pdf -o signed.pdf --key key.pem --certificates chain.pem \
     --time-request time.tsq
curl -H "Content-Type: application/timestamp-query" --data-binary @time.tsq \
     https://time.example > time.tsr
medu timestamp signed.pdf -o final.pdf --answer time.tsr
```

This has to be done before the next person signs. Medu checks that the answer
belongs to this signature, not whether the service can be trusted. In Rust it is
`wants_time` in `Signing`, then `medu::sign::time_request` and `add_time`.

A file that is to be signed and encrypted gets both in one step:
`--password-file` names a file with the password that opens it, and
`--owner-password-file` one with that of the owner. The document is rendered
without `encryption` for this. Nobody else can sign such a file afterwards. In
Rust it is `medu::sign::sign_encrypted`.

#### Looking at signatures

`medu verify` looks at the signatures of a PDF, also of one that another program
wrote or that is encrypted:

```sh
medu verify signed.pdf --trust roots.pem --crl office.crl --crl root.crl
```

For each signature it says whether what it covers is as it was signed, who signed
it and who gave out the certificate, whether that can be trusted, whether a
certificate was withdrawn, when it was signed, and whether something was added to
the file later. `--json` gives the same for programs. The exit status is 0 only if
all signatures are good and the last one covers the whole file.

Medu trusts nobody by itself and fetches nothing. You say whom to trust with
`--trust`: the certificates of offices, or of single persons, as PEM or DER.
`--certificates` hands over more that may be needed on the way to one of them.
`--crl` takes a list of withdrawn certificates and `--ocsp` the answer of an
office about one; with any of them, this has to be known for each certificate on
the way, and without them the signature can be good while it says "not known". That
includes the one you trust, unless it is an office that gave out its own
certificate: trust a person's certificate, and hand over the list of the office
that gave it out with the certificate of that office. The reasons in a list count:
if the key of a time service may have been stolen, its marks prove nothing, also
older ones. Times are compared to the minute.
What counts is the time that a trusted time service proves, or else now, or
`--date`. The time that only the signer names is shown as such.

If something was added after a signature, look at the file as it was signed:
`--version 1 -o as-signed.pdf` writes it. Signatures of others that were added
later are fine, since each of them vouches for all before it; a note says how many
bytes were added and who can vouch for them. A mark that a time
service put on the whole file vouches for nothing but the time, so a file with
additions that only such a mark covers is not good, although some programs add
certificates to a file in this way.

Read are signatures with SHA-256, SHA-384 and SHA-512 by RSA (also PSS, and
with keys that are meant for PSS alone) with 2048 bits or more, and by the curves P-256 and P-384. Older kinds count as not good,
and other curves are not read. A rule in a certificate that Medu does not know,
such as one that limits the names an office may vouch for, is never passed over:
that certificate does not count. Certificates that name their purposes have to name
documents or mail, and so have the offices above them; those for web servers do not
count. In Rust it is `medu::sign::verify` with a `Trust`.

### Attachments

`attachments` in `pdf` puts files into the PDF. `file` names a file handed
over (`--file` on the command line) or is a `data:` address.

```json
{
  "medu": 1,
  "info": { "date": "2026-01-31" },
  "pdf": {
    "attachments": [
      { "file": "data:text/csv;base64,YTtiCjE7Mgo=", "name": "prices.csv",
        "description": "All prices", "relation": "data" }
    ]
  },
  "content": ["The prices are attached."]
}
```

`name` is what readers see, by default the name of the file; it is a plain
file name without a folder. `media_type` is told from the name unless given.
`relation` says what the file is to the document: `"source"`, `"data"`,
`"alternative"`, `"supplement"` or `"unspecified"`; it is written where the
version or the standard knows it (PDF 2.0 and PDF/A-3). `date` is the date of
the file, by default the one in `info`. Of the archive formats only PDF/A-3,
`"a-4f"` and `"a-4e"` allow attachments. All together may have 128 MB.

### Electronic invoices

`e_invoice` in `pdf` makes the PDF an invoice that programs can read
(ZUGFeRD, Factur-X, XRechnung). Give the invoice as data, and Medu
calculates the sums, checks the rules, writes the XML and puts it into the
file:

```json
{
  "medu": 1,
  "info": { "title": "Invoice 2026-0001", "date": "2026-01-31" },
  "pdf": {
    "e_invoice": {
      "number": "2026-0001",
      "seller": { "name": "Example Ltd", "vat_id": "DE123456789", "street": "Hafenstraße 12",
        "postcode": "20457", "city": "Hamburg", "country": "DE" },
      "buyer": { "name": "Bakery Sunshine", "postcode": "34117", "city": "Kassel", "country": "DE" },
      "items": [
        { "name": "Consulting", "quantity": 6.5, "unit": "hour", "price": 96, "tax_rate": 0.19 }
      ],
      "payment": { "iban": "DE89 3704 0044 0532 0130 00", "due": "2026-02-14" },
      "total": 742.56
    }
  },
  "content": ["Total 742.56 €"]
}
```

- `profile` is `en16931` for companies in Europe, or `xrechnung` for German
  authorities; that one also needs a `buyer_reference` (the Leitweg-ID), a
  `contact` of the seller and the addresses for electronic invoices.
- Prices are without tax. Rates are shares: `0.19` is 19 %. Where no tax is
  due, `tax_category` says why: `zero`, `exempt` (with the reason in
  `exemption`), `reverse-charge`, `intra-community`, `export` or `outside`.
- `discounts` and `charges` change the whole invoice, `discount` a line.
  `paid` is taken off what is due. `kind` makes a `credit-note`, a
  `correction` or another kind; `corrects` names the first invoice.
- `total` is the sum with tax that the pages show. If the invoice comes to
  another one, the document is refused.

Medu writes the pages from `content`, not from this object, so both have to
say the same. A template takes care of that: fill both from the same `data`,
as `examples/e-invoice.json` does. `medu invoice document.json -o invoice.xml`
writes only the XML, which is how German authorities want an XRechnung.
Whether the tax is right for what you sell, Medu cannot know.

An invoice that another program made as UN/CEFACT XML is named instead: the
name of a file handed over, or a `data:` address.

```
"pdf": { "e_invoice": "invoice.xml" }
```

Medu reads its profile (MINIMUM, BASIC WL, BASIC, EN 16931, EXTENDED or
XRECHNUNG) and attaches it under the name the standard wants. It does not
check the sums and rules of such a file.

Either way the PDF is PDF/A-3 and needs a date in `info`. `"standard"` may
ask for `"a-3u"` or `"a-3a"` instead of `"a-3b"`.

## Pages as pictures

`medu render in.json -o page.svg` or `-o page.png` draws each page as a
picture. These settings belong to the command, not to the document: `--pages
1,3-5` chooses pages, `--ppi` says how many pixels of a PNG make an inch (144
if not given, at most 2400), and `--transparent` leaves out the white ground.

Each page is a file of its own. One page gets the name as it is; several
become `page-1.png`, `page-2.png` and so on. Or the name says where the number
goes: `{p}` is the number of the page, `{0p}` the same with zeros in front and
`{t}` the number of all pages. Files of an earlier run are not removed.

In an SVG, letters are outlines: it looks the same everywhere and needs no
font, but its text cannot be selected. Links work in it, those inside the
document only within the page. Attachments, bookmarks and the structure for
reading aloud exist only in the PDF. Colours for print (`cmyk`) look as the profile of the
document says, or as on common coated paper ([Colours for print](#colours-for-print)). Lines thinner than half a pixel are
drawn half a pixel wide in a PNG.

## As a web page

`medu render in.json -o page.html` writes one HTML file whose text finds its
own lines, also on a small screen. It holds everything it needs, loads nothing
and has no scripts; a rule within it tells the browser to keep it so.

What is a heading, a list, a table, a quote or a figure stays one, and so do
languages, the direction of writing, links, and what pictures say in words.
Numbers, references and literature are those of the PDF. Pictures, charts,
diagrams, codes and formulas are drawings within the file. Footnotes stand at
the end, with links there and back.

A web page has no pages, so some things are not there or differ:

- Of headers and footers, what they say that is nowhere else, such as a bank
  account, stands once at the top and at the end; it is taken from the first
  page where they say something. The elements for page numbers with up to two
  words beside them, watermarks and line numbers are
  left out, also the pages in a table of contents. "See page 3" still
  names the page of the PDF.
- Columns, grids for layout and rows of a `stack` keep their form. On a small
  screen there are fewer columns, and the cells of a grid stand below each
  other, unless there are two of them and one is narrow, such as a symbol beside
  its text. The heights of rows follow from what is in them. Columns are about
  equally long, whatever `balance` says, and a `colbreak` ends them. Columns that go on over several pages
  would have to be read up and down the whole web page; they are kept only in
  browsers that can cut them into pieces as high as the screen, and are one
  column in others.
- Things placed freely follow in the order of the document, and shapes among
  them that hold no text are left out. Turned, scaled and slanted text stands
  upright.
- In a `figure` with a drawing the text beside it is drawn as well; it is also
  a part of what the drawing says in words, and its links follow below.
- Boxes, cells and shapes that hold text keep their ground and border, with
  one colour for a gradient; shapes without text are drawn as they are. Tables get thin lines of their own instead of those you chose.
- The paper is that of most of the text. Text in the colour of what is behind
  it, or from pages with another paper, becomes black or white where it would
  be hard to read, and tiny text gets larger, so that everything that is in the
  file is also seen.
- Fonts are named, not included: whoever has not got them sees a similar one.
  Gradients in text become one colour.
- Fields can be filled in, but nothing is sent or kept; a field for a
  signature is an empty line.
- Attachments, passwords and signatures exist only in the PDF.

## Errors

A document that is not valid is not rendered. Every problem is reported at
once, each with the place as a JSON Pointer, the reason and, where Medu can
tell, the fix:

```text
/content/1/txt: unknown property "txt" in Par (did you mean "text"? ...)
/content/1/color: "blu" is not a colour; did you mean "blue"? ...
```

`medu check` sets the document as `medu render` would and says what is wrong,
but writes nothing; it needs the same files, data and fonts. A picture that is
missing, damaged or too large is named like any other problem, with its place. `--json` and
`Error::to_json` give the same as data.

A document that worked may still bring warnings, for things that are probably
not as meant: a label that does not exist, a word wider than its column, or
text that is in the file but cannot be seen on the page, because it stands
outside of it, is cut off, see-through, smaller than one point or in the colour
of what is behind it. Look at them before the document goes out; `medu check --json`
and `medu render --json` give them as data.

Medu reads no Markdown: `# Title` or `**bold**` in a text is printed as it
stands. Where a text looks like it, a warning says where and what to write
instead; it is a guess, and what may well be meant as it stands, such as `# 5`,
brings none.

## Limits

Input is treated as hostile. The limits, all adjustable through `Limits` in
the library: 16 MB of input, 48 elements inside one another, 2000 pages,
256 KB per paragraph, 100 000 signs and parts in a formula and a million in all
formulas, and 30 seconds for the whole call: filling in data, diagrams,
literature, layout and writing the file share them. A citation style may do only so much work for the
sources it is given. A document has at most 20 000 works and 1000 in one
citation.
A page drawn as a PNG has at most 100 million pixels, one
written as SVG at most 256 MB, as has a web page.
Reaching one is an error. Page numbers that refer to each other are settled
in at most 5 layout rounds; if they still move then, the document is written
as it stands and a warning says so. Reading the JSON is not timed; its work grows with the size of the
input.
