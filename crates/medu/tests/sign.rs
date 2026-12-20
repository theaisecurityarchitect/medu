//! Digital signatures.
#![cfg(all(feature = "bundled-fonts", feature = "signatures"))]

use medu::sign::{Signer, Signing, Trust, draw_look, sign, verify};
use medu::{Files, FontBook, Input, Limits};
use p256::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha384};

/// A value of a kind, as certificates write it.
fn der(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let inner = parts.concat();
    let mut out = vec![kind, 0x82];
    out.extend((inner.len() as u16).to_be_bytes());
    out.extend(inner);
    out
}

/// A certificate for a key, which nobody vouches for.
fn certificate(key: &[u8]) -> String {
    let name = der(0x0c, &["Erika Müster".as_bytes()]);
    let name = der(0x30, &[b"\x06\x03\x55\x04\x03", &name]);
    let name = der(0x30, &[&der(0x31, &[&name])]);
    let time = der(
        0x30,
        &[
            &der(0x17, &[b"250101000000Z"]),
            &der(0x18, &[b"20510101000000Z"]),
        ],
    );
    let kind = der(0x30, &[b"\x06\x08\x2a\x86\x48\xce\x3d\x04\x03\x02"]);
    let inner = der(
        0x30,
        &[
            b"\xa0\x03\x02\x01\x02",
            b"\x02\x01\x07",
            &kind,
            &name,
            &time,
            &name,
            key,
        ],
    );
    let all = der(0x30, &[&inner, &kind, &der(0x03, &[b"\0nothing"])]);
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        base64(&all)
    )
}

