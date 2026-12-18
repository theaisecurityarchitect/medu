//! Electronic invoices after Factur-X and ZUGFeRD: a PDF/A-3 that carries the
//! same invoice as XML and says so in its metadata.
//!
//! The profile is read from the XML rather than asked for, because the file
//! is refused by readers when the two do not agree. Medu looks at the form of
//! the XML, not at the sums and rules of the invoice in it.

/// The name space of the root element of the invoice.
const CII: &str = "urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100";
/// The deepest nesting of the XML.
const MAX_DEPTH: usize = 128;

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
                rest if rest.starts_with("#compliant#urn:xeinkauf.de:kosit:xrechnung_")
                    || rest.starts_with("#compliant#urn:xoev-de:kosit:standard:xrechnung_") =>
                {
                    Self::XRechnung
                }
                _ => return None,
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

/// The part of a name behind the prefix.
fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, l)| l)
}

/// The name and the rest of a start tag.
fn split_name(tag: &str) -> (&str, &str) {
    let end = tag
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(tag.len());
    tag.split_at(end)
}

/// The attributes of a start tag, or `None` if they are not well formed.
fn attributes(mut s: &str) -> Option<Vec<(&str, &str)>> {
    let mut out = Vec::new();
    loop {
        let rest = s.trim_start();
        if rest.is_empty() {
            return Some(out);
        }
        // Something has to stand between two attributes.
        if rest.len() == s.len() {
            return None;
        }
        let (name, rest) = rest.split_once('=')?;
        let name = name.trim_end();
        if name.is_empty() || name.contains(|c: char| c.is_whitespace() || "\"'<".contains(c)) {
            return None;
        }
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, rest) = rest[1..].split_once(quote)?;
        if value.contains('<') {
            return None;
        }
        out.push((name, value));
        s = rest;
    }
}

/// The end of a tag: the first `>` outside quotes.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, b) in s.bytes().enumerate() {
        match (quote, b) {
            (None, b'>') => return Some(i),
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), b) if q == b => quote = None,
            _ => {}
        }
    }
    None
}

/// Checks the form of the XML of an invoice and finds its profile.
pub fn profile_of(xml: &[u8]) -> Result<Profile, String> {
    const PATH: [&str; 4] = [
        "CrossIndustryInvoice",
        "ExchangedDocumentContext",
        "GuidelineSpecifiedDocumentContextParameter",
        "ID",
    ];
    let broken = |what: &str| format!("the XML of the invoice is damaged: {what}");
    let text = std::str::from_utf8(xml).map_err(|_| broken("it is not UTF-8"))?;
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    if let Some(head) = rest.strip_prefix("<?xml") {
        let end = head.find("?>").ok_or_else(|| broken("its first line"))?;
        let attrs = attributes(&head[..end]).ok_or_else(|| broken("its first line"))?;
        if attrs
            .iter()
            .any(|(k, v)| *k == "encoding" && !v.eq_ignore_ascii_case("utf-8"))
        {
            return Err(broken("it says it is not UTF-8"));
        }
        rest = &head[end + 2..];
    }
    let mut open: Vec<&str> = Vec::new();
    let mut seen_root = false;
    let mut guideline: Option<String> = None;
    loop {
        let on_path = open.len() == PATH.len()
            && open
                .iter()
                .zip(PATH)
                .all(|(name, want)| local(name) == want);
        let Some(at) = rest.find('<') else {
            if !open.is_empty() || !rest.trim().is_empty() {
                return Err(broken("it ends too early"));
            }
            break;
        };
        let words = &rest[..at];
        if open.is_empty() && !words.trim().is_empty() {
            return Err(broken("there is text outside of its elements"));
        }
        if on_path {
            guideline.get_or_insert_default().push_str(words);
        }
        rest = &rest[at..];
        if let Some(r) = rest.strip_prefix("<!--") {
            let end = r.find("-->").ok_or_else(|| broken("an open comment"))?;
            rest = &r[end + 3..];
        } else if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let end = r.find("]]>").ok_or_else(|| broken("an open CDATA part"))?;
            if open.is_empty() {
                return Err(broken("there is text outside of its elements"));
            }
            if on_path {
                guideline.get_or_insert_default().push_str(&r[..end]);
            }
            rest = &r[end + 3..];
        } else if let Some(r) = rest.strip_prefix("<?") {
            let end = r.find("?>").ok_or_else(|| broken("an open instruction"))?;
            rest = &r[end + 2..];
        } else if rest.starts_with("<!") {
            return Err("the XML of the invoice has a document type, which is not allowed".into());
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>').ok_or_else(|| broken("an open tag"))?;
            if open.pop() != Some(r[..end].trim_end()) {
                return Err(broken("its tags do not match"));
            }
            rest = &r[end + 1..];
        } else {
            let r = &rest[1..];
            let end = tag_end(r).ok_or_else(|| broken("an open tag"))?;
            let (tag, empty) = match r[..end].strip_suffix('/') {
                Some(t) => (t, true),
                None => (&r[..end], false),
            };
            let (name, attrs) = split_name(tag);
            let attrs = attributes(attrs).ok_or_else(|| broken("the attributes of a tag"))?;
            if name.is_empty() || name.contains(['<', '"', '\'', '=', '&']) {
                return Err(broken("the name of a tag"));
            }
            if open.is_empty() {
                if seen_root {
                    return Err(broken("it has more than one root element"));
                }
                seen_root = true;
                let declaration = match name.split_once(':') {
                    Some((prefix, _)) => format!("xmlns:{prefix}"),
                    None => "xmlns".into(),
                };
                let known = attrs.iter().any(|(k, v)| *k == declaration && *v == CII);
                if local(name) != PATH[0] || !known {
                    return Err(
                        "the XML is not an invoice of the kind Factur-X and ZUGFeRD use (a UN/CEFACT CrossIndustryInvoice)"
                            .into(),
                    );
                }
            }
            if !empty {
                if open.len() >= MAX_DEPTH {
                    return Err(broken("it is nested too deeply"));
                }
                open.push(name);
            }
            rest = &r[end + 1..];
        }
    }
    if !seen_root {
        return Err(broken("it is empty"));
    }
    let Some(id) = guideline else {
        return Err(
            "the XML of the invoice does not name its profile (GuidelineSpecifiedDocumentContextParameter)"
                .into(),
        );
    };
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
            "<?xml version='1.0' encoding=\"UTF-8\"?>\n<!-- a > b -->\n<rsm:CrossIndustryInvoice xmlns:rsm=\"{CII}\" xmlns:ram='x'>\
             <rsm:ExchangedDocumentContext><ram:GuidelineSpecifiedDocumentContextParameter>\
             <ram:ID a=\">\">{id}</ram:ID></ram:GuidelineSpecifiedDocumentContextParameter>\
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
            good.replace("a=\">\"", "a=>"),
            format!("{good}<again/>"),
            format!("{good}text"),
            "<a>".repeat(100_000),
            good.replace("<ram:Empty/>", &"<a>".repeat(1000)),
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
