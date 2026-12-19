//! Digital signatures: who signed a PDF, and that nobody changed it since.
//!
//! A signature follows PAdES (ETSI EN 319 142, level B-B): it covers the whole
//! file but itself, and names the certificate it belongs to. It is put behind
//! the file, so that earlier signatures stay whole. There is no time from a
//! trusted source in it, since Medu never uses the network.

use std::collections::HashSet;

use p256::ecdsa::signature::hazmat::PrehashSigner;
use p256::pkcs8::EncodePublicKey;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::traits::PublicKeyParts;
use sha2::{Digest, Sha256, Sha384};

use crate::export::revise::{Revision, get, named, set, text};

/// The largest file that is signed, as many bytes as a place in it has digits.
const MAX_BYTES: usize = 4_000_000_000;
/// The most certificates, and the most bytes of one.
const MAX_CERTIFICATES: usize = 10;
const MAX_CERTIFICATE: usize = 64 * 1024;

const FOREIGN: &str = "this is not a PDF that Medu wrote; others cannot be signed";

/// What signs.
enum Key {
    Rsa(Box<rsa::PrivateKey>),
    P256(p256::ecdsa::SigningKey),
    P384(p384::ecdsa::SigningKey),
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(not shown)")
    }
}

/// Who signs: a key, and the certificates that say whose it is.
#[derive(Debug)]
pub struct Signer {
    key: Key,
    /// That of the signer first, then those of who vouches for it.
    certificates: Vec<Vec<u8>>,
    own: Certificate,
}

/// What a signature says beside who made it.
#[derive(Debug, Clone, Default)]
pub struct Signing {
    /// The name of the signature field. Without it the first one that is free
    /// is signed, or the file without a field if it has none.
    pub field: Option<String>,
    /// When it was signed, such as `2026-01-31T12:00:00+01:00`. It is what the
    /// computer of the signer says, not a proof.
    pub date: String,
    /// Why.
    pub reason: Option<String>,
    /// Where.
    pub location: Option<String>,
    /// How to reach the signer.
    pub contact: Option<String>,
}

// The little of DER, the binary form of certificates, that is needed here.

/// The kind of a value, all of it, its content and what follows.
type Value<'d> = (u8, &'d [u8], &'d [u8], &'d [u8]);

/// The value at the beginning.
fn value(data: &[u8]) -> Option<Value<'_>> {
    let (&kind, &first) = (data.first()?, data.get(1)?);
    let (head, len) = match first {
        0..=0x7f => (2, usize::from(first)),
        0x81..=0x84 => {
            let n = usize::from(first & 0x7f);
            let len = data.get(2..2 + n)?.iter();
            (2 + n, len.fold(0, |all, b| all << 8 | usize::from(*b)))
        }
        _ => return None,
    };
    let (whole, rest) = data.split_at_checked(head.checked_add(len)?)?;
    Some((kind, whole, &whole[head..], rest))
}

/// A value of a kind with its content.
fn der(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = vec![kind];
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let from = bytes.iter().position(|b| *b != 0).unwrap_or(0);
        out.push(0x80 | (bytes.len() - from) as u8);
        out.extend_from_slice(&bytes[from..]);
    }
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