fn base64(data: &[u8]) -> String {
    const SIGNS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in data.chunks(3) {
        let at = |i: usize| u32::from(three.get(i).copied().unwrap_or(0));
        let all = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            out.push(if i <= three.len() {
                char::from(SIGNS[(all >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

enum Public {
    Rsa(rsa::PublicKey),
    P256(p256::ecdsa::VerifyingKey),
    P384(p384::ecdsa::VerifyingKey),
}

/// Two primes of no worth to anybody.
const FIRST: &str = "dc5e96ce53ccfddc882365697c0496d9d483fb93f3d25aaa88f5cd02657c886425ec2a6ae097\
     18976b721fde7dfde162329843d333886e1fc8c31bd179939164bb03a149617e3e87363ca50f\
     cb59ea789976f3e358035b6931697d9bd210421366a79416f038c2dde74bac02095ca3ee32c3\
     074487e00703ba45439150764cb1";
const SECOND: &str = "c536af0f0a0fb545493d4cf98dcd98d22c5b6f216a48a962b6b0df37bb2c0df231a1eebea60b\
     b9141cc4ccabffd0a96c2c2f600d498222eb7617f19fe8767a54e11755f76691e460a42629df\
     d909a8016b9ef1f1042d021c8c86a75a885dda81174e10cf167936a65618d6edbf8251949ad3\
     2c09fc01bf6e35ef2e021cae3f5f";

fn signers() -> Vec<(Signer, Public)> {
    let number = |hex: &str| {
        let bytes: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..][..2], 16).unwrap())
            .collect();
        rsa::BoxedUint::from_be_slice(&bytes, 1024).unwrap()
    };
    let e = rsa::BoxedUint::from(65537_u64);
    let rsa = rsa::PrivateKey::from_p_q(number(FIRST), number(SECOND), e).unwrap();
    let p256 = p256::SecretKey::from_slice(&[7; 32]).unwrap();
    let p384 = p384::SecretKey::from_slice(&[9; 48]).unwrap();
    let made = |key: &str, public: &[u8]| Signer::from_pem(key, &certificate(public)).unwrap();
    vec![
        (
            made(
                &rsa.to_pkcs8_pem(LineEnding::LF).unwrap(),
                rsa.to_public_key().to_public_key_der().unwrap().as_bytes(),
            ),
            Public::Rsa(rsa.to_public_key()),
        ),
        (
            made(
                &p256.to_pkcs8_pem(LineEnding::LF).unwrap(),
                p256.public_key().to_public_key_der().unwrap().as_bytes(),
            ),
            Public::P256(p256.public_key().into()),
        ),
        (
            made(
                &p384.to_pkcs8_pem(LineEnding::LF).unwrap(),
                p384.public_key().to_public_key_der().unwrap().as_bytes(),
            ),
            Public::P384(p384.public_key().into()),
        ),
    ]
}

fn render(pdf: Value, content: Value) -> Vec<u8> {
    let doc =
        json!({ "medu": 1, "info": { "date": "2026-01-31" }, "pdf": pdf, "content": content });
    medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default())
        .unwrap()
        .pdf
}

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).position(|w| w == what)
}

/// The kind of a value, its content and what follows.
fn value(data: &[u8]) -> (u8, &[u8], &[u8]) {
    let (head, len) = match data[1] {
        n @ 0..=0x7f => (2, usize::from(n)),
        n => {
            let n = usize::from(n & 0x7f);
            let all = data[2..2 + n].iter();
            (2 + n, all.fold(0, |a, b| a << 8 | usize::from(*b)))
        }
    };
    (data[0], &data[head..head + len], &data[head + len..])
}

/// Whether the first signature after `from` is good, and where what it covers
/// ends.
fn checked(file: &[u8], from: usize, key: &Public) -> (bool, usize) {
    let range = from + find(&file[from..], b"/ByteRange[").unwrap() + 11;
    let end = range + find(&file[range..], b"]").unwrap();
    let numbers: Vec<usize> = std::str::from_utf8(&file[range..end])
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let [0, before, after, rest] = numbers[..] else {
        panic!("{numbers:?}");
    };
    assert_eq!(&file[before - 9..before + 1], b"/Contents<");
    assert_eq!(file[after - 1], b'>');
    let digits = std::str::from_utf8(&file[before + 1..after - 1]).unwrap();
    let message: Vec<u8> = (0..digits.len() / 2)
        .map(|i| u8::from_str_radix(&digits[2 * i..][..2], 16).unwrap())
        .collect();
    let covered = [&file[..before], &file[after..after + rest]].concat();
    // Down to the one who signed, which is the last entry.
    let (_, all, _) = value(&message);
    let (_, _, all) = value(all);
    let (_, all, _) = value(value(all).1);
    let mut last = all;
    while !value(last).2.is_empty() {
        last = value(last).2;
    }
    let (_, signer, _) = value(value(last).1);
    let (_, _, signer) = value(signer);
    let (_, _, signer) = value(signer);
    let (_, _, signer) = value(signer);
    let (kind, said, rest_of) = value(signer);
    assert_eq!(kind, 0xa0);
    let (_, signature, _) = value(value(rest_of).2);
    // What is signed is a set.
    let mut signed = signer[..signer.len() - rest_of.len()].to_vec();
    signed[0] = 0x31;
    let (sum, good) = match key {
        Public::Rsa(key) => (
            Sha256::digest(&covered).to_vec(),
            key.verify(
                rsa::Pkcs1v15Sign::new::<Sha256>(),
                &Sha256::digest(&signed),
                signature,
            )
            .is_ok(),
        ),
        Public::P256(key) => (Sha256::digest(&covered).to_vec(), {
            use p256::ecdsa::signature::Verifier;
            let signature = p256::ecdsa::Signature::from_der(signature).unwrap();
            key.verify(&signed, &signature).is_ok()
        }),
        Public::P384(key) => (Sha384::digest(&covered).to_vec(), {
            use p384::ecdsa::signature::Verifier;
            let signature = p384::ecdsa::Signature::from_der(signature).unwrap();
            key.verify(&signed, &signature).is_ok()
        }),
    };
    (good && find(said, &sum).is_some(), after + rest)
}

fn about(field: Option<&str>) -> Signing {
    Signing {
        field: field.map(str::to_owned),
        date: "2026-01-31T12:00:00+01:00".into(),
        reason: Some("Read (and) agreed".into()),
        location: Some("Köln".into()),
        contact: None,
        wants_time: false,
        look: None,
    }
}

#[test]
fn signatures_cover_the_whole_file() {
    let field = |name: &str| json!({ "type": "field", "name": name, "kind": "signature" });
    let plain = render(json!({}), json!(["Text"]));
    let form = render(json!({}), json!([field("buyer"), field("seller")]));
    for start in [plain, form] {
        let mut file = start;
        let mut ends = Vec::new();
        let signers = signers();
        for (signer, _) in &signers {
            assert_eq!(signer.name(), Some("Erika Müster"));
            let signed = sign(&file, signer, &about(None)).unwrap();
            // What was there before is still there.
            assert!(signed.starts_with(&file));
            // The same once more.
            assert_eq!(sign(&file, signer, &about(None)).unwrap(), signed);
            ends.push((file.len(), signed.len()));
            file = signed;
        }
        for ((_, key), (from, to)) in signers.iter().zip(&ends) {
            assert_eq!(checked(&file, *from, key), (true, *to));
        }
        // Any change is noticed, also behind a signature that was not the last.
        for at in [100, ends[0].0 + 3, ends[0].1 - 3] {
            let mut changed = file.clone();
            changed[at] ^= 1;
            assert!(!checked(&changed, ends[0].0, &signers[0].1).0, "{at}");
            assert!(!checked(&changed, ends[2].0, &signers[2].1).0, "{at}");
        }
        assert!(find(&file, b"(D:20260131120000+01'00)").is_some());
        assert!(find(&file, b"(Read \\(and\\) agreed)").is_some());
    }
}

#[test]
fn signatures_that_cannot_be_are_refused() {
    let content = json!([{ "type": "field", "name": "buyer", "kind": "signature" }]);
    let file = render(json!({}), content.clone());
    let all = signers();
    let (signer, _) = &all[1];
    let once = sign(&file, signer, &about(Some("buyer"))).unwrap();
    let refused = |file: &[u8], about: &Signing| sign(file, signer, about).unwrap_err();
    assert!(refused(&once, &about(Some("buyer"))).contains("signed already"));
    assert!(refused(&file, &about(Some("other"))).contains("no signature field named"));
    for (date, why) in [
        ("2024-12-31T23:59:00Z", "not valid"),
        ("2051-01-01T01:00:00Z", "not valid"),
        ("2025-01-01T00:30:00+01:00", "not valid"),
        ("2026-02-30", "written as"),
        ("2026-13-01T00:00:00Z", "written as"),
        ("2026-01-01T00:00:00", "written as"),
        ("2026-01-01T00:00:00+99:00", "written as"),
        ("", "written as"),
        ("ä-é-üT1:2Z", "written as"),
        ("2026-04-31T12:00:00Z", "written as"),
        ("2027-02-29T12:00:00Z", "written as"),
        ("2026-01-01T00:00:00Z01:00", "written as"),
        ("2026-01-01T00:00:00+01:99", "written as"),
        ("2026-01-01T00:00:00.abcZ", "written as"),
    ] {
        let about = Signing {
            date: date.into(),
            ..about(None)
        };
        assert!(refused(&file, &about).contains(why), "{date}");
    }
    #[cfg(feature = "encryption")]
    {
        let locked = render(json!({ "encryption": { "password": "x" } }), content);
        assert!(refused(&locked, &about(None)).contains("encrypted"));
    }
    // A key and a certificate of somebody else, and things that are neither.
    let p256 = p256::SecretKey::from_slice(&[7; 32]).unwrap();
    let other = p256::SecretKey::from_slice(&[8; 32]).unwrap();
    let key = p256.to_pkcs8_pem(LineEnding::LF).unwrap();
    let own = certificate(p256.public_key().to_public_key_der().unwrap().as_bytes());
    let foreign = certificate(other.public_key().to_public_key_der().unwrap().as_bytes());
    for (key, certificates, why) in [
        (&key[..], &foreign[..], "does not belong"),
        (&key, "", "no certificate"),
        ("", &own, "the key cannot be read"),
        (&own, &own, "the key cannot be read"),
    ] {
        let message = Signer::from_pem(key, certificates).unwrap_err();
        assert!(message.contains(why), "{message}");
    }
    assert!(!format!("{signer:?}").contains(", 7, 7, 7"));

    // Files that were made to be a nuisance.
    for bad in [
        &b""[..],
        b"startxref",
        b"startxref 0",
        b"xref 0 1 trailer<</Prev 0>>startxref 0",
        b"xref 0 99999999999 0 0 n trailer<<>>startxref 0",
        b"xref 4294967295 2 0 0 n 0 0 n trailer<<>>startxref 0",
    ] {
        refused(bad, &about(None));
    }
    let mut seed = 5_u32;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % n
    };
    for _ in 0..3000 {
        let mut changed = once.clone();
        for _ in 0..3 {
            let at = next(changed.len());
            match next(3) {
                0 => changed[at] = next(256) as u8,
                1 => changed[at] = b"<>[]()/ 0R"[next(10)],
                _ => changed.truncate(at.max(1)),
            }
        }
        let _ = sign(&changed, signer, &about(None));
    }
}

