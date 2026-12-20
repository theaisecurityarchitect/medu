//! Electronic invoices after Factur-X and ZUGFeRD: a PDF/A-3 that carries the
//! same invoice as XML and says so in its metadata.
//!
//! The profile is read from the XML rather than asked for, because the file
//! is refused by readers when the two do not agree. Medu looks at the form of
//! the XML, not at the sums and rules of the invoice in it.

/// The name space of the root element of the invoice.
const CII: &str = "urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100";
/// The name space of the parts every kind of document has.
const RAM: &str =
    "urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100";
/// The largest XML and the most elements and texts in it.
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_NODES: u32 = 1_000_000;
/// The most attributes of an element, and how deep elements may stand in
/// each other. Real invoices have a handful and about ten.
const MAX_ATTRIBUTES: usize = 100;
const MAX_DEPTH: usize = 100;
/// How many name spaces may be looked at for all names together.
const MAX_LOOKUPS: usize = 50_000_000;

/// How much of an invoice the XML holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Only the sums.
    Minimum,
    /// Without the lines of the invoice.
    BasicWl,
    /// With simple lines.
    Basic,
    /// The European standard.
    En16931,
    /// More than the European standard.
    Extended,
    /// The German rules for public authorities.
    XRechnung,
}

impl Profile {
    fn of_guideline(id: &str) -> Option<Self> {
        const CORE: &str = "urn:cen.eu:en16931:2017";
        Some(match id {
            "urn:factur-x.eu:1p0:minimum" => Self::Minimum,
            "urn:factur-x.eu:1p0:basicwl" => Self::BasicWl,
            CORE => Self::En16931,
            _ => match id.strip_prefix(CORE)? {
                "#compliant#urn:factur-x.eu:1p0:basic" => Self::Basic,
                "#conformant#urn:factur-x.eu:1p0:extended" => Self::Extended,
                rest => {
                    let version = rest
                        .strip_prefix("#compliant#urn:xeinkauf.de:kosit:xrechnung_")
                        .or_else(|| {
                            rest.strip_prefix("#compliant#urn:xoev-de:kosit:standard:xrechnung_")
                        })?;
                    // An extension may follow the version.
                    let version = version.split('#').next()?;
                    let (major, minor) = version.split_once('.')?;
                    let digits = |s: &str| {
                        (1..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
                    };
                    if !digits(major) || !digits(minor) {
                        return None;
                    }
                    Self::XRechnung
                }
            },
        })
    }

    /// The name of the profile in the metadata.
    pub fn level(self) -> &'static str {
        match self {
            Self::Minimum => "MINIMUM",
            Self::BasicWl => "BASIC WL",
            Self::Basic => "BASIC",
            Self::En16931 => "EN 16931",
            Self::Extended => "EXTENDED",
            Self::XRechnung => "XRECHNUNG",
        }
    }

    /// The name the XML has to have in the PDF.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::XRechnung => "xrechnung.xml",
            _ => "factur-x.xml",
        }
    }

    /// Whether the XML is a whole invoice and not only some data of it.
    pub fn is_whole(self) -> bool {
        !matches!(self, Self::Minimum | Self::BasicWl)
    }
}

/// Whether the XML takes no more work than its length suggests. The parser
/// compares the attributes of an element with each other, and looks through
/// the name spaces for every name.
fn is_simple(text: &str) -> bool {
    // The name spaces known inside of the elements that are open.
    let mut open = vec![0_usize];
    let mut lookups = 0_usize;
    let mut rest = text;
    'next: while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        for (start, end) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")] {
            if let Some(inner) = rest.strip_prefix(start) {
                // What has no end is left to the parser.
                let Some(at) = inner.find(end) else {
                    return true;
                };
                rest = &inner[at + end.len()..];
                continue 'next;
            }
        }
        if let Some(inner) = rest.strip_prefix("</") {
            if open.len() > 1 {
                open.pop();
            }
            rest = inner;
            continue;
        }
        let (mut attributes, mut spaces) = (0, 0);
        let mut quote = None;
        let mut before = b' ';
        let mut end = None;
        for (i, b) in rest.bytes().enumerate().skip(1) {
            match (quote, b) {
                (Some(q), _) if q == b => quote = None,
                (Some(_), _) => {}
                (None, b'"' | b'\'') => quote = Some(b),
                (None, b'=') => attributes += 1,
                (None, b'x') if rest[i..].starts_with("xmlns") => spaces += 1,
                (None, b'>') => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
            before = b;
        }
        let Some(end) = end else {
            return true;
        };
        let known = open.last().copied().unwrap_or(0) + spaces;
        lookups = lookups.saturating_add(known * (attributes + 1));
        if before != b'/' {
            open.push(known);
        }
        if attributes > MAX_ATTRIBUTES || open.len() > MAX_DEPTH || lookups > MAX_LOOKUPS {
            return false;
        }
        rest = &rest[end..];
    }
    true
}

