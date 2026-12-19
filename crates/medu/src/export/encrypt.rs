//! Encrypts a PDF that was just written, with AES and keys of 256 bits as PDF
//! 2.0 describes it.
//!
//! Everything people see or wrote is encrypted: contents, texts, pictures,
//! fonts, attachments and what is known about the document. What stays readable
//! is how many streams there are, how long they are and of which kind.

use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
use aes::{Aes128, Aes256};
use sha2::{Digest, Sha256, Sha384, Sha512};

use super::revise::{Revision, after_string, after_value, get, set};
use crate::model::{Encryption, Permission};

/// How many parts one stream holds.
const PACKED: usize = 100;
/// The most bytes of a password that count.
const MAX_PASSWORD: usize = 127;

type Block = [u8; 16];

/// What can go wrong.
const NO_CHANCE: &str = "the system has no random numbers, which encryption needs";
const UNREADABLE: &str = "the file could not be encrypted";

/// A password as bytes, if every program turns it into the same ones.
pub fn password(text: &str) -> Result<&[u8], String> {
    // Programs bring a password into a common form before they use it. These
    // signs are in it already; with others it would depend on the program
    // whether the password fits.
    let is_plain = |c: char| {
        matches!(u32::from(c),
            0x20..=0x7e
            | 0xa1..=0xa7 | 0xa9 | 0xab | 0xac | 0xae | 0xb0 | 0xb1 | 0xb6 | 0xb7 | 0xbb | 0xbf
            | 0xc0..=0x131 | 0x134..=0x13e | 0x141..=0x148 | 0x14a..=0x17e
            | 0x386 | 0x388..=0x38a | 0x38c | 0x38e..=0x3a1 | 0x3a3..=0x3ce
            | 0x400..=0x481 | 0x48a..=0x52f
            | 0x3041..=0x3096 | 0x30a1..=0x30fa | 0x4e00..=0x9fff | 0xac00..=0xd7a3
            | 0x20ac)
    };
    if text.is_empty() {
        return Err("a password cannot be empty".into());
    }
    if text.len() > MAX_PASSWORD {
        return Err(format!(
            "a password has at most {MAX_PASSWORD} bytes, and others are not looked at"
        ));
    }
    if !text.chars().all(is_plain) {
        return Err(
            "the password has a sign that not every program reads in the same way; take letters, digits and common signs".into(),
        );
    }
    Ok(text.as_bytes())
}

fn random<const N: usize>() -> Result<[u8; N], &'static str> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|_| NO_CHANCE)?;
    Ok(out)
}

/// Encrypts whole blocks, each mixed with the one before it.
fn chained(
    cipher: &impl BlockCipherEncrypt<BlockSize = aes::cipher::consts::U16>,
    start: Block,
    data: &mut [u8],
) {
    let mut last = start;
    for block in data.as_chunks_mut::<16>().0 {
        for (b, l) in block.iter_mut().zip(last) {
            *b ^= l;
        }
        let mut now = Array::from(*block);
        cipher.encrypt_block(&mut now);
        *block = now.into();
        last = *block;
    }
}

/// The slow sum over a password, by which programs tell whether it fits.
fn hash(password: &[u8], salt: &[u8], user: &[u8]) -> [u8; 32] {
    let mut key: Vec<u8> = Sha256::new()
        .chain_update(password)
        .chain_update(salt)
        .chain_update(user)
        .finalize()
        .to_vec();
    let mut round = 0_usize;
    let mut last = 0_usize;
    while round < 64 || last > round - 32 {
        let mut data = [password, &key, user].concat().repeat(64);
        let (cipher, start) = halves(&key);
        chained(&Aes128::new(&Array::from(cipher)), start, &mut data);
        let sum: usize = data.iter().take(16).map(|b| usize::from(*b)).sum();
        key = match sum % 3 {
            0 => Sha256::digest(&data).to_vec(),
            1 => Sha384::digest(&data).to_vec(),
            _ => Sha512::digest(&data).to_vec(),
        };
        last = data.last().map_or(0, |b| usize::from(*b));
        round += 1;
    }
    std::array::from_fn(|i| key.get(i).copied().unwrap_or(0))
}

