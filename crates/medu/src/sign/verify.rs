//! Looks at the signatures of a PDF: whether what they cover is as it was,
//! who made them, and whether that can be trusted.
//!
//! Medu never uses the network. Whom to trust, and which certificates were
//! withdrawn, is said by the caller with files. What is not known is said to
//! be not known, and does not count as good.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use super::x509::{
    Cert, Der, FOR_STATUS, FOR_TIME, Paths, Sealed, Sum, Use, extensions, is_signed,
};
use super::{
    CONTENT_TYPE, DATA, MAX_CERTIFICATE, MESSAGE_DIGEST, OCTETS, SEQUENCE, SET, SIGNED_DATA,
    SIGNING_CERTIFICATE, TIME_INFO, TIME_TOKEN, certificate_time, date, pem, value,
};

/// The most signatures that are looked at in one file.
const MAX_SIGNATURES: usize = 100;
/// The most bytes that are summed up for all of them together.
const MAX_WORK: usize = 16 << 30;
/// The most bytes of one signature with its certificates.
const MAX_MESSAGE: usize = 8 << 20;
/// The most certificates that one may hand over, and that one signature has.
const MAX_GIVEN: usize = 2000;
const MAX_WITHIN: usize = 100;
/// How many signatures of certificates are looked at for one signature, and for
/// all of a file.
const MAX_CHECKS: usize = 200;
const MAX_ALL_CHECKS: usize = 3000;
/// The most blanks between the name of a value and the value.
const MAX_BLANKS: usize = 200;
/// The largest list of withdrawn certificates.
const MAX_LIST: usize = 256 << 20;

const SIGNING_TIME: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x09\x05";
const BASIC_ANSWER: &[u8] = b"\x06\x09\x2b\x06\x01\x05\x05\x07\x30\x01\x01";
const SHA_1: &[u8] = b"\x06\x05\x2b\x0e\x03\x02\x1a";

/// Whom to trust, and what is known about certificates. All of it comes from
/// the caller.
#[derive(Debug, Clone, Default)]
pub struct Trust {
    anchors: Vec<Vec<u8>>,
    others: Vec<Vec<u8>>,
    lists: Vec<Vec<u8>>,
    answers: Vec<Vec<u8>>,
}

/// The parts of a file that is PEM or the plain form of it.
fn parts(data: &[u8], name: &str) -> Result<Vec<Vec<u8>>, String> {
    if data.first() == Some(&SEQUENCE) {
        return Ok(vec![data.to_vec()]);
    }
    let text = std::str::from_utf8(data).map_err(|_| "it is neither PEM nor DER")?;
    let mut out = Vec::new();
    for (kind, data) in pem(text) {
        if kind == name {
            out.push(data.ok_or("a part of it is damaged")?);
        }
    }
    if out.is_empty() {
        return Err(format!("there is no {name} in it"));
    }
    Ok(out)
}

impl Trust {
    /// Nobody, and nothing known.
    pub fn new() -> Self {
        Self::default()
    }

    fn certificates(&self, data: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        let all = parts(data, "CERTIFICATE")?;
        if self.anchors.len() + self.others.len() + all.len() > MAX_GIVEN {
            return Err(format!("there are more than {MAX_GIVEN} certificates"));
        }
        let is_read = |d: &Vec<u8>| d.len() <= MAX_CERTIFICATE && Cert::read(d).is_some();
        all.iter()
            .all(is_read)
            .then_some(all)
            .ok_or_else(|| "a certificate in it cannot be read".into())
    }

    /// Certificates that are trusted, and all that they vouch for, as PEM or
    /// DER: those of offices, or that of a single person.
    pub fn add_anchors(&mut self, data: &[u8]) -> Result<(), String> {
        let more = self.certificates(data)?;
        self.anchors.extend(more);
        Ok(())
    }

    /// Certificates that may be needed on the way to one that is trusted.
    pub fn add_certificates(&mut self, data: &[u8]) -> Result<(), String> {
        let more = self.certificates(data)?;
        self.others.extend(more);
        Ok(())
    }

    /// A list of certificates that were withdrawn (CRL), as PEM or DER.
    pub fn add_list(&mut self, data: &[u8]) -> Result<(), String> {
        let have: usize = self.lists.iter().map(Vec::len).sum();
        if have + data.len() > MAX_LIST {
            return Err("the lists are too large".into());
        }
        for one in parts(data, "X509 CRL")? {
            List::read(&one).ok_or("the list cannot be read")?;
            self.lists.push(one);
        }
        Ok(())
    }

    /// The answer of an office about a certificate (OCSP), as DER.
    pub fn add_answer(&mut self, data: &[u8]) -> Result<(), String> {
        if data.len() > MAX_MESSAGE || self.answers.len() >= MAX_GIVEN {
            return Err("there are too many answers, or it is too large".into());
        }
        Answer::read(data).ok_or("the answer cannot be read, or the office gave none")?;
        self.answers.push(data.to_vec());
        Ok(())
    }
}

/// What is known about whether certificates were withdrawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// None of them was, at the time that counts.
    Good,
    /// One of them was; the text says which and when.
    Withdrawn(String),
    /// It is not known for all of them; the text says why.
    Unknown(String),
}

/// What was found out about one signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// Whether it is the mark of a time service over the whole file instead of
    /// the signature of a person or a company.
    pub is_time_mark: bool,
    /// The name in the certificate.
    pub signer: String,
    /// Who gave out the certificate.
    pub issuer: String,
    /// How many bytes from the beginning of the file it covers.
    pub covers: usize,
    /// Whether nothing was added to the file after it.
    pub is_last: bool,
    /// Whether what it covers is as it was signed, or why not.
    pub intact: Result<(), String>,
    /// Whether somebody who is trusted vouches for the signer, or why not.
    pub trusted: Result<(), String>,
    /// Whether the certificates were withdrawn.
    pub status: Status,
    /// When it was signed as a trusted time service says.
    pub proven_time: Option<String>,
    /// When it was signed as the signer says, which is no proof.
    pub claimed_time: Option<String>,
    /// What else there is to say.
    pub notes: Vec<String>,
}

