//! Electronic invoices from data: the sums, the XML and what is refused.

use medu::font::FontBook;
use medu::invoice::EInvoice;
use medu::{Error, Limits};
use serde_json::{Value, json};

fn plain() -> Value {
    json!({
        "number": "1",
        "seller": { "name": "S", "vat_id": "DE123456789", "country": "DE" },
        "buyer": { "name": "B & <Co>\u{1}", "country": "DE" },
        "items": [{ "name": "Thing", "price": 10, "tax_rate": 0.19 }],
        "payment": { "iban": "DE89 3704 0044 0532 0130 00", "due": "2026-02-14" }
    })
}

fn document(invoice: &Value) -> String {
    json!({
        "medu": 1,
        "info": { "title": "T", "date": "2026-01-31" },
        "pdf": { "e_invoice": invoice },
        "content": ["x"]
    })
    .to_string()
}

fn xml(invoice: &Value) -> String {
    let doc = medu::parse(&document(invoice), &Limits::default())
        .unwrap_or_else(|e| panic!("{invoice}: {e}"));
    match &doc.pdf.e_invoice {
        Some(EInvoice::Data(i)) => i.xml(doc.info.date.as_deref()).expect("sums"),
        other => panic!("{other:?}"),
    }
}

/// The texts of all elements of a name.
fn texts<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<ram:{name}");
    xml.split(&open)
        .skip(1)
        .filter(|rest| rest.starts_with(['>', ' ']))
        .filter_map(|rest| rest.split_once('>')?.1.split('<').next())
        .collect()
}

fn set(invoice: &mut Value, path: &str, value: Value) {
    let (parent, key) = path.rsplit_once('/').expect("path");
    let parent = invoice.pointer_mut(parent).expect("parent");
    if value.is_null() {
        parent.as_object_mut().expect("object").remove(key);
    } else {
        parent[key] = value;
    }
}

#[test]
fn sums_follow_the_standard() {
    let mut i = plain();
    i["items"] = json!([
        { "name": "a", "quantity": 3, "price": 0.335, "tax_rate": 0.19 },
        { "name": "b", "quantity": "3", "price": "0.335", "tax_rate": "0.19" },
        { "name": "c", "quantity": 0.1, "price": 0.2, "tax_rate": 0.07, "discount": 0.01 },
        { "name": "d", "quantity": -1, "price": 5, "tax_rate": 0.19 }
    ]);
    i["discounts"] = json!([{ "amount": 1, "reason": "r", "tax_rate": 0.19 }]);
    i["charges"] = json!([{ "amount": 10.5, "reason": "r", "tax_rate": 0.07 }]);
    i["paid"] = json!(1.5);
    let xml = xml(&i);
    // 1.005 is rounded up, as money is, and each line on its own.
    assert_eq!(
        texts(&xml, "LineTotalAmount"),
        ["1.01", "1.01", "0.01", "-5.00", "-2.97"]
    );
    assert_eq!(texts(&xml, "BasisAmount"), ["10.51", "-3.98"]);
    assert_eq!(texts(&xml, "CalculatedAmount"), ["0.74", "-0.76"]);
    assert_eq!(texts(&xml, "TaxBasisTotalAmount"), ["6.53"]);
    assert_eq!(texts(&xml, "TaxTotalAmount"), ["-0.02"]);
    assert_eq!(texts(&xml, "GrandTotalAmount"), ["6.51"]);
    assert_eq!(texts(&xml, "DuePayableAmount"), ["5.01"]);
    assert_eq!(texts(&xml, "ChargeAmount"), ["0.335", "0.335", "0.2", "5"]);
}

#[test]
fn the_xml_is_well_formed_and_goes_into_the_file() {
    let xml = xml(&plain());
    assert!(xml.contains("<ram:Name>B &amp; &lt;Co&gt;</ram:Name>"));
    assert!(xml.contains("format=\"102\">20260131<"));
    let profile = medu::export::einvoice::profile_of(xml.as_bytes()).expect("good XML");
    assert_eq!(profile.level(), "EN 16931");
    let out = medu::render_pdf(&document(&plain()), &FontBook::new(), &Limits::default())
        .expect("render");
    let has = |s: &str| out.pdf.windows(s.len()).any(|w| w == s.as_bytes());
    assert!(has("<fx:ConformanceLevel>EN 16931</fx:ConformanceLevel>"));
    assert!(has("(factur-x.xml)"));
}