/// The first two blocks of a key.
fn halves(key: &[u8]) -> (Block, Block) {
    let at = |from: usize| std::array::from_fn(|i| key.get(from + i).copied().unwrap_or(0));
    (at(0), at(16))
}

/// What the file says about a password: whether it fits, and the key of the
/// file, locked with it.
struct Lock {
    check: Vec<u8>,
    key: [u8; 32],
}

fn lock(password: &[u8], user: &[u8], file_key: &[u8; 32]) -> Result<Lock, &'static str> {
    let (for_check, for_key) = (random::<8>()?, random::<8>()?);
    let check = [&hash(password, &for_check, user)[..], &for_check, &for_key].concat();
    let mut key = *file_key;
    let cipher = Aes256::new(&Array::from(hash(password, &for_key, user)));
    chained(&cipher, [0; 16], &mut key);
    Ok(Lock { check, key })
}

/// What may be done with the file, as a number whose bits stand for rights.
fn rights(allow: Option<&[Permission]>) -> i32 {
    let Some(allow) = allow else {
        return -4;
    };
    // Reading aloud is always allowed, and bits without a meaning are set.
    allow.iter().fold(!0xfff | 0xc0 | 0x200, |all, p| {
        all | match p {
            Permission::PrintDraft => 0x4,
            Permission::Print => 0x804,
            Permission::Edit => 0x8,
            Permission::Copy => 0x10,
            Permission::Comment => 0x20,
            Permission::FillIn => 0x100,
            Permission::Assemble => 0x400,
        }
    })
}

/// Encrypts the parts of a file.
struct Locker {
    cipher: Aes256,
}

impl Locker {
    fn sealed(&self, data: &[u8]) -> Result<Vec<u8>, &'static str> {
        let start = random::<16>()?;
        // The last block says how much of it is filled up.
        let more = 16 - data.len() % 16;
        let mut out = Vec::with_capacity(16 + data.len() + more);
        out.extend(start);
        out.extend_from_slice(data);
        out.resize(16 + data.len() + more, more as u8);
        chained(&self.cipher, start, &mut out[16..]);
        Ok(out)
    }

    /// A value with every text in it encrypted.
    fn value(&self, value: &[u8]) -> Result<Vec<u8>, &'static str> {
        let mut out = Vec::with_capacity(value.len());
        let mut at = 0;
        while let Some(b) = value.get(at) {
            let next = value.get(at + 1);
            let end = match b {
                b'(' => after_string(value, at),
                b'<' if next != Some(&b'<') => after_value(value, at),
                b'<' | b'>' if next == Some(b) => {
                    out.extend([*b, *b]);
                    at += 2;
                    continue;
                }
                _ => {
                    out.push(*b);
                    at += 1;
                    continue;
                }
            };
            let end = end.ok_or(UNREADABLE)?;
            out.extend(hex(&self.sealed(&plain(&value[at..end]))?));
            at = end;
        }
        Ok(out)
    }

    fn part(&self, part: &[u8]) -> Result<Vec<u8>, &'static str> {
        let end = after_value(part, 0).ok_or(UNREADABLE)?;
        let value = self.value(&part[..end])?;
        let rest = part[end..].trim_ascii_start();
        if rest.is_empty() {
            return Ok(value);
        }
        // What follows are the bytes of a stream, as many as it says.
        let rest = rest.strip_prefix(b"stream").ok_or(UNREADABLE)?;
        let rest = rest.strip_prefix(b"\r").unwrap_or(rest);
        let rest = rest.strip_prefix(b"\n").ok_or(UNREADABLE)?;
        let len: usize = get(part, "Length")
            .and_then(|n| std::str::from_utf8(n).ok()?.parse().ok())
            .ok_or(UNREADABLE)?;
        let (data, after) = rest.split_at_checked(len).ok_or(UNREADABLE)?;
        if after.trim_ascii() != b"endstream" {
            return Err(UNREADABLE);
        }
        let data = self.sealed(data)?;
        let mut out = set(&value, "Length", Some(data.len().to_string().as_bytes()));
        out.extend(b"\nstream\n");
        out.extend(data);
        out.extend(b"\nendstream");
        Ok(out)
    }
}

