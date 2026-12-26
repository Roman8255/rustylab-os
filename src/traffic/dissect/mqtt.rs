//! MQTT, the message bus of many home devices. Payloads and passwords are not shown.
use super::{clean, Parser, MAX_TEXT};
use crate::traffic::Proto;

impl Parser<'_> {
    /// `false` when the bytes do not look like the start of an MQTT packet: the middle
    /// of a long message must not be read as a new one.
    pub(super) fn mqtt(&mut self, at: usize) -> bool {
        let Some(first) = self.u8(at) else { return false };
        let (kind, flags) = (first >> 4, first & 0x0f);
        let flags_fit = match kind {
            3 => flags >> 1 & 3 != 3,
            6 | 8 | 10 => flags == 2,
            1..=14 => flags == 0,
            _ => false,
        };
        // remaining length: up to four bytes, seven bits each
        let (mut length, mut size) = (0usize, 0usize);
        for i in 0..4 {
            let Some(b) = self.u8(at + 1 + i) else { return false };
            length |= usize::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                size = i + 1;
                break;
            }
        }
        let body = at + 1 + size;
        let wire_end = self.ip_end.unwrap_or(self.f.len());
        if !flags_fit || size == 0 || body.saturating_add(length) > wire_end {
            return false;
        }
        let what = [
            "Connect", "Connect Ack", "Publish", "Publish Ack", "Publish Received", "Publish Release", "Publish Complete",
            "Subscribe", "Subscribe Ack", "Unsubscribe", "Unsubscribe Ack", "Ping Request", "Ping Response", "Disconnect",
        ];
        let Some(what) = what.get(usize::from(kind) - 1) else { return false };
        if kind == 1 && !matches!(self.bytes(body, 6), Some([0, 4, b'M', b'Q', b'T', b'T'] | [0, 6, b'M', b'Q', b'I', b's'])) {
            return false;
        }
        self.d.proto = Proto::Mqtt;
        self.layer("MQTT", at, body + length);
        self.field("Message type", what, at, at + 1);
        self.field("Remaining length", length, at + 1, body);
        self.d.info = (*what).to_string();
        let _ = self.mqtt_body(kind, flags, body);
        true
    }

    fn mqtt_text(&self, at: usize) -> Option<(String, usize)> {
        let n = usize::from(self.u16(at)?);
        Some((clean(self.bytes(at + 2, n)?, MAX_TEXT), at + 2 + n))
    }

    fn mqtt_body(&mut self, kind: u8, flags: u8, at: usize) -> Option<()> {
        match kind {
            1 => {
                let (protocol, pos) = self.mqtt_text(at)?;
                self.field("Protocol name", protocol, at, pos);
                self.field("Protocol level", self.u8(pos)?, pos, pos + 1);
                let bits = self.u8(pos + 1)?;
                let credentials = match bits & 0xc0 {
                    0xc0 => "user name and password",
                    0x80 => "user name",
                    0x40 => "password",
                    _ => "none",
                };
                self.field("Credentials", credentials, pos + 1, pos + 2);
                // level 5 has properties between the keep alive and the client ID
                let mut id = pos + 4;
                if self.u8(pos)? >= 5 {
                    let properties = self.u8(id)?;
                    if properties >= 0x80 {
                        return Some(());
                    }
                    id += 1 + usize::from(properties);
                }
                let (client, end) = self.mqtt_text(id)?;
                self.field("Client ID", &client, id, end);
                self.d.info = format!("Connect, client {client}");
            }
            2 => {
                let code = self.u8(at + 1)?;
                self.field("Return code", code, at + 1, at + 2);
                self.d.problem = code != 0;
                if code != 0 {
                    self.d.info = format!("Connect Ack, refused ({code})");
                }
            }
            3 => {
                let (topic, end) = self.mqtt_text(at)?;
                self.field("Topic", &topic, at, end);
                self.field("QoS", flags >> 1 & 3, at, at + 1);
                self.d.info = format!("Publish {topic}");
            }
            8 | 10 => {
                // packet identifier, then the first topic filter
                let (topic, end) = self.mqtt_text(at + 2)?;
                self.field("Topic", &topic, at + 2, end);
                self.d.info = format!("{} {topic}", self.d.info);
            }
            _ => {}
        }
        Some(())
    }
}
