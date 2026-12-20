# Templates

How data is filled into a document written as JSON. These words are the same
for every program that uses the crate `medu-template`; what they produce is
plain JSON, and only then is it looked at as a document.

A document is a template if it has `data`, `let` or `components`, or if the
caller hands data over. Otherwise it is never searched for placeholders. The
result has none of the three left. `"type": "each"`, `"if"` and `"use"` are
taken in every list of the document, so no program may give them another
meaning.

```json
{
  "medu": 1,
  "lang": "en",
  "data": { "customer": "Example Ltd", "items": [{ "text": "Work", "price": 96 }] },
  "let": { "total": "sum(items.*.price)" },
  "content": [
    "For {{customer}}",
    { "type": "each", "in": "items", "as": "it", "index": "n",
      "content": ["{{n}}. {{it.text}}: {{it.price | currency:EUR}}"], "empty": ["Nothing."] },
    { "type": "if", "test": "total > 50", "content": ["Total {{total | currency:EUR}}"] }
  ]
}
```

**Placeholders.** `{{ name }}` is replaced by a value of the data; a path
such as `order.customer.name` or `items.0.price` leads into objects and
lists. A string that is nothing but one placeholder keeps the kind of the
value: `"columns": "{{cols}}"` may give a list, `"colspan": "{{n}}"` a
number. Write `\\{{` for two braces that are meant as text; after an even
number of backslashes, such as the `\\\\` that ends a line of a formula, the
placeholder counts. A value that
does not exist is an error, unless a default stands in: `{{ note |
default:'' }}`. What the data contains is never read as a placeholder,
and it brings no elements: where an object with a `type` from the data would
become part of the document, filling stops with an error. (Programs in which
objects without a `type` are elements as well refuse every object.) Elements are
written in the document; it may also hand them to a component by `with`.

In a place with a language of its own, such as a formula, a text from the data
stays a text: each program sees to that for its own places. In Medu's formulas
signs like `\` and `_` in the data are shown as they are, and a value is one
part of the formula: `\frac{{a}}{{b}}` is a fraction of the two, however long
they are. After `\text`, `\color` and the like a value may stand with braces of
its own or without: `\text{{a}}`. Only where the
placeholder is the whole formula (`"tex": "{{formula}}"`) is the data read as one.
A text that was put together with a text of the data is an error where it is to
be the whole formula, for nobody can tell any more which words are whose: one
handed to a component as `"y {{a}}"`, and one joined by an expression, as in
`{{ 'y + ' + a }}` or `join(list, ' + ')`, also through `let`. Hand over the value
and write the formula where it is used. Numbers do no harm: `"x = {{n}}"` and
`"x = {{n | number:2}}"` may be handed over. What a component is handed may have
up to 512 parts that come from the data; of more than that nobody keeps count,
and all its texts are taken for texts of the data.

**Calculating.** `+ - * /`, brackets, comparisons (`== != < <= > >=`), `and`,
`or`, `not`. Numbers are decimal: `0.1 + 0.2` is `0.3`, and rounding is
commercial. `items.*.price` is the list of all prices; lists can be
calculated with entry by entry (`items.*.qty * items.*.price`). Functions:
`sum`, `avg`, `min`, `max`, `count`, `round(value, places)`, `abs`,
`join(list, ', ')`. In a text in quotes a backslash stands before a
quotation mark or another backslash; before a letter it is an error. `round` works on a list entry by entry, and dividing by zero is an
error. `count` gives 0 for a value that does not exist, and `count(people.*.mail)`
is the number of those that have one.

An entry that lacks the field asked for is an error, so that no price is
forgotten in a sum. Where a value may be missing, which is in a test, in `count` and
before a `default`, it is left out instead: `sum(items.*.discount) > 0` is true if any entry has one.

**Formats**, by the language of the document (`lang`, `region`):

| Format | `en` | `de` |
|---|---|---|
| `{{ 1234.5 \| number:2 }}` | 1,234.50 | 1.234,50 |
| `{{ 1234.5 \| currency:EUR }}` | €1,234.50 | 1.234,50 € |
| `{{ 0.19 \| percent }}` | 19% | 19 % |
| `{{ d \| date }}` (the same as `date:long`; also `date:short`, `medium`, `full`, `iso`, `date:'DD.MM.YYYY'`) | December 18, 2026 | 18. Dezember 2026 |
| `upper`, `lower`, `default:value` | | |

A pattern for dates is made of `D` `DD`, `M` `MM` `MMM` `MMMM`, `YY` `YYYY` and
`ddd` `dddd` for the day of the week; words in it stand between apostrophes.
A letter of a date too many, as in `DDD`, is an error.
`currency:EUR:0` and `percent:1` say how many decimal places there are. Without
a number `number` writes as many as there are, at most six; `percent` writes up to four
(`0.081` is 8.1%), and a share with more, such as a third, as a whole percent.
`currency:EUR:auto` writes more than the two usual places where an amount has them, at most six: a price of
€0.085. After `currency:` may also stand the name of a value that holds the code, as in
`currency:cur`; after `default:` a word always stands for itself.
A format leaves a missing value as it is if a `default` stands before or after it: `{{ day | date:short | default:'open' }}`.

Languages known for
this are `de`, `en`, `fr`, `es`, `it`, `nl`, `pt`, `pl`, `sv`, `da` and `nb`; others are written
as in English. `en` alone is the English of the United States: a British document says
`en-GB`. Regions with ways of their own are `de-AT`, `de-CH`, `de-LI`, `fr-CA`, `fr-CH`, `it-CH`, `nl-BE`, `pt-BR`,
`es-MX` with its neighbours (`US`, `PR`, `GT`, `HN`, `NI`, `SV`, `PA`, `PE`, `DO`) and
`en-CA`; every other region of English is written as in Britain, and every other region of another
language as the language itself. Numbers in India are not grouped in lakhs.

The language itself may come from the data, as one text: `"lang": "{{lang}}"`. It
is known before anything is calculated, so nothing else may stand there.

A number in the data with more than twelve decimal places is rounded to them
where it is calculated with or written into a text, and one too large to
calculate with is an error there. Alone in a placeholder each stays as it is.

**`let`** names values that are calculated once, at the top of the document
or for every round of an `each`. They may build on each other in any order. A name
in `let` wins over the same name in the data, also in data handed over: what is
calculated is never replaced.

**`each`** repeats its `content` for every entry of the list `in`. The entry
is called `item`, or what `as` says; `index` names a counter that starts at
1. `empty` is used when the list has no entries. In a table's `rows`, the
content of an `each` is a list of rows.

**`if`** keeps `content` when `test` is true, and `else` otherwise. A value
that does not exist, an empty text, an empty list and zero count as false.

**Components** are pieces that are written once and used many times:

```json
{
  "medu": 1,
  "components": {
    "note": {
      "params": { "title": "Note", "color": "#1f3a5f" },
      "content": [
        { "type": "block", "inset": "8pt", "fill": "#f4f6f8",
          "stroke": { "left": "2pt + {{color}}" },
          "content": [{ "type": "paragraph", "weight": "bold", "text": "{{title}}" }, "{{body}}"] }
      ]
    }
  },
  "data": { "body": "Shared text from the data." },
  "content": [
    { "type": "use", "component": "note" },
    { "type": "use", "component": "note", "with": { "title": "Warning", "color": "#a00000" } }
  ]
}
```

The values in `params` stand in for those that are not handed over, and may have
placeholders of the data themselves (`"color": "{{company.color}}"`). A component sees its parameters and the data, not the loop variables of the
place it is used in; hand those over with `with`.

Components may use other components, up to 8 inside one another, but not
themselves.

## Limits

A template cannot run away: there is no loop without a list and no recursion.
`medu_template::Limits` bounds the values (2 million) and the text (64 MB) of
the filled document, the steps of work (50 million) and the nesting
(160); the caller may change them and set a deadline. Repetitions, conditions and
components cost steps also where they give nothing, and calculated values hold
no more together than the document may. An expression has at most 1000 bytes and
makes at most 1 MB of text, a `let` has at most 100 names, a component 200 parameters, and after 100 problems
the work ends.

## For programs

```text
medu_template::expand(&document, Some(&data), &Limits::default())
    -> Result<serde_json::Value, Vec<Problem>>

