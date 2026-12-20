#set document(title: "Dienstleistungsvertrag")
#set text(lang: "de", size: 11pt)
#set par(justify: true)
#set heading(numbering: "§ 1")
#show heading: set text(size: 12pt)
#set page(paper: "a4", margin: (x: 3cm, y: 2.7cm), numbering: "1 / 1")

#align(center, text(size: 18pt, weight: "bold")[Dienstleistungsvertrag])

#align(center)[zwischen]

#align(center)[#strong[Nordlicht Software GmbH]\ Hafenstraße 12, 20457 Hamburg\ – nachfolgend „Auftragnehmer“ –]

#align(center)[und]

#align(center)[#strong[Bäckerei Sonnenschein KG]\ Mühlenweg 7, 34117 Kassel\ – nachfolgend „Auftraggeber“ –]

#v(0.4cm)

= Vertragsgegenstand

#enum(numbering: "(1)",
  [Der Auftragnehmer übernimmt für den Auftraggeber die Wartung und Betreuung des in Anlage 1 beschriebenen Kassensystems einschließlich der zugehörigen Software.],
  [Zu den Leistungen gehören insbesondere die Beseitigung von Störungen, die Bereitstellung von Aktualisierungen sowie die telefonische Unterstützung der Mitarbeitenden des Auftraggebers während der üblichen Geschäftszeiten.],
  [Leistungen, die über den in Anlage 1 beschriebenen Umfang hinausgehen, werden gesondert beauftragt und nach Aufwand vergütet.]
)

= Vergütung

#enum(numbering: "(1)",
  [Der Auftraggeber zahlt für die vereinbarten Leistungen eine monatliche Pauschale von 189,00 Euro zuzüglich der gesetzlichen Umsatzsteuer.],
  [Zusätzliche Leistungen werden mit einem Stundensatz von 96,00 Euro zuzüglich Umsatzsteuer berechnet. Angefangene Stunden werden im Viertelstundentakt abgerechnet.],
  [Rechnungen sind innerhalb von 21 Tagen nach Zugang ohne Abzug zur Zahlung fällig.]
)

= Pflichten des Auftraggebers

Der Auftraggeber unterstützt den Auftragnehmer bei der Erbringung der Leistungen in angemessenem Umfang. Er stellt insbesondere sicher, dass

#enum(numbering: "a)",
  [dem Auftragnehmer der erforderliche Zugang zu den Systemen gewährt wird,],
  [ein fachkundiger Ansprechpartner benannt ist und],
  [regelmäßige Datensicherungen nach dem Stand der Technik durchgeführt werden.]
)

= Haftung

#enum(numbering: "(1)",
  [Der Auftragnehmer haftet unbeschränkt für Vorsatz und grobe Fahrlässigkeit sowie für Schäden aus der Verletzung des Lebens, des Körpers oder der Gesundheit.],
  [Bei leichter Fahrlässigkeit haftet der Auftragnehmer nur bei Verletzung einer wesentlichen Vertragspflicht und der Höhe nach begrenzt auf den vertragstypischen, vorhersehbaren Schaden.],
  [Die Haftung für Datenverlust ist auf den typischen Wiederherstellungsaufwand beschränkt, der bei regelmäßiger und gefahrentsprechender Anfertigung von Sicherungskopien eingetreten wäre.]
)

= Laufzeit und Kündigung

#enum(numbering: "(1)",
  [Der Vertrag beginnt am 1. Januar 2027 und wird auf unbestimmte Zeit geschlossen.],
  [Er kann von beiden Parteien mit einer Frist von drei Monaten zum Ende eines Kalenderquartals gekündigt werden. Das Recht zur außerordentlichen Kündigung aus wichtigem Grund bleibt unberührt.],
  [Kündigungen bedürfen der Textform.]
)

= Vertraulichkeit und Datenschutz

Die Parteien verpflichten sich, alle im Rahmen der Zusammenarbeit erlangten vertraulichen Informationen der jeweils anderen Partei zeitlich unbegrenzt vertraulich zu behandeln und nur für die Zwecke dieses Vertrages zu verwenden. Soweit der Auftragnehmer personenbezogene Daten im Auftrag verarbeitet, schließen die Parteien eine gesonderte Vereinbarung zur Auftragsverarbeitung.

= Schlussbestimmungen

#enum(numbering: "(1)",
  [Änderungen und Ergänzungen dieses Vertrages bedürfen der Textform. Dies gilt auch für die Aufhebung dieses Formerfordernisses.],
  [Sollte eine Bestimmung dieses Vertrages unwirksam sein oder werden, bleibt die Wirksamkeit der übrigen Bestimmungen unberührt.],
  [Es gilt das Recht der Bundesrepublik Deutschland. Gerichtsstand ist, soweit gesetzlich zulässig, Hamburg.]
)

#v(1.4cm)

#{
set par(justify: false)
grid(columns: (1fr, 1fr), column-gutter: 1.5cm,
  [Hamburg, den \_\_\_\_\_\_\_\_\_\_\_\_], [Kassel, den \_\_\_\_\_\_\_\_\_\_\_\_],
  [#v(1.3cm) #block(below: 4pt, line(length: 100%, stroke: 0.5pt)) #text(size: 9pt)[Nordlicht Software GmbH\ Jonas Petersen, Geschäftsführer]],
  [#v(1.3cm) #block(below: 4pt, line(length: 100%, stroke: 0.5pt)) #text(size: 9pt)[Bäckerei Sonnenschein KG\ Marlene Überbacher, Komplementärin]],
)
}
