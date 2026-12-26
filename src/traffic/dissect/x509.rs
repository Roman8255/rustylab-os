//! Just enough DER to read who a certificate is for. Nothing is verified.
use super::{clean, MAX_NAME};

/// Tag, content and what follows. `false` when the content is cut short.
fn item(d: &[u8]) -> Option<(u8, &[u8], &[u8], bool)> {
    let (&tag, d) = d.split_first()?;
    let (&first, mut d) = d.split_first()?;
    let mut length = usize::from(first);
    if first & 0x80 != 0 {
        let n = usize::from(first & 0x7f);
        if n == 0 || n > 3 {
            return None;
        }
        length = 0;
        for _ in 0..n {
            let (&b, rest) = d.split_first()?;
            length = length << 8 | usize::from(b);
            d = rest;
        }
    }
    Some(match d.split_at_checked(length) {
        Some((content, rest)) => (tag, content, rest, true),
        None => (tag, d, &[], false),
    })
}

/// The items inside `d`, at most 64 of them.
fn items(mut d: &[u8]) -> impl Iterator<Item = (u8, &[u8], bool)> {
    std::iter::from_fn(move || {
        let (tag, content, rest, whole) = item(d)?;
        d = rest;
        Some((tag, content, whole))
    })
    .take(64)
}

/// The common name of a `Name`.
fn common_name(name: &[u8]) -> Option<String> {
    for (_, set, _) in items(name) {
        for (_, pair, _) in items(set) {
            let mut parts = items(pair);
            let (Some((0x06, oid, _)), Some((_, value, true))) = (parts.next(), parts.next()) else { continue };
            if oid == [0x55, 0x04, 0x03] {
                return Some(clean(value, MAX_NAME));
            }
        }
    }
    None
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Certificate {
    pub issuer: Option<String>,
    pub subject: Option<String>,
    /// DNS names of the subject alternative name extension.
    pub names: Vec<String>,
}

/// Reads as far as the bytes go; a value that is cut short is left out.
pub(super) fn read(der: &[u8]) -> Certificate {
    let mut cert = Certificate::default();
    let Some((0x30, outer, _, _)) = item(der) else { return cert };
    let Some((0x30, body, _, _)) = item(outer) else { return cert };
    let mut fields = items(body).skip_while(|f| f.0 == 0xa0); // version
    // serial number, signature algorithm
    let (Some(_), Some(_)) = (fields.next(), fields.next()) else { return cert };
    cert.issuer = fields.next().and_then(|f| common_name(f.1));
    let _validity = fields.next();
    cert.subject = fields.next().and_then(|f| common_name(f.1));
    // public key, then maybe unique IDs, then [3] with the extensions
    let Some((_, wrapper, _)) = fields.find(|f| f.0 == 0xa3) else { return cert };
    let Some((0x30, extensions, _, _)) = item(wrapper) else { return cert };
    for (_, extension, _) in items(extensions) {
        let mut parts = items(extension);
        if !matches!(parts.next(), Some((0x06, oid, _)) if oid == [0x55, 0x1d, 0x11]) {
            continue;
        }
        // an optional "critical" flag comes before the value
        let Some((_, value, _)) = parts.find(|p| p.0 == 0x04) else { break };
        let Some((0x30, names, _, _)) = item(value) else { break };
        cert.names = items(names).filter(|n| n.0 == 0x82 && n.2).map(|n| clean(n.1, MAX_NAME)).collect();
        break;
    }
    cert
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A self signed certificate made by OpenSSL, so the reader is not only tested
    /// against what this program writes itself.
    #[rustfmt::skip]
    const OPENSSL: &[&str] = &[
        "308201bd30820162a00302010202140b771d6f3c91e4ab06099051042594592bf97f26300a06082a8648ce3d04030230",
        "2d3110300e060355040a0c074578616d706c653119301706035504030c107265616c2e6578616d706c652e636f6d301e",
        "170d3236313232363030303631385a170d3336313232333030303631385a302d3110300e060355040a0c074578616d70",
        "6c653119301706035504030c107265616c2e6578616d706c652e636f6d3059301306072a8648ce3d020106082a8648ce",
        "3d03010703420004aadb8fffd5a6c2a4851f76b0e0f85a613b545ab18bdfc53867604fa7e6d610137f75605a1e71af9e",
        "43353b25b1226c07e48201ce7d8f3f763f6fd9b4202d363fa360305e301d0603551d0e041604146905921c76a45b8be4",
        "3c732a1a82e0ee987dad6b300f0603551d130101ff040530030101ff302c0603551d110425302382107265616c2e6578",
        "616d706c652e636f6d820f616c742e6578616d706c652e6f7267300a06082a8648ce3d0403020349003046022100ac5c",
        "659fe9ec73b12b6e3b3ab845ffcc401f51b6060a581627d01bb78b1edeed022100ef0f4f02280df523839e3ee2639fef",
        "40ff018393fc4c59a4b757e570ff4186c0",
    ];

    fn der() -> Vec<u8> {
        let text: String = OPENSSL.concat();
        (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn reads_an_openssl_certificate() {
        let cert = read(&der());
        assert_eq!(cert.subject.as_deref(), Some("real.example.com"));
        assert_eq!(cert.issuer.as_deref(), Some("real.example.com"));
        assert_eq!(cert.names, ["real.example.com", "alt.example.org"]);
    }

    #[test]
    fn cut_or_damaged_certificates_never_panic_or_invent_names() {
        let whole = der();
        for n in 0..whole.len() {
            let cert = read(&whole[..n]);
            assert!(cert.subject.is_none_or(|s| s == "real.example.com"));
            assert!(cert.names.iter().all(|s| s == "real.example.com" || s == "alt.example.org"));
        }
        for at in 0..whole.len() {
            for value in [0, 0x30, 0x80, 0x84, 0xff] {
                let mut d = whole.clone();
                d[at] = value;
                read(&d);
            }
        }
    }
}
