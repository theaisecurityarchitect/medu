//! Certificates, and who vouches for whom (a part of RFC 5280).
//!
//! What is not understood is not trusted: a certificate with a rule that has
//! to be kept and is not known here counts as no good.

use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::pkcs8::DecodePublicKey;
use rsa::traits::PublicKeyParts;
use sha2::{Digest, Sha256, Sha384, Sha512};

use super::{OCTETS, RSA, SEQUENCE, SHA_256, SHA_384, certificate_time, common_name, value};

const BITS: u8 = 0x03;
const SHA_512: &[u8] = b"\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x03";
const RSA_KEY: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01";
const RSA_PSS: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0a";
const RSA_WITH: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01";
const ECDSA_WITH: &[u8] = b"\x06\x08\x2a\x86\x48\xce\x3d\x04\x03";
const MGF1: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01\x08";
const P256: &[u8] = b"\x06\x08\x2a\x86\x48\xce\x3d\x03\x01\x07";
const P384: &[u8] = b"\x06\x05\x2b\x81\x04\x00\x22";

/// The purposes a certificate may be limited to, behind `2b 06 01 05 05 07 03`.
pub const FOR_TIME: u8 = 8;
pub const FOR_STATUS: u8 = 9;
/// The name for all purposes.
const ANY: &[u8] = &[0x55, 0x1d, 37, 0];

/// What a signature is for, which all on the way to it have to be meant for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Documents,
    Time,
}

/// Reads values one after the other.
pub struct Der<'d>(pub &'d [u8]);

impl<'d> Der<'d> {
    /// The kind of the next value.
    pub fn kind(&self) -> Option<u8> {
        self.0.first().copied()
    }

    /// The next value whole and its content, if it is of this kind.
    pub fn both(&mut self, kind: u8) -> Option<(&'d [u8], &'d [u8])> {
        let (found, whole, inner, rest) = value(self.0)?;
        if found != kind {
            return None;
        }
        self.0 = rest;
        Some((whole, inner))
    }

    /// The content of the next value, if it is of this kind.
    pub fn take(&mut self, kind: u8) -> Option<&'d [u8]> {
        self.both(kind).map(|v| v.1)
    }

    /// The same for one that may be missing.
    pub fn maybe(&mut self, kind: u8) -> Option<&'d [u8]> {
        if self.kind() == Some(kind) {
            self.take(kind)
        } else {
            None
        }
    }

    /// Passes over the next value.
    pub fn skip(&mut self) -> Option<&'d [u8]> {
        let (_, whole, _, rest) = value(self.0)?;
        self.0 = rest;
        Some(whole)
    }

    /// The time that comes next, in minutes.
    pub fn time(&mut self) -> Option<i64> {
        let kind = self.kind()?;
        if !matches!(kind, 0x17 | 0x18) {
            return None;
        }
        certificate_time(kind, self.take(kind)?)
    }
}

/// How a sum is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sum {
    Sha256,
    Sha384,
    Sha512,
}

impl Sum {
    /// The kind that an entry with a name and maybe nothing else says.
    pub fn read(kind: &[u8]) -> Result<Self, String> {
        [
            (SHA_256, Self::Sha256),
            (SHA_384, Self::Sha384),
            (SHA_512, Self::Sha512),
        ]
        .into_iter()
        .find(|(name, _)| matches!(kind.strip_prefix(*name), Some([] | [5, 0])))
        .map(|f| f.1)
        .ok_or_else(|| "its kind of sum is too weak or not known".into())
    }

    pub fn of(self, parts: &[&[u8]]) -> Vec<u8> {
        fn sum<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut sum = D::new();
            for part in parts {
                sum.update(part);
            }
            sum.finalize().to_vec()
        }
        match self {
            Self::Sha256 => sum::<Sha256>(parts),
            Self::Sha384 => sum::<Sha384>(parts),
            Self::Sha512 => sum::<Sha512>(parts),
        }
    }
}

/// How a signature was made.
enum How {
    Rsa(Sum),
    /// With the length of the salt.
    Pss(Sum, usize),
    Curve(Sum),
}