/// What was found out about a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// The signatures in the order in which they were made.
    pub signatures: Vec<Checked>,
    /// Whether all of them are intact, trusted and not withdrawn, and the last
    /// one covers all of the file.
    pub is_good: bool,
    /// Why not.
    pub why: Vec<String>,
}

/// Where a signature stands in a file.
struct Found {
    /// The first byte of the digits and the one behind the last.
    place: (usize, usize),
    /// The end of what it covers.
    end: usize,
}

/// The name that begins here, as it is meant: `#42` stands for `B`. Gives back
/// the bytes behind it too. `None` if it is another one than `wanted`.
fn after_name<'p>(pdf: &'p [u8], wanted: &[u8]) -> Option<&'p [u8]> {
    let mut rest = pdf.strip_prefix(b"/")?;
    for letter in wanted {
        let (is, len) = match rest {
            [b'#', a, b, ..] => {
                let digit = |d: &u8| char::from(*d).to_digit(16);
                (digit(a)? * 16 + digit(b)?, 3)
            }
            [b, ..] => (u32::from(*b), 1),
            [] => return None,
        };
        if is != u32::from(*letter) {
            return None;
        }
        rest = &rest[len..];
    }
    let ends = |b: &u8| b.is_ascii_whitespace() || b"\0()<>[]{}/%".contains(b);
    rest.first().is_none_or(ends).then_some(rest)
}

/// Looks for all that says which bytes it covers. This reads no PDF: whatever
/// is in the file, a signature counts for the bytes it names and no others.
fn find(pdf: &[u8]) -> Vec<Result<Found, usize>> {
    let mut out: Vec<Result<Found, usize>> = Vec::new();
    let mut from = 0;
    while let Some(at) = pdf[from..].iter().position(|b| *b == b'/') {
        let at = from + at;
        from = at + 1;
        let Some(rest) = after_name(&pdf[at..], b"ByteRange") else {
            continue;
        };
        let is_blank = |b: &u8| b.is_ascii_whitespace() || *b == 0;
        let start = rest.iter().position(|b| !is_blank(b));
        let rest = &rest[start.unwrap_or(rest.len())..];
        let Some(inner) = rest[..rest.len().min(120)].strip_prefix(b"[") else {
            // The numbers may stand elsewhere, which no signer does. Other
            // than that, these are only words.
            if rest
                .first()
                .is_some_and(|b| b.is_ascii_digit() || *b == b'%')
            {
                out.push(Err(at));
            }
            if out.len() > MAX_SIGNATURES {
                break;
            }
            continue;
        };
        let numbers: Option<Vec<usize>> = inner
            .iter()
            .position(|b| *b == b']')
            .and_then(|end| std::str::from_utf8(&inner[..end]).ok())
            .and_then(|t| t.split_ascii_whitespace().map(|n| n.parse().ok()).collect());
        // What cannot be read, such as the stars in a file that is prepared to
        // be signed, may be read by others, and is told.
        let numbers = numbers.unwrap_or_default();
        let found = match numbers[..] {
            [0, before, after, rest]
                if before < after
                    && pdf.get(before) == Some(&b'<')
                    && pdf.get(after - 1) == Some(&b'>')
                    && pdf[before.saturating_sub(MAX_BLANKS)..before]
                        .trim_ascii_end()
                        .ends_with(b"/Contents") =>
            {
                let end = after.checked_add(rest).filter(|e| *e <= pdf.len());
                end.map(|end| Found {
                    place: (before + 1, after - 1),
                    end,
                })
            }
            _ => None,
        };
        let is_there = |f: &Found| {
            let same = |o: &Result<Found, usize>| matches!(o, Ok(o) if o.place == f.place && o.end == f.end);
            out.iter().any(same)
        };
        match found {
            Some(f) if is_there(&f) => {}
            Some(f) => out.push(Ok(f)),
            None => out.push(Err(at)),
        }
        if out.len() > MAX_SIGNATURES {
            break;
        }
    }
    out.sort_by_key(|f| match f {
        Ok(f) => f.end,
        Err(at) => *at,
    });
    out
}

/// The time that stands beside a signature in its file (`/M`), in minutes.
fn said_beside(pdf: &[u8], found: &Found) -> Option<i64> {
    let near = [
        &pdf[found.place.1..found.end.min(found.place.1 + 1000)],
        &pdf[found.place.0.saturating_sub(1000)..found.place.0],
    ];
    near.into_iter().find_map(|near| {
        let at = near.windows(3).position(|w| w == b"/M(" || w == b"/M ")?;
        let rest = near[at + 2..].trim_ascii_start().strip_prefix(b"(D:")?;
        let digits = [rest.get(..14)?, b"Z"].concat();
        let time = certificate_time(0x18, &digits)?;
        // How far that is from UTC, such as +01'00.
        let shift = rest.get(14..20).and_then(|s| {
            let n = |s: &[u8]| std::str::from_utf8(s).ok()?.parse::<i64>().ok();
            let shift = n(&s[1..3])? * 60 + n(&s[4..6]).unwrap_or(0);
            match s[0] {
                b'+' => Some(shift),
                b'-' => Some(-shift),
                _ => None,
            }
        });
        Some(time - shift.unwrap_or(0))
    })
}

/// The message in the digits of a signature.
fn message(digits: &[u8]) -> Option<Vec<u8>> {
    if digits.len() > 2 * MAX_MESSAGE {
        return None;
    }
    let mut half = None;
    let mut out = Vec::with_capacity(digits.len() / 2);
    for c in digits.iter().filter(|c| !c.is_ascii_whitespace()) {
        let n = char::from(*c).to_digit(16)? as u8;
        match half.take() {
            Some(h) => out.push(h << 4 | n),
            None => half = Some(n),
        }
    }
    // Some programs do not say how long some parts are.
    let mut plain = Vec::with_capacity(out.len());
    let len = out.len() - definite(&out, &mut plain, 0)?.len();
    // Only empty room may follow.
    if out[len..].iter().any(|b| *b != 0) {
        return None;
    }
    Some(plain)
}