// The same, but each text from the data is shown to a function first, which
// knows the property, what stands in front, and whether the placeholder is the
// whole text. It may change the text or refuse it:
medu_template::expand_with(&document, Some(&data), &Limits::default(), &|at| ...)

// The same with rules: the function above is `guard`; `raw` says where braces are
// text, as in the source of a diagram; `every` says where the guard also sees
// numbers and texts of the document itself within a text; `objects` says where the data may put in
// objects, for documents in which every object may be an element. They know the
// path, the property and the type of the object it belongs to. Besides the
// document it gives a filler with the same values and what is left of the limits.
medu_template::expand_by(&document, Some(&data), &limits,
    Rules { guard, raw, objects, every }) -> Result<(Value, Filler), Vec<Problem>>

// Single texts, for documents that are not JSON:
let mut filler = Filler::new(&words, Some(&data), &Limits::default())?;
filler.text("{{ total }}", "/Sheet1/B2") -> Result<Value, Vec<Problem>>
// Names for one round of a loop; `text_guarded` takes a function as above:
filler.text_with("{{n}}. {{it.name}}", "/Sheet1/B2", &[("it", &row), ("n", &number)])
// The value of an expression, as `in` reads it:
filler.value("order.items", "/Sheet1/B2", &[]) -> Result<Value, Vec<Problem>>
// Always a text, also for one placeholder alone, and whether a test holds:
filler.sentence("{{ total }}", "/slide1", &[]) -> Result<String, Vec<Problem>>
filler.test("total > 5", "/slide1", &[]) -> Result<bool, Vec<Problem>>
filler.values(); filler.locale();

// What a text asks for, without any data:
placeholders("For {{ customer.name }}") -> Vec<Placeholder>
```

A value changes its kind only where a format is written: `{{ total }}` alone in
a text stays a number and `{{ day }}` the text `"2026-12-18"`, while
`{{ total | number:2 }}` is a text.

A `Problem` has the `path` in the document as a JSON Pointer, the `message`
and, where there is one, a `hint`. `medu_template::format` offers the numbers,
money and dates on their own (`Decimal`, `Date`, `Locale`); `locale_of("de-CH", None)` reads a language,
and `is_name` says whether a word can name a value.

Within version 1 words are added, but none is taken away or given another
meaning. Programs that share the crate agree on new ones first.
