//! TLS records and the handshake messages that travel unencrypted.
use super::{clean, ja4, join, x509, Parser, MAX_NAME};
use crate::traffic::Proto;

fn version(v: u16) -> String {
    let name = match v {
        0x0304 => "TLS 1.3",
        0x0303 => "TLS 1.2",
        0x0302 => "TLS 1.1",
        0x0301 => "TLS 1.0",
        0x0300 => "SSL 3.0",
        _ if ja4::grease(v) => "GREASE",
        _ => "unknown",
    };
    format!("{name} (0x{v:04x})")
}

fn cipher(c: u16) -> String {
    let name = match c {
        0x1301 => "TLS_AES_128_GCM_SHA256",
        0x1302 => "TLS_AES_256_GCM_SHA384",
        0x1303 => "TLS_CHACHA20_POLY1305_SHA256",
        0xc02b => "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256",
        0xc02c => "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384",
        0xc02f => "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256",
        0xc030 => "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384",
        0xcca8 => "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256",
        0xcca9 => "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256",
        0xc009 => "TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA",
        0xc00a => "TLS_ECDHE_ECDSA_WITH_AES_256_CBC_SHA",
        0xc013 => "TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA",
        0xc014 => "TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA",
        0x009c => "TLS_RSA_WITH_AES_128_GCM_SHA256",
        0x009d => "TLS_RSA_WITH_AES_256_GCM_SHA384",
        0x002f => "TLS_RSA_WITH_AES_128_CBC_SHA",
        0x0035 => "TLS_RSA_WITH_AES_256_CBC_SHA",
        0x000a => "TLS_RSA_WITH_3DES_EDE_CBC_SHA",
        0x00ff => "TLS_EMPTY_RENEGOTIATION_INFO_SCSV",
        _ if ja4::grease(c) => "GREASE",
        _ => return format!("0x{c:04x}"),
    };
    format!("{name} (0x{c:04x})")
}

fn group(g: u16) -> String {
    match g {
        23 => "secp256r1".into(),
        24 => "secp384r1".into(),
        25 => "secp521r1".into(),
        29 => "x25519".into(),
        30 => "x448".into(),
        256 => "ffdhe2048".into(),
        257 => "ffdhe3072".into(),
        0x11ec => "X25519MLKEM768".into(),
        _ if ja4::grease(g) => "GREASE".into(),
        _ => format!("0x{g:04x}"),
    }
}

fn extension(e: u16) -> String {
    let name = match e {
        0 => "server_name",
        5 => "status_request",
        10 => "supported_groups",
        11 => "ec_point_formats",
        13 => "signature_algorithms",
        16 => "alpn",
        18 => "signed_certificate_timestamp",
        21 => "padding",
        23 => "extended_master_secret",
        27 => "compress_certificate",
        35 => "session_ticket",
        41 => "pre_shared_key",
        42 => "early_data",
        43 => "supported_versions",
        45 => "psk_key_exchange_modes",
        51 => "key_share",
        0xfe0d => "encrypted_client_hello",
        0xff01 => "renegotiation_info",
        _ if ja4::grease(e) => "GREASE",
        _ => return e.to_string(),
    };
    name.into()
}

fn alert(description: u8) -> &'static str {
    match description {
        0 => "close_notify",
        10 => "unexpected_message",
        20 => "bad_record_mac",
        40 => "handshake_failure",
        42 => "bad_certificate",
        43 => "unsupported_certificate",
        44 => "certificate_revoked",
        45 => "certificate_expired",
        46 => "certificate_unknown",
        47 => "illegal_parameter",
        48 => "unknown_ca",
        49 => "access_denied",
        50 => "decode_error",
        51 => "decrypt_error",
        70 => "protocol_version",
        71 => "insufficient_security",
        80 => "internal_error",
        86 => "inappropriate_fallback",
        90 => "user_canceled",
        109 => "missing_extension",
        112 => "unrecognized_name",
        120 => "no_application_protocol",
        _ => "unknown",
    }
}