/// Writes a value with the length of each of its parts, which BER allows to
/// leave out (X.690, 8.1.3.6). Parts in which none is missing stay as they are,
/// byte by byte. Gives back what follows.
fn definite<'d>(data: &'d [u8], out: &mut Vec<u8>, depth: usize) -> Option<&'d [u8]> {
    // Zero only marks an end.
    if data.first() == Some(&0) {
        return None;
    }
    if let Some((kind, whole, inside, rest)) = value(data) {
        let mut inner = Vec::new();
        let mut left = inside;
        let mut is_read = kind & 0x20 != 0 && depth < 16;
        while is_read && !left.is_empty() {
            match definite(left, &mut inner, depth + 1) {
                Some(next) => left = next,
                None => is_read = false,
            }
        }
        if is_read && (inner != inside || kind == OCTETS | 0x20) {
            put(kind, inner, out)?;
        } else {
            out.extend_from_slice(whole);
        }
        return Some(rest);
    }
    let (&kind, rest) = data.split_first()?;
    // Only what holds other parts can end where they end.
    let mut rest = rest.strip_prefix(&[0x80]).filter(|_| kind & 0x20 != 0)?;
    if depth >= 16 {
        return None;
    }
    let mut inner = Vec::new();
    while !rest.starts_with(&[0, 0]) {
        rest = definite(rest, &mut inner, depth + 1)?;
    }
    put(kind, inner, out)?;
    Some(&rest[2..])
}

/// Writes a value that holds others. Bytes in pieces are the same bytes.
fn put(kind: u8, inner: Vec<u8>, out: &mut Vec<u8>) -> Option<()> {
    if kind != OCTETS | 0x20 {
        out.extend(super::der(kind, &[&inner]));
        return Some(());
    }
    let mut whole = Vec::with_capacity(inner.len());
    let mut pieces = Der(&inner);
    while !pieces.0.is_empty() {
        whole.extend_from_slice(pieces.take(OCTETS)?);
    }
    out.extend(super::der(OCTETS, &[&whole]));
    Some(())
}

/// Whether two numbers of certificates are the same, however many zeros some
/// program wrote before them.
fn is_same_serial(a: &[u8], b: &[u8]) -> bool {
    let short = |n: &[u8]| -> usize { n.iter().take_while(|b| **b == 0).count() };
    a[short(a)..] == b[short(b)..]
}

/// A signed message (CMS) with its one signer.
struct Message<'m> {
    /// The kind of what was signed, and that itself if it is in the message.
    kind: &'m [u8],
    content: Option<&'m [u8]>,
    certificates: Vec<Cert<'m>>,
    sum: Sum,
    /// What the signer says, as it was signed but for its kind.
    said: Option<&'m [u8]>,
    how: &'m [u8],
    signature: &'m [u8],
    /// What was added after signing.
    added: Option<&'m [u8]>,
    /// The certificate of the signer among the others.
    signer: usize,
}

impl<'m> Message<'m> {
    fn read(data: &'m [u8]) -> Result<Self, String> {
        Self::parts(data).unwrap_or_else(|| Err("it is of a kind that cannot be read".into()))
    }

    fn parts(data: &'m [u8]) -> Option<Result<Self, String>> {
        let all = Der(data).take(SEQUENCE)?.strip_prefix(SIGNED_DATA)?;
        let mut all = Der(Der(Der(all).take(0xa0)?).take(SEQUENCE)?);
        all.take(0x02)?;
        all.take(SET)?;
        let mut inner = Der(all.take(SEQUENCE)?);
        let kind = inner.skip()?;
        let content = match inner.maybe(0xa0) {
            Some(c) => Some(Der(c).take(OCTETS)?),
            None => None,
        };
        let mut certificates = Vec::new();
        if let Some(list) = all.maybe(0xa0) {
            let mut list = Der(list);
            while !list.0.is_empty() {
                // Other forms of certificates have kinds of their own.
                let one = list.skip()?;
                if one.len() > MAX_CERTIFICATE {
                    return Some(Err("it has a certificate that is too large".into()));
                }
                certificates.extend(Cert::read(one));
                if certificates.len() > MAX_WITHIN {
                    return Some(Err("it has too many certificates".into()));
                }
            }
        }
        all.maybe(0xa1);
        let mut signers = Der(all.take(SET)?);
        let mut one = Der(signers.take(SEQUENCE)?);
        if !signers.0.is_empty() {
            return Some(Err("it has several signers at once".into()));
        }
        one.take(0x02)?;
        let signer = if one.kind() == Some(0x80) {
            let name = one.take(0x80)?;
            certificates.iter().position(|c| c.key_name == Some(name))
        } else {
            let mut who = Der(one.take(SEQUENCE)?);
            let issuer = who.both(SEQUENCE)?.0;
            let serial = who.take(0x02)?;
            certificates
                .iter()
                .position(|c| c.issuer == issuer && c.serial == serial)
        };
        let Some(signer) = signer else {
            return Some(Err("it does not bring the certificate of its signer".into()));
        };
        let sum = match Sum::read(one.take(SEQUENCE)?) {
            Ok(sum) => sum,
            Err(e) => return Some(Err(e)),
        };
        let said = if one.kind() == Some(0xa0) {
            Some(one.both(0xa0)?.0)
        } else {
            None
        };
        let how = one.take(SEQUENCE)?;
        let signature = one.take(OCTETS)?;
        let added = one.maybe(0xa1);
        Some(Ok(Self {
            kind,
            content,
            certificates,
            sum,
            said,
            how,
            signature,
            added,
            signer,
        }))
    }