fn hex(data: &[u8]) -> Vec<u8> {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = Vec::with_capacity(2 * data.len() + 2);
    out.push(b'<');
    for b in data {
        out.extend([DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 15)]]);
    }
    out.push(b'>');
    out
}

/// The bytes of a text as it is written in a file, with its brackets.
fn plain(text: &[u8]) -> Vec<u8> {
    let inner = &text[1..text.len() - 1];
    let mut out = Vec::with_capacity(inner.len());
    if text[0] == b'<' {
        let mut digits = inner
            .iter()
            .filter_map(|b| char::from(*b).to_digit(16))
            .map(|d| d as u8);
        while let Some(high) = digits.next() {
            out.push(high << 4 | digits.next().unwrap_or(0));
        }
        return out;
    }
    let mut bytes = inner.iter().copied().peekable();
    while let Some(b) = bytes.next() {
        if b == b'\r' {
            // Each end of a line counts as one sign.
            bytes.next_if_eq(&b'\n');
            out.push(b'\n');
            continue;
        }
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match bytes.next() {
            Some(b'n') => out.push(b'\n'),
            Some(b'r') => out.push(b'\r'),
            Some(b't') => out.push(b'\t'),
            Some(b'b') => out.push(8),
            Some(b'f') => out.push(12),
            Some(b'\n') | None => {}
            Some(b'\r') => {
                bytes.next_if_eq(&b'\n');
            }
            Some(first @ b'0'..=b'7') => {
                let mut code = u32::from(first - b'0');
                for _ in 0..2 {
                    if let Some(next) = bytes.next_if(|b| (b'0'..=b'7').contains(b)) {
                        code = code * 8 + u32::from(next - b'0');
                    }
                }
                out.push(code as u8);
            }
            Some(other) => out.push(other),
        }
    }
    out
}

/// Encrypts a file. `is_new` says that it is PDF 2.0, which knows this way of
/// encrypting by itself.
pub fn encrypt(pdf: &[u8], setup: &Encryption, is_new: bool) -> Result<Vec<u8>, String> {
    let file = Revision::read(pdf).ok_or(UNREADABLE)?;
    Ok(sealed(file, setup, is_new, None)?.0)
}

/// The same for a file with an empty signature in the part `signature`, which
/// stays readable as the signature is written into it later. Also says from
/// where the places within this part are counted: where it begins, and by how
/// much what stands before the signature got longer.
#[cfg(feature = "signatures")]
pub fn encrypt_signed(
    file: Revision<'_>,
    setup: &Encryption,
    is_new: bool,
    signature: u32,
) -> Result<(Vec<u8>, usize), String> {
    sealed(file, setup, is_new, Some(signature))
}