impl How {
    /// `sum` is the one that a message names apart from the kind.
    fn read(kind: &[u8], sum: Option<Sum>) -> Result<Self, String> {
        let unknown = || "its kind of signature is too weak or not known".to_owned();
        let of = |last: u8| match last {
            2 => Some(Sum::Sha256),
            3 => Some(Sum::Sha384),
            4 => Some(Sum::Sha512),
            _ => None,
        };
        if kind == RSA || kind == RSA_KEY {
            return sum.map(Self::Rsa).ok_or_else(unknown);
        }
        if let Some(rest) = kind.strip_prefix(RSA_PSS) {
            return Self::pss(rest).ok_or_else(unknown);
        }
        if let Some([last, 5, 0] | [last]) = kind.strip_prefix(RSA_WITH) {
            // 11, 12 and 13 are RSA with the sums of 256, 384 and 512 bits.
            return last
                .checked_sub(9)
                .and_then(of)
                .map(Self::Rsa)
                .ok_or_else(unknown);
        }
        if let Some([last] | [last, 5, 0]) = kind.strip_prefix(ECDSA_WITH) {
            return of(*last).map(Self::Curve).ok_or_else(unknown);
        }
        Err(unknown())
    }

    fn pss(rest: &[u8]) -> Option<Self> {
        let mut all = Der(Der(rest).take(SEQUENCE)?);
        // What is left out stands for the weak sum of old.
        let sum = Sum::read(Der(all.take(0xa0)?).take(SEQUENCE)?).ok()?;
        let mask = Der(all.take(0xa1)?).take(SEQUENCE)?;
        let inner = Der(mask.strip_prefix(MGF1)?).take(SEQUENCE)?;
        if Sum::read(inner).ok()? != sum {
            return None;
        }
        let salt = match all.maybe(0xa2) {
            Some(salt) => match Der(salt).take(0x02)? {
                [n @ 0..0x80] => usize::from(*n),
                _ => return None,
            },
            None => 20,
        };
        all.0.is_empty().then_some(Self::Pss(sum, salt))
    }
}

/// Whether a key for PSS alone may be used with this sum.
fn is_meant(named: &[u8], sum: Sum) -> bool {
    match named.strip_prefix(RSA_PSS) {
        Some([]) => true,
        Some(rest) => matches!(How::pss(rest), Some(How::Pss(own, _)) if own == sum),
        None => false,
    }
}

/// Whether a key signed something. The key is written as in a certificate.
pub fn is_signed(
    key: &[u8],
    kind: &[u8],
    sum: Option<Sum>,
    parts: &[&[u8]],
    signature: &[u8],
) -> Result<(), String> {
    let how = How::read(kind, sum)?;
    let wrong = || "the signature does not fit".to_owned();
    let unread = || "its key is of a kind that is not read".to_owned();
    let named = Der(key).take(SEQUENCE).and_then(|k| Der(k).take(SEQUENCE));
    let named = named.ok_or_else(unread)?;
    // A key may be kept to the newer kind of signature.
    let is_rsa = named.starts_with(RSA_KEY)
        || named.starts_with(RSA_PSS) && matches!(&how, How::Pss(sum, _) if is_meant(named, *sum));
    match how {
        How::Rsa(sum) | How::Pss(sum, _) if is_rsa => {
            if key.len() > 4096 {
                return Err(unread());
            }
            let mut inner = Der(Der(key).take(SEQUENCE).ok_or_else(unread)?);
            inner.skip();
            let bits = inner.take(BITS).and_then(|b| b.strip_prefix(&[0]));
            let key = rsa::PublicKey::from_pkcs1_der(bits.ok_or_else(unread)?);
            let key = key.map_err(|_| unread())?;
            if !(2048..=8192).contains(&key.n().bit_width()) {
                return Err("its key is too short or too long".into());
            }
            let digest = sum.of(parts);
            let done = match (how, sum) {
                (How::Pss(_, n), Sum::Sha256) => {
                    key.verify(rsa::Pss::<Sha256>::new_with_salt(n), &digest, signature)
                }
                (How::Pss(_, n), Sum::Sha384) => {
                    key.verify(rsa::Pss::<Sha384>::new_with_salt(n), &digest, signature)
                }
                (How::Pss(_, n), Sum::Sha512) => {
                    key.verify(rsa::Pss::<Sha512>::new_with_salt(n), &digest, signature)
                }
                (_, Sum::Sha256) => {
                    key.verify(rsa::Pkcs1v15Sign::new::<Sha256>(), &digest, signature)
                }
                (_, Sum::Sha384) => {
                    key.verify(rsa::Pkcs1v15Sign::new::<Sha384>(), &digest, signature)
                }
                (_, Sum::Sha512) => {
                    key.verify(rsa::Pkcs1v15Sign::new::<Sha512>(), &digest, signature)
                }
            };
            done.map_err(|_| wrong())
        }
        How::Curve(sum) if named.ends_with(P256) => {
            use p256::ecdsa::signature::hazmat::PrehashVerifier;
            let key = p256::PublicKey::from_public_key_der(key).map_err(|_| unread())?;
            let signature = p256::ecdsa::Signature::from_der(signature).map_err(|_| wrong())?;
            p256::ecdsa::VerifyingKey::from(key)
                .verify_prehash(&sum.of(parts), &signature)
                .map_err(|_| wrong())
        }
        How::Curve(sum) if named.ends_with(P384) => {
            use p384::ecdsa::signature::hazmat::PrehashVerifier;
            let key = p384::PublicKey::from_public_key_der(key).map_err(|_| unread())?;
            let signature = p384::ecdsa::Signature::from_der(signature).map_err(|_| wrong())?;
            p384::ecdsa::VerifyingKey::from(key)
                .verify_prehash(&sum.of(parts), &signature)
                .map_err(|_| wrong())
        }
        _ => Err(unread()),
    }
}