    fn own(&self) -> &Cert<'m> {
        &self.certificates[self.signer]
    }

    /// What the signer says under a name. `Err` if it is there more than once.
    fn says(list: &'m [u8], name: &[u8]) -> Result<Option<&'m [u8]>, String> {
        let odd = || "what the signer says cannot be read".to_owned();
        let mut list = Der(list);
        let mut found = None;
        while !list.0.is_empty() {
            let one = list.take(SEQUENCE).ok_or_else(odd)?;
            let Some(rest) = one.strip_prefix(name) else {
                continue;
            };
            let mut all = Der(Der(rest).take(SET).ok_or_else(odd)?);
            let first = all.skip().ok_or_else(odd)?;
            if found.replace(first).is_some() || !all.0.is_empty() {
                return Err(odd());
            }
        }
        Ok(found)
    }

    /// Whether this is the signature of its signer over these parts.
    fn covers(&self, parts: &[&[u8]]) -> Result<(), String> {
        let Some(said) = self.said else {
            return is_signed(
                self.own().key,
                self.how,
                Some(self.sum),
                parts,
                self.signature,
            );
        };
        let list = value(said).map(|v| v.2).unwrap_or_default();
        if Self::says(list, CONTENT_TYPE)? != Some(self.kind) {
            return Err("it is about something else than it says".into());
        }
        let sum = Self::says(list, MESSAGE_DIGEST)?.and_then(|v| Der(v).take(OCTETS));
        if sum != Some(&self.sum.of(parts)[..]) {
            return Err("what it covers was changed after it was signed".into());
        }
        // Which certificate is meant, so that none can take its place.
        if let Some(names) = Self::says(list, SIGNING_CERTIFICATE)? {
            let inner = || {
                let mut first =
                    Der(Der(Der(Der(names).take(SEQUENCE)?).take(SEQUENCE)?).take(SEQUENCE)?);
                let sum = match first.maybe(SEQUENCE) {
                    Some(kind) => Sum::read(kind).ok()?,
                    None => Sum::Sha256,
                };
                Some(first.take(OCTETS)? == sum.of(&[self.own().whole]))
            };
            if inner() != Some(true) {
                return Err("it was made with another certificate".into());
            }
        }
        // It is signed as a set, and written with another kind.
        let rest = said.get(1..).unwrap_or_default();
        is_signed(
            self.own().key,
            self.how,
            Some(self.sum),
            &[&[SET], rest],
            self.signature,
        )
    }
}

/// What a time service says: the sum it is about, and when that was there.
struct Mark<'m> {
    kind: Sum,
    sum: &'m [u8],
    time: i64,
}

impl<'m> Mark<'m> {
    fn read(content: &'m [u8]) -> Option<Self> {
        let mut all = Der(Der(content).take(SEQUENCE)?);
        all.take(0x02)?;
        all.take(0x06)?;
        let mut about = Der(all.take(SEQUENCE)?);
        let kind = Sum::read(about.take(SEQUENCE)?).ok()?;
        let sum = about.take(OCTETS)?;
        all.take(0x02)?;
        let time = all.take(0x18)?;
        let digits = [time.get(..14)?, b"Z"].concat();
        Some(Self {
            kind,
            sum,
            time: certificate_time(0x18, &digits)?,
        })
    }
}

/// Which certificates of its office a list is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part<'d> {
    All,
    /// Only those that name the place of the list, or only those of offices,
    /// or only the others.
    Some {
        place: Option<&'d [u8]>,
        offices: Option<bool>,
    },
    /// It is not known, or it is a list of changes.
    Unknown,
}

impl<'d> Part<'d> {
    /// What a list says about itself (RFC 5280, 5.2.5).
    fn read(data: &'d [u8]) -> Option<Self> {
        let mut all = Der(Der(data).take(SEQUENCE)?);
        let place = match all.maybe(0xa0) {
            // A name relative to that of the office is not read.
            Some(name) => Some(Der(name).take(0xa0)?),
            None => None,
        };
        let others = all.maybe(0x81).is_some_and(|v| v != [0]);
        let offices = all.maybe(0x82).is_some_and(|v| v != [0]);
        // Only for some reasons, for other offices too, or for something
        // else than certificates of people.
        if !all.0.is_empty() || (others && offices) {
            return None;
        }
        Some(Self::Some {
            place,
            offices: (others || offices).then_some(offices),
        })
    }

    fn has(self, cert: &Cert<'_>) -> bool {
        match self {
            Self::All => true,
            Self::Unknown => false,
            Self::Some { place, offices } => {
                let is_there = |names: &[u8]| {
                    let mut names = Der(names);
                    while let Some(name) = names.skip() {
                        if cert.lists.windows(name.len()).any(|w| w == name) {
                            return true;
                        }
                    }
                    false
                };
                offices.is_none_or(|o| o == cert.is_office()) && place.is_none_or(is_there)
            }
        }
    }
}

/// A list of withdrawn certificates.
struct List<'d> {
    sealed: Sealed<'d>,
    issuer: &'d [u8],
    from: i64,
    until: Option<i64>,
    entries: &'d [u8],
    part: Part<'d>,
}

impl<'d> List<'d> {
    fn read(data: &'d [u8]) -> Option<Self> {
        let mut all = Der(Der(data).take(SEQUENCE)?);
        let sealed = Sealed::read(&mut all)?;
        let mut inner = Der(Der(sealed.what).take(SEQUENCE)?);
        inner.maybe(0x02);
        if inner.take(SEQUENCE)? != sealed.kind {
            return None;
        }
        let issuer = inner.both(SEQUENCE)?.0;
        let from = inner.time()?;
        let until = match inner.kind() {
            Some(0x17 | 0x18) => Some(inner.time()?),
            _ => None,
        };
        let entries = inner.maybe(SEQUENCE).unwrap_or_default();
        let mut part = Part::All;
        if let Some(more) = inner.maybe(0xa0) {
            for (name, must, data) in extensions(Der(more).take(SEQUENCE)?)? {
                if name == [0x55, 0x1d, 27] {
                    // It has only the changes since another list.
                    part = Part::Unknown;
                } else if name == [0x55, 0x1d, 28] && part == Part::All {
                    part = Part::read(data).unwrap_or(Part::Unknown);
                } else if must {
                    part = Part::Unknown;
                }
            }
        }
        Some(Self {
            sealed,
            issuer,
            from,
            until,
            entries,
            part,
        })
    }