#[test]
fn wrong_invoices_say_what_is_wrong() {
    for (path, value, at, word) in [
        ("/number", json!(" "), "/number", "needs number"),
        ("/currency", json!("eur"), "/currency", "capital"),
        ("/date", json!("31.1.2026"), "/date", "2026-01-31"),
        ("/seller/vat_id", Value::Null, "/seller", "tax_number"),
        ("/seller/vat_id", json!("123"), "/seller/vat_id", "letters"),
        ("/seller/country", json!("Germany"), "/seller/country", "DE"),
        ("/items", json!([]), "/items", "at least one"),
        ("/items/0/tax_rate", json!(19), "/items/0/tax_rate", "0.19"),
        (
            "/items/0/tax_rate",
            Value::Null,
            "/items/0/tax_rate",
            "tax_category",
        ),
        (
            "/items/0/tax_category",
            json!("exempt"),
            "/items/0/tax_rate",
            "standard",
        ),
        ("/items/0/price", json!(-1), "/items/0/price", "quantity"),
        ("/items/0/price", json!("1,50"), "/items/0/price", "1234.5"),
        ("/items/0/price", json!(1e300), "/items/0/price", "1234.5"),
        ("/items/0/price", json!(1e16), "/items/0/price", "too large"),
        (
            "/items/0/discount",
            json!(0.001),
            "/items/0/discount",
            "two decimal",
        ),
        ("/items/0/unit", json!("hours"), "/items/0/unit", "HUR"),
        (
            "/payment/iban",
            json!("DE89370400440532013001"),
            "/payment/iban",
            "check digits",
        ),
        ("/payment/iban", Value::Null, "/payment", "iban"),
        ("/payment/bic", json!("X"), "/payment/bic", "BIC"),
        ("/payment/due", Value::Null, "", "due or terms"),
        (
            "/payment/means",
            json!("direct-debit"),
            "/payment",
            "mandate",
        ),
        (
            "/period",
            json!({ "start": "2026-02-01", "end": "2026-01-01" }),
            "/period",
            "before",
        ),
        ("/total", json!(11.91), "/total", "11.90"),
        (
            "/profile",
            json!("xrechnung"),
            "/buyer_reference",
            "buyer_reference",
        ),
        ("/nonsense", json!(1), "/nonsense", "unknown"),
        // Codes that no list of the standard has.
        ("/currency", json!("ABC"), "/currency", "EUR"),
        ("/buyer/country", json!("XX"), "/buyer/country", "DE"),
        ("/buyer/country", json!("UK"), "/buyer/country", "GB"),
        ("/seller/vat_id", json!("XX12"), "/seller/vat_id", "country"),
        ("/items/0/unit", json!("99"), "/items/0/unit", "HUR"),
        (
            "/buyer",
            json!({ "name": "B", "country": "DE", "electronic_address": "a", "electronic_scheme": "9999" }),
            "/buyer/electronic_scheme",
            "0204",
        ),
        // Texts of which nothing would be left.
        ("/number", json!("\u{1}"), "/number", "needs number"),
        ("/seller/name", json!("\u{1}"), "/seller/name", "name"),
        (
            "/items",
            json!([{ "name": "a", "price": 5, "tax_rate": 0.19, "discount": 1, "discount_reason": " " }]),
            "/items/0/discount_reason",
            "discount_reason",
        ),
        (
            "/items/0/price",
            json!(999_999_999_999_999_i64),
            "",
            "too large",
        ),
    ] {
        let mut i = plain();
        set(&mut i, path, value.clone());
        let at = format!("/pdf/e_invoice{at}");
        match medu::parse(&document(&i), &Limits::default()) {
            Err(Error::Invalid(list)) => assert!(
                list.iter().any(|p| p.path == at
                    && (p.message.contains(word)
                        || p.hint.as_deref().is_some_and(|h| h.contains(word)))),
                "{path} {value}: {list:?}"
            ),
            other => panic!("{path} {value}: {other:?}"),
        }
    }
    let mut good = plain();
    good["total"] = json!("11.9");
    xml(&good);
}

#[test]
fn taxes_that_are_not_due_need_a_reason() {
    for (category, missing) in [
        ("exempt", "exemption"),
        ("reverse-charge", "vat_id"),
        ("intra-community", "deliver_to"),
        ("outside", "tax_number"),
    ] {
        let mut i = plain();
        i["items"] = json!([{ "name": "a", "price": 1, "tax_category": category }]);
        let err = medu::parse(&document(&i), &Limits::default()).expect_err(category);
        assert!(err.to_string().contains(missing), "{category}: {err}");
    }
    let mut i = plain();
    i["items"] = json!([{ "name": "a", "price": 1, "tax_category": "exempt" }]);
    i["exemption"] = json!("Small business");
    assert!(xml(&i).contains("<ram:ExemptionReason>Small business</ram:ExemptionReason>"));
}

