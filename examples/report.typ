#set document(title: "Geschäftsbericht 2026", author: "Nordlicht Software GmbH")
#set text(lang: "de", size: 10.5pt)
#set par(justify: true)
#set heading(numbering: "1.1")
#show heading: set text(fill: rgb("#0b4f6c"))
#set page(paper: "a4", margin: (x: 2.5cm, y: 2.8cm),
  header: text(size: 8.5pt, fill: rgb("#666666"), grid(columns: (1fr, auto), [Nordlicht Software GmbH], [Geschäftsbericht 2026])),
  footer: align(center, text(size: 8.5pt, fill: rgb("#666666"), context [Seite #counter(page).display() von #counter(page).final().first()])),
)

#text(size: 24pt, weight: "bold", fill: rgb("#0b4f6c"))[Geschäftsbericht 2026]

#text(size: 12pt, fill: rgb("#555555"))[Nordlicht Software GmbH · Hamburg]

#v(0.6cm)

= Überblick

Das Geschäftsjahr 2026 war für die Nordlicht Software GmbH ein Jahr des Wachstums und der Erneuerung. Trotz eines anspruchsvollen gesamtwirtschaftlichen Umfelds konnten wir den Umsatz deutlich steigern, unsere Kundenbasis verbreitern und zugleich die Grundlagen für die kommenden Jahre legen. Die Nachfrage nach verlässlicher, wartungsarmer Software für kleine und mittlere Unternehmen ist ungebrochen hoch.

#block(fill: rgb("#eef4f7"), inset: 10pt, radius: 2pt, width: 100%, stroke: (left: 2.5pt + rgb("#0b4f6c")))[#strong[Auf einen Blick: ]Umsatz 6,84 Mio. € (+12,4 %), Ergebnis vor Steuern 0,91 Mio. € (+9,1 %), 51 Mitarbeitende, 1.240 betreute Kunden.]

Besonders erfreulich entwickelte sich das Geschäft mit wiederkehrenden Erlösen. Wartungs- und Betreuungsverträge tragen inzwischen mehr als die Hälfte zum Gesamtumsatz bei und sorgen für eine hohe Planbarkeit. Gleichzeitig haben wir die Abhängigkeit von einzelnen Großkunden weiter verringert: Kein Kunde steht für mehr als sieben Prozent der Erlöse.

== Kennzahlen

Die folgende Übersicht zeigt die wichtigsten Kennzahlen im Vergleich zum Vorjahr. Alle Beträge sind in #strong[Tausend Euro] angegeben, sofern nicht anders vermerkt.

#{
set par(justify: false)
table(columns: (1fr, auto, auto, auto), align: (left, right, right, right), stroke: none,
  fill: (x, y) => if y > 0 and calc.even(y) { rgb("#f2f5f7") },
  table.hline(stroke: 0.8pt),
  table.header([*Kennzahl*], [*2025*], [*2026*], [*Veränderung*]),
  table.hline(stroke: 0.5pt),
  [Umsatzerlöse], [6.086], [6.840], [+12,4 %],
  [davon wiederkehrend], [3.012], [3.621], [+20,2 %],
  [Materialaufwand], [812], [874], [+7,6 %],
  [Personalaufwand], [3.455], [3.902], [+12,9 %],
  [Abschreibungen], [241], [263], [+9,1 %],
  [Ergebnis vor Steuern], [834], [910], [+9,1 %],
  [Mitarbeitende (Jahresende)], [42], [51], [+21,4 %],
  [Betreute Kunden], [1.105], [1.240], [+12,2 %],
  table.hline(stroke: 0.8pt),
)
}

== Mitarbeitende

Die Zahl der Mitarbeitenden stieg im Jahresverlauf von 42 auf 51. Neueinstellungen erfolgten vor allem in der Entwicklung und in der Kundenbetreuung. Die Fluktuation blieb mit unter vier Prozent auf einem sehr niedrigen Niveau, was wir auch auf unsere Weiterbildungsangebote und die flexible Arbeitszeitgestaltung zurückführen.

- Neun Neueinstellungen, davon fünf in der Entwicklung
- Durchschnittlich 4,5 Weiterbildungstage je Person
- Einführung eines Mentorenprogramms für neue Kolleginnen und Kollegen, das den Einstieg erleichtert und den Austausch zwischen den Teams fördert

= Geschäftsverlauf

Investitionen flossen überwiegend in die Modernisierung unserer Produktplattform. Die Umstellung auf eine einheitliche technische Basis wurde im dritten Quartal abgeschlossen. Sie verkürzt die Zeit von der Anforderung bis zur Auslieferung spürbar und senkt die laufenden Betriebskosten.

Die Entwicklung verlief in den einzelnen Quartalen unterschiedlich. Nach einem verhaltenen Jahresbeginn zog das Geschäft ab dem zweiten Quartal #emph[deutlich] an. Das vierte Quartal war mit einem Umsatz von knapp zwei Millionen Euro das stärkste der Unternehmensgeschichte.

== Produkte

Erfreulich entwickelte sich das Geschäft mit wiederkehrenden Erlösen. Wartungs- und Betreuungsverträge tragen inzwischen mehr als die Hälfte zum Gesamtumsatz bei und sorgen für eine hohe Planbarkeit. Gleichzeitig haben wir die Abhängigkeit von einzelnen Großkunden weiter verringert: Kein Kunde steht für mehr als sieben Prozent der Erlöse.

Weitere Mittel flossen überwiegend in die Modernisierung unserer Produktplattform. Die Umstellung auf eine einheitliche technische Basis wurde im dritten Quartal abgeschlossen. Sie verkürzt die Zeit von der Anforderung bis zur Auslieferung spürbar und senkt die laufenden Betriebskosten.

== Märkte

Auch regional betrachtet war das Jahr für die Nordlicht Software GmbH ein Jahr des Wachstums und der Erneuerung. Trotz eines anspruchsvollen gesamtwirtschaftlichen Umfelds konnten wir den Umsatz deutlich steigern, unsere Kundenbasis verbreitern und zugleich die Grundlagen für die kommenden Jahre legen. Die Nachfrage nach verlässlicher, wartungsarmer Software für kleine und mittlere Unternehmen ist ungebrochen hoch.

#{
set par(justify: false)
table(columns: (1fr, auto, auto), align: (left, right, right), stroke: none,
  fill: (x, y) => if y > 0 and calc.even(y) { rgb("#f2f5f7") },
  table.hline(stroke: 0.8pt),
  table.header([*Region*], [*Umsatz*], [*Anteil*]),
  table.hline(stroke: 0.5pt),
  [Norddeutschland], [3.210], [46,9 %],
  [Westdeutschland], [1.544], [22,6 %],
  [Süddeutschland], [1.102], [16,1 %],
  [Ostdeutschland], [611], [8,9 %],
  [Österreich und Schweiz], [373], [5,5 %],
  table.hline(stroke: 0.8pt),
)
}