    /// Whether and when a certificate was withdrawn.
    fn withdrawn(&self, serial: &[u8]) -> ListSays {
        let odd = || "a list of withdrawn certificates is damaged".to_owned();
        let mut rest = Der(self.entries);
        let mut found = None;
        while !rest.0.is_empty() {
            let mut one = Der(rest.take(SEQUENCE).ok_or_else(odd)?);
            let is_this = is_same_serial(one.take(0x02).ok_or_else(odd)?, serial);
            let mut end = End {
                time: one.time().ok_or_else(odd)?,
                is_harmless: false,
                is_back: false,
            };
            if one.0.is_empty() {
                if is_this {
                    found.get_or_insert(end);
                }
                continue;
            }
            let more = one.take(SEQUENCE).and_then(extensions).ok_or_else(odd)?;
            for (name, must, data) in more {
                match name {
                    [0x55, 0x1d, 21] => {
                        let [reason] = Der(data).take(0x0a).ok_or_else(odd)? else {
                            return Err(odd());
                        };
                        end.because(*reason);
                    }
                    // Since when it can no longer be relied on.
                    [0x55, 0x1d, 24] => {
                        end.time = end.time.min(Der(data).time().ok_or_else(odd)?);
                    }
                    // Such as the entries of another office.
                    _ if must => {
                        return Err(
                            "a list has an entry with a rule that Medu does not know".into()
                        );
                    }
                    _ => {}
                }
            }
            if is_this {
                found.get_or_insert(end);
            }
        }
        Ok(found)
    }
}

/// Whether a list names a certificate, or why that cannot be said.
type ListSays = Result<Option<End>, String>;

/// The end of a certificate before its time.
#[derive(Debug, Clone, Copy)]
struct End {
    /// Since when it does not count, in minutes.
    time: i64,
    /// Whether the key surely stayed with its owner (RFC 3161, 4).
    is_harmless: bool,
    /// Whether it was taken off the list again.
    is_back: bool,
}

impl End {
    fn because(&mut self, reason: u8) {
        // Not said more closely, another company, replaced, no longer used.
        self.is_harmless = matches!(reason, 0 | 3 | 4 | 5);
        self.is_back = reason == 8;
    }
}

/// What an office says about single certificates.
struct Answer<'d> {
    sealed: Sealed<'d>,
    time: i64,
    entries: &'d [u8],
    certificates: Vec<Cert<'d>>,
}

impl<'d> Answer<'d> {
    fn read(data: &'d [u8]) -> Option<Self> {
        let mut all = Der(Der(data).take(SEQUENCE)?);
        // 0 says that there is an answer.
        if all.take(0x0a)? != [0] {
            return None;
        }
        let inner = Der(all.take(0xa0)?).take(SEQUENCE)?;
        let basic = Der(inner.strip_prefix(BASIC_ANSWER)?).take(OCTETS)?;
        let mut all = Der(Der(basic).take(SEQUENCE)?);
        let sealed = Sealed::read(&mut all)?;
        let mut certificates = Vec::new();
        if let Some(list) = all.maybe(0xa0) {
            let mut list = Der(Der(list).take(SEQUENCE)?);
            while !list.0.is_empty() && certificates.len() < MAX_WITHIN {
                certificates.push(Cert::read(list.skip()?)?);
            }
        }
        let mut inner = Der(Der(sealed.what).take(SEQUENCE)?);
        inner.maybe(0xa0);
        // Who answers; the signature tells it better.
        inner.skip()?;
        let time = inner.time()?;
        let entries = inner.take(SEQUENCE)?;
        if let Some(more) = inner.maybe(0xa1) {
            let all = extensions(Der(more).take(SEQUENCE)?)?;
            if all.iter().any(|(_, must, _)| *must) {
                return None;
            }
        }
        Some(Self {
            sealed,
            time,
            entries,
            certificates,
        })
    }

    /// Whether it comes from the office that gave out a certificate, or from
    /// somebody that office named for this.
    fn is_by(&self, office: &Cert<'_>, is_withdrawn: impl Fn(&Cert<'_>) -> bool) -> bool {
        self.sealed.is_by(office.key).is_ok()
            || self.certificates.iter().take(5).any(|c| {
                c.is_for(FOR_STATUS)
                    && c.good.0 <= self.time
                    && self.time <= c.good.1
                    && c.is_from(office)
                    && self.sealed.is_by(c.key).is_ok()
                    && !is_withdrawn(c)
            })
    }

    /// All it says about a certificate: from when and until when that holds,
    /// and whether the certificate was withdrawn. `None` for what it says in a
    /// way that cannot be read.
    fn about(&self, cert: &Cert<'_>, office: &Cert<'_>) -> Vec<Option<Said>> {
        use sha1::{Digest, Sha1};
        // Sums only to find the right one; it is the signature that counts.
        let bits = || {
            let mut inner = Der(Der(office.key).take(SEQUENCE)?);
            inner.skip()?;
            inner.take(0x03)?.get(1..)
        };
        let Some(bits) = bits() else {
            return Vec::new();
        };
        let mut sums: Vec<(Option<Sum>, Vec<u8>, Vec<u8>)> = Vec::new();
        let mut is_this = |which: &[u8]| -> Option<bool> {
            let mut which = Der(which);
            let kind = which.take(SEQUENCE)?;
            let (name, key) = (which.take(OCTETS)?, which.take(OCTETS)?);
            if !is_same_serial(which.take(0x02)?, cert.serial) {
                return Some(false);
            }
            let kind = match kind.starts_with(SHA_1) {
                true => None,
                false => Some(Sum::read(kind).ok()?),
            };
            if !sums.iter().any(|s| s.0 == kind) {
                let of = |data: &[u8]| match kind {
                    Some(kind) => kind.of(&[data]),
                    None => Sha1::digest(data).to_vec(),
                };
                sums.push((kind, of(office.subject), of(bits)));
            }
            Some(
                sums.iter()
                    .any(|s| s.0 == kind && s.1 == name && s.2 == key),
            )
        };
        let mut out = Vec::new();
        let mut rest = Der(self.entries);
        let mut is_open = false;
        while !rest.0.is_empty() {
            let Some(one) = rest.take(SEQUENCE) else {
                out.push(None);
                break;
            };
            let mut one = Der(one);
            match one.take(SEQUENCE).and_then(&mut is_this) {
                Some(false) => {}
                // 2 says that the office does not know it.
                Some(true) if one.kind() == Some(0x82) => is_open = true,
                Some(true) => out.push(Said::read(one)),
                // It may be about this one, or not.
                None => out.push(None),
            }
        }
        if is_open && !out.is_empty() {
            out.push(None);
        }
        out
    }
}