/// Checks the form of the XML of an invoice and finds its profile.
pub fn profile_of(xml: &[u8]) -> Result<Profile, String> {
    let broken = |what: &str| format!("the XML of the invoice is damaged: {what}");
    if xml.len() > MAX_BYTES {
        return Err(format!(
            "the XML of the invoice is larger than {} MB",
            MAX_BYTES >> 20
        ));
    }
    let text = std::str::from_utf8(xml).map_err(|_| broken("it is not UTF-8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // The parser reads text and pays no heed to what the first line says.
    if let Some(head) = text.strip_prefix("<?xml")
        && let Some((head, _)) = head.split_once("?>")
        && let Some((_, encoding)) = head.split_once("encoding")
        && !encoding.to_ascii_lowercase().contains("utf-8")
    {
        return Err(broken("it says it is not UTF-8"));
    }
    if !is_simple(text) {
        return Err("the XML of the invoice is more intricate than an invoice can be".into());
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(text, options).map_err(|e| match e {
        roxmltree::Error::DtdDetected => {
            "the XML of the invoice has a document type, which is not allowed".to_owned()
        }
        roxmltree::Error::NodesLimitReached => "the XML of the invoice is too large".to_owned(),
        e => broken(&e.to_string().chars().take(200).collect::<String>()),
    })?;
    let root = doc.root_element();
    if !root.has_tag_name((CII, "CrossIndustryInvoice")) {
        return Err(
            "the XML is not an invoice of the kind Factur-X and ZUGFeRD use (a UN/CEFACT CrossIndustryInvoice)"
                .into(),
        );
    }
    let mut ids = root
        .children()
        .filter(|n| n.has_tag_name((CII, "ExchangedDocumentContext")))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((RAM, "GuidelineSpecifiedDocumentContextParameter")))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((RAM, "ID")));
    let Some(id) = ids.next() else {
        return Err(
            "the XML of the invoice does not name its profile (GuidelineSpecifiedDocumentContextParameter)"
                .into(),
        );
    };
    if ids.next().is_some() {
        return Err("the XML of the invoice names more than one profile".into());
    }
    // Comments may stand between the parts of a text.
    let id: String = id
        .children()
        .filter_map(|n| n.text().filter(|_| n.is_text()))
        .collect();
    let id = id.trim();
    Profile::of_guideline(id).ok_or_else(|| {
        let shown: String = id.chars().filter(|c| !c.is_control()).take(100).collect();
        format!("the XML of the invoice names the profile \"{shown}\", which Medu does not know")
    })
}

/// What PDF/A wants to know about the properties below.
const SCHEMA: &str = concat!(
    r#"<rdf:li rdf:parseType="Resource">"#,
    "<pdfaSchema:schema>Factur-X PDFA Extension Schema</pdfaSchema:schema>",
    "<pdfaSchema:namespaceURI>urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#</pdfaSchema:namespaceURI>",
    "<pdfaSchema:prefix>fx</pdfaSchema:prefix><pdfaSchema:property><rdf:Seq>",
    r#"<rdf:li rdf:parseType="Resource"><pdfaProperty:name>DocumentFileName</pdfaProperty:name><pdfaProperty:valueType>Text</pdfaProperty:valueType><pdfaProperty:category>external</pdfaProperty:category><pdfaProperty:description>The name of the embedded XML document</pdfaProperty:description></rdf:li>"#,
    r#"<rdf:li rdf:parseType="Resource"><pdfaProperty:name>DocumentType</pdfaProperty:name><pdfaProperty:valueType>Text</pdfaProperty:valueType><pdfaProperty:category>external</pdfaProperty:category><pdfaProperty:description>The type of the hybrid document in capital letters, e.g. INVOICE or ORDER</pdfaProperty:description></rdf:li>"#,
    r#"<rdf:li rdf:parseType="Resource"><pdfaProperty:name>Version</pdfaProperty:name><pdfaProperty:valueType>Text</pdfaProperty:valueType><pdfaProperty:category>external</pdfaProperty:category><pdfaProperty:description>The actual version of the standard applying to the embedded XML document</pdfaProperty:description></rdf:li>"#,
    r#"<rdf:li rdf:parseType="Resource"><pdfaProperty:name>ConformanceLevel</pdfaProperty:name><pdfaProperty:valueType>Text</pdfaProperty:valueType><pdfaProperty:category>external</pdfaProperty:category><pdfaProperty:description>The conformance level of the embedded XML document</pdfaProperty:description></rdf:li>"#,
    "</rdf:Seq></pdfaSchema:property></rdf:li>",
);

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn find_last(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

fn number(digits: &[u8]) -> Option<usize> {
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// Says in the metadata of a finished PDF that it carries an invoice.
///
/// The PDF writer has no place for such properties, so they are set into the
/// metadata afterwards and the table of positions is put right. `None` if the
/// file is not built as expected.
pub fn mark(pdf: &[u8], profile: Profile) -> Option<Vec<u8>> {
    // The table of positions is found from the end of the file, as a reader
    // does it, so that nothing inside the document can be mistaken for it.
    let start_word = find_last(pdf, b"startxref\n")?;
    let digits = &pdf[start_word + 10..];
    let table_at = number(&digits[..digits.iter().position(|b| *b == b'\n')?])?;
    let table = pdf.get(table_at..start_word)?;
    let body = table.strip_prefix(b"xref\n0 ")?;
    let line = body.iter().position(|b| *b == b'\n')?;
    let count = number(body[..line].trim_ascii())?;
    let entries_at = table_at + 7 + line + 1;
    let entries = pdf.get(entries_at..entries_at.checked_add(count.checked_mul(20)?)?)?;
    if entries_at + entries.len() > start_word {
        return None;
    }
    let mut offsets = Vec::with_capacity(count);
    for entry in entries.as_chunks::<20>().0 {
        offsets.push((entry[17] == b'n').then(|| number(&entry[..10])).flatten());
    }

    // The metadata is the object that begins like this.
    let mut found = None;
    for at in offsets.iter().flatten() {
        let head = pdf.get(*at..table_at)?;
        let head = &head[..head.len().min(120)];
        let Some(dict) = find(head, b" 0 obj\n<</Length ") else {
            continue;
        };
        let number_at = dict + 17;
        let len = head[number_at..].iter().position(|b| *b == b'/')?;
        if head[..dict].iter().all(u8::is_ascii_digit)
            && head[number_at + len..].starts_with(b"/Type/Metadata/Subtype/XML>>\nstream\n")
        {
            let length = number(&head[number_at..number_at + len])?;
            let digits = at + number_at..at + number_at + len;
            let data = digits.end + b"/Type/Metadata/Subtype/XML>>\nstream\n".len();
            if found.replace((*at, digits, data, length)).is_some() {
                return None;
            }
        }
    }
    let (object, digits, data, length) = found?;
    let xmp = std::str::from_utf8(pdf.get(data..data.checked_add(length)?)?).ok()?;

    // Text is escaped in there, so a tag is always a tag.
    let schemas = "<pdfaExtension:schemas><rdf:Bag>";
    let first = xmp.find(schemas)? + schemas.len();
    let second = xmp.rfind("</rdf:RDF>").filter(|at| *at > first)?;
    let new = format!(
        concat!(
            "{}{}{}",
            r#"<rdf:Description rdf:about="" xmlns:fx="urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#">"#,
            "<fx:DocumentType>INVOICE</fx:DocumentType>",
            "<fx:DocumentFileName>{}</fx:DocumentFileName>",
            "<fx:Version>1.0</fx:Version>",
            "<fx:ConformanceLevel>{}</fx:ConformanceLevel>",
            "</rdf:Description>{}"
        ),
        &xmp[..first],
        SCHEMA,
        &xmp[first..second],
        profile.file_name(),
        profile.level(),
        &xmp[second..],
    );

    let new_length = new.len().to_string();
    let grown = (new.len() - xmp.len()) + (new_length.len() - digits.len());
    let mut out = Vec::with_capacity(pdf.len() + grown);
    out.extend_from_slice(&pdf[..digits.start]);
    out.extend_from_slice(new_length.as_bytes());
    out.extend_from_slice(&pdf[digits.end..data]);
    out.extend_from_slice(new.as_bytes());
    out.extend_from_slice(&pdf[data + length..entries_at]);
    for (entry, offset) in entries.as_chunks::<20>().0.iter().zip(&offsets) {
        match offset {
            Some(at) if *at > object => {
                out.extend_from_slice(format!("{:010}", at + grown).as_bytes());
                out.extend_from_slice(&entry[10..]);
            }
            _ => out.extend_from_slice(entry),
        }
    }
    out.extend_from_slice(&pdf[entries_at + entries.len()..start_word]);
    out.extend_from_slice(format!("startxref\n{}\n%%EOF", table_at + grown).as_bytes());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invoice(id: &str) -> String {
        format!(
            "<?xml version='1.0' encoding=\"UTF-8\"?>\n<!-- a > b -->\n<rsm:CrossIndustryInvoice xmlns:rsm=\"{CII}\" xmlns:ram='{RAM}'>\
             <rsm:ExchangedDocumentContext><ram:GuidelineSpecifiedDocumentContextParameter>\
             <ram:ID a=\"&gt;\">{id}</ram:ID></ram:GuidelineSpecifiedDocumentContextParameter>\
             </rsm:ExchangedDocumentContext><ram:Empty/></rsm:CrossIndustryInvoice>\n"
        )
    }

    #[test]
    fn profiles_are_read() {
        for (id, level) in [
            ("urn:factur-x.eu:1p0:minimum", "MINIMUM"),
            ("urn:factur-x.eu:1p0:basicwl", "BASIC WL"),
            (
                "urn:cen.eu:en16931:2017#compliant#urn:factur-x.eu:1p0:basic",
                "BASIC",
            ),
            (" urn:cen.eu:en16931:2017 ", "EN 16931"),
            ("<![CDATA[urn:cen.eu:en16931:2017]]>", "EN 16931"),
            ("urn&#58;cen.eu:<!-- x -->en16931:2017", "EN 16931"),
            (
                "urn:cen.eu:en16931:2017#conformant#urn:factur-x.eu:1p0:extended",
                "EXTENDED",
            ),
            (
                "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0",
                "XRECHNUNG",
            ),
        ] {
            let profile = profile_of(invoice(id).as_bytes()).expect(id);
            assert_eq!(profile.level(), level);
        }
        let err = profile_of(invoice("urn:other").as_bytes()).expect_err("unknown");
        assert!(err.contains("urn:other"), "{err}");
    }

    #[test]
    fn damaged_xml_is_refused() {
        let good = invoice("urn:cen.eu:en16931:2017");
        // Cut anywhere, it is never taken for a whole invoice.
        let end = good.trim_end().len();
        for i in (0..end).filter(|i| good.is_char_boundary(*i)) {
            assert!(profile_of(&good.as_bytes()[..i]).is_err(), "cut at {i}");
        }
        for bad in [
            good.replace("</ram:ID>", "</ram:Id>"),
            good.replace("<!-- a > b -->", "<!DOCTYPE x [<!ENTITY a \"b\">]>"),
            good.replace(CII, "urn:else"),
            good.replace("UTF-8", "ISO-8859-1"),
            good.replace("a=\"&gt;\"", "a=>"),
            good.replace("a=\"&gt;\"", "a=\"1\" a=\"2\""),
            good.replace("<ram:Empty/>", "a & b"),
            good.replace("<ram:Empty/>", "&nope;"),
            good.replace("<ram:Empty/>", "\u{1}"),
            good.replace("<ram:Empty/>", "<1a/>"),
            good.replace("<ram:Empty/>", "<no:prefix/>"),
            good.replace("<ram:ID", "<ram:ID xmlns:ram='evil'"),
            good.replace("2017</ram:ID>", "2017</ram:ID><ram:ID>#x</ram:ID>"),
            good.replace(
                "2017</ram:ID>",
                "2017#compliant#urn:xeinkauf.de:kosit:xrechnung_x</ram:ID>",
            ),
            format!("{good}<again/>"),
            format!("{good}text"),
            "<a>".repeat(100_000),
            good.replace("<ram:Empty/>", &"<a>".repeat(100_000)),
            String::new(),
        ] {
            assert!(profile_of(bad.as_bytes()).is_err(), "{:.200}", bad);
        }
        assert!(profile_of(&[0xff, 0xfe, 0, 0]).is_err());
    }

    #[test]
    fn other_files_are_not_marked() {
        for bad in [
            &b""[..],
            b"startxref\n",
            b"startxref\n99999999999999999999\n%%EOF",
            b"xref\n0 99999999999999\nstartxref\n0\n%%EOF",
            b"xref\n0 1\nstartxref\n0\n%%EOF",
        ] {
            assert_eq!(mark(bad, Profile::Basic), None);
        }
    }
}
