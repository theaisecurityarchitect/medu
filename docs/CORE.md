# The stable core

Other programs that write documents from JSON share these elements with Medu,
so this part of the format is fixed. Within `"medu": 1` nothing listed here is
renamed, removed or given another meaning; properties and values may be added.
A test (`core_is_stable`) holds the list against the schema. Everything else
in [FORMAT.md](FORMAT.md) may still change until the first release.

## Rules

- `content` is an array of blocks: a string is a paragraph, an array is one
  paragraph of several pieces, an object with a `type` is an element.
- Inside a paragraph a string is text, and an object is a piece of text with
  properties. Line breaks in a string (`\n`) end the line.
- Names are written with `_`; `-` is accepted in its place.
- Unknown names are errors, with the place, the reason and a suggestion.
- A length is a number of points or a string with its unit (`pt`, `mm`, `cm`,
  `in`, `em`); colours are `"#rrggbb"` or a name.
- Text properties are inherited by everything inside an element. A style named
  like an element applies to all of its kind; `style` names others; what is
  written on the element wins.

A program that cannot show a property says so instead of leaving it out in
silence.

## Elements

| Element | Properties of the core |
| --- | --- |
| `paragraph` | `text` |
| `heading` | `text`, `level` (1 to 6), `numbering`, `label`, `outlined` |
| `list` | `items`, `marker`, `tight` |
| `enum` | `items`, `numbering`, `start`, `tight` |
| `table` | `columns`, `column_align`, `header`, `rows`, `footer`, `fill`, `stroke`, `inset`, `width`, `label` |
| `cell` | `content`, `colspan`, `rowspan`, `align`, `fill`, `stroke`, `inset` |
| `image` | `src`, `alt`, `width`, `height`, `fit` |
| `figure` | `content`, `caption`, `label`, `kind` |
| `footnote` | `content` |
| `link` | `to`, `text` |
| `ref` | `to` |
| `pagebreak` | |
| `linebreak` | |
| `span`, `strong`, `emph`, `underline`, `strike`, `sub`, `super`, `code` | `text` |

An item of a list and the content of a cell are a string, an element or an
array of blocks. A row is an array of cells, and a cell without properties is
just its content.

Text properties of the core: `font`, `size`, `weight`, `italic`, `color`,
`lang`, `align`, `justify`, `underline`, `strike`, `highlight`.

The document itself has `medu`, `content`, `styles`, `info` (`title`,
`author`, `subject`, `keywords`, `date`), `page` (`paper`, `width`, `height`,
`landscape`, `margin`, `header`, `footer`), and the text properties. Filling
in data (`data`, `let`, `components`) is described in
[TEMPLATES.md](TEMPLATES.md).

## Example

```json
{
  "medu": 1,
  "lang": "en",
  "info": { "title": "The core", "author": "Example Ltd" },
  "page": { "paper": "a4", "margin": "2.5cm" },
  "styles": { "heading": { "color": "#1f3a5f" } },
  "content": [
    { "type": "heading", "level": 1, "text": "Results", "label": "results" },
    ["A ", { "type": "strong", "text": "good" }, " year",
     { "type": "footnote", "content": "Compared with the one before." }, ", see ",
     { "type": "link", "to": "https://example.org", "text": "the site" }, "."],
    { "type": "list", "items": ["One", ["Two", { "type": "enum", "items": ["Deeper"] }]] },
    { "type": "table", "columns": ["1fr", "auto"], "column_align": ["left", "right"],
      "header": [["Item", "Sum"]],
      "rows": [["Work", "960.00"],
               [{ "type": "cell", "content": "Total", "weight": "bold" }, "960.00"]] }
  ]
}
```
