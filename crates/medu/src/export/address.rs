//! Writes addresses the way they stand in a PDF: with signs of ASCII only.
//! Programs read others in different ways and then open another page.

use std::fmt::Write;

/// An address in ASCII. Names of hosts are written as `xn--...`, everything
/// else as `%..`.
pub fn ascii(address: &str) -> String {
    let Some((kind, rest)) = address.split_once(':') else {
        return percent(address);
    };
    let kind = kind.to_ascii_lowercase();
    let mut out = format!("{kind}:");
    if kind == "mailto" {
        let end = rest.find('?').unwrap_or(rest.len());
        for (i, one) in rest[..end].split(',').enumerate() {
            if i > 0 {
                out.push(',');
            }
            match one.rsplit_once('@') {
                Some((name, host)) => {
                    let _ = write!(out, "{}@{}", percent(name), self::host(host));
                }
                None => out.push_str(&percent(one)),
            }
        }
        out.push_str(&percent(&rest[end..]));
        return out;
    }
    let Some(rest) = rest.strip_prefix("//") else {
        return out + &percent(rest);
    };
    out.push_str("//");
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let (place, path) = rest.split_at(end);
    let place = match place.rsplit_once('@') {
        Some((who, place)) => {
            let _ = write!(out, "{}@", percent(who));
            place
        }
        None => place,
    };
    let (name, port) = match place.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => (name, Some(port)),
        _ => (place, None),
    };
    out.push_str(&host(name));
    if let Some(port) = port {
        let _ = write!(out, ":{port}");
    }
    out + &percent(path)
}

/// The name of a host. One in ASCII stays as it is.
fn host(name: &str) -> String {
    if name.is_ascii() {
        return percent(name);
    }
    // Accents that stand alone would have to be put on their letters first,
    // which browsers do when they read such a name.
    let is_loose = |c: char| matches!(c, '\u{300}'..='\u{36f}');
    let lower = name.to_lowercase();
    if lower.contains(is_loose) {
        return percent(name);
    }
    let mut out = String::new();
    for (i, label) in lower.split(['.', '。', '．', '｡']).enumerate() {
        if i > 0 {
            out.push('.');
        }
        let is_name = |c: char| c.is_alphanumeric() || c == '-' || !c.is_ascii();
        match punycode(label) {
            _ if label.is_ascii() => out.push_str(&percent(label)),
            Some(code) if label.chars().all(is_name) => {
                let _ = write!(out, "xn--{code}");
            }
            _ => out.push_str(&percent(label)),
        }
    }
    out
}

/// Writes what is not allowed in an address as the numbers of its bytes.
fn percent(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        let is_free = b.is_ascii_graphic()
            && !matches!(
                b,
                b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}'
            );
        if is_free {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A label of a host in letters of ASCII, as RFC 3492 describes it. `None` if
/// it is longer than any name may be.
fn punycode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    const LEAST: u32 = 1;
    const MOST: u32 = 26;
    let all: Vec<u32> = label.chars().map(u32::from).collect();
    if all.len() > 63 {
        return None;
    }
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let plain = u32::try_from(out.len()).ok()?;
    if plain > 0 {
        out.push('-');
    }
    let digit = |d: u32| char::from_digit(d, 36);
    // Digits are counted behind the letters here.
    let sign = |d: u32| match d {
        0..26 => digit(d + 10),
        _ => digit(d - 26),
    };
    let (mut n, mut delta, mut bias, mut done) = (128_u32, 0_u32, 72_u32, plain);
    let count = u32::try_from(all.len()).ok()?;
    while done < count {
        let next = all.iter().copied().filter(|c| *c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(done + 1)?)?;
        n = next;
        for c in &all {
            if *c < n {
                delta = delta.checked_add(1)?;
            }
            if *c != n {
                continue;
            }
            let (mut q, mut k) = (delta, BASE);
            loop {
                let t = k.saturating_sub(bias).clamp(LEAST, MOST);
                if q < t {
                    break;
                }
                out.push(sign(t + (q - t) % (BASE - t))?);
                q = (q - t) / (BASE - t);
                k += BASE;
            }
            out.push(sign(q)?);
            let mut d = if done == plain {
                delta / 700
            } else {
                delta / 2
            };
            d += d / (done + 1);
            let mut k = 0;
            while d > (BASE - LEAST) * MOST / 2 {
                d /= BASE - LEAST;
                k += BASE;
            }
            bias = k + (BASE - LEAST + 1) * d / (d + 38);
            delta = 0;
            done += 1;
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::ascii;

    #[test]
    fn addresses_are_written_in_ascii() {
        for (from, to) in [
            ("https://a.example/x?y=(1)#z", "https://a.example/x?y=(1)#z"),
            (
                "HTTPS://www.München.de:80/Straße?q=ä%20b",
                "https://www.xn--mnchen-3ya.de:80/Stra%C3%9Fe?q=%C3%A4%20b",
            ),
            ("mailto:jörg@x.de", "mailto:j%C3%B6rg@x.de"),
            (
                "mailto:a@bücher.de,b@x.de?subject=Grüße",
                "mailto:a@xn--bcher-kva.de,b@x.de?subject=Gr%C3%BC%C3%9Fe",
            ),
            ("https://例え.テスト/", "https://xn--r8jz45g.xn--zckzah/"),
            (
                "https://пример。испытание",
                "https://xn--e1afmkfd.xn--80akhbyknj4f",
            ),
            ("https://straße.de", "https://xn--strae-oqa.de"),
            ("https://üser@[::1]:8/", "https://%C3%BCser@[::1]:8/"),
            ("https://mu\u{308}nchen.de", "https://mu%CC%88nchen.de"),
            ("tel:+49 30", "tel:+49%2030"),
            ("https://a.b/{x}|\\", "https://a.b/%7Bx%7D%7C%5C"),
        ] {
            assert_eq!(ascii(from), to);
        }
        let long = format!("https://{}.de", "ü".repeat(100));
        assert!(ascii(&long).starts_with("https://%C3%BC"));
    }
}