/// A set, whose entries stand in order.
fn set_of(kind: u8, mut parts: Vec<Vec<u8>>) -> Vec<u8> {
    parts.sort_unstable();
    der(kind, &parts.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
const OCTETS: u8 = 0x04;

// Names of things, each with its kind and length.
const SIGNED_DATA: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02";
const DATA: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x01";
const CONTENT_TYPE: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x09\x03";
const MESSAGE_DIGEST: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x09\x04";
const SIGNING_CERTIFICATE: &[u8] = b"\x06\x0b\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x02\x2f";
const SHA_256: &[u8] = b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01";
const SHA_384: &[u8] = b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x02";
const RSA: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01\x05\x00";
const ECDSA_256: &[u8] = b"\x06\x08\x2a\x86\x48\xce\x3d\x04\x03\x02";
const ECDSA_384: &[u8] = b"\x06\x08\x2a\x86\x48\xce\x3d\x04\x03\x03";
const COMMON_NAME: &[u8] = b"\x06\x03\x55\x04\x03";

/// What is needed of a certificate.
#[derive(Debug)]
struct Certificate {
    serial: Vec<u8>,
    issuer: Vec<u8>,
    /// From when until when it is good, in minutes.
    good: (i64, i64),
    name: Option<String>,
    key: Vec<u8>,
}

impl Certificate {
    fn read(data: &[u8]) -> Option<Self> {
        let (SEQUENCE, _, all, []) = value(data)? else {
            return None;
        };
        let (SEQUENCE, _, mut rest, _) = value(all)? else {
            return None;
        };
        if rest.first() == Some(&0xa0) {
            rest = value(rest)?.3;
        }
        let (0x02, serial, _, rest) = value(rest)? else {
            return None;
        };
        let (_, _, _, rest) = value(rest)?;
        let (SEQUENCE, issuer, _, rest) = value(rest)? else {
            return None;
        };
        let (SEQUENCE, _, times, rest) = value(rest)? else {
            return None;
        };
        let (kind, _, from, times) = value(times)?;
        let (last, _, to, _) = value(times)?;
        let (SEQUENCE, _, subject, rest) = value(rest)? else {
            return None;
        };
        let (SEQUENCE, key, _, _) = value(rest)? else {
            return None;
        };
        Some(Self {
            serial: serial.to_vec(),
            issuer: issuer.to_vec(),
            good: (certificate_time(kind, from)?, certificate_time(last, to)?),
            name: common_name(subject),
            key: key.to_vec(),
        })
    }
}

/// The name of a person or company in a certificate.
fn common_name(mut subject: &[u8]) -> Option<String> {
    while let Some((SET, _, entry, rest)) = value(subject) {
        subject = rest;
        let (SEQUENCE, _, entry, _) = value(entry)? else {
            return None;
        };
        if let Some(named) = entry.strip_prefix(COMMON_NAME) {
            let (kind, _, name, _) = value(named)?;
            // Plain letters or UTF-8; others are rare and left out.
            return matches!(kind, 0x0c | 0x13 | 0x16)
                .then(|| String::from_utf8(name.to_vec()).ok())?;
        }
    }
    None
}

/// The minutes since the beginning of 1970.
fn minutes(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> Option<i64> {
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if is_leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=12).contains(&month)
        || !(1..=days).contains(&day)
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
    {
        return None;
    }
    // Years that begin in March have the odd day at their end.
    let (y, m) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days =
        365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + day
            - 1
            - 719_468;
    Some((days * 24 + hour) * 60 + minute)
}

/// The numbers in a text of digits, two for each, the first with `first`.
fn numbers(text: &str, first: usize) -> Option<Vec<i64>> {
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, rest) = text.split_at_checked(first)?;
    let mut out = vec![year.parse().ok()?];
    for pair in rest.as_bytes().chunks(2) {
        out.push(std::str::from_utf8(pair).ok()?.parse().ok()?);
    }
    Some(out)
}

fn certificate_time(kind: u8, text: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(text).ok()?.strip_suffix('Z')?;
    let all = numbers(text, if kind == 0x17 { 2 } else { 4 })?;
    let [year, month, day, hour, minute, ..] = all[..] else {
        return None;
    };
    let year = match kind {
        0x17 if year < 50 => 2000 + year,
        0x17 => 1900 + year,
        _ => year,
    };
    minutes(year, month, day, hour, minute)
}

/// A date and time as PDF writes it, and in minutes.
fn date(text: &str) -> Result<(String, i64), String> {
    let read = || {
        let (day, time) = text.trim().split_once(['T', ' '])?;
        let [y, m, d] = day.split('-').collect::<Vec<_>>()[..] else {
            return None;
        };
        let zone = time.find(['Z', '+', '-'])?;
        let (time, zone) = time.split_at(zone);
        let mut clock = time.split(':');
        let (h, min) = (clock.next()?, clock.next()?);
        let s = clock.next().unwrap_or("00");
        // Parts of a second have no place in a PDF.
        let (s, part) = s.split_once('.').unwrap_or((s, "0"));
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if clock.next().is_some() || y.len() != 4 || [m, d, h, min, s].iter().any(|p| p.len() != 2)
        {
            return None;
        }
        let digits = [y, m, d, h, min, s].concat();
        let all = numbers(&digits, 4)?;
        let (shift, zone) = if zone == "Z" {
            (0, "Z".to_owned())
        } else {
            let (hours, rest) = zone[1..].split_once(':')?;
            let (more, least) = (
                numbers(hours, hours.len())?[0],
                numbers(rest, rest.len())?[0],
            );
            let both = more * 60 + least;
            if zone.starts_with('Z')
                || hours.len() != 2
                || rest.len() != 2
                || least > 59
                || both > 14 * 60
            {
                return None;
            }
            let sign = &zone[..1];
            let shift = if sign == "-" { -both } else { both };
            (shift, format!("{sign}{hours}'{rest}"))
        };
        if all[5] > 59 {
            return None;
        }
        let at = minutes(all[0], all[1], all[2], all[3], all[4])? - shift;
        Some((format!("D:{digits}{zone}"), at))
    };
    read().ok_or_else(|| {
        "the time of signing has to be written as 2026-01-31T12:00:00+01:00 or with Z for UTC"
            .into()
    })
}

/// The contents of the parts of a PEM file, with their names.
fn pem(text: &str) -> Vec<(String, Option<Vec<u8>>)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((_, begun)) = rest.split_once("-----BEGIN ") {
        let Some((name, body)) = begun.split_once("-----") else {
            break;
        };
        let Some((body, after)) = body.split_once(&format!("-----END {name}-----")) else {
            break;
        };
        out.push((name.to_owned(), crate::image::base64(body)));
        rest = after;
    }
    out
}