/// Another file with its table, as a program of somebody else might write it.
fn file(parts: &[&str], more: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut places = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        places.push(out.len());
        out.extend(format!("{} 0 obj\n{part}\nendobj\n\n", i + 1).into_bytes());
    }
    let table = out.len();
    let size = parts.len() + 1;
    out.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").into_bytes());
    for place in places {
        out.extend(format!("{place:010} 00000 n \n").into_bytes());
    }
    out.extend(
        format!("trailer\n<</Size {size}/Root 1 0 R{more}>>\nstartxref\n{table}\n%%EOF")
            .into_bytes(),
    );
    out
}

#[test]
fn files_that_can_be_read_in_two_ways_are_not_signed() {
    let all = signers();
    let sign = |file: &[u8]| sign(file, &all[1].0, &about(None));
    let parts = [
        "<</Type/Catalog/Pages 2 0 R/AcroForm 4 0 R>>",
        "<</Type/Pages/Count 1/Kids[3 0 R]>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>",
        "<</Fields[]>>",
    ];
    let good = file(&parts, "");
    let once = sign(&good).unwrap();
    assert!(sign(&once).is_ok());
    // Another table, the same name twice or written in another way, a size
    // that hides parts, and what nobody knows.
    for more in [
        "/XRefStm 9",
        "/Prev 9/Prev 9",
        "/Pr#65v 9",
        "/Size 2",
        "/Other 1",
        " % remark\n",
        "/Info[%\n]",
    ] {
        assert!(sign(&file(&parts, more)).is_err(), "{more}");
    }
    for (i, part) in [
        (
            0,
            "<</Type/Catalog/Pages 2 0 R/Pages 3 0 R/AcroForm 4 0 R>>",
        ),
        (0, "<</Type/Catalog/Pages 2 0 R/Acro#46orm 4 0 R>>"),
        // One that is written within the catalog would be lost.
        (
            0,
            "<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[3 0 R]>>>>",
        ),
        (
            2,
            "<</Type/Page/Parent 2 0 R/Contents 3 0 R/#43ontents 4 0 R>>",
        ),
        (3, "<</Fields[3 0 R 3 0 R]>>"),
        (3, "<</Fields[]>>\nendobj\n9 0 obj 1"),
        (1, "<</Type/Pages/Count 1/Kids[2 0 R]>>"),
    ] {
        let mut parts = parts;
        parts[i] = part;
        assert!(sign(&file(&parts, "")).is_err(), "{part}");
    }
    // What lets the page look different later on, or makes it do something.
    for (i, part) in [
        (
            2,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/MediaBox[0 0 8 8]>>",
        ),
        (
            2,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<</Font<</F 4 0 R/F 2 0 R>>>>>>",
        ),
        (
            2,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<</F#6fnt 4 0 R>>>>",
        ),
        (2, "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]%x\n>>"),
        (
            2,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/AA<</O<</S/JavaScript/JS(x)>>>>>>",
        ),
        (
            2,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 9 0 R>>",
        ),
        (
            0,
            "<</Type/Catalog/Pages 2 0 R/AcroForm 4 0 R/OpenAction<</S/JavaScript/JS(x)>>>>",
        ),
        (
            0,
            "<</Type/Catalog/Pages 2 0 R/AcroForm 4 0 R/OpenAction<</S/Launch/F(x)>>>>",
        ),
        (0, "<</Type/Catalog/Pages 2 0 R/AcroForm 4 0 R/AA<<>>>>"),
        (
            0,
            "<</Type/Catalog/Pages 2 0 R/AcroForm 4 0 R/OCProperties<<>>>>",
        ),
        (3, "<</Fields[]/XFA(x)>>"),
        (3, "<</Fields[]/NeedAppearances true>>"),
    ] {
        let mut parts = parts;
        parts[i] = part;
        assert!(sign(&file(&parts, "")).is_err(), "{part}");
    }
    // A part that nothing leads to, and content that lies in another file.
    let mut more = parts.to_vec();
    more.push("<</Type/Page/Parent 2 0 R>>");
    assert!(sign(&file(&more, "")).is_err());
    let page = "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 5 0 R>>";
    for (content, is_good) in [
        ("<</Length 3>>\nstream\nq Q\nendstream", true),
        // What is begun ends, and nothing stands in it that Medu does not write.
        ("<</Length 1>>\nstream\nq\nendstream", false),
        ("<</Length 2>>\nstream\nsh\nendstream", false),
        ("<</Length 4>>\nstream\n/a x\nendstream", false),
        ("<</Length 5>>\nstream\n/a Do\nendstream", false),
        ("<</Length 3/F(x)>>\nstream\nq Q\nendstream", false),
    ] {
        let parts = [parts[0], parts[1], page, parts[3], content];
        assert_eq!(sign(&file(&parts, "")).is_ok(), is_good, "{content}");
    }
    // Rows of the table that are shorter than they should be.
    let text = String::from_utf8(good.clone()).unwrap();
    let short = text.replace(" 00000 n \n", " 00000 n\n");
    assert!(sign(short.as_bytes()).is_err());
    // Words between the parts, before and after them.
    for (at, word) in [
        (9, "x"),
        (good.len(), "\n1 0 obj 2 endobj"),
        (good.len() - 5, "5"),
    ] {
        let mut changed = good.clone();
        changed.splice(at..at, word.bytes());
        assert!(sign(&changed).is_err(), "{word}");
    }
}