impl Parser<'_> {
    /// Adds what a record or message is to the info line, once.
    fn tls_note(&mut self, what: &str) {
        if self.d.info == "TLS" {
            self.d.info = what.to_string();
        } else if !self.d.info.contains(what) && self.d.info.len() < 200 {
            self.d.info = format!("{}, {what}", self.d.info);
        }
    }

    pub(super) fn tls(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Tls;
        self.d.info = "TLS".into();
        self.layer("TLS", at, self.f.len());
        let mut pos = at;
        let mut encrypted = false;
        // a segment often holds several records
        for i in 0..8 {
            let Some(kind) = self.u8(pos) else { break };
            if i > 0 && (!(20..=23).contains(&kind) || self.u8(pos + 1) != Some(3)) {
                break;
            }
            let what = match kind { 20 => "Change Cipher Spec", 21 => "Alert", 22 => "Handshake", _ => "Application Data" };
            self.field("Content type", what, pos, pos + 1);
            self.field("Version", version(self.u16(pos + 1)?), pos + 1, pos + 3);
            let length = usize::from(self.u16(pos + 3)?);
            self.field("Length", length, pos + 3, pos + 5);
            let body = pos + 5;
            let end = body + length;
            match kind {
                20 => {
                    encrypted = true;
                    self.tls_note(what);
                }
                21 => self.tls_alert(body, length, encrypted)?,
                22 if !encrypted => self.tls_handshake(body, end.min(self.f.len()))?,
                22 => self.tls_note("Encrypted Handshake"),
                _ => self.tls_note(what),
            }
            pos = end;
        }
        Some(())
    }

    fn tls_alert(&mut self, at: usize, length: usize, encrypted: bool) -> Option<()> {
        if length != 2 || encrypted {
            self.tls_note("Encrypted Alert");
            return Some(());
        }
        let level = self.u8(at)?;
        let fatal = level == 2;
        self.field("Alert level", if fatal { "fatal" } else { "warning" }, at, at + 1);
        let description = self.u8(at + 1)?;
        let name = alert(description);
        self.field("Alert description", format!("{name} ({description})"), at + 1, at + 2);
        self.d.problem |= fatal || !matches!(description, 0 | 90);
        self.tls_note(&format!("Alert ({name})"));
        Some(())
    }

    pub(super) fn tls_handshake(&mut self, mut pos: usize, end: usize) -> Option<()> {
        for _ in 0..8 {
            if pos >= end {
                break;
            }
            let kind = self.u8(pos)?;
            let name = match kind {
                1 => "Client Hello",
                2 => "Server Hello",
                4 => "New Session Ticket",
                8 => "Encrypted Extensions",
                11 => "Certificate",
                12 => "Server Key Exchange",
                13 => "Certificate Request",
                14 => "Server Hello Done",
                15 => "Certificate Verify",
                16 => "Client Key Exchange",
                20 => "Finished",
                _ => "Handshake",
            };
            self.field("Handshake type", name, pos, pos + 1);
            self.tls_note(name);
            let length = self.u32(pos)? as usize & 0x00ff_ffff;
            let body = pos + 4;
            match kind {
                // Often a hello goes on in the next segment: read what is there.
                1 => self.client_hello(body, length)?,
                2 => self.server_hello(body)?,
                11 => self.certificate(body)?,
                _ => {}
            }
            pos = body + length;
        }
        Some(())
    }

    /// The numbers of a list that starts at `at` and is `length` bytes long (as far as they are there).
    fn numbers(&self, at: usize, length: usize) -> Vec<u16> {
        (0..length.min(512) / 2).map_while(|i| self.u16(at + 2 * i)).collect()
    }

    /// The names of an ALPN list; each has a length byte in front.
    fn alpn(&self, at: usize, size: usize) -> Vec<&[u8]> {
        let mut out = Vec::new();
        let mut pos = at + 2;
        while pos < at + size && out.len() < 16 {
            let Some(n) = self.u8(pos).map(usize::from) else { break };
            let Some(name) = self.bytes(pos + 1, n) else { break };
            out.push(name);
            pos += 1 + n;
        }
        out
    }

    fn client_hello(&mut self, at: usize, length: usize) -> Option<()> {
        let legacy = self.u16(at)?;
        self.field("Handshake version", version(legacy), at, at + 2);
        let session = at + 34;
        let ciphers = session + 1 + usize::from(self.u8(session)?);
        let cipher_bytes = usize::from(self.u16(ciphers)?);
        let offered = self.numbers(ciphers + 2, cipher_bytes);
        self.field("Cipher suites", join(offered.iter().map(|&c| cipher(c))), ciphers + 2, ciphers + 2 + cipher_bytes);
        let compression = ciphers + 2 + cipher_bytes;
        let extensions = compression + 1 + usize::from(self.u8(compression)?);
        let end = extensions + 2 + usize::from(self.u16(extensions)?);
        let mut hello = ja4::Hello { version: legacy, ciphers: offered, quic: self.over_quic, ..Default::default() };
        let mut pos = extensions + 2;
        while pos < end && hello.extensions.len() < 64 {
            let (Some(ext), Some(size)) = (self.u16(pos), self.u16(pos + 2).map(usize::from)) else { break };
            let data = pos + 4;
            hello.extensions.push(ext);
            let _ = self.client_extension(ext, data, size, &mut hello);
            pos = data + size;
        }
        self.field("Extensions", join(hello.extensions.iter().map(|&e| extension(e))), extensions + 2, end);
        // A fingerprint of half a hello would be a different client's.
        let whole = pos == end && end <= at + length && self.bytes(at, length).is_some();
        if whole && self.layers.is_some() {
            self.field("JA4", ja4::fingerprint(&hello), at, at + length);
        }
        Some(())
    }

    fn client_extension(&mut self, ext: u16, at: usize, size: usize, hello: &mut ja4::Hello) -> Option<()> {
        let end = at + size;
        match ext {
            // list length, name type, name length, name
            0 => {
                hello.sni = true;
                if self.u8(at + 2)? != 0 {
                    return None;
                }
                let n = usize::from(self.u16(at + 3)?);
                let host = clean(self.bytes(at + 5, n)?, MAX_NAME).to_ascii_lowercase();
                if !host.is_empty() {
                    self.field("Server name (SNI)", &host, at + 5, at + 5 + n);
                    // messages that follow the hello keep their place after the name
                    self.d.info = format!("Client Hello (SNI={host})");
                    self.d.server_name = Some(host);
                }
            }
            10 => {
                let groups = self.numbers(at + 2, usize::from(self.u16(at)?));
                self.field("Supported groups", join(groups.iter().map(|&g| group(g))), at, end);
            }
            13 => {
                hello.signatures = self.numbers(at + 2, usize::from(self.u16(at)?));
                let list = hello.signatures.iter().map(|s| format!("0x{s:04x}"));
                self.field("Signature algorithms", join(list), at, end);
            }
            16 => {
                let names = self.alpn(at, size);
                hello.alpn = names.first().map(|n| n.to_vec()).unwrap_or_default();
                let list: Vec<String> = names.iter().map(|n| clean(n, 32)).collect();
                self.field("ALPN", join(list), at, end);
            }
            43 => {
                let versions = self.numbers(at + 1, usize::from(self.u8(at)?));
                if let Some(best) = versions.iter().copied().filter(|&v| !ja4::grease(v)).max() {
                    hello.version = best;
                }
                self.field("Supported versions", join(versions.iter().map(|&v| version(v))), at, end);
            }
            _ => {}
        }
        Some(())
    }

    fn server_hello(&mut self, at: usize) -> Option<()> {
        let mut chosen = self.u16(at)?;
        self.field("Handshake version", version(chosen), at, at + 2);
        let session = at + 34;
        let suite_at = session + 1 + usize::from(self.u8(session)?);
        let suite = self.u16(suite_at)?;
        self.field("Cipher suite", cipher(suite), suite_at, suite_at + 2);
        // then one compression method and the extensions
        let extensions = suite_at + 3;
        let end = extensions + 2 + usize::from(self.u16(extensions).unwrap_or(0));
        let mut pos = extensions + 2;
        let mut seen = Vec::new();
        while pos < end && seen.len() < 64 {
            let (Some(ext), Some(size)) = (self.u16(pos), self.u16(pos + 2).map(usize::from)) else { break };
            seen.push(ext);
            if ext == 43 {
                chosen = self.u16(pos + 4)?;
            }
            if ext == 16 {
                let list: Vec<String> = self.alpn(pos + 4, size).iter().map(|n| clean(n, 32)).collect();
                self.field("ALPN", join(list), pos + 4, pos + 4 + size);
            }
            pos += 4 + size;
        }
        self.field("Extensions", join(seen.iter().map(|&e| extension(e))), extensions + 2, end);
        self.field("Negotiated version", version(chosen), at, at + 2);
        let short = |s: String| s.split(" (").next().unwrap_or_default().to_string();
        let what = format!("Server Hello ({}, {})", short(version(chosen)), short(cipher(suite)));
        self.d.info = self.d.info.replacen("Server Hello", &what, 1);
        Some(())
    }

    /// The first certificate of the chain is the server's own (TLS 1.2 and older).
    fn certificate(&mut self, at: usize) -> Option<()> {
        // list length (3), certificate length (3), DER
        let length = self.u32(at + 2)? as usize & 0x00ff_ffff;
        let start = at + 6;
        let end = start.saturating_add(length).min(self.f.len());
        let cert = x509::read(self.f.get(start..end).unwrap_or_default());
        if let Some(name) = &cert.subject {
            self.field("Certificate subject", name, start, end);
        }
        if let Some(name) = &cert.issuer {
            self.field("Certificate issuer", name, start, end);
        }
        if !cert.names.is_empty() {
            self.field("Certificate names", join(cert.names.clone()), start, end);
        }
        if let Some(name) = cert.subject.as_ref().or(cert.names.first()) {
            self.d.info = self.d.info.replacen("Certificate", &format!("Certificate ({name})"), 1);
        }
        Some(())
    }
}