#[test]
fn large_numbers_do_no_harm() {
    let mut i = plain();
    let huge = json!({ "name": "a", "quantity": 999999999999999_i64, "price": "999999999999999.999", "tax_rate": "0.999999999999" });
    i["items"] = Value::Array(vec![huge; 2000]);
    // Either it can be calculated exactly, or it is refused.
    let _ = medu::parse(&document(&i), &Limits::default());
    let many = json!({ "name": "a", "price": 0.01, "tax_rate": 0.19 });
    i["items"] = Value::Array(vec![many.clone(); 15_000]);
    assert_eq!(texts(&xml(&i), "GrandTotalAmount"), ["178.50"]);
    i["items"] = Value::Array(vec![many; 15_001]);
    assert!(medu::parse(&document(&i), &Limits::default()).is_err());
}

#[test]
fn the_example_says_the_same_twice() {
    let path = format!(
        "{}/../../examples/e-invoice.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let json = std::fs::read_to_string(path).expect("example");
    let doc = medu::parse(&json, &Limits::default()).unwrap_or_else(|e| panic!("{e}"));
    let Some(EInvoice::Data(invoice)) = &doc.pdf.e_invoice else {
        panic!("no data");
    };
    let xml = invoice.xml(doc.info.date.as_deref()).expect("sums");
    assert_eq!(texts(&xml, "GrandTotalAmount").len(), 1);
    assert!(xml.contains("xrechnung_3.0"));
    medu::render_pdf(&json, &FontBook::new(), &Limits::default()).expect("render");
}

#[test]
fn blank_texts_leave_no_empty_elements() {
    let mut i = plain();
    for (path, key) in [
        ("/seller", "registration"),
        ("/seller", "tax_number"),
        ("/seller", "extra"),
        ("/seller", "id"),
        ("/items/0", "note"),
        ("/items/0", "description"),
        ("", "order"),
        ("", "corrects"),
        ("", "notes"),
        ("/payment", "terms"),
        ("", "buyer_reference"),
    ] {
        set(&mut i, &format!("{path}/{key}"), json!(" "));
    }
    i["seller"]["contact"] = json!({ "name": "", "phone": " ", "email": "" });
    let xml = xml(&i);
    for (at, _) in xml.match_indices("></") {
        let before = &xml[..at];
        let last = &before[before.rfind('<').expect("tag")..];
        assert!(
            last.starts_with("</") || last.contains("HeaderTradeDelivery"),
            "{last}"
        );
    }
}

fn strict() -> Value {
    let mut i = plain();
    i["profile"] = json!("xrechnung");
    i["buyer_reference"] = json!("04011000-12345-03");
    i["seller"] = json!({
        "name": "S", "vat_id": "DE123456789", "country": "DE", "postcode": "1", "city": "c",
        "contact": { "name": "N", "phone": "0401234", "email": "a@example.com" }
    });
    i["buyer"] = json!({
        "name": "B", "country": "DE", "postcode": "1", "city": "c",
        "electronic_address": "c@example.com"
    });
    i
}

#[test]
fn discounts_for_programs_stand_in_lines_of_their_own() {
    for (terms, good) in [
        ("#SKONTO#TAGE=14#PROZENT=2.00#", true),
        ("#SKONTO#TAGE=14#PROZENT=2.00#\nThanks", true),
        ("#SKONTO#TAGE=7#PROZENT=3.00#BASISBETRAG=-10.50#", true),
        ("Pay #1 now#", true),
        ("#SKONTO#TAGE=14#PROZENT=2#", false),
        ("#SKONTO#TAGE=#PROZENT=2.00#", false),
        ("#SKONTO#TAGE=14#PROZENT=2.00", false),
        ("#SKONTO#TAGE=14#PROZENT=2.00#X=1.00#", false),
        ("#", false),
    ] {
        let mut i = strict();
        i["payment"]["terms"] = json!(terms);
        let ok = medu::parse(&document(&i), &Limits::default());
        assert_eq!(ok.is_ok(), good, "{terms}: {:?}", ok.err());
        if good && terms.starts_with('#') {
            let end = format!("{terms}\n</ram:Description>");
            assert!(xml(&i).contains(&end), "{terms}");
        }
        // Only XRechnung reads them.
        i["profile"] = json!("en16931");
        xml(&i);
    }
}

/// A product is rounded once, from its exact value.
#[test]
fn products_are_rounded_once() {
    let mut i = plain();
    for (quantity, price, line) in [
        ("1.5", "0.329999999999", "0.49"),
        ("0.5", "0.029999999999", "0.01"),
        ("0.5", "0.03", "0.02"),
        ("-0.5", "0.03", "-0.02"),
    ] {
        i["items"] =
            json!([{ "name": "a", "quantity": quantity, "price": price, "tax_rate": 0.19 }]);
        assert_eq!(texts(&xml(&i), "LineTotalAmount")[0], line, "{quantity}");
    }
}