#[test]
fn files_that_programs_show_in_different_ways_are_not_signed() {
    let all = signers();
    let sign = |parts: &[&str]| sign(&file(parts, ""), &all[1].0, &about(None));
    let parts = [
        "<</Type/Catalog/Pages 2 0 R/AcroForm 4 0 R>>",
        "<</Type/Pages/Count 2/Kids[3 0 R 8 0 R]>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 90.5 90]/Annots[5 0 R 6 0 R]\
         /Resources<</XObject<</x 7 0 R>>>>>>",
        "<</Fields[5 0 R]>>",
        "<</Type/Annot/Subtype/Widget/FT/Tx/T(a)/V(1)/Rect[0 0 9 9]/F 4/AP<</N 7 0 R>>>>",
        "<</Type/Annot/Subtype/Link/Rect[0 0 9 9]/F 4/Border[0 0 0]\
         /A<</S/URI/URI(https://example.com)>>>>",
        "<</Subtype/Form/BBox[0 0 9 9]/Length 3>>\nstream\nq Q\nendstream",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 90 90]>>",
        "<</X 9 0 R>>",
    ];
    let good = &parts[..8];
    sign(good).unwrap();
    for (i, from, to) in [
        // What a part says of itself is not what leads to it.
        (0, "/Type/Catalog", "/URI<</Base(http://example.com/)>>"),
        (0, "/Type/Catalog", "/Type/Catalog/PageMode/FullScreen"),
        (
            0,
            "/Type/Catalog",
            "/Type/Catalog/Names<</JavaScript 4 0 R>>",
        ),
        (7, "/Type/Page", "/Rotate 90"),
        (7, "/Type/Page", "/Type/Page/CropBox[0 0 9 9]"),
        (5, "/Type/Annot/Subtype/Link", "/Subtype/Movie"),
        (5, "/Subtype/Link", "/Subtype/Link/PA<</S/URI>>"),
        // A tree of pages that does not fit together.
        (1, "/Count 2", "/Count 1"),
        (1, "/Count 2", "/Count 9"),
        (1, "8 0 R]", "8 0 R 3 0 R]"),
        (1, "8 0 R]", "null]"),
        (7, "/Parent 2 0 R", "/Parent 3 0 R"),
        // Numbers and words that programs read in their own ways.
        (7, "90 90]", "90 90-40]"),
        (7, "90 90]", "90 --40]"),
        (7, "90 90]", "90 4e2]"),
        (7, "90 90]", "90 foo]"),
        (7, "90 90]", "+90 90]"),
        (3, "[5 0 R]", "[+5 0 R]"),
        (3, "[5 0 R]", "[05 0 R]"),
        // Fields and notes that the program draws, hides or does not list.
        (4, "/AP<</N 7 0 R>>", ""),
        (4, "/N 7 0 R", "/D 7 0 R"),
        (4, "/F 4", "/F 36"),
        (4, "/F 4", "/F 2"),
        (5, "/Subtype/Link", "/Subtype/FreeText/DA(x)/Contents(x)"),
        (3, "[5 0 R]", "[]"),
        // Addresses that open something here.
        (5, "https://example.com", "javascript:app.alert\\(1\\)"),
        (5, "https://example.com", "file:///x"),
        (5, "/S/URI/URI(https://example.com)", "/S/Launch/F(x)"),
        (5, "https://example.com", "https://ex\\141mple.com"),
        (5, "(https://example.com)", "<68747470733A2F2F612E62>"),
        (6, "/Subtype/Form", "/Subtype/PS"),
        // Lines around links, and layers and colours for paper only.
        (5, "/Border[0 0 0]", ""),
        (5, "/Border[0 0 0]", "/Border[0 0 40]"),
        (5, "/Border[0 0 0]", "/Border[0 0 0]/BS<</W 60>>"),
        (6, "/Subtype/Form", "/Subtype/Form/Y<</Type/OCG/Usage<<>>>>"),
        (6, "/Subtype/Form", "/Subtype/Form/Y<</TR 8 0 R>>"),
        (6, "/Subtype/Form", "/Subtype/Form/Y<</BG 8 0 R>>"),
        (
            6,
            "/Subtype/Form",
            "/Subtype/Form/Y[/Separation/None/DeviceRGB 8 0 R]",
        ),
        (6, "/BBox[0 0 9 9]", ""),
        (
            6,
            "/Subtype/Form",
            "/Subtype/Form/Resources<</Properties<</a 8 0 R>>>>",
        ),
        (
            6,
            "/Subtype/Form",
            "/Subtype/Form/Resources<</ColorSpace<</DefaultRGB/DeviceRGB>>/XObject<</a 7 0 R>>>>",
        ),
        // Looks and fields where none belong, and a link with two goals.
        (5, "/F 4", "/F 4/AP<</N 7 0 R>>"),
        (5, "/F 4", "/F 4/FT/Tx/T(b)"),
        (5, "/F 4", "/F 4/Dest[3 0 R/XYZ 0 0 null]"),
        (4, "/AP<</N 7 0 R>>", "/AP<</N 7 0 R/D 7 0 R>>"),
        (2, "5 0 R 6 0 R", "6 0 R"),
        (3, "[5 0 R]", "[5 0 R 5 0 R]"),
        (
            0,
            "/Type/Catalog",
            "/Type/Catalog/ViewerPreferences<</HideMenubar true>>",
        ),
        // Streams that programs cannot unpack, or only some can.
        (6, "/Length", "/Filter/FlateDecode/Length"),
        (6, "/Length", "/Filter/DCTDecode/Length"),
        (6, "/Length", "/Filter/Unknown/Length"),
        (6, "/Length", "/Filter[/Crypt]/Length"),
        (6, "/Length", "/DecodeParms<<>>/Length"),
        // A box to tick whose look does not go with its value.
        (4, "/AP<</N 7 0 R>>", "/AP<</N<</Off 7 0 R/On 7 0 R>>>>"),
        (4, "/AP<</N 7 0 R>>", "/AP<</N 7 0 R>>/AS/On"),
    ] {
        let mut parts = good.to_vec();
        let changed = parts[i].replace(from, to);
        assert_ne!(changed, parts[i], "{from}");
        parts[i] = &changed;
        assert!(sign(&parts).is_err(), "{from} -> {to}");
    }
    let button = |value: &str, state: &str| {
        let mut parts = good.to_vec();
        let part = format!(
            "<</Type/Annot/Subtype/Widget/FT/Btn/T(a){value}{state}/Rect[0 0 9 9]/F 4\
             /AP<</N<</Off 7 0 R/On 7 0 R>>>>>>"
        );
        parts[4] = &part;
        sign(&parts).is_ok()
    };
    for (value, state, is_good) in [
        ("/V/On", "/AS/On", true),
        ("/V/Off", "/AS/Off", true),
        ("", "/AS/Off", true),
        ("", "/AS/On", false),
        ("/V/On", "/AS/Off", false),
        ("/V/Off", "/AS/On", false),
        ("/V/On", "/AS/Other", false),
        ("/V/On", "", false),
    ] {
        assert_eq!(button(value, state), is_good, "{value}{state}");
    }
    // Pictures hold all of their pixels, and fonts are in the file.
    let shown = |part: &str| {
        let mut parts = good.to_vec();
        let page = parts[2].replace("/x 7 0 R", "/x 7 0 R/y 9 0 R");
        parts[2] = &page;
        parts.push(part);
        sign(&parts).is_ok()
    };
    let picture = |about: &str, data: &str| {
        let len = data.len();
        shown(&format!(
            "<</Subtype/Image/Width 2/Height 2/BitsPerComponent 8{about}/Length {len}>>\nstream\n{data}\nendstream"
        ))
    };
    assert!(picture("/ColorSpace/DeviceGray", "abcd"));
    for (about, data) in [
        ("/ColorSpace/DeviceGray", "abc"),
        ("/ColorSpace/DeviceRGB", "abcd"),
        ("/ColorSpace[/CalGray<</WhitePoint[1 1 1]>>]", "abcd"),
        ("/ColorSpace/DeviceGray/Filter/DCTDecode", "abcd"),
        ("/ColorSpace/DeviceGray/Decode[1 0]", "abcd"),
        ("/ColorSpace/DeviceGray/Alternates[]", "abcd"),
    ] {
        assert!(!picture(about, data), "{about} {data}");
    }
    let mut more = good.to_vec();
    let page = more[2].replace("/XObject", "/Font<</f 9 0 R>>/XObject");
    more[2] = &page;
    more.push("<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>");
    assert!(sign(&more).is_err());
    // Letters that are drawings, as in fonts with little pictures.
    let drawn = |font: &str, letter: &str| {
        let mut parts = good.to_vec();
        let page = parts[2].replace("/XObject", "/Font<</f 9 0 R>>/XObject");
        parts[2] = &page;
        let len = letter.len();
        let letter = format!("<</Length {len}>>\nstream\n{letter}\nendstream");
        parts.extend([
            font,
            "<</Type/CMap/Length 1>>\nstream\n \nendstream",
            &letter,
        ]);
        sign(&parts).is_ok()
    };
    let font = "<</Type/Font/Subtype/Type3/FontBBox[0 0 1 1]/FontMatrix[1 0 0 1 0 0]\
         /FirstChar 0/LastChar 0/Widths[5]/ToUnicode 10 0 R/Resources<</XObject<</x 7 0 R>>>>\
         /Encoding<</Differences[0/g0]>>/CharProcs<</g0 11 0 R>>>>";
    assert!(drawn(font, "5 0 d0 /x Do"));
    for letter in ["/x Do", "5 0 d1 /x Do", "5 0 d0 /y Do", "5 0 d0 q"] {
        assert!(!drawn(font, letter), "{letter}");
    }
    for (from, to) in [
        ("/LastChar 0", "/LastChar 1"),
        ("[5]", "[5 5]"),
        ("0/g0]", "0/g1]"),
        ("0/g0]", "0/g0/g0]"),
        ("0/g0]", "1/g0]"),
        ("/Encoding", "/Encoding/WinAnsiEncoding/Old"),
        // A letter that is drawn with itself.
        ("/XObject", "/Font<</f 9 0 R>>/XObject"),
    ] {
        let changed = font.replace(from, to);
        assert!(!drawn(&changed, "5 0 d0 /x Do"), "{to}");
    }
    // The word that says what it does is kept somewhere else.
    let mut more = parts.to_vec();
    more[5] = "<</Type/Annot/Subtype/Link/Rect[0 0 9 9]/F 4/Border[0 0 0]/A<</S 9 0 R/F(x)>>>>";
    more[8] = "/Launch";
    assert!(sign(&more).is_err());
}