/// What an answer says about one certificate.
struct Said {
    from: i64,
    until: Option<i64>,
    end: Option<End>,
}

impl Said {
    fn read(mut one: Der<'_>) -> Option<Self> {
        let end = match one.kind()? {
            0x80 => {
                one.skip()?;
                None
            }
            0xa1 => {
                let mut inner = Der(one.take(0xa1)?);
                let mut end = End {
                    time: inner.time()?,
                    is_harmless: false,
                    is_back: false,
                };
                if let Some(reason) = inner.maybe(0xa0) {
                    let [reason] = Der(reason).take(0x0a)? else {
                        return None;
                    };
                    end.because(*reason);
                    end.is_back = false;
                }
                Some(end)
            }
            _ => return None,
        };
        let from = one.time()?;
        let until = match one.maybe(0xa0) {
            Some(until) => Some(Der(until).time()?),
            None => None,
        };
        let mut end = end;
        if let Some(more) = one.maybe(0xa1) {
            for (name, must, data) in extensions(Der(more).take(SEQUENCE)?)? {
                match (name, &mut end) {
                    ([0x55, 0x1d, 24], Some(end)) => {
                        end.time = end.time.min(Der(data).time()?);
                    }
                    _ if must => return None,
                    _ => {}
                }
            }
        }
        Some(Self { from, until, end })
    }
}

/// A time in minutes as people write it, in UTC.
pub(super) fn written(time: i64) -> String {
    let (days, rest) = (time.div_euclid(1440), time.rem_euclid(1440));
    // The days since March 1st of the year 0, in cycles of 400 years.
    let z = days + 719_468;
    let (era, day) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let m = (5 * day + 2) / 153;
    let d = day - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{d:02}T{:02}:{:02}Z",
        rest / 60,
        rest % 60
    )
}

/// What all signatures are looked at with.
struct Judge<'t> {
    anchors: Vec<Cert<'t>>,
    others: Vec<Cert<'t>>,
    lists: Vec<List<'t>>,
    answers: Vec<Answer<'t>>,
    now: i64,
    /// Which lists were found to come from which key. Lists can be large, and
    /// a file can have many signatures.
    known: RefCell<Vec<(usize, Vec<u8>, bool)>>,
    /// What lists say about which serial number.
    looked: RefCell<HashMap<(usize, Vec<u8>), ListSays>>,
    /// How many signatures of certificates may still be looked at.
    left: Cell<usize>,
}

impl<'t> Judge<'t> {
    fn is_by(&self, number: usize, list: &List<'_>, office: &Cert<'_>) -> bool {
        let mut known = self.known.borrow_mut();
        if let Some(k) = known.iter().find(|k| k.0 == number && k.1 == office.key) {
            return k.2;
        }
        let is_so = list.sealed.is_by(office.key).is_ok();
        known.push((number, office.key.to_vec(), is_so));
        is_so
    }

    /// What a list says about a serial number.
    fn withdrawn(&self, number: usize, list: &List<'_>, serial: &[u8]) -> ListSays {
        let mut looked = self.looked.borrow_mut();
        let found = looked.entry((number, serial.to_vec()));
        found.or_insert_with(|| list.withdrawn(serial)).clone()
    }

    /// Whether somebody who is trusted vouches for a certificate, and whether
    /// one on the way was withdrawn.
    fn way(&self, message: &Message<'t>, time: i64, wanted: Use) -> Result<Status, String> {
        if self.anchors.is_empty() {
            return Err("nobody was named whom to trust".into());
        }
        let mut others = message.certificates.clone();
        others.extend(self.others.iter().cloned());
        let before = MAX_CHECKS.min(self.left.get());
        let mut paths = Paths {
            anchors: &self.anchors,
            others: &others,
            time,
            wanted,
            left: before,
        };
        let way = paths.find(message.own());
        let above = way.as_ref().ok().and_then(|way| paths.above(way.last()?));
        self.left
            .set(self.left.get().saturating_sub(before - paths.left));
        let way = way?;
        let mut unknown = None;
        let mut note = |status: Status| match status {
            Status::Good => None,
            Status::Unknown(why) => {
                unknown.get_or_insert(why);
                None
            }
            withdrawn => Some(withdrawn),
        };
        for two in way.windows(2) {
            if let Some(withdrawn) = note(self.status(&two[0], &two[1], time, wanted)) {
                return Ok(withdrawn);
            }
        }
        // The one that is trusted can have been withdrawn too. An office at the
        // very top can only say so itself, and need not.
        if let Some(last) = way.last() {
            let status = if last.subject == last.issuer {
                match self.status(last, last, time, wanted) {
                    Status::Unknown(_) => Status::Good,
                    known => known,
                }
            } else if let Some(above) = above {
                self.status(last, &above, time, wanted)
            } else {
                Status::Unknown(format!(
                    "the certificate of {} is missing, without which nobody can tell whether that of {} was withdrawn",
                    super::x509::shown(last.issuer),
                    last.name()
                ))
            };
            if let Some(withdrawn) = note(status) {
                return Ok(withdrawn);
            }
        }
        Ok(unknown.map_or(Status::Good, Status::Unknown))
    }

    /// Whether a list of this office says that a certificate, which answers for
    /// it, was withdrawn at some time.
    fn is_listed(&self, cert: &Cert<'_>, office: &Cert<'_>) -> bool {
        self.lists.iter().enumerate().any(|(i, list)| {
            list.issuer == cert.issuer
                && office.may(6)
                && self.is_by(i, list, office)
                && !matches!(self.withdrawn(i, list, cert.serial), Ok(None))
        })
    }