fn sealed(
    mut file: Revision<'_>,
    setup: &Encryption,
    is_new: bool,
    signature: Option<u32>,
) -> Result<(Vec<u8>, usize), String> {
    let opening = match &setup.password {
        Some(text) => password(text)?,
        None => &[],
    };
    // Without a password of the owner nobody knows it.
    let unknown = random::<32>()?;
    let owner = match &setup.owner_password {
        Some(text) => password(text)?,
        None => &unknown,
    };
    let key = random::<32>()?;
    let user = lock(opening, &[], &key)?;
    let owner = lock(owner, &user.check, &key)?;
    let rights = rights(setup.allow.as_ref().map(|a| a.0.as_slice()));
    let locker = Locker {
        cipher: Aes256::new(&Array::from(key)),
    };
    // The rights once more, so that nobody changes them unseen.
    let mut sealed = [0xff; 16];
    sealed[..4].copy_from_slice(&rights.to_le_bytes());
    sealed[8..12].copy_from_slice(b"Tadb");
    sealed[12..].copy_from_slice(&random::<4>()?);
    let mut sealed = Array::from(sealed);
    locker.cipher.encrypt_block(&mut sealed);

    if !is_new {
        // Before PDF 2.0 it was an extension, which the file has to name.
        let root = file.catalog().ok_or(UNREADABLE)?;
        file.set(
            root,
            "Extensions",
            "<</ADBE<</BaseVersion/1.7/ExtensionLevel 8>>>>",
        )
        .ok_or(UNREADABLE)?;
    }
    // What is no stream goes into streams of its own, as names and numbers
    // would stay readable otherwise: what somebody chose in a form, and how
    // wide the letters of each font are in the order in which they come.
    let mut small: Vec<(u32, Vec<u8>)> = Vec::new();
    // The catalog stays outside, with its texts encrypted: Apple's programs
    // look at it before they have a key.
    let root = file.catalog().ok_or(UNREADABLE)?;
    let ids: Vec<u32> = file.ids().collect();
    let mut longer = 0;
    for id in ids {
        let part = file.part(id).unwrap_or_default();
        if Some(id) == signature {
            // Its signature is never encrypted, only what it says besides.
            let key = b"/ByteRange[0 ";
            let at = part.windows(key.len()).rposition(|w| w == key);
            let (head, tail) = part.split_at(at.ok_or(UNREADABLE)?);
            let mut part = locker.value(head)?;
            longer = part.len() - head.len();
            part.extend_from_slice(tail);
            file.replace(id, part);
            continue;
        }
        let end = after_value(part, 0).ok_or(UNREADABLE)?;
        if id != root && part[end..].trim_ascii().is_empty() {
            small.push((id, part[..end].to_vec()));
            file.remove(id);
        } else {
            let part = locker.part(part)?;
            file.replace(id, part);
        }
    }
    // The places in which they are found: the number of the stream, and which
    // one within it.
    let mut within: Vec<(u32, u32, u16)> = Vec::new();
    let first = 1 + small
        .iter()
        .map(|s| s.0)
        .chain(file.ids())
        .max()
        .unwrap_or(0);
    for (next, some) in (first..).zip(small.chunks(PACKED)) {
        let (mut places, mut data) = (String::new(), Vec::new());
        for (i, (id, part)) in some.iter().enumerate() {
            places.push_str(&format!("{id} {} ", data.len()));
            data.extend_from_slice(part);
            data.push(b'\n');
            within.push((*id, next, i as u16));
        }
        let first = places.len();
        let data = locker.sealed(&packed(&[places.as_bytes(), &data].concat())?)?;
        let mut part = format!(
            "<</Type/ObjStm/N {}/First {first}/Filter/FlateDecode/Length {}>>\nstream\n",
            some.len(),
            data.len()
        )
        .into_bytes();
        part.extend(data);
        part.extend(b"\nendstream");
        file.replace(next, part);
    }
    let text = |data: &[u8]| String::from_utf8_lossy(&hex(data)).into_owned();
    let about = format!(
        "<</Filter/Standard/V 5/R 6/Length 256/P {rights}\
         /CF<</StdCF<</AuthEvent/DocOpen/CFM/AESV3/Length 32>>>>/StmF/StdCF/StrF/StdCF\
         /U {}/UE {}/O {}/OE {}/Perms {}>>",
        text(&user.check),
        text(&user.key),
        text(&owner.check),
        text(&owner.key),
        text(&sealed),
    );
    let id = file.add(about.into_bytes());
    let mut trailer = file.trailer.clone();
    trailer = set(&trailer, "Encrypt", Some(format!("{id} 0 R").as_bytes()));
    // The one that is there was counted from what the file says, so that it
    // would tell whether a guess at its content is right.
    let id = text(&random::<16>()?);
    trailer = set(&trailer, "ID", Some(format!("[{id}{id}]").as_bytes()));
    file.trailer = trailer;
    let (out, place) = file
        .write_packed(&within, packed, signature)
        .ok_or(UNREADABLE)?;
    Ok((out, place + longer))
}

fn packed(data: &[u8]) -> Result<Vec<u8>, &'static str> {
    use std::io::Write;
    let mut out = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    out.write_all(data).map_err(|_| UNREADABLE)?;
    out.finish().map_err(|_| UNREADABLE)
}
