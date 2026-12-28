//! How long a name server took to answer, worked out when a packet is looked at, so
//! nothing is kept per packet.
use super::{dissect, Packet, Proto};
use std::collections::VecDeque;

/// A query and its answer are no further apart than this; transaction ids come round again.
const WINDOW_US: u64 = 10_000_000;

/// Transaction id, question (name and type) and whether it is the answer.
fn message(p: &Packet) -> Option<(String, String, bool)> {
    let layers = dissect::layers(&p.raw.data);
    let dns = layers.iter().find(|l| l.name == "DNS")?;
    let first = |name: &str| dns.fields.iter().find(|f| f.name == name).map_or("", |f| f.value.as_str());
    let id = dns.fields.iter().find(|f| f.name == "Transaction ID")?.value.clone();
    let response = first("Flag bits").split(", ").any(|b| b == "QR");
    Some((id, format!("{} {}", first("Name"), first("Type")), response))
}

/// Microseconds from the query to the answer of the exchange `of` belongs to. `None` when
/// one of them is missing, or when either was seen twice: the time would be a guess.
pub fn answer_time(packets: &VecDeque<Packet>, of: &Packet) -> Option<u64> {
    if of.d.proto != Proto::Dns {
        return None;
    }
    let (id, question, _) = message(of)?;
    let here = ((of.d.src_ip, of.d.src_port), (of.d.dst_ip, of.d.dst_port));
    let back = (here.1, here.0);
    let (mut query, mut answer) = (None, None);
    // Packets are kept in the order they came: only those around this one are looked at.
    let first = packets.partition_point(|p| p.raw.ts_us.saturating_add(WINDOW_US) < of.raw.ts_us);
    for p in packets.iter().skip(first).take_while(|p| p.raw.ts_us <= of.raw.ts_us.saturating_add(WINDOW_US)) {
        let ends = ((p.d.src_ip, p.d.src_port), (p.d.dst_ip, p.d.dst_port));
        if p.d.proto != Proto::Dns || (ends != here && ends != back) || p.raw.ts_us.abs_diff(of.raw.ts_us) > WINDOW_US {
            continue;
        }
        let Some((other_id, other_question, response)) = message(p) else { continue };
        if other_id != id || other_question != question {
            continue;
        }
        let slot = if response { &mut answer } else { &mut query };
        if slot.replace(p.raw.ts_us).is_some() {
            return None;
        }
    }
    answer?.checked_sub(query?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traffic::flows::Store;
    use crate::traffic::{sample, RawPacket};

    /// The first DNS query of the sample traffic and its answer.
    fn exchange() -> (RawPacket, RawPacket) {
        let mut store = Store::new(5000, 8 << 20);
        for raw in sample::packets(1_000_000_000, 1_060_000_000) {
            store.push(raw);
        }
        let all = store.packets();
        all.iter()
            .filter(|p| p.d.proto == Proto::Dns && message(p).is_some_and(|m| !m.2))
            .find_map(|q| {
                let key = message(q)?;
                let a = all.iter().find(|a| a.seq > q.seq && message(a).is_some_and(|m| m.2 && m.0 == key.0 && m.1 == key.1))?;
                Some((q.raw.clone(), a.raw.clone()))
            })
            .expect("the sample data asks a name server")
    }

    fn times(frames: &[(&RawPacket, u64)]) -> Vec<Option<u64>> {
        let mut store = Store::new(100, 1 << 20);
        for (raw, at) in frames {
            store.push(RawPacket { ts_us: *at, ..(*raw).clone() });
        }
        store.packets().iter().map(|p| answer_time(store.packets(), p)).collect()
    }

    #[test]
    fn measured_from_either_packet() {
        let (q, a) = exchange();
        assert_eq!(times(&[(&q, 1_000), (&a, 13_500)]), [Some(12_500), Some(12_500)]);
    }

    #[test]
    fn never_guessed() {
        let (q, a) = exchange();
        assert_eq!(times(&[(&q, 1_000)]), [None], "no answer");
        assert_eq!(times(&[(&a, 1_000)]), [None], "no query");
        assert_eq!(times(&[(&q, 1_000), (&q, 2_000), (&a, 3_000)]), [None, None, None], "asked twice");
        assert_eq!(times(&[(&q, 1_000), (&a, 2_000), (&a, 3_000)]), [None, None, None], "answered twice");
        assert_eq!(times(&[(&q, 1_000), (&a, 1_000 + 2 * WINDOW_US)]), [None, None], "another exchange");
    }
}