    /// Whether a certificate was withdrawn at a time.
    fn status(&self, cert: &Cert<'_>, office: &Cert<'_>, time: i64, wanted: Use) -> Status {
        let name = cert.name();
        let why = RefCell::new(format!(
            "nothing was handed over that says whether the certificate of {name} was withdrawn"
        ));
        let mut is_good = false;
        // What is listed in a way that cannot be read is not good, whatever
        // else is said.
        let mut is_odd = false;
        let ended = |end: Option<End>| {
            let end = end.filter(|e| !e.is_back)?;
            if end.time <= time {
                return Some(Status::Withdrawn(format!(
                    "the certificate of {name} was withdrawn at {}",
                    written(end.time)
                )));
            }
            // Whoever has the key of a time service can write any time.
            (wanted == Use::Time && !end.is_harmless).then(|| {
                Status::Withdrawn(format!(
                    "the certificate of {name} was withdrawn at {}, and nothing says that its key was safe before",
                    written(end.time)
                ))
            })
        };
        let mut weigh = |from: i64, until: Option<i64>| {
            if from > self.now + 5 {
                why.replace("a list or an answer is from the future".into());
            } else if until.unwrap_or(from + 1440) < time {
                why.replace(format!(
                    "what is known about the certificate of {name} is from {}, before the time that counts",
                    written(from)
                ));
            } else if from > cert.good.1 {
                // Lists leave out what has expired.
                why.replace(format!(
                    "what is known is from a time when the certificate of {name} had expired"
                ));
            } else {
                is_good = true;
            }
        };
        for (i, list) in self.lists.iter().enumerate() {
            if list.issuer != cert.issuer {
                continue;
            }
            if !office.may(6) || !self.is_by(i, list, office) {
                why.replace("a list does not come from the office it names".into());
                continue;
            }
            let end = match self.withdrawn(i, list, cert.serial) {
                Ok(end) => end,
                Err(e) => {
                    is_odd = true;
                    why.replace(e);
                    continue;
                }
            };
            // Also a list of changes can tell that it was withdrawn.
            if let Some(bad) = ended(end) {
                return bad;
            }
            if list.part.has(cert) {
                weigh(list.from, list.until);
            } else if !is_odd {
                why.replace(format!(
                    "the list that was handed over is not about the certificate of {name}"
                ));
            }
        }
        for answer in &self.answers {
            let said = answer.about(cert, office);
            if said.is_empty() || !answer.is_by(office, |c| self.is_listed(c, office)) {
                continue;
            }
            for said in said {
                let Some(said) = said else {
                    is_odd = true;
                    why.replace("an answer of an office says something that cannot be read".into());
                    continue;
                };
                if let Some(bad) = ended(said.end) {
                    return bad;
                }
                weigh(said.from, said.until);
            }
        }
        if is_good && !is_odd {
            Status::Good
        } else {
            Status::Unknown(why.into_inner())
        }
    }

    /// The time that a service put on a signature, if the service is trusted.
    fn time(&self, message: &Message<'t>, token: &'t [u8]) -> Result<(i64, Status), String> {
        let mark = Message::read(token)?;
        let time = self.mark(&mark, |m| m.kind.of(&[message.signature]) == m.sum)?;
        match self.way(&mark, time, Use::Time)? {
            Status::Withdrawn(why) => Err(why),
            status => Ok((time, status)),
        }
    }

    /// Whether a mark is whole and made by a time service.
    fn mark(&self, message: &Message<'t>, fits: impl Fn(&Mark) -> bool) -> Result<i64, String> {
        let content = message.content.unwrap_or_default();
        let mark = (message.kind == TIME_INFO)
            .then(|| Mark::read(content))
            .flatten()
            .ok_or("it cannot be read")?;
        if !fits(&mark) {
            return Err("it belongs to something else".into());
        }
        message.covers(&[content])?;
        if !message.own().is_for(FOR_TIME) {
            return Err("it was not made by a time service".into());
        }
        if mark.time > self.now + 5 {
            return Err("it is from the future".into());
        }
        Ok(mark.time)
    }

    fn check(&self, data: &'t [u8], covered: &[&[u8]]) -> Result<Checked, String> {
        let message = Message::read(data)?;
        let is_time_mark = message.kind == TIME_INFO;
        let own = message.own();
        let mut notes = Vec::new();
        let mut proven = None;
        let intact = if is_time_mark {
            let time = self.mark(&message, |m| m.kind.of(covered) == m.sum);
            time.map(|t| proven = Some(t))
        } else if message.kind != DATA || message.content.is_some() {
            Err("it is about something else than the file".into())
        } else {
            message.covers(covered)
        };
        let mut claimed = None;
        if let Some(said) = message.said {
            let list = value(said).map(|v| v.2).unwrap_or_default();
            let time = Message::says(list, SIGNING_TIME).ok().flatten();
            claimed = time.and_then(|t| Der(t).time());
        }
        let mut of_time = Status::Good;
        if let Some(added) = message.added
            && let Some(token) = Message::says(added, TIME_TOKEN).transpose()
        {
            match token.and_then(|token| self.time(&message, token)) {
                Ok((time, known)) => {
                    proven = Some(time);
                    of_time = known;
                }
                Err(why) => notes.push(format!("the time in it does not count: {why}")),
            }
        }
        // Without a proof of the time, only what holds now counts.
        let time = proven.unwrap_or(self.now);
        let wanted = if is_time_mark {
            Use::Time
        } else {
            Use::Documents
        };
        let (trusted, status) = match self.way(&message, time, wanted) {
            Ok(status) => (
                match wanted {
                    Use::Time => Ok(()),
                    Use::Documents => own.is_for_documents(),
                },
                status,
            ),
            Err(why) => (Err(why), Status::Unknown("this was not looked at".into())),
        };
        // The time is worth as much as what is known about its service.
        let status = match status {
            Status::Good => of_time,
            other => other,
        };
        if is_time_mark && trusted.is_err() {
            proven = None;
        }
        Ok(Checked {
            is_time_mark,
            signer: own.name(),
            issuer: super::x509::shown(own.issuer),
            covers: 0,
            is_last: false,
            intact,
            trusted,
            status,
            proven_time: proven.map(written),
            claimed_time: claimed.map(written),
            notes,
        })
    }
}