/// Entries that are known, with values that programs read in their own ways.
#[test]
fn values_that_make_no_sense_are_not_signed() {
    let all = signers();
    let stream = |about: &str, text: &str| {
        format!(
            "<<{about}/Length {}>>\nstream\n{text}\nendstream",
            text.len()
        )
    };
    // A page with a content, resources and further parts.
    let sign = |content: &str, resources: &str, more: &[String]| {
        let content = stream("", content);
        let page = format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 90 90]/Contents 4 0 R/Resources<<{resources}>>>>"
        );
        let mut parts = vec![
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Count 1/Kids[3 0 R]>>",
            &page,
            &content,
        ];
        parts.extend(more.iter().map(String::as_str));
        sign(&file(&parts, ""), &all[1].0, &about(None)).is_ok()
    };
    let draws = |content: &str| sign(content, "", &[]);
    for good in [
        "1 0 0 1 5 5 cm",
        "/DeviceRGB cs 1 0 0 scn 0.5 g",
        "[3 1] 0 d [] 0 d 2 w 1 J",
        "q /DeviceCMYK cs 1 0 0 0 scn Q",
    ] {
        assert!(draws(good), "{good}");
    }
    for bad in [
        "1 0 0 1 4294967306 5 cm",
        "/DeviceGray cs 1 0 0 scn",
        "q /DeviceRGB cs Q 1 0 0 scn",
        "/Other cs",
        "BT 3.5 Tr ET",
        "BT 9 Tr ET",
        "[0 0] 0 d",
        "[-5 5] 0 d",
        "-1 w",
        "5 J",
        "BT (a) Tj ET",
        "BT [5] ET",
    ] {
        assert!(!draws(bad), "{bad}");
    }
    // Gradients.
    let two = "/FunctionType 2/Domain[0 1]/C0[1 1 1]/C1[0 0 0]/N 1";
    let axis = "/ShadingType 2/ColorSpace/DeviceRGB/Coords[0 0 9 0]/Extend[true true]";
    let shown = |gradient: &str| sign("/s sh", &format!("/Shading<</s<<{gradient}>>>>"), &[]);
    assert!(shown(&format!("{axis}/Function<<{two}>>")));
    let many = |bounds: &str, encode: &str| {
        shown(&format!(
            "{axis}/Function<</FunctionType 3/Domain[0 1]/Functions[<<{two}>><<{two}>>]\
             /Bounds[{bounds}]/Encode[{encode}]>>"
        ))
    };
    assert!(many("0.5", "0 1 0 1"));
    // Functions of functions of functions take too long.
    let one = format!("<</FunctionType 3/Domain[0 1]/Functions[<<{two}>>]/Bounds[]/Encode[0 1]>>");
    let deep = |inner: &str| {
        shown(&format!(
            "{axis}/Function<</FunctionType 3/Domain[0 1]/Functions[{inner}]/Bounds[]/Encode[0 1]>>"
        ))
    };
    assert!(deep(&format!("<<{two}>>")));
    assert!(!deep(&one));
    for (bounds, encode) in [("", "0 1 0 1"), ("5", "0 1 0 1"), ("0.5", "0 1")] {
        assert!(!many(bounds, encode), "{bounds} {encode}");
    }
    for (from, to) in [
        ("[true true]", "[true false]"),
        ("[true true]", "[true]"),
        ("[0 0 9 0]", "[0 0]"),
        ("[0 0 9 0]", "[0 0 9 0]/Domain[0 0]"),
        ("DeviceRGB", "DeviceGray"),
        ("/ShadingType 2", "/ShadingType 3"),
        ("/C1[0 0 0]", ""),
        ("/C1[0 0 0]", "/C1[0]"),
        ("/N 1", "/N 1/Range[0 0 0 0 0 0]"),
        ("/Domain[0 1]", "/Domain[]"),
    ] {
        let gradient = format!("{axis}/Function<<{two}>>").replace(from, to);
        assert!(!shown(&gradient), "{to}");
    }
    let program = |text: &str, range: &str| {
        let function = stream(
            &format!("/FunctionType 4/Domain[0 9 0 9]/Range[{range}]"),
            text,
        );
        let gradient = "/Shading<</s<</ShadingType 1/ColorSpace/DeviceRGB/Domain[0 9 0 9]\
             /Matrix[1 0 0 1 0 0]/Function 5 0 R>>>>";
        sign("/s sh", gradient, &[function])
    };
    let range = "0 1 0 1 0 1";
    let line = "{ 0.0 sub exch 0.0 sub dup dup 0.0001 lt exch -0.0001 gt and \
                { pop 0.0001 } if atan dup 0.0 le { pop 1.0 0.0 0.0 } { dup 360.0 le \
                { 0.0 sub 360.0 0.0 sub div 0 index 1.0 exch 0.0 1.0 sub mul add \
                1 index 0.0 exch 0.0 0.0 sub mul add 2 index 0.0 exch 1.0 0.0 sub mul add \
                4 -1 roll pop } { 0.0 0.0 1.0 } ifelse } ifelse }";
    assert!(program(line, range));
    assert!(!program(line, "0 1"));
    assert!(!program(
        &line.replace("360.0 0.0 sub div", "0.0 0.0 sub div"),
        range
    ));
    for other in [
        "{pop 2 div dup dup}",
        "{pop pop pop 1 1 1}",
        "{pop pop 5 0.5 mod 0 0}",
        "{pop 1 add 7 mod 0 0}",
        "{0 mul exch 0 mul atan 360 div 0 0}",
        "{pop 0 le {5 1}{6 2} ifelse exch dup 3 le {pop pop 1 0 0}\
         {pop dup 3 le {3 3 sub div 0 0}{pop 1 0 0} ifelse} ifelse}",
    ] {
        assert!(!program(other, range), "{other}");
    }
    // Tiles, and a mask that is a picture.
    let tiles = |about: &str| {
        let tile = stream(
            &format!("/PatternType 1/PaintType 1{about}/Resources<<>>"),
            "1 g",
        );
        sign("/Pattern cs /p scn", "/Pattern<</p 5 0 R>>", &[tile])
    };
    assert!(tiles("/TilingType 1/BBox[0 0 5 5]/XStep 5/YStep 5"));
    assert!(!tiles("/TilingType 9/BBox[0 0 5 5]/XStep 5/YStep 5"));
    assert!(!tiles("/TilingType 1/BBox[0 0 5 5]/XStep 0/YStep 5"));
    let gray = "/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceGray";
    let mask = "/ExtGState<</g<</Type/ExtGState/SMask<</Type/Mask/S/Alpha/G 5 0 R>>>>>>";
    assert!(!sign("/g gs", mask, &[stream(gray, "a")]));
    let form = "/Subtype/Form/BBox[0 0 9 9]/Group<</S/Transparency/CS/DeviceGray>>";
    assert!(sign("/g gs", mask, &[stream(form, "1 g")]));
    // A space of colours that nothing uses is left behind by the writer.
    let left = ["[/ICCBased 6 0 R]".to_owned(), stream("/N 3", "abc")];
    assert!(sign("", "", &left));
    assert!(!sign("", "", &[stream("/N 3", "abc")]));
}