impl Key {
    fn read(text: &str) -> Result<Self, String> {
        let unread = "the key cannot be read; it has to be an RSA key or one of the curves P-256 and P-384, as PEM (PKCS #8)";
        for (name, data) in pem(text) {
            let data = data.ok_or(unread)?;
            let rsa = match name.as_str() {
                "PRIVATE KEY" => {
                    if let Ok(key) = p256::ecdsa::SigningKey::from_pkcs8_der(&data) {
                        return Ok(Self::P256(key));
                    }
                    if let Ok(key) = p384::ecdsa::SigningKey::from_pkcs8_der(&data) {
                        return Ok(Self::P384(key));
                    }
                    rsa::PrivateKey::from_pkcs8_der(&data).map_err(|_| unread)?
                }
                "RSA PRIVATE KEY" => rsa::PrivateKey::from_pkcs1_der(&data).map_err(|_| unread)?,
                "EC PRIVATE KEY" => {
                    return Err("the key has an old form; turn it into PKCS #8, for example with \"openssl pkcs8 -topk8 -nocrypt\"".into());
                }
                "ENCRYPTED PRIVATE KEY" => {
                    return Err("the key has a password; hand it over without one, for example from \"openssl pkcs8\"".into());
                }
                _ => continue,
            };
            if !(2048..=8192).contains(&rsa.n().bit_width()) {
                return Err("an RSA key needs 2048 to 8192 bits".into());
            }
            return Ok(Self::Rsa(Box::new(rsa)));
        }
        Err(unread.into())
    }

    /// The other half, as it stands in a certificate.
    fn public(&self) -> Option<Vec<u8>> {
        let key = match self {
            Self::Rsa(key) => key.to_public_key().to_public_key_der(),
            Self::P256(key) => p256::PublicKey::from(key.verifying_key()).to_public_key_der(),
            Self::P384(key) => p384::PublicKey::from(key.verifying_key()).to_public_key_der(),
        };
        Some(key.ok()?.into_vec())
    }

    /// The names of the sum and of the kind of signature.
    fn names(&self) -> (&'static [u8], &'static [u8]) {
        match self {
            Self::Rsa(_) => (SHA_256, RSA),
            Self::P256(_) => (SHA_256, ECDSA_256),
            Self::P384(_) => (SHA_384, ECDSA_384),
        }
    }

