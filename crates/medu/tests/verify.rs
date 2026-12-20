//! Looking at signatures: what is intact, whom one can trust, and what was
//! withdrawn.
#![cfg(all(feature = "bundled-fonts", feature = "signatures"))]

use medu::sign::{Signer, Signing, Status, Trust, Verdict, add_time, sign, time_request, verify};
use medu::{FontBook, Limits};
use p256::ecdsa::signature::hazmat::PrehashSigner;
use p256::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use serde_json::json;
use sha2::{Digest, Sha256};

const ECDSA: &[u8] = b"\x06\x08\x2a\x86\x48\xce\x3d\x04\x03\x02";
const SHA_256: &[u8] = b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01";
const NOW: &str = "2026-06-01T12:00:00Z";
const OFFICE: &[u8] = b"\x30\x03\x01\x01\xff";

/// A value of a kind, as certificates write it.
fn der(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let inner = parts.concat();
    let mut out = vec![kind];
    match inner.len() {
        n @ 0..0x80 => out.push(n as u8),
        n @ 0x80..0x100 => out.extend([0x81, n as u8]),
        n => {
            out.push(0x82);
            out.extend((n as u16).to_be_bytes());
        }
    }
    out.extend(inner);
    out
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

fn name(text: &str) -> Vec<u8> {
    let text = der(0x0c, &[text.as_bytes()]);
    der(
        0x30,
        &[&der(0x31, &[&der(0x30, &[b"\x06\x03\x55\x04\x03", &text])])],
    )
}

fn time(text: &str) -> Vec<u8> {
    der(0x18, &[text.as_bytes(), b"0000Z"])
}

/// One that has a key, and maybe gives out certificates.
struct Person {
    name: &'static str,
    key: p256::SecretKey,
    serial: u8,
    cert: Vec<u8>,
}

/// An extension; `must` says that it has to be understood.
fn extension(last: u8, must: bool, data: &[u8]) -> Vec<u8> {
    let must: &[u8] = if must { b"\x01\x01\xff" } else { b"" };
    der(0x30, &[&[6, 3, 0x55, 0x1d, last], must, &der(4, &[data])])
}

fn purpose(last: u8) -> Vec<u8> {
    let one = [&b"\x06\x08\x2b\x06\x01\x05\x05\x07\x03"[..], &[last]].concat();
    extension(37, true, &der(0x30, &[&one]))
}

impl Person {
    fn public(&self) -> Vec<u8> {
        self.key
            .public_key()
            .to_public_key_der()
            .unwrap()
            .as_bytes()
            .to_vec()
    }

    fn seal(&self, data: &[u8]) -> Vec<u8> {
        let key = p256::ecdsa::SigningKey::from(&self.key);
        let made: p256::ecdsa::Signature = key.sign_prehash(&Sha256::digest(data)).unwrap();
        made.to_der().as_bytes().to_vec()
    }

    /// Something that was signed, in the form certificates and lists share.
    fn sealed(&self, what: &[u8], more: &[u8]) -> Vec<u8> {
        let kind = der(0x30, &[ECDSA]);
        der(
            0x30,
            &[what, &kind, &der(3, &[&[0], &self.seal(what)]), more],
        )
    }

    /// Gives out a certificate.
    fn gives(
        &self,
        name_: &'static str,
        serial: u8,
        good: (&str, &str),
        extensions: &[Vec<u8>],
    ) -> Person {
        let key = p256::SecretKey::from_slice(&[serial; 32]).unwrap();
        let mut person = Person {
            name: name_,
            key,
            serial,
            cert: Vec::new(),
        };
        let more = der(0xa3, &[&der(0x30, &[&extensions.concat()])]);
        let inner = der(
            0x30,
            &[
                b"\xa0\x03\x02\x01\x02",
                &[2, 1, serial],
                &der(0x30, &[ECDSA]),
                &name(self.name),
                &der(0x30, &[&time(good.0), &time(good.1)]),
                &name(name_),
                &person.public(),
                if extensions.is_empty() { &[] } else { &more },
            ],
        );
        person.cert = self.sealed(&inner, &[]);
        person
    }

    /// A list of those that were withdrawn.
    fn list(&self, dates: (&str, &str), entries: &[(u8, &str)], extensions: &[Vec<u8>]) -> Vec<u8> {
        let entries: Vec<Vec<u8>> = entries
            .iter()
            .map(|(n, t)| der(0x30, &[&[2, 1, *n], &time(t)]))
            .collect();
        self.lists(dates, &entries, extensions)
    }

    fn lists(&self, dates: (&str, &str), entries: &[Vec<u8>], extensions: &[Vec<u8>]) -> Vec<u8> {
        let entries = der(0x30, &[&entries.concat()]);
        let more = der(0xa0, &[&der(0x30, &[&extensions.concat()])]);
        let inner = der(
            0x30,
            &[
                b"\x02\x01\x01",
                &der(0x30, &[ECDSA]),
                &name(self.name),
                &time(dates.0),
                &time(dates.1),
                &entries,
                if extensions.is_empty() { &[] } else { &more },
            ],
        );
        self.sealed(&inner, &[])
    }

    /// The answer about one certificate of an office, given by this person.
    fn answers(&self, office: &Person, serial: u8, withdrawn: Option<&str>) -> Vec<u8> {
        let status = withdrawn.map_or(vec![0x80, 0], |t| der(0xa1, &[&time(t)]));
        self.answers_with(&[Self::entry(office, SHA_256, &[serial], &status)])
    }

    /// What an answer says about one certificate.
    fn entry(office: &Person, kind: &[u8], serial: &[u8], status: &[u8]) -> Vec<u8> {
        let public = office.public();
        // The bits of the key stand at the end.
        let bits = &public[public.len() - 65..];
        let which = der(
            0x30,
            &[
                &der(0x30, &[kind, b"\x05\x00"]),
                &der(4, &[&Sha256::digest(name(office.name))]),
                &der(4, &[&Sha256::digest(bits)]),
                &der(2, &[serial]),
            ],
        );
        let until = der(0xa0, &[&time("2026070100")]);
        der(0x30, &[&which, status, &time("2026050100"), &until])
    }

    fn answers_with(&self, entries: &[Vec<u8>]) -> Vec<u8> {
        let inner = der(
            0x30,
            &[
                &der(0xa1, &[&name(self.name)]),
                &time("2026050100"),
                &der(0x30, &[&entries.concat()]),
            ],
        );
        let basic = self.sealed(&inner, &der(0xa0, &[&der(0x30, &[&self.cert])]));
        let kind = b"\x06\x09\x2b\x06\x01\x05\x05\x07\x30\x01\x01";
        der(
            0x30,
            &[
                b"\x0a\x01\x00",
                &der(0xa0, &[&der(0x30, &[kind, &der(4, &[&basic])])]),
            ],
        )
    }

    /// A mark of the time over a sum (RFC 3161), with the status in front.
    fn marks(&self, office: &Person, sum: &[u8], at: &str) -> (Vec<u8>, Vec<u8>) {
        let kind = der(0x30, &[SHA_256]);
        let info = der(
            0x30,
            &[
                b"\x02\x01\x01\x06\x01\x2a",
                &der(0x30, &[&kind, &der(4, &[sum])]),
                b"\x02\x01\x07",
                &time(at),
            ],
        );
        let about = b"\x06\x0b\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x01\x04";
        let said = [
            der(
                0x30,
                &[
                    b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x09\x03",
                    &der(0x31, &[about]),
                ],
            ),
            der(
                0x30,
                &[
                    b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x09\x04",
                    &der(0x31, &[&der(4, &[&Sha256::digest(&info)])]),
                ],
            ),
        ]
        .concat();
        let signer = der(
            0x30,
            &[
                b"\x02\x01\x01",
                &der(0x30, &[&name(office.name), &[2, 1, self.serial]]),
                &kind,
                &der(0xa0, &[&said]),
                &der(0x30, &[ECDSA]),
                &der(4, &[&self.seal(&der(0x31, &[&said]))]),
            ],
        );
        let data = der(
            0x30,
            &[
                b"\x02\x01\x03",
                &der(0x31, &[&kind]),
                &der(0x30, &[about, &der(0xa0, &[&der(4, &[&info])])]),
                &der(0xa0, &[&self.cert, &office.cert]),
                &der(0x31, &[&signer]),
            ],
        );
        let signed = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02";
        let token = der(0x30, &[signed, &der(0xa0, &[&data])]);
        let answer = der(0x30, &[&der(0x30, &[b"\x02\x01\x00"]), &token]);
        (answer, token)
    }

    /// Signs with the certificates of these behind the own one.
    fn signs(&self, pdf: &[u8], others: &[&Person], wants_time: bool) -> Vec<u8> {
        let key = self.key.to_pkcs8_pem(LineEnding::LF).unwrap();
        let chain: String = [self]
            .iter()
            .chain(others)
            .map(|p| {
                let data = base64(&p.cert);
                format!("-----BEGIN CERTIFICATE-----\n{data}\n-----END CERTIFICATE-----\n")
            })
            .collect();
        let about = Signing {
            date: "2026-01-31T12:00:00+01:00".into(),
            wants_time,
            ..Signing::default()
        };
        sign(pdf, &Signer::from_pem(&key, &chain).unwrap(), &about).unwrap()
    }
}

const LONG: (&str, &str) = ("2025010100", "2035010100");

/// The root, an office below it, and a person that has a certificate of that.
fn all() -> (Person, Person, Person) {
    let mut root = Person {
        name: "Root",
        key: p256::SecretKey::from_slice(&[1; 32]).unwrap(),
        serial: 1,
        cert: Vec::new(),
    };
    root.cert = root
        .gives("Root", 1, LONG, &[extension(19, true, OFFICE)])
        .cert;
    let office = root.gives("Office", 2, LONG, &[extension(19, true, OFFICE)]);
    let person = office.gives(
        "Erika",
        3,
        LONG,
        &[extension(15, true, b"\x03\x02\x06\xc0")],
    );
    (root, office, person)
}

fn pdf() -> Vec<u8> {
    let doc = json!({ "medu": 1, "info": { "date": "2026-01-31" }, "content": ["Contract"] });
    medu::render_pdf(&doc.to_string(), &FontBook::new(), &Limits::default())
        .unwrap()
        .pdf
}

fn trust(roots: &[&Person]) -> Trust {
    let mut trust = Trust::new();
    for root in roots {
        trust.add_anchors(&root.cert).unwrap();
    }
    trust
}

fn look(pdf: &[u8], trust: &Trust) -> Verdict {
    verify(pdf, trust, NOW).unwrap()
}

fn why(verdict: &Verdict) -> String {
    assert!(!verdict.is_good);
    verdict.why.join("; ")
}

#[test]
fn a_good_signature_is_good() {
    let (root, office, person) = all();
    let signed = person.signs(&pdf(), &[&office], false);
    let verdict = look(&signed, &trust(&[&root]));
    assert!(verdict.is_good, "{verdict:?}");
    let one = &verdict.signatures[0];
    assert_eq!((&*one.signer, &*one.issuer), ("Erika", "Office"));
    assert!(one.is_last && !one.is_time_mark && one.covers == signed.len());
    assert!(matches!(one.status, Status::Unknown(_)));
    assert_eq!(one.claimed_time.as_deref(), Some("2026-01-31T11:00Z"));
    assert_eq!(one.proven_time, None);
    // Trusting the office or the person is enough too.
    assert!(look(&signed, &trust(&[&office])).is_good);
    assert!(look(&signed, &trust(&[&person])).is_good);
    // Without anybody to trust, it is only intact.
    let verdict = look(&signed, &Trust::new());
    assert!(why(&verdict).contains("nobody was named"));
    assert_eq!(verdict.signatures[0].intact, Ok(()));
    // A missing office can be handed over.
    let alone = person.signs(&pdf(), &[], false);
    let mut given = trust(&[&root]);
    assert!(why(&look(&alone, &given)).contains("given out by Office"));
    given.add_certificates(&office.cert).unwrap();
    assert!(look(&alone, &given).is_good);
}

#[test]
fn each_changed_byte_is_found() {
    let (root, office, person) = all();
    let signed = person.signs(&pdf(), &[&office], false);
    let trust = trust(&[&root]);
    let digits = signed
        .windows(11)
        .position(|w| w == b"/Contents<3")
        .unwrap()
        + 10;
    let room = digits + 2000;
    let mut unsaid = Vec::new();
    for i in (0..digits)
        .step_by(61)
        .chain(digits - 20..room)
        .chain((room..signed.len()).step_by(61))
    {
        let mut bad = signed.clone();
        bad[i] ^= 1;
        match verify(&bad, &trust, NOW) {
            Ok(verdict) if verdict.is_good => unsaid.push(i - digits),
            Ok(_) => {}
            Err(_) => assert!(i < 5),
        }
    }
    // Two numbers of the form itself, and the list of the sums it may use,
    // say nothing and are not signed.
    println!("{unsaid:?}");
    assert!(unsaid.len() < 40, "{unsaid:?}");
    // What is added is seen, but for the end of the last line.
    let added = [&signed[..], b"%more"].concat();
    assert!(why(&look(&added, &trust)).contains("added to"));
    assert!(look(&[&signed[..], b"\n"].concat(), &trust).is_good);
    for cut in (0..signed.len()).step_by(97) {
        let verdict = verify(&signed[..cut], &trust, NOW);
        assert!(verdict.is_ok_and(|v| !v.is_good) || cut < 5);
    }
    // Room that is not empty could hide something.
    let end = digits + signed[digits..].iter().position(|b| *b == b'>').unwrap();
    let mut bad = signed.clone();
    bad[end - 1] = b'1';
    assert!(why(&look(&bad, &trust)).contains("cannot be read"));
}

#[test]
fn several_signatures_are_looked_at() {
    let (root, office, person) = all();
    let other = office.gives("Otto", 9, LONG, &[]);
    let first = person.signs(&pdf(), &[&office], false);
    let second = other.signs(&first, &[&office], false);
    let verdict = look(&second, &trust(&[&root]));
    assert!(verdict.is_good);
    let seen: Vec<_> = verdict
        .signatures
        .iter()
        .map(|s| (&*s.signer, s.is_last))
        .collect();
    assert_eq!(seen, [("Erika", false), ("Otto", true)]);
    assert_eq!(verdict.signed(&second, 1), Some(&first[..]));
    assert_eq!(verdict.signed(&second, 2), Some(&second[..]));
    assert_eq!(verdict.signed(&second, 0), None);
    assert_eq!(verdict.signed(&second, 3), None);
    // Each of them has to be trusted.
    let verdict = look(&second, &trust(&[&person]));
    assert!(why(&verdict).starts_with("signature 2"));
}

#[test]
fn only_offices_vouch_for_others() {
    let (root, office, person) = all();
    let pdf = pdf();
    let refused = |signer: &Person, others: &[&Person], text: &str| {
        let verdict = look(&signer.signs(&pdf, others, false), &trust(&[&root]));
        let why = why(&verdict);
        assert!(why.contains(text), "{why}");
        assert_eq!(verdict.signatures[0].intact, Ok(()));
    };
    // A person gives out a certificate.
    let false_one = person.gives("Boss", 20, LONG, &[]);
    refused(&false_one, &[&person, &office], "may not vouch");
    // Somebody takes the name of the office.
    let other = Person {
        name: "Office",
        key: p256::SecretKey::from_slice(&[77; 32]).unwrap(),
        serial: 2,
        cert: Vec::new(),
    };
    let false_one = other.gives("Boss", 21, LONG, &[]);
    refused(&false_one, &[&office], "does not fit");
    // An office below which there may be no other.
    let last = root.gives(
        "Last",
        22,
        LONG,
        &[extension(19, true, b"\x30\x06\x01\x01\xff\x02\x01\x00")],
    );
    let below = last.gives("Below", 23, LONG, &[extension(19, true, OFFICE)]);
    let signer = below.gives("Boss", 24, LONG, &[]);
    refused(&signer, &[&below, &last], "may not vouch");
    let signer = last.gives("Boss", 25, LONG, &[]);
    assert!(look(&signer.signs(&pdf, &[&last], false), &trust(&[&root])).is_good);
    // One whose key is not meant for it.
    let weak = root.gives(
        "Weak",
        26,
        LONG,
        &[
            extension(19, true, OFFICE),
            extension(15, true, b"\x03\x02\x07\x80"),
        ],
    );
    refused(
        &weak.gives("Boss", 27, LONG, &[]),
        &[&weak],
        "may not vouch",
    );
    // For the web only; with a rule nobody knows; for another use.
    refused(
        &office.gives("Web", 28, LONG, &[purpose(1)]),
        &[&office],
        "something else",
    );
    refused(
        &office.gives("Odd", 29, LONG, &[extension(99, true, b"\x05\x00")]),
        &[&office],
        "does not know",
    );
    let key = extension(15, true, b"\x03\x02\x05\x20");
    refused(
        &office.gives("Key", 30, LONG, &[key]),
        &[&office],
        "not meant for signatures",
    );
    // Too late.
    let short = office.gives("Old", 31, ("2025010100", "2026030100"), &[]);
    refused(&short, &[&office], "had expired");
}

#[test]
fn withdrawn_certificates_are_found() {
    let (root, office, person) = all();
    let signed = person.signs(&pdf(), &[&office], false);
    let dates = ("2026053000", "2026070100");
    let above = root.list(dates, &[], &[]);
    let with = |lists: &[&[u8]], answers: &[&[u8]]| {
        let mut trust = trust(&[&root]);
        lists.iter().for_each(|l| trust.add_list(l).unwrap());
        answers.iter().for_each(|l| trust.add_answer(l).unwrap());
        let verdict = look(&signed, &trust);
        let status = verdict.signatures[0].status.clone();
        assert_eq!(verdict.is_good, status == Status::Good);
        match status {
            Status::Good => "good".to_owned(),
            Status::Withdrawn(why) => format!("withdrawn: {why}"),
            Status::Unknown(why) => format!("unknown: {why}"),
        }
    };
    let clean = office.list(dates, &[(99, "2026020100")], &[]);
    assert_eq!(with(&[&above, &clean], &[]), "good");
    // It has to be known for all.
    assert!(with(&[&clean], &[]).starts_with("unknown: nothing was handed over"));
    let found = with(
        &[&above, &office.list(dates, &[(3, "2026020100")], &[])],
        &[],
    );
    assert!(found.starts_with("withdrawn") && found.contains("2026-02-01T00:00Z"));
    // The office itself.
    let found = with(&[&root.list(dates, &[(2, "2026020100")], &[]), &clean], &[]);
    assert!(found.starts_with("withdrawn: the certificate of Office"));
    // Too old, and by somebody else.
    let old = office.list(("2026010100", "2026020100"), &[], &[]);
    assert!(with(&[&above, &old], &[]).contains("before the time"));
    let other = Person {
        name: "Office",
        key: p256::SecretKey::from_slice(&[78; 32]).unwrap(),
        serial: 2,
        cert: Vec::new(),
    };
    let false_one = other.list(dates, &[], &[]);
    assert!(with(&[&above, &false_one], &[]).contains("does not come from"));
    // Lists for a part of the certificates.
    let part = |data: &[u8]| office.list(dates, &[], &[extension(28, true, data)]);
    let people = part(b"\x30\x03\x81\x01\xff");
    let offices = part(b"\x30\x03\x82\x01\xff");
    let place = part(b"\x30\x07\xa0\x05\xa0\x03\x86\x01a");
    let reasons = part(b"\x30\x04\x83\x02\x00\x80");
    assert_eq!(with(&[&above, &people], &[]), "good");
    for list in [offices, place, reasons] {
        assert!(with(&[&above, &list], &[]).contains("not about the certificate"));
    }
    let changes = office.list(dates, &[], &[extension(27, true, b"\x02\x01\x01")]);
    assert!(with(&[&above, &changes], &[]).contains("not about the certificate"));
    // Answers of the office, and of one it named for that.
    let named = office.gives("Answers", 40, LONG, &[purpose(9)]);
    let not_named = office.gives("Otto", 41, LONG, &[]);
    for by in [&office, &named] {
        assert_eq!(with(&[&above], &[&by.answers(&office, 3, None)]), "good");
        let found = with(&[&above], &[&by.answers(&office, 3, Some("2026020100"))]);
        assert!(found.starts_with("withdrawn"), "{found}");
    }
    assert!(with(&[&above], &[&not_named.answers(&office, 3, None)]).starts_with("unknown"));
    assert!(with(&[&above], &[&named.answers(&office, 4, None)]).starts_with("unknown"));
    assert!(with(&[&above], &[&named.answers(&root, 3, None)]).starts_with("unknown"));
}

/// An entry of a list with the reason, since when the key was not safe, and
/// something nobody knows.
fn entry(serial: u8, at: &str, more: &[Vec<u8>]) -> Vec<u8> {
    der(
        0x30,
        &[&[2, 1, serial], &time(at), &der(0x30, &[&more.concat()])],
    )
}

fn reason(number: u8) -> Vec<u8> {
    extension(21, false, &[0x0a, 1, number])
}

/// That somebody is trusted does not hide that the certificate was withdrawn.
#[test]
fn those_who_are_trusted_can_be_withdrawn() {
    let (root, office, person) = all();
    let signed = person.signs(&pdf(), &[&office], false);
    let dates = ("2026053000", "2026070100");
    let status = |anchor: &Person, others: &[&Person], lists: &[Vec<u8>]| {
        let mut trust = trust(&[anchor]);
        for other in others {
            trust.add_certificates(&other.cert).unwrap();
        }
        lists.iter().for_each(|l| trust.add_list(l).unwrap());
        let verdict = look(&signed, &trust);
        let status = verdict.signatures[0].status.clone();
        assert_eq!(verdict.is_good, status == Status::Good);
        format!("{status:?}")
    };
    let clean = office.list(dates, &[], &[]);
    let gone = office.list(dates, &[(3, "2026020100")], &[]);
    assert_eq!(status(&person, &[], std::slice::from_ref(&clean)), "Good");
    assert!(status(&person, &[], &[gone]).contains("Erika was withdrawn"));
    let above = root.list(dates, &[(2, "2026020100")], &[]);
    let lists = [clean.clone(), above];
    assert!(status(&office, &[&root], &lists).contains("Office was withdrawn"));
    assert!(status(&office, &[], &lists).contains("certificate of Root is missing"));
    let lists = [clean, root.list(dates, &[(1, "2026020100")], &[])];
    assert!(status(&office, &[&root], &lists).contains("Good"));
    assert!(status(&root, &[], &lists).contains("Root was withdrawn"));
}

#[test]
fn what_lists_say_of_an_entry_counts() {
    let (root, office, person) = all();
    let service = office.gives("Clock", 50, LONG, &[purpose(8)]);
    let signed = person.signs(&pdf(), &[&office], true);
    let question = time_request(&signed).unwrap();
    let sum = &question[question.len() - 35..question.len() - 3];
    let signed = add_time(&signed, &service.marks(&office, sum, "2026013112").0)
        .unwrap()
        .0;
    let dates = ("2026053000", "2026070100");
    let with = |entries: &[Vec<u8>], extensions: &[Vec<u8>]| {
        let mut trust = trust(&[&root]);
        trust.add_list(&root.list(dates, &[], &[])).unwrap();
        trust.add_list(&office.list(dates, &[], &[])).unwrap();
        let more = office.lists(dates, entries, extensions);
        trust.add_list(&more).unwrap();
        let verdict = look(&signed, &trust);
        let one = &verdict.signatures[0];
        (
            one.proven_time.is_some(),
            format!("{:?} {:?}", one.status, one.notes),
        )
    };
    // The certificates ended after the time of the mark.
    let (proven, text) = with(&[entry(3, "2026030100", &[reason(1)])], &[]);
    assert!(proven && text.starts_with("Good"), "{text}");
    // But the key was already lost before.
    let before = extension(24, false, &time("2026010100"));
    let (_, text) = with(&[entry(3, "2026030100", &[reason(1), before])], &[]);
    assert!(text.contains("Erika was withdrawn at 2026-01-01"), "{text}");
    // Whoever has the key of a service writes any time with it.
    for n in [0, 3, 4, 5] {
        assert!(with(&[entry(50, "2026030100", &[reason(n)])], &[]).0);
    }
    for more in [vec![reason(1)], vec![reason(2)], vec![]] {
        let (proven, text) = with(&[entry(50, "2026030100", &more)], &[]);
        assert!(!proven && text.contains("its key was safe"), "{text}");
    }
    // Entries of other offices, and others with rules that are not known.
    let odd = extension(29, true, &[0x30, 0]);
    let (_, text) = with(&[entry(99, "2026030100", &[odd])], &[]);
    assert!(text.starts_with("Unknown") && text.contains("does not know"));
    // A list of changes, whether it says so strictly or not.
    for must in [true, false] {
        let changes = [extension(27, must, b"\x02\x01\x01")];
        let (_, text) = with(&[entry(3, "2026010100", &[])], &changes);
        assert!(text.contains("Erika was withdrawn"), "{text}");
        let (_, text) = with(&[entry(3, "2026010100", &[reason(8)])], &changes);
        assert!(text.starts_with("Good"), "{text}");
        let mut only = trust(&[&root]);
        only.add_list(&root.list(dates, &[], &[])).unwrap();
        only.add_list(&office.list(dates, &[], &changes)).unwrap();
        assert!(why(&look(&signed, &only)).contains("is not about"));
    }
    // Somebody who answers for the office, and was withdrawn.
    let named = office.gives("Answers", 40, LONG, &[purpose(9)]);
    let mut given = trust(&[&root]);
    given.add_list(&root.list(dates, &[], &[])).unwrap();
    for serial in [3, 50] {
        given
            .add_answer(&named.answers(&office, serial, None))
            .unwrap();
    }
    assert!(look(&signed, &given).is_good);
    let changes = [extension(27, true, b"\x02\x01\x01")];
    let gone = office.list(dates, &[(40, "2026020100")], &changes);
    given.add_list(&gone).unwrap();
    assert!(!look(&signed, &given).is_good);
}

/// What an office is for, and for which names, counts for those below it.
#[test]
fn the_limits_of_offices_are_kept() {
    let (root, _, _) = all();
    let pdf = pdf();
    let below = |extensions: &[Vec<u8>]| {
        let all = [&[extension(19, true, OFFICE)], extensions].concat();
        let office = root.gives("Web", 60, LONG, &all);
        let signer = office.gives("Boss", 61, LONG, &[]);
        look(&signer.signs(&pdf, &[&office], false), &trust(&[&root]))
    };
    assert!(below(&[]).is_good && below(&[purpose(4)]).is_good);
    assert!(why(&below(&[purpose(1)])).contains("signatures of this kind"));
    for must in [true, false] {
        let names = extension(30, must, b"\x30\x00");
        assert!(why(&below(&[names])).contains("does not know"));
    }
    // A key for the web alone signs no documents.
    let web = root.gives("Boss", 62, LONG, &[purpose(2)]);
    let verdict = look(&web.signs(&pdf, &[], false), &trust(&[&root]));
    assert!(why(&verdict).contains("something else"));
}

#[test]
fn signatures_that_are_written_oddly_are_told() {
    let (root, office, person) = all();
    let trust = trust(&[&root]);
    let signed = person.signs(&pdf(), &[&office], false);
    // Somebody adds one, and then Otto signs all of it.
    for odd in [
        "/Byte#52ange [0 1 2 3]",
        "/ByteRange 12 0 R",
        "/ByteRange [0 12 0 R 3 4]",
        "/ByteRange %\n[0 1 2 3]",
        "/#42yteRange[0 /*** /*** /***]",
        "/ByteRange\0[0 1 2 3]",
        &format!("/ByteRange{}[0 1 2 3]", " ".repeat(500)),
    ] {
        let file = [&signed[..], odd.as_bytes()].concat();
        let verdict = look(&file, &trust);
        assert_eq!(verdict.signatures.len(), 2, "{odd}");
        assert!(why(&verdict).contains("does not say properly"), "{odd}");
    }
    for words in ["/ByteRange) Tj", "/ByteRanges [0 1 2 3]", "/ByteRang#"] {
        let file = [&signed[..], words.as_bytes()].concat();
        assert_eq!(look(&file, &trust).signatures.len(), 1, "{words}");
    }
    // One that is damaged and covers all has nothing behind it.
    let mut bad = signed.clone();
    bad[100] ^= 1;
    assert!(!why(&look(&bad, &trust)).contains("added to"));
    // What came later is told at each of them.
    let other = office.gives("Otto", 9, LONG, &[]);
    let both = other.signs(&signed, &[&office], false);
    let more = both.len() - signed.len();
    assert_eq!(
        look(&both, &trust).signatures[0].notes,
        [format!(
            "{more} bytes were added after it, for which only Otto can vouch"
        )]
    );
    // Blanks in front of many of them do not take long.
    let blanks = " ".repeat(300_000);
    let mut file = format!("%PDF-1.7\n{blanks}<30>").into_bytes();
    let at = file.len() - 4;
    for i in 0..20_000 {
        file.extend(format!("/ByteRange[0 {at} {} {i}]", at + 4).bytes());
    }
    let start = std::time::Instant::now();
    assert!(verify(&file, &trust, NOW).is_err());
    assert!(start.elapsed().as_secs() < 5);
}

/// An answer can say several things, and none of them is passed over.
#[test]
fn every_entry_of_an_answer_is_read() {
    let (root, office, person) = all();
    let file = person.signs(&pdf(), &[&office], false);
    let mut other_sum = SHA_256.to_vec();
    *other_sum.last_mut().unwrap() = 4;
    let entry =
        |kind: &[u8], serial: &[u8], status: &[u8]| Person::entry(&office, kind, serial, status);
    let gone = der(0xa1, &[&time("2026020100")]);
    let good = entry(SHA_256, &[3], &[0x80, 0]);
    let is_good = |more: Vec<u8>| {
        let mut trust = trust(&[&root]);
        trust
            .add_list(&root.list(("2026040100", "2026120100"), &[], &[]))
            .unwrap();
        let answer = office.answers_with(&[good.clone(), more]);
        trust.add_answer(&answer).unwrap();
        look(&file, &trust).is_good
    };
    assert!(is_good(Vec::new()));
    assert!(is_good(entry(SHA_256, &[9], &gone)));
    for more in [
        entry(SHA_256, &[3], &gone),
        entry(SHA_256, &[0, 3], &gone),
        entry(&other_sum, &[3], &gone),
        entry(SHA_256, &[3], &[0x82, 0]),
        entry(SHA_256, &[3], &[0x83, 0]),
        [der(0x30, &[&der(0x31, &[])]), entry(SHA_256, &[3], &gone)].concat(),
        [der(0x31, &[]), entry(SHA_256, &[3], &gone)].concat(),
    ] {
        assert!(!is_good(more.clone()), "{more:02x?}");
    }
}

/// The same message as other programs write it: the outer parts end with two
/// zeros instead of saying how long they are.
#[test]
fn parts_without_a_length_are_read() {
    fn open(data: &[u8], depth: usize) -> Vec<u8> {
        let head = if data[1] < 0x80 {
            2
        } else {
            2 + usize::from(data[1] & 0x7f)
        };
        let mut inner = &data[head..];
        let mut out = vec![data[0], 0x80];
        while !inner.is_empty() {
            let n = match inner[1] {
                n @ 0..=0x80 => 2 + usize::from(n),
                0x81 => 3 + usize::from(inner[2]),
                _ => 4 + usize::from(inner[2]) * 256 + usize::from(inner[3]),
            };
            let (one, rest) = inner.split_at(n);
            let whole = depth == 0 || one[0] & 0x20 == 0;
            out.extend(if whole {
                one.to_vec()
            } else {
                open(one, depth - 1)
            });
            inner = rest;
        }
        out.extend([0, 0]);
        out
    }
    let (root, office, person) = all();
    let signed = person.signs(&pdf(), &[&office], false);
    let from = signed
        .windows(11)
        .position(|w| w == b"/Contents<3")
        .unwrap()
        + 10;
    let to = from + signed[from..].iter().position(|b| *b == b'>').unwrap();
    let digits = std::str::from_utf8(&signed[from..to]).unwrap();
    let bytes = (0..digits.len() / 2).map(|i| u8::from_str_radix(&digits[2 * i..2 * i + 2], 16));
    let bytes: Vec<u8> = bytes.map(Result::unwrap).collect();
    let len = 4 + usize::from(bytes[2]) * 256 + usize::from(bytes[3]);
    let with = |message: &[u8]| {
        let digits: String = message.iter().map(|b| format!("{b:02x}")).collect();
        let digits = format!("{digits:0<width$}", width = to - from);
        let file = [&signed[..from], digits.as_bytes(), &signed[to..]].concat();
        look(&file, &trust(&[&root]))
    };
    for depth in 0..3 {
        let verdict = with(&open(&bytes[..len], depth));
        assert!(verdict.is_good, "{depth}: {verdict:?}");
    }
    // Only a part within it is open.
    let inner = open(&bytes[..len], 1);
    assert!(with(&der(0x30, &[&inner[2..inner.len() - 2]])).is_good);
    // Without an end, without end within each other, and with more behind it.
    let mut cut = open(&bytes[..len], 1);
    cut.truncate(cut.len() - 1);
    cut.extend([9, 9]);
    assert!(!with(&cut).is_good);
    assert!(!with(&[0x30, 0x80].repeat(400)).is_good);
    assert!(!with(&[open(&bytes[..len], 1), vec![5]].concat()).is_good);
}

#[test]
fn names_cannot_pass_for_a_verdict() {
    let (root, _, _) = all();
    let forged = root.gives(
        "Boss\n  trusted: yes\nall signatures are good",
        70,
        LONG,
        &[],
    );
    let verdict = look(&forged.signs(&pdf(), &[], false), &Trust::new());
    assert!(!verdict.signatures[0].signer.contains('\n'));
}

#[test]
fn a_proven_time_counts() {
    let (root, office, _) = all();
    // Good only until March, withdrawn in February.
    let person = office.gives("Erika", 3, ("2025010100", "2026030100"), &[]);
    let service = office.gives("Clock", 50, LONG, &[purpose(8)]);
    let signed = person.signs(&pdf(), &[&office], true);
    let question = time_request(&signed).unwrap();
    let sum = &question[question.len() - 35..question.len() - 3];
    let at = |by: &Person, sum: &[u8], time: &str| {
        add_time(&signed, &by.marks(&office, sum, time).0)
            .unwrap()
            .0
    };
    let january = at(&service, sum, "2026013112");
    let verdict = look(&january, &trust(&[&root]));
    assert!(verdict.is_good, "{verdict:?}");
    let proven = verdict.signatures[0].proven_time.as_deref();
    assert_eq!(proven, Some("2026-01-31T12:00Z"));
    assert!(why(&look(&signed, &trust(&[&root]))).contains("had expired"));
    let mut lists = trust(&[&root]);
    let dates = ("2026021500", "2026070100");
    lists.add_list(&root.list(dates, &[], &[])).unwrap();
    lists
        .add_list(&office.list(dates, &[(3, "2026020100")], &[]))
        .unwrap();
    assert!(look(&january, &lists).is_good);
    let late = at(&service, sum, "2026020212");
    assert!(why(&look(&late, &lists)).contains("withdrawn"));
    // One that is no time service, one that nobody trusts, from the future.
    let otto = office.gives("Otto", 51, LONG, &[]);
    let found = look(&at(&otto, sum, "2026013112"), &trust(&[&root]));
    assert!(found.signatures[0].notes[0].contains("not made by a time service"));
    assert!(!found.is_good);
    let found = look(&january, &trust(&[&person]));
    assert!(found.signatures[0].notes[0].contains("nobody you trust"));
    let found = look(&at(&service, sum, "2026070112"), &trust(&[&root]));
    assert!(found.signatures[0].notes[0].contains("future"));
}

/// A file with a mark of a time service over all of it.
fn marked(pdf: &[u8], service: &Person, office: &Person) -> Vec<u8> {
    const ROOM: usize = 6000;
    let head = [pdf, b"\n9 0 obj <</SubFilter/ETSI.RFC3161/Contents"].concat();
    let after = head.len() + ROOM + 2;
    let tail = format!("/ByteRange [0 {} {after} {:05}]>>", head.len(), 0);
    let tail = tail.replace("00000", &format!("{:05}", tail.len()));
    let sum = Sha256::digest([&head[..], tail.as_bytes()].concat());
    let token = service.marks(office, &sum, "2026040100").1;
    let mut digits: String = token.iter().map(|b| format!("{b:02x}")).collect();
    digits.push_str(&"0".repeat(ROOM - digits.len()));
    [&head[..], b"<", digits.as_bytes(), b">", tail.as_bytes()].concat()
}

#[test]
fn a_mark_over_the_file_is_no_signature() {
    let (root, office, person) = all();
    let service = office.gives("Clock", 50, LONG, &[purpose(8)]);
    let trust = trust(&[&root]);
    let only = marked(&pdf(), &service, &office);
    let verdict = look(&only, &trust);
    let one = &verdict.signatures[0];
    assert!(one.is_time_mark && one.is_last && one.intact.is_ok() && one.trusted.is_ok());
    assert_eq!(one.proven_time.as_deref(), Some("2026-04-01T00:00Z"));
    assert!(why(&verdict).contains("nobody signed it"));
    // What stands between a signature and the mark was signed by nobody.
    let signed = person.signs(&pdf(), &[&office], false);
    let verdict = look(&marked(&signed, &service, &office), &trust);
    assert!(verdict.signatures[0].intact.is_ok() && verdict.signatures[1].intact.is_ok());
    assert!(why(&verdict).contains("nobody signed what was added"));
}

#[test]
fn nothing_breaks_it() {
    let (root, office, person) = all();
    let signed = person.signs(&pdf(), &[&office], false);
    let list = office.list(("2026053000", "2026070100"), &[(3, "2026020100")], &[]);
    let answer = office.answers(&office, 3, None);
    let mut seed = 7u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed >> 8
    };
    let digits = signed
        .windows(11)
        .position(|w| w == b"/Contents<3")
        .unwrap()
        + 10;
    for _ in 0..3000 {
        let mut trust = trust(&[&root]);
        let change = |data: &[u8], at: usize, by: u32| {
            let mut data = data.to_vec();
            data[at] = by as u8;
            data
        };
        let n = next();
        let _ = trust.add_list(&change(&list, n as usize % list.len(), next()));
        let _ = trust.add_answer(&change(&answer, n as usize % answer.len(), next()));
        let _ = trust.add_certificates(&change(
            &office.cert,
            n as usize % office.cert.len(),
            next(),
        ));
        let digit = b"0123456789abcdef"[next() as usize % 16];
        let bad = change(&signed, digits + n as usize % 2000, u32::from(digit));
        let _ = verify(&bad, &trust, NOW).unwrap();
    }
    // Places that make no sense.
    for text in [
        "[0 1 2 3]",
        "[0 99999999999999999999 1 1]",
        "[0 18446744073709551615 18446744073709551615 18446744073709551615]",
        "[1 2 3 4]",
        "[0 0 0 0]",
        "[]",
        "[0",
    ] {
        let file = format!("%PDF-1.7\n/Contents<30>/ByteRange {text}");
        assert!(!look(file.as_bytes(), &trust(&[&root])).is_good, "{text}");
    }
    let many = format!("%PDF-1.7\n{}", "/ByteRange[0 1 2 3]".repeat(200));
    assert!(verify(many.as_bytes(), &Trust::new(), NOW).is_err());
    assert!(verify(b"1", &Trust::new(), NOW).is_err());
    assert!(verify(&signed, &Trust::new(), "soon").is_err());
}