/// Gradients that end early, colours of printing machines around a centre, and
/// lines with many dashes.
#[test]
fn unusual_looks_can_be_signed() {
    let all = signers();
    let dashes = vec!["2"; 33].join(" ");
    let drawing = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='50' height='50'>\
         <path d='M0 9h50' stroke='red' stroke-dasharray='{dashes}'/></svg>"
    );
    // A gradient that begins again a billion times.
    let dense = "<svg xmlns='http://www.w3.org/2000/svg' width='50' height='50'>\
         <linearGradient id='a' gradientUnits='userSpaceOnUse' x2='0.00000005' \
         spreadMethod='repeat'><stop stop-color='red'/><stop offset='1' stop-color='blue'/>\
         </linearGradient><path d='M0 0h50v50H0z' fill='url(#a)'/></svg>";
    let image = |drawing: &str| {
        json!({ "type": "image", "alt": "x",
            "src": format!("data:image/svg+xml;base64,{}", base64(drawing.as_bytes())) })
    };
    // One that repeats is written out, so that archives may have it, too.
    let wide = dense.replace("0.00000005", "9");
    for again in [dense, &wide, &wide.replace("'repeat'", "'reflect'")] {
        render(json!({ "standard": "a-2b" }), json!([image(again)]));
    }
    let mut looks = vec![image(&drawing), image(dense), image(&wide)];
    for last in ["90%", "99.99999%", "100%"] {
        for (a, b) in [
            ("red", "blue"),
            ("#ff000080", "blue"),
            ("red", "#0000ff10"),
            ("cmyk(100%, 0%, 0%, 0%)", "cmyk(0%, 100%, 0%, 0%)"),
        ] {
            let stops = json!([a, { "color": b, "at": last }]);
            looks.push(json!({ "type": "rect", "width": "2cm", "height": "2cm",
                "fill": { "gradient": "conic", "stops": stops } }));
        }
    }
    for look in looks {
        let pdf = render(json!({}), json!([look]));
        assert!(sign(&pdf, &all[1].0, &about(None)).is_ok(), "{look}");
    }
}