    fn sum(&self, parts: &[&[u8]]) -> Vec<u8> {
        fn of<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut sum = D::new();
            for part in parts {
                sum.update(part);
            }
            sum.finalize().to_vec()
        }
        match self {
            Self::P384(_) => of::<Sha384>(parts),
            _ => of::<Sha256>(parts),
        }
    }

    fn sign(&self, sum: &[u8]) -> Option<Vec<u8>> {
        match self {
            Self::Rsa(key) => key.sign(rsa::Pkcs1v15Sign::new::<Sha256>(), sum).ok(),
            Self::P256(key) => {
                let signed: p256::ecdsa::Signature = key.sign_prehash(sum).ok()?;
                Some(signed.to_der().as_bytes().to_vec())
            }
            Self::P384(key) => {
                let signed: p384::ecdsa::Signature = key.sign_prehash(sum).ok()?;
                Some(signed.to_der().as_bytes().to_vec())
            }
        }
    }
}

impl Signer {
    /// Reads a key and the certificates, as PEM: that of the signer first,
    /// then those of who vouches for it.
    pub fn from_pem(key: &str, certificates: &str) -> Result<Self, String> {
        let key = Key::read(key)?;
        let mut all = Vec::new();
        for (name, data) in pem(certificates) {
            if name != "CERTIFICATE" {
                continue;
            }
            let data = data
                .filter(|d| d.len() <= MAX_CERTIFICATE && Certificate::read(d).is_some())
                .ok_or("a certificate cannot be read")?;
            all.push(data);
        }
        if all.len() > MAX_CERTIFICATES {
            return Err(format!(
                "there are more than {MAX_CERTIFICATES} certificates"
            ));
        }
        let own = all.first().and_then(|d| Certificate::read(d));
        let own = own.ok_or("there is no certificate; it is needed as PEM")?;
        if key.public().as_ref() != Some(&own.key) {
            return Err("the first certificate does not belong to the key".into());
        }
        Ok(Self {
            key,
            certificates: all,
            own,
        })
    }

    /// The name in the certificate.
    pub fn name(&self) -> Option<&str> {
        self.own.name.as_deref()
    }

    /// The signature over a sum, in the form all programs know (CMS).
    fn message(&self, sum: &[u8]) -> Option<Vec<u8>> {
        let (digest, kind) = self.key.names();
        let digest = der(SEQUENCE, &[digest]);
        let who = der(SEQUENCE, &[&self.own.issuer, &self.own.serial]);
        let about = |name: &[u8], value: &[u8]| der(SEQUENCE, &[name, &der(SET, &[value])]);
        let issuer = der(SEQUENCE, &[&der(0xa4, &[&self.own.issuer])]);
        let this = der(
            SEQUENCE,
            &[
                &der(OCTETS, &[&Sha256::digest(&self.certificates[0])]),
                &der(SEQUENCE, &[&issuer, &self.own.serial]),
            ],
        );
        let this = der(SEQUENCE, &[&der(SEQUENCE, &[&this])]);
        let signed = vec![
            about(CONTENT_TYPE, DATA),
            about(MESSAGE_DIGEST, &der(OCTETS, &[sum])),
            about(SIGNING_CERTIFICATE, &this),
        ];
        // It is signed as a set, and written with another kind.
        let signature = self
            .key
            .sign(&self.key.sum(&[&set_of(SET, signed.clone())]))?;
        let signer = der(
            SEQUENCE,
            &[
                b"\x02\x01\x01",
                &who,
                &digest,
                &set_of(0xa0, signed),
                &der(SEQUENCE, &[kind]),
                &der(OCTETS, &[&signature]),
            ],
        );
        let all = der(
            SEQUENCE,
            &[
                b"\x02\x01\x01",
                &der(SET, &[&digest]),
                &der(SEQUENCE, &[DATA]),
                &set_of(0xa0, self.certificates.clone()),
                &der(SET, &[&signer]),
            ],
        );
        Some(der(SEQUENCE, &[SIGNED_DATA, &der(0xa0, &[&all])]))
    }
}

/// The numbers of the parts in a list.
fn list(value: &[u8]) -> Vec<u32> {
    let text = String::from_utf8_lossy(value);
    text.trim_matches(['[', ']', ' ', '\n', '\r'])
        .split('R')
        .filter_map(|one| named(format!("{}R", one.trim_start()).as_bytes()))
        .collect()
}

