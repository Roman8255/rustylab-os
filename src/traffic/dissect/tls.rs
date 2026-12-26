//! TLS records and the ClientHello.
use super::{clean, Parser, MAX_NAME};
use crate::traffic::Proto;

impl Parser<'_> {
    pub(super) fn tls(&mut self, at: usize) -> Option<()> {
        self.d.proto = Proto::Tls;
        self.d.info = "TLS".into();
        self.layer("TLS", at, self.f.len());
        let kind = self.u8(at)?;
        let what = match kind { 20 => "Change Cipher Spec", 21 => "Alert", 22 => "Handshake", _ => "Application Data" };
        self.field("Content type", what, at, at + 1);
        self.field("Version", format!("0x{:04x}", self.u16(at + 1)?), at + 1, at + 3);
        let length = usize::from(self.u16(at + 3)?);
        self.field("Length", length, at + 3, at + 5);
        self.d.info = what.into();
        if kind != 22 {
            return Some(());
        }
        let hs = self.u8(at + 5)?;
        let name = match hs { 1 => "Client Hello", 2 => "Server Hello", 11 => "Certificate", 16 => "Client Key Exchange", _ => "Handshake" };
        self.field("Handshake type", name, at + 5, at + 6);
        self.d.info = name.into();
        if hs != 1 {
            return Some(());
        }
        // Often the hello goes on in the next segment: read what is there.
        let session = at + 43;
        let ciphers = session + 1 + usize::from(self.u8(session)?);
        let compression = ciphers + 2 + usize::from(self.u16(ciphers)?);
        let extensions = compression + 1 + usize::from(self.u8(compression)?);
        let end = extensions + 2 + usize::from(self.u16(extensions)?);
        let mut pos = extensions + 2;
        while pos < end {
            let (ext, size) = (self.u16(pos)?, usize::from(self.u16(pos + 2)?));
            if ext == 0 {
                // list length, name type, name length, name
                if self.u8(pos + 6)? != 0 {
                    break;
                }
                let n = usize::from(self.u16(pos + 7)?);
                let host = clean(self.bytes(pos + 9, n)?, MAX_NAME).to_ascii_lowercase();
                if !host.is_empty() {
                    self.field("Server name (SNI)", &host, pos + 9, pos + 9 + n);
                    self.d.info = format!("Client Hello (SNI={host})");
                    self.d.server_name = Some(host);
                }
                break;
            }
            pos += 4 + size;
        }
        Some(())
    }
}