/// Something that was signed: what, how and the signature itself.
#[derive(Debug, Clone)]
pub struct Sealed<'d> {
    pub what: &'d [u8],
    pub kind: &'d [u8],
    pub signature: &'d [u8],
}

impl<'d> Sealed<'d> {
    /// Reads the form that certificates, lists and answers share, and gives
    /// back what follows in it.
    pub fn read(all: &mut Der<'d>) -> Option<Self> {
        let what = all.skip()?;
        let kind = all.take(SEQUENCE)?;
        let signature = all.take(BITS)?.strip_prefix(&[0])?;
        Some(Self {
            what,
            kind,
            signature,
        })
    }

    pub fn is_by(&self, key: &[u8]) -> Result<(), String> {
        is_signed(key, self.kind, None, &[self.what], self.signature)
    }
}

/// A certificate.
#[derive(Debug, Clone)]
pub struct Cert<'d> {
    pub whole: &'d [u8],
    sealed: Sealed<'d>,
    pub serial: &'d [u8],
    pub issuer: &'d [u8],
    pub subject: &'d [u8],
    pub key: &'d [u8],
    /// From when until when it is good, in minutes.
    pub good: (i64, i64),
    /// Whether it may vouch for others, and over how many steps.
    office: Option<Option<u8>>,
    /// What its key may be used for, bit by bit.
    usage: Option<[u8; 2]>,
    /// What it may be used for, and whether this has to be kept.
    purposes: Option<Vec<&'d [u8]>>,
    /// The name of its key.
    pub key_name: Option<&'d [u8]>,
    /// Where the lists stand that would name it.
    pub lists: &'d [u8],
    /// Whether it has a rule that is not known here.
    is_odd: bool,
}

impl<'d> Cert<'d> {
    pub fn read(data: &'d [u8]) -> Option<Self> {
        let (whole, all) = Der(data).both(SEQUENCE)?;
        let mut all = Der(all);
        let sealed = Sealed::read(&mut all)?;
        if !all.0.is_empty() {
            return None;
        }
        let mut inner = Der(Der(sealed.what).take(SEQUENCE)?);
        inner.maybe(0xa0);
        let serial = inner.take(0x02)?;
        // It says twice how it was signed, and has to say the same.
        if inner.take(SEQUENCE)? != sealed.kind {
            return None;
        }
        let issuer = inner.both(SEQUENCE)?.0;
        let mut times = Der(inner.take(SEQUENCE)?);
        let good = (times.time()?, times.time()?);
        let subject = inner.both(SEQUENCE)?.0;
        let key = inner.both(SEQUENCE)?.0;
        inner.maybe(0x81);
        inner.maybe(0x82);
        let mut cert = Self {
            whole,
            sealed,
            serial,
            issuer,
            subject,
            key,
            good,
            office: None,
            usage: None,
            purposes: None,
            key_name: None,
            lists: &[],
            is_odd: false,
        };
        if let Some(more) = inner.maybe(0xa3) {
            let mut seen = Vec::new();
            for (name, must, data) in extensions(Der(more).take(SEQUENCE)?)? {
                if seen.contains(&name) {
                    return None;
                }
                seen.push(name);
                cert.extend(name, must, data)?;
            }
        }
        Some(cert)
    }