/// The signature fields of a file: their parts, names, and whether they are
/// free.
fn fields(file: &Revision<'_>, form: &[u8]) -> Option<Vec<(u32, Vec<u8>, bool)>> {
    let all = get(form, "Fields").map(list).unwrap_or_default();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for id in all {
        // A field that is there twice is none of Medu's.
        if !seen.insert(id) {
            return None;
        }
        let Some(part) = file.part(id) else {
            continue;
        };
        if get(part, "FT") == Some(b"/Sig") {
            let name = get(part, "T").unwrap_or_default().to_vec();
            out.push((id, name, get(part, "V").is_none()));
        }
    }
    Some(out)
}

/// The first page.
fn first_page(file: &Revision<'_>, root: u32) -> Option<u32> {
    let mut at = file.leads_to(root, "Pages")?;
    let mut seen = HashSet::new();
    while seen.len() < 64 && seen.insert(at) {
        let part = file.part(at)?;
        if get(part, "Type")? == b"/Page" {
            return Some(at);
        }
        at = *list(get(part, "Kids")?).first()?;
    }
    None
}

/// Puts a field that nobody sees on the first page.
fn add_field(file: &mut Revision<'_>, root: u32, form: u32) -> Option<u32> {
    let page = first_page(file, root)?;
    if !file.is_plain(page) {
        return None;
    }
    let taken: HashSet<&[u8]> = list(get(file.part(form)?, "Fields")?)
        .into_iter()
        .filter_map(|id| get(file.part(id)?, "T"))
        .collect();
    let name = (1..=taken.len() + 1)
        .map(|n| text(&format!("Signature{n}")))
        .find(|name| !taken.contains(name.as_bytes()))?;
    // Some standards want to know how every field looks.
    let look = "<</Type/XObject/Subtype/Form/BBox[0 0 0 0]/Length 0>>\nstream\n\nendstream";
    let look = file.add(look.into());
    let id = file.add(
        format!("<</Type/Annot/Subtype/Widget/FT/Sig/T{name}/F 132/Rect[0 0 0 0]/P {page} 0 R/AP<</N {look} 0 R>>>>")
            .into_bytes(),
    );
    let part = file.part(page)?;
    // The list may be a part of its own.
    match get(part, "Annots").map(<[u8]>::to_vec) {
        Some(all) if named(&all).is_some() => {
            let at = named(&all)?;
            let inner = file.part(at)?.trim_ascii().strip_suffix(b"]")?;
            let more = [inner, format!(" {id} 0 R]").as_bytes()].concat();
            file.replace(at, more);
        }
        all => {
            let all = all.unwrap_or_else(|| b"[]".to_vec());
            let inner = all.strip_suffix(b"]")?;
            let more = [inner, format!(" {id} 0 R]").as_bytes()].concat();
            let part = set(part, "Annots", Some(&more));
            file.replace(page, part);
        }
    }
    Some(id)
}

/// Whether the end of a file says that it is encrypted.
fn is_encrypted(pdf: &[u8]) -> bool {
    let read = || {
        let end = &pdf[pdf.len().saturating_sub(64)..];
        let at = end.windows(9).rposition(|w| w == b"startxref")? + 9;
        let at = std::str::from_utf8(&end[at..]).ok()?;
        let at: usize = at.split_ascii_whitespace().next()?.parse().ok()?;
        // Medu writes such a file with a table that is a stream.
        let about = pdf.get(at..)?.get(..1024).unwrap_or(&pdf[at..]);
        let from = about.windows(2).position(|w| w == b"<<")?;
        get(&about[from..], "Encrypt")
    };
    read().is_some()
}