/// Buttons that stand for the same are chosen together.
#[test]
fn radio_buttons_with_one_value_can_be_signed() {
    let button = |value: &str, checked: bool| json!({ "type": "field", "kind": "radio", "name": "a", "value": value, "checked": checked });
    let fields = json!([button("1", true), button("1", false), button("2", false)]);
    let pdf = render(json!({}), fields);
    let count = |text: &str| {
        pdf.windows(text.len())
            .filter(|w| *w == text.as_bytes())
            .count()
    };
    assert_eq!((count("/AS/1"), count("/AS/Off")), (2, 1));
    sign(&pdf, &signers()[1].0, &about(None)).unwrap();
}

/// What people write in addresses cannot be signed only if it is in ASCII.
#[test]
fn links_with_other_letters_can_be_signed() {
    let link = |to: &str| json!([[{ "type": "link", "to": to, "text": "there" }]]);
    for (to, written) in [
        (
            "https://www.münchen.de/Straße (1)".replace(' ', "%20"),
            "(https://www.xn--mnchen-3ya.de/Stra%C3%9Fe%20(1))",
        ),
        ("mailto:jörg@x.de".into(), "(mailto:j%C3%B6rg@x.de)"),
        ("HTTP://a.example/:)".into(), "(http://a.example/:\\))"),
    ] {
        let pdf = render(json!({}), link(&to));
        assert!(find(&pdf, written.as_bytes()).is_some(), "{to}");
        sign(&pdf, &signers()[1].0, &about(None)).unwrap();
    }
}

#[test]
fn a_second_signature_does_not_repeat_the_first_field() {
    let field = |name: &str| json!({ "type": "field", "name": name, "kind": "signature" });
    let start = render(json!({}), json!([field("buyer"), field("seller")]));
    let all = signers();
    let once = sign(&start, &all[1].0, &about(Some("seller"))).unwrap();
    let twice = sign(&once, &all[1].0, &about(Some("buyer"))).unwrap();
    let more = &twice[once.len()..];
    assert!(find(more, b"(buyer)").is_some());
    assert!(find(more, b"(seller)").is_none());
}

/// The look of a signature from a document, for a file.
fn look(pdf: &[u8], about: &Signing, doc: &Value) -> Result<(Vec<u8>, Vec<String>), String> {
    let input = Input {
        json: &doc.to_string(),
        data: None,
        fonts: &FontBook::new(),
        files: &Files::default(),
        limits: &Limits::default(),
    };
    draw_look(pdf, &signers()[1].0, about, &input)
}

#[test]
fn a_signature_shows_a_look_of_its_own() {
    let field = |name: &str| {
        json!({ "type": "field", "name": name, "kind": "signature",
            "width": "5cm", "height": "2cm" })
    };
    let turned = json!({ "type": "rotate", "angle": 90, "content": [field("side")] });
    let signer = &signers()[1].0;
    let doc = json!({ "medu": 1, "size": 8,
        "content": ["By {{signer}}", "{{reason}}", "{{location}}{{contact}}", "{{date}}"] });
    for setup in [
        json!({}),
        json!({ "standard": "a-2b" }),
        json!({ "standard": "a-4" }),
        json!({ "version": "1.4" }),
    ] {
        let mut file = render(setup, json!([field("buyer"), field("seller"), turned]));
        for name in ["seller", "buyer", "side"] {
            let mut about = about(Some(name));
            let (made, warnings) = look(&file, &about, &doc).unwrap();
            assert_eq!(warnings, Vec::<String>::new());
            about.look = Some(made);
            let signed = sign(&file, signer, &about).unwrap();
            assert!(signed.starts_with(&file));
            assert_eq!(sign(&file, signer, &about).unwrap(), signed);
            let more = &signed[file.len()..];
            assert!(find(more, b"/x1 Do").is_some());
            // It is turned like the field.
            assert_eq!(find(more, b"/Matrix [0.0").is_some(), name == "side");
            file = signed;
        }
        let seen = verify(&file, &Trust::default(), "2026-06-01T12:00:00Z").unwrap();
        assert_eq!(seen.signatures.len(), 3);
        assert!(seen.signatures.iter().all(|s| s.intact.is_ok()));
    }
}

#[test]
fn looks_that_cannot_be_are_refused() {
    let field = json!({ "type": "field", "name": "buyer", "kind": "signature" });
    let pdf = render(json!({}), json!([field]));
    let signer = &signers()[1].0;
    let simple = json!({ "medu": 1, "size": 5, "content": ["x"] });
    let with = |look: &[u8]| Signing {
        look: Some(look.to_vec()),
        ..about(None)
    };
    let good = look(&pdf, &about(None), &simple).unwrap().0;
    sign(&pdf, signer, &with(&good)).unwrap();
    // Nowhere to show it.
    let plain = render(json!({}), json!(["Text"]));
    assert!(
        look(&plain, &about(None), &simple)
            .unwrap_err()
            .contains("field")
    );
    assert!(
        sign(&plain, signer, &with(&good))
            .unwrap_err()
            .contains("place")
    );
    let missing = look(&pdf, &about(Some("nobody")), &simple);
    assert!(missing.unwrap_err().contains("field"));
    // Fields are drawn as they are, and links are told to be gone.
    let filled = json!({ "medu": 1, "size": 5, "content": [
        { "type": "field", "name": "a", "value": "X" },
        { "type": "link", "to": "https://example.org", "text": "y" }] });
    let (filled, warnings) = look(&pdf, &about(None), &filled).unwrap();
    assert!(find(&filled, b"/Widget").is_none());
    assert!(warnings.iter().any(|w| w.contains("links")), "{warnings:?}");
    sign(&pdf, signer, &with(&filled)).unwrap();
    // More than fits.
    let long = json!({ "medu": 1, "content": ["a", { "type": "pagebreak" }, "b"] });
    let long = look(&pdf, &about(None), &long).unwrap().0;
    assert!(
        sign(&pdf, signer, &with(&long))
            .unwrap_err()
            .contains("one page")
    );
    // Mistakes in it are named.
    for (doc, what) in [
        (json!([1]), "document"),
        (
            json!({ "medu": 1, "content": [{ "type": "nothing" }] }),
            "nothing",
        ),
        (json!({ "medu": 1, "content": ["{{nobody}}"] }), "nobody"),
    ] {
        let e = look(&pdf, &about(None), &doc).unwrap_err();
        assert!(e.contains(what), "{e}");
    }
    // Nothing gets in that Medu did not write.
    for (from, to) in [
        (&b"/MediaBox"[..], &b"/AA 1 0 R"[..]),
        (b"/Type/Page/", b"/Type/Pxge/"),
        (b"endobj", b"endxbj"),
    ] {
        let mut bad = good.clone();
        let at = find(&bad, from).unwrap_or_else(|| panic!("{from:?}"));
        bad[at..at + to.len()].copy_from_slice(to);
        assert!(sign(&pdf, signer, &with(&bad)).is_err(), "{to:?}");
    }
    assert!(sign(&pdf, signer, &with(b"%PDF-1.7")).is_err());
    for i in (0..good.len()).step_by(23) {
        let mut bad = good.clone();
        bad[i] = b'<';
        // It can only be refused or give a file that can be signed again.
        if let Ok(done) = sign(&pdf, signer, &with(&bad)) {
            sign(&done, signer, &about(None)).unwrap();
        }
        assert!(sign(&pdf, signer, &with(&good[..i])).is_err());
    }
}