    fn extend(&mut self, name: &'d [u8], must: bool, data: &'d [u8]) -> Option<()> {
        match name {
            [0x55, 0x1d, 19] => {
                let mut inner = Der(Der(data).take(SEQUENCE)?);
                let is_office = inner.maybe(0x01).is_some_and(|v| v != [0]);
                let steps = match inner.maybe(0x02) {
                    None => None,
                    Some([n @ 0..0x80]) => Some(*n),
                    Some(_) => Some(0x7f),
                };
                self.office = is_office.then_some(steps);
            }
            [0x55, 0x1d, 15] => {
                let bits = Der(data).take(BITS)?.get(1..)?;
                let at = |i: usize| bits.get(i).copied().unwrap_or(0);
                self.usage = Some([at(0), at(1)]);
            }
            [0x55, 0x1d, 37] => {
                let mut inner = Der(Der(data).take(SEQUENCE)?);
                let mut all = Vec::new();
                while !inner.0.is_empty() {
                    all.push(inner.take(0x06)?);
                }
                self.purposes = Some(all);
            }
            [0x55, 0x1d, 14] => self.key_name = Der(data).take(OCTETS),
            [0x55, 0x1d, 31] => self.lists = data,
            // Other names, and under which rules it was given out.
            [0x55, 0x1d, 17 | 32] => {}
            // For which names an office may vouch. It is not looked at, so it
            // is told, also if the certificate leaves that open.
            [0x55, 0x1d, 30] => self.is_odd = true,
            _ => self.is_odd |= must,
        }
        Some(())
    }

    /// The name of a person, a company or an office.
    pub fn name(&self) -> String {
        shown(self.subject)
    }

    /// Whether it is that of an office.
    pub fn is_office(&self) -> bool {
        self.office.is_some()
    }

    /// Whether the key may be used for this; the first bit is 0.
    pub fn may(&self, bit: usize) -> bool {
        self.usage
            .is_none_or(|u| u[bit / 8] & (0x80 >> (bit % 8)) != 0)
    }

    /// Whether it is meant for one of the purposes that all know by number.
    pub fn is_for(&self, purpose: u8) -> bool {
        self.purposes
            .as_ref()
            .is_some_and(|all| all.iter().any(|p| *p == [0x2b, 6, 1, 5, 5, 7, 3, purpose]))
    }

    /// Whether documents may be signed with it.
    pub fn is_for_documents(&self) -> Result<(), String> {
        if !self.may(0) && !self.may(1) {
            return Err("its key is not meant for signatures".into());
        }
        let Some(purposes) = &self.purposes else {
            return Ok(());
        };
        self.mean_documents(purposes)
            .then_some(())
            .ok_or_else(|| "it is meant for something else than documents".into())
    }

    /// Whether one of the purposes is for documents.
    fn mean_documents(&self, purposes: &[&[u8]]) -> bool {
        // Documents after Adobe and Microsoft.
        const MORE: [&[u8]; 2] = [
            &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x2f, 1, 1, 5],
            &[0x2b, 6, 1, 4, 1, 0x82, 0x37, 10, 3, 12],
        ];
        // For mail and for documents. Those for the web name neither.
        self.is_for(4) || self.is_for(36) || purposes.iter().any(|p| *p == ANY || MORE.contains(p))
    }

    /// Whether an office may vouch for those that do this. Most offices do not
    /// say for what they are.
    fn may_vouch_for(&self, wanted: Use) -> bool {
        self.purposes.as_ref().is_none_or(|all| match wanted {
            Use::Documents => self.mean_documents(all),
            Use::Time => self.is_for(FOR_TIME) || all.contains(&ANY),
        })
    }

    fn is_good_at(&self, time: i64) -> Result<(), String> {
        if time < self.good.0 {
            return Err(format!(
                "the certificate of {} was not valid yet",
                self.name()
            ));
        }
        if time > self.good.1 {
            return Err(format!("the certificate of {} had expired", self.name()));
        }
        if self.is_odd {
            return Err(format!(
                "the certificate of {} has a rule that Medu does not know",
                self.name()
            ));
        }
        Ok(())
    }
}

/// An extension of a certificate, a list or an answer: the name, whether it has
/// to be understood, and the content.
type Extension<'d> = (&'d [u8], bool, &'d [u8]);

pub fn extensions(list: &[u8]) -> Option<Vec<Extension<'_>>> {
    let mut list = Der(list);
    let mut out = Vec::new();
    while !list.0.is_empty() {
        let mut one = Der(list.take(SEQUENCE)?);
        let name = one.take(0x06)?;
        let must = one.maybe(0x01).is_some_and(|v| v != [0]);
        out.push((name, must, one.take(OCTETS)?));
        if out.len() > 100 {
            return None;
        }
    }
    Some(out)
}