/// Signs a PDF that Medu wrote, and gives it back with the signature behind
/// it. It may be signed several times, by one after the other.
pub fn sign(pdf: &[u8], signer: &Signer, about: &Signing) -> Result<Vec<u8>, String> {
    use std::fmt::Write;
    let (written, at) = date(&about.date)?;
    let (from, to) = signer.own.good;
    if at < from || at > to {
        return Err("the certificate is not valid at the time of signing".into());
    }
    if pdf.len() > MAX_BYTES / 2 {
        return Err("the file is too large to be signed".into());
    }
    if is_encrypted(pdf) {
        return Err("a file that is encrypted cannot be signed".into());
    }
    let mut file = Revision::read_strictly(pdf).ok_or(FOREIGN)?;
    let root = file.catalog().ok_or(FOREIGN)?;
    if !file.is_plain(root) {
        return Err(FOREIGN.into());
    }
    let form = match file.part(root).and_then(|part| get(part, "AcroForm")) {
        Some(form) => named(form)
            .filter(|form| file.is_plain(*form))
            .ok_or(FOREIGN)?,
        None => {
            let form = file.add(b"<</Fields[]>>".to_vec());
            file.set(root, "AcroForm", &format!("{form} 0 R"))
                .ok_or(FOREIGN)?;
            form
        }
    };
    let there = fields(&file, file.part(form).ok_or(FOREIGN)?).ok_or(FOREIGN)?;
    let field = match &about.field {
        Some(name) => {
            let wanted = text(name.trim());
            let (id, _, is_free) = there
                .iter()
                .find(|(_, found, _)| found == wanted.as_bytes())
                .ok_or_else(|| {
                    let name: String = name.chars().take(60).collect();
                    format!("the file has no signature field named \"{name}\"")
                })?;
            if !is_free {
                return Err("this field is signed already".into());
            }
            *id
        }
        None => match there.iter().find(|(_, _, is_free)| *is_free) {
            Some((id, ..)) => *id,
            None => {
                let id = add_field(&mut file, root, form).ok_or(FOREIGN)?;
                let part = file.part(form).ok_or(FOREIGN)?;
                let all = get(part, "Fields").unwrap_or(b"[]");
                let inner = all.strip_suffix(b"]").ok_or(FOREIGN)?;
                let more = [inner, format!(" {id} 0 R]").as_bytes()].concat();
                let part = set(part, "Fields", Some(&more));
                file.replace(form, part);
                id
            }
        },
    };
    if !file.is_plain(field) {
        return Err(FOREIGN.into());
    }
    // It has signatures, and may only be added to.
    file.set(form, "SigFlags", "3").ok_or(FOREIGN)?;

    // How long the signature gets is known from one over nothing. Those of
    // curves differ by some bytes.
    let failed = "the signature could not be made";
    let nothing = signer.key.sum(&[]);
    let room = signer.message(&nothing).ok_or(failed)?.len() + 32;
    let mut what = String::from("<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/ETSI.CAdES.detached");
    let _ = write!(what, "/M{}", text(&written));
    for (key, value) in [
        ("Name", signer.name()),
        ("Reason", about.reason.as_deref()),
        ("Location", about.location.as_deref()),
        ("ContactInfo", about.contact.as_deref()),
    ] {
        if let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) {
            let value: String = value
                .chars()
                .filter(|c| !c.is_control())
                .take(1000)
                .collect();
            let _ = write!(what, "/{key}{}", text(&value));
        }
    }
    let range = "/ByteRange[0 ";
    let range_at = what.len() + range.len();
    // Three numbers of ten digits with a space between them.
    let _ = write!(what, "{range}{:32}]/Contents", "");
    let contents_at = what.len();
    let _ = write!(what, "<{}>>>", "0".repeat(2 * room));
    let signature = file.add(what.into_bytes());
    file.set(field, "V", &format!("{signature} 0 R"))
        .ok_or(FOREIGN)?;
    let (mut out, places) = file.behind(pdf);
    let place = *places.get(&signature).ok_or(failed)?;
    let (before, after) = (place + contents_at, place + contents_at + 2 * room + 2);
    if out.len() > MAX_BYTES {
        return Err("the file is too large to be signed".into());
    }
    let numbers = format!("{before:<10} {after:<10} {:<10}", out.len() - after);
    out[place + range_at..][..32].copy_from_slice(numbers.as_bytes());
    let sum = signer.key.sum(&[&out[..before], &out[after..]]);
    let message = signer.message(&sum).ok_or(failed)?;
    if message.len() > room {
        return Err(failed.into());
    }
    for (i, b) in message.iter().enumerate() {
        let digits = format!("{b:02X}");
        out[before + 1 + 2 * i..][..2].copy_from_slice(digits.as_bytes());
    }
    Ok(out)
}