/// Notes at each signature how much was added after it, and who signed that.
fn tell_what_was_added(all: &mut [Checked], len: usize) {
    for i in 0..all.len() {
        let one = &all[i];
        if one.is_last || one.covers == 0 {
            continue;
        }
        let mut by: Vec<&str> = Vec::new();
        for later in &all[i + 1..] {
            let counts = !later.is_time_mark && later.intact.is_ok() && later.covers > one.covers;
            if counts && !by.contains(&&*later.signer) {
                by.push(&later.signer);
            }
        }
        let more = len - one.covers;
        let note = match by[..] {
            [] => format!("{more} bytes were added after it, which nobody signed"),
            _ => format!(
                "{more} bytes were added after it, for which only {} can vouch",
                by.join(" and ")
            ),
        };
        all[i].notes.push(note);
    }
}

/// Their form was looked at when they were handed over.
fn certs(all: &[Vec<u8>]) -> Vec<Cert<'_>> {
    all.iter().filter_map(|d| Cert::read(d)).collect()
}

/// Looks at all signatures of a file, also one that Medu did not write. `now`
/// is the time of the one who asks, such as `2026-01-31T12:00:00Z`.
pub fn verify(pdf: &[u8], trust: &Trust, now: &str) -> Result<Verdict, String> {
    let now = date(now)
        .map_err(|_| "the time has to be written as 2026-01-31T12:00:00+01:00 or with Z for UTC")?
        .1;
    if !pdf.starts_with(b"%PDF-") {
        return Err("this is not a PDF file".into());
    }
    let found = find(pdf);
    if found.len() > MAX_SIGNATURES {
        return Err(format!(
            "the file has more than {MAX_SIGNATURES} signatures"
        ));
    }
    // Several may name the same digits.
    let mut messages: HashMap<(usize, usize), Option<Vec<u8>>> = HashMap::new();
    for f in found.iter().flatten() {
        let read = || message(&pdf[f.place.0..f.place.1]);
        messages.entry(f.place).or_insert_with(read);
    }
    let judge = Judge {
        anchors: certs(&trust.anchors),
        others: certs(&trust.others),
        lists: trust.lists.iter().filter_map(|d| List::read(d)).collect(),
        answers: trust
            .answers
            .iter()
            .filter_map(|d| Answer::read(d))
            .collect(),
        now,
        known: RefCell::default(),
        looked: RefCell::default(),
        left: Cell::new(MAX_ALL_CHECKS),
    };
    let mut left = MAX_WORK;
    let mut signatures = Vec::new();
    for found in &found {
        let unread = |covers: usize, why: &str| Checked {
            is_time_mark: false,
            signer: "(not known)".into(),
            issuer: "(not known)".into(),
            covers,
            is_last: false,
            intact: Err(why.into()),
            trusted: Err("the signature cannot be read".into()),
            status: Status::Unknown("the signature cannot be read".into()),
            proven_time: None,
            claimed_time: None,
            notes: Vec::new(),
        };
        let data = found.as_ref().ok().and_then(|f| messages.get(&f.place));
        let data = data.and_then(Option::as_ref);
        let mut one = match (found, data) {
            (Ok(f), Some(data)) => {
                // The message itself is summed up for several reasons.
                left = left
                    .checked_sub(f.end + 5 * data.len())
                    .ok_or("the file has too many large signatures")?;
                let covered = [&pdf[..f.place.0 - 1], &pdf[f.place.1 + 1..f.end]];
                let mut one = judge
                    .check(data, &covered)
                    .unwrap_or_else(|why| unread(f.end, &why));
                one.covers = f.end;
                if one.claimed_time.is_none() && !one.is_time_mark {
                    one.claimed_time = said_beside(pdf, f).map(written);
                }
                one
            }
            (Ok(f), None) => unread(f.end, "it cannot be read"),
            (Err(_), _) => unread(0, "it does not say properly which bytes it covers"),
        };
        // The end of the last line may be missing in what it names.
        one.is_last = one.covers > 0
            && pdf[one.covers..].iter().all(|b| matches!(b, b'\r' | b'\n'))
            && pdf.len() - one.covers <= 2;
        signatures.push(one);
        if judge.left.get() == 0 {
            return Err("the file has too many certificates".into());
        }
    }
    tell_what_was_added(&mut signatures, pdf.len());
    let mut why = Vec::new();
    if signatures.is_empty() {
        why.push("the file has no signature".to_owned());
    } else if signatures.iter().all(|s| s.is_time_mark) {
        why.push("the file has only the mark of a time service, and nobody signed it".to_owned());
    } else if !signatures.iter().any(|s| s.is_last && !s.is_time_mark) {
        // The mark of a time service does not help: it is given to any file.
        why.push(
            "the file was added to after the last signature, and nobody signed what was added"
                .to_owned(),
        );
    }
    let asked = !(trust.lists.is_empty() && trust.answers.is_empty());
    for (i, one) in signatures.iter().enumerate() {
        let mut say = |what: &str| why.push(format!("signature {}: {what}", i + 1));
        if let Err(e) = &one.intact {
            say(e);
        }
        if let Err(e) = &one.trusted {
            say(e);
        }
        match &one.status {
            Status::Good => {}
            Status::Withdrawn(e) => say(e),
            // Who hands over lists wants to know it for all.
            Status::Unknown(e) if asked && one.trusted.is_ok() => say(e),
            Status::Unknown(_) => {}
        }
    }
    Ok(Verdict {
        is_good: why.is_empty(),
        signatures,
        why,
    })
}

impl Verdict {
    /// The bytes that a signature covers, counted from 1, with the signature
    /// itself: the file as its signer had it.
    pub fn signed<'p>(&self, pdf: &'p [u8], number: usize) -> Option<&'p [u8]> {
        let one = self.signatures.get(number.checked_sub(1)?)?;
        pdf.get(..one.covers).filter(|p| !p.is_empty())
    }
}