/// What to call the one a name stands for.
pub fn shown(name: &[u8]) -> String {
    let inner = Der(name).take(SEQUENCE).unwrap_or_default();
    let found = common_name(inner).or_else(|| {
        // Some offices have only the name of their organization.
        let mut rest = Der(inner);
        while let Some(entry) = rest.take(super::SET) {
            let mut entry = Der(Der(entry).take(SEQUENCE)?);
            let is_company = entry.take(0x06)? == [0x55, 4, 10];
            let kind = entry.kind()?;
            if is_company && matches!(kind, 0x0c | 0x13 | 0x16) {
                return String::from_utf8(entry.take(kind)?.to_vec()).ok();
            }
        }
        None
    });
    found.map_or_else(
        || "(without a name)".into(),
        // A line of its own could pass for one of the verdict.
        |n| {
            let letters = n.chars().take(200);
            letters
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        },
    )
}

/// Looks for a way from a certificate to one that is trusted.
pub struct Paths<'a, 'd> {
    /// Those that are trusted.
    pub anchors: &'a [Cert<'d>],
    /// Those that may stand between.
    pub others: &'a [Cert<'d>],
    /// When the certificates have to be valid, in minutes.
    pub time: i64,
    /// What the first one is used for.
    pub wanted: Use,
    /// How many signatures may still be looked at.
    pub left: usize,
}

/// The longest way that is followed.
const STEPS: usize = 10;

impl<'d> Paths<'_, 'd> {
    /// The way from this certificate to one that is trusted, both included.
    pub fn find(&mut self, cert: &Cert<'d>) -> Result<Vec<Cert<'d>>, String> {
        let mut way = vec![cert.clone()];
        self.step(&mut way)?;
        Ok(way)
    }

    /// The office that gave out this certificate, whether it is trusted or not.
    pub fn above(&mut self, cert: &Cert<'d>) -> Option<Cert<'d>> {
        let (anchors, others) = (self.anchors, self.others);
        let mut all = anchors.iter().chain(others);
        let found = all.find(|o| {
            let may = o.subject == cert.issuer && o.is_office() && self.left > 0;
            may && {
                self.left -= 1;
                cert.is_from(o)
            }
        });
        found.cloned()
    }

    fn step(&mut self, way: &mut Vec<Cert<'d>>) -> Result<(), String> {
        let Some(last) = way.last().cloned() else {
            return Err("there is no certificate".into());
        };
        last.is_good_at(self.time)?;
        if self.anchors.iter().any(|a| a.whole == last.whole) {
            return Ok(());
        }
        let mut why = format!(
            "nobody you trust vouches for {}; the certificate was given out by {}",
            last.name(),
            shown(last.issuer)
        );
        if way.len() >= STEPS {
            return Err(why);
        }
        let (anchors, others) = (self.anchors, self.others);
        for next in anchors.iter().chain(others) {
            if next.subject != last.issuer || way.iter().any(|w| w.whole == next.whole) {
                continue;
            }
            // How many offices stand between this one and the end.
            let between = way[1..].iter().filter(|w| w.subject != w.issuer).count();
            match next.office {
                Some(steps) if steps.is_none_or(|n| usize::from(n) >= between) => {}
                _ => {
                    why = format!("{} may not vouch for others", next.name());
                    continue;
                }
            }
            if !next.may(5) {
                why = format!("{} may not vouch for others", next.name());
                continue;
            }
            if !next.may_vouch_for(self.wanted) {
                why = format!("{} may not vouch for signatures of this kind", next.name());
                continue;
            }
            self.left = self
                .left
                .checked_sub(1)
                .ok_or("there are too many certificates")?;
            if let Err(e) = last.sealed.is_by(next.key) {
                why = format!("the certificate of {}: {e}", last.name());
                continue;
            }
            way.push(next.clone());
            match self.step(way) {
                Ok(()) => return Ok(()),
                Err(e) => why = e,
            }
            way.pop();
        }
        Err(why)
    }
}

impl Cert<'_> {
    /// Whether another one gave this one out.
    pub fn is_from(&self, office: &Cert<'_>) -> bool {
        self.issuer == office.subject && self.sealed.is_by(office.key).is_ok()
    }
}
