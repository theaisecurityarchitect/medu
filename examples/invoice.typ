#set document(title: "Rechnung 2026-0417", author: "Nordlicht Software GmbH")
#set text(lang: "de", size: 10pt)
#let label(body) = text(size: 8pt, fill: rgb("#666666"), body)
#set page(
  paper: "a4",
  margin: (x: 2.2cm, top: 2.2cm, bottom: 2.8cm),
  footer: {
    block(below: 6pt, line(length: 100%, stroke: 0.4pt + rgb("#999999")))
    set text(size: 8pt, fill: rgb("#555555"))
    grid(columns: (1fr, 1fr, auto),
      [Nordlicht Software GmbH\ Hafenstraße 12 · 20457 Hamburg],
      [IBAN DE12 2005 0550 1234 5678 90\ BIC HASPDEHHXXX · USt-IdNr. DE123456789],
      grid.cell(align: right, context [Seite #counter(page).display() von #counter(page).final().first()]),
    )
  },
)

#grid(columns: (1fr, auto),
  [
    #text(size: 20pt, weight: "bold", fill: rgb("#0b4f6c"))[Nordlicht Software]

    #label[Software für den Mittelstand]
  ],
  grid.cell(align: right, text(size: 9pt)[Hafenstraße 12\ 20457 Hamburg\ Telefon 040 1234567\ rechnung\@nordlicht.example]),
)
#v(1.6cm)
#label[Nordlicht Software GmbH · Hafenstraße 12 · 20457 Hamburg]

Bäckerei Sonnenschein KG\ Frau Marlene Überbacher\ Mühlenweg 7\ 34117 Kassel
#v(1.2cm)
#grid(columns: (1fr, auto, auto), column-gutter: 14pt, row-gutter: 4pt,
  grid.cell(rowspan: 3, align: bottom)[= Rechnung],
  label[Rechnungsnummer], [2026-0417],
  label[Rechnungsdatum], [18\. Dezember 2026],
  label[Leistungszeitraum], [November 2026],
)

Sehr geehrte Frau Überbacher,

für die im November erbrachten Leistungen erlauben wir uns, Ihnen folgende Positionen in Rechnung zu stellen:

#let thin = 0.3pt + rgb("#cccccc")
#table(
  columns: (auto, 1fr, auto, auto, auto),
  align: (left, left, right, right, right),
  inset: (x: 6pt, y: 5pt),
  stroke: none,
  fill: (x, y) => if y == 0 { rgb("#eef4f7") },
  table.hline(stroke: 0.8pt),
  table.header([*Pos.*], [*Beschreibung*], [*Menge*], [*Einzelpreis*], [*Betrag*]),
  table.hline(stroke: 0.5pt),
  [1], [Wartungsvertrag Kassensystem

    #label[Monatspauschale laut Vertrag vom 1. März 2025]], [1], [189,00 €], [189,00 €],
  table.hline(stroke: thin),
  [2], [Einrichtung Online-Bestellformular], [6,5 Std.], [96,00 €], [624,00 €],
  table.hline(stroke: thin),
  [3], [Schulung der Mitarbeitenden vor Ort], [3 Std.], [96,00 €], [288,00 €],
  table.hline(stroke: thin),
  [4], [Anfahrt Hamburg–Kassel und zurück], [620 km], [0,42 €], [260,40 €],
  table.hline(stroke: thin),
  [5], [Bondrucker Epson TM-T88VII], [2], [329,00 €], [658,00 €],
  table.hline(stroke: 0.5pt),
  table.cell(colspan: 4, align: right)[Zwischensumme], [2.019,40 €],
  table.cell(colspan: 4, align: right)[Umsatzsteuer 19 %], [383,69 €],
  table.hline(stroke: thin),
  table.cell(colspan: 4, align: right)[*Rechnungsbetrag*], [*2.403,09 €*],
  table.hline(stroke: 0.8pt),
)

#block(fill: rgb("#f6f6f6"), inset: 10pt, radius: 3pt, width: 100%, stroke: (left: 2pt + rgb("#0b4f6c")))[
  Bitte überweisen Sie den Betrag von *2.403,09 €* bis zum *8. Januar 2027* unter Angabe der Rechnungsnummer auf das unten genannte Konto.
]

Vielen Dank für Ihr Vertrauen und die gute Zusammenarbeit.

Mit freundlichen Grüßen
#v(0.8cm)
Jonas Petersen\ Nordlicht Software GmbH