= Ausblick

Für das Jahr 2027 erwarten wir ein Umsatzwachstum im hohen einstelligen Prozentbereich bei einer stabilen Ergebnismarge. Risiken sehen wir vor allem in der Verfügbarkeit von Fachkräften und in steigenden Kosten für Rechenzentrumsleistungen. Chancen ergeben sich aus der anhaltenden Digitalisierung des Handwerks und des stationären Einzelhandels.

Auch im kommenden Jahr wollen wir wachsen. Neueinstellungen erfolgten vor allem in der Entwicklung und in der Kundenbetreuung. Die Fluktuation blieb mit unter vier Prozent auf einem sehr niedrigen Niveau, was wir auch auf unsere Weiterbildungsangebote und die flexible Arbeitszeitgestaltung zurückführen.

== Chancen und Risiken

Insgesamt erwarten wir ein Umsatzwachstum im hohen einstelligen Prozentbereich bei einer stabilen Ergebnismarge. Risiken sehen wir vor allem in der Verfügbarkeit von Fachkräften und in steigenden Kosten für Rechenzentrumsleistungen. Chancen ergeben sich aus der anhaltenden Digitalisierung des Handwerks und des stationären Einzelhandels.

#enum(numbering: "1.",
  [Fachkräftemangel in der Softwareentwicklung],
  [Steigende Kosten für Rechenzentrumsleistungen und Energie],
  [Zunehmende regulatorische Anforderungen an Datenschutz und Informationssicherheit, die zusätzliche Prüfungen und Nachweise erforderlich machen]
)

Wir blicken zuversichtlich auf das neue Geschäftsjahr. Trotz eines anspruchsvollen gesamtwirtschaftlichen Umfelds konnten wir den Umsatz deutlich steigern, unsere Kundenbasis verbreitern und zugleich die Grundlagen für die kommenden Jahre legen. Die Nachfrage nach verlässlicher, wartungsarmer Software für kleine und mittlere Unternehmen ist ungebrochen hoch.

Hamburg, im Dezember 2026

Die Geschäftsführung