/// What a time service answers to a question.
fn answer(question: &[u8], status: u8) -> Vec<u8> {
    // The sum is the last but the wish for a certificate.
    let sum = &question[question.len() - 35..question.len() - 3];
    let kind = der(0x30, &[b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01"]);
    let imprint = der(0x30, &[&kind, &der(0x04, &[sum])]);
    let time = der(0x18, &[b"20260131120000.5Z"]);
    let info = der(
        0x30,
        &[
            b"\x02\x01\x01",
            b"\x06\x01\x2a",
            &imprint,
            b"\x02\x01\x07",
            &time,
        ],
    );
    let content = der(
        0x30,
        &[
            b"\x06\x0b\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x01\x04",
            &der(0xa0, &[&der(0x04, &[&info])]),
        ],
    );
    let data = der(0x30, &[b"\x02\x01\x03", &der(0x31, &[]), &content]);
    let token = der(
        0x30,
        &[
            b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02",
            &der(0xa0, &[&data]),
        ],
    );
    der(0x30, &[&der(0x30, &[&[2, 1, status]]), &token])
}

#[test]
fn a_time_service_proves_when_it_was() {
    use medu::sign::{add_time, time_request};
    let pdf = render(json!({}), json!(["Text"]));
    assert!(time_request(&pdf).is_err());
    for signer in signers() {
        let timed = Signing {
            wants_time: true,
            ..about(None)
        };
        let signed = sign(&pdf, &signer.0, &timed).unwrap();
        let question = time_request(&signed).unwrap();
        // It tells nothing but a sum.
        assert!(question.len() < 70);
        let good = answer(&question, 0);
        let (done, time) = add_time(&signed, &good).unwrap();
        assert_eq!(time, "2026-01-31T12:00:00Z");
        // Nothing changes but the signature itself, which is not covered.
        assert_eq!(done.len(), signed.len());
        let from = find(&signed, b"/Contents<3082").unwrap();
        let to = from + signed[from..].iter().position(|b| *b == b'>').unwrap();
        assert_eq!(done[..from], signed[..from]);
        assert_eq!(done[to..], signed[to..]);
        assert!(find(&done[from..to], b"060B2A864886F70D010910020E").is_some());
        // Once is enough, and others may sign it afterwards.
        assert!(add_time(&done, &good).is_err());
        let twice = sign(&done, &signer.0, &timed).unwrap();
        assert!(add_time(&twice, &good).unwrap_err().contains("another"));
        assert!(add_time(&signed, &answer(&question, 2)).is_err());
        // Without room for it there is no place.
        let small = sign(&pdf, &signer.0, &about(None)).unwrap();
        let more = answer(&time_request(&small).unwrap(), 0);
        assert!(add_time(&small, &more).unwrap_err().contains("room"));
        // Broken answers are refused and break nothing.
        for i in 0..good.len() {
            let _ = add_time(&signed, &good[..i]).unwrap_err();
            for b in [0, 0x7f, 0x84, 0xff] {
                let mut bad = good.clone();
                bad[i] = b;
                let _ = add_time(&signed, &bad);
            }
        }
        // So are broken files.
        for i in (from..signed.len()).step_by(37) {
            let mut bad = signed.clone();
            bad[i] = b'/';
            let _ = time_request(&bad);
            let _ = add_time(&bad[..i], &good);
        }
    }
}

#[cfg(feature = "encryption")]
#[test]
fn a_file_is_signed_and_encrypted_at_once() {
    use medu::model::Encryption;
    use medu::sign::sign_encrypted;
    let setup = Encryption {
        password: Some("long enough".into()),
        ..Encryption::default()
    };
    let pdf = render(json!({}), json!(["Text"]));
    let signer = &signers()[0].0;
    let about = Signing {
        reason: Some("Grund /ByteRange[0 1".into()),
        ..about(None)
    };
    let done = sign_encrypted(&pdf, signer, &about, &setup).unwrap();
    assert!(find(&done, b"/Encrypt").is_some());
    for hidden in [&b"Grund"[..], b"D:2026"] {
        assert!(find(&done, hidden).is_none());
    }
    // It covers all but itself.
    assert!(medu::sign::time_request(&done).is_ok());
    let field = json!({ "type": "field", "name": "buyer", "kind": "signature" });
    let form = render(json!({}), json!([field]));
    let shown = json!({ "medu": 1, "size": 5, "content": ["{{signer}}"] });
    let seen = Signing {
        look: Some(look(&form, &about, &shown).unwrap().0),
        ..about.clone()
    };
    assert!(sign_encrypted(&form, signer, &seen, &setup).is_ok());
    assert!(sign(&done, signer, &about).is_err());
    // What is signed cannot be encrypted any more, nor can an archive.
    let signed = sign(&pdf, signer, &about).unwrap();
    assert!(sign_encrypted(&signed, signer, &about, &setup).is_err());
    let refused = |pdf: &[u8]| sign_encrypted(pdf, signer, &about, &setup).unwrap_err();
    let archive = render(json!({ "standard": "a-2b" }), json!(["Text"]));
    assert!(refused(&archive).contains("PDF/A"));
    let old = render(json!({ "version": "1.4" }), json!(["Text"]));
    assert!(refused(&old).contains("needs PDF 1.7"));
    // A title does not make it one.
    let doc =
        json!({ "medu": 1, "info": { "title": "What <pdfaid:part> means" }, "content": ["Text"] });
    let pdf = medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default());
    assert!(sign_encrypted(&pdf.unwrap().pdf, signer, &about, &setup).is_ok());
}
