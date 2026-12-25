//! Read-only connectors for routers that are not OpenWrt. No window code here.
//!
//! Each kind of router lives in its own file and implements [`Connector`]. A value the router
//! does not report stays `None`: it must never be shown as a real zero.
//! Try one against a real router with `--probe <kind> <address> [--user name]`,
//! password in `RUSTYLAB_ROUTER_PASS`.
pub mod huawei;
pub mod snmp;
pub mod tplink;
pub mod upnp;
// the agent has no window to poll for
#[cfg(feature = "gui")]
pub mod worker;

#[derive(Clone, Default)]
pub struct Config {
    /// Address of the router, e.g. `192.168.1.1`.
    pub host: String,
    pub user: String,
    pub password: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Upnp,
    TpLink,
    Huawei,
    Snmp,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Upnp, Kind::TpLink, Kind::Huawei, Kind::Snmp];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Upnp => "upnp",
            Kind::TpLink => "tplink",
            Kind::Huawei => "huawei",
            Kind::Snmp => "snmp",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == s)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Client {
    pub name: String,
    pub ip: String,
    pub mac: String,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub model: Option<String>,
    pub uptime_s: Option<u64>,
    pub load1: Option<f32>,
    pub mem_total: Option<u64>,
    pub mem_free: Option<u64>,
    pub wan_ip: Option<String>,
    /// Byte counters since the router chose to start counting; rates come from two readings.
    pub wan_rx_bytes: Option<u64>,
    pub wan_tx_bytes: Option<u64>,
    /// `None` when the router cannot list its clients.
    pub clients: Option<Vec<Client>>,
}

pub trait Connector: Send {
    /// Reads the current state. Must not change anything on the router.
    fn poll(&mut self) -> Result<Status, String>;
}

pub fn connect(kind: Kind, config: &Config) -> Result<Box<dyn Connector>, String> {
    match kind {
        Kind::Upnp => upnp::connect(config),
        Kind::TpLink => tplink::connect(config),
        Kind::Huawei => huawei::connect(config),
        Kind::Snmp => snmp::connect(config),
    }
}

/// `--probe <kind> <address>`: connect, read once and print what the router reported.
pub fn probe(args: &[String]) -> Result<String, String> {
    let at = args.iter().position(|a| a == "--probe").ok_or("no --probe")?;
    let kinds = Kind::ALL.map(Kind::id).join(", ");
    let kind = args.get(at + 1).and_then(|s| Kind::parse(s)).ok_or(format!("router kind must be one of: {kinds}"))?;
    let host = args.get(at + 2).ok_or("router address is missing")?.clone();
    let user = args.iter().position(|a| a == "--user").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
    let password = std::env::var("RUSTYLAB_ROUTER_PASS").unwrap_or_default();
    let status = connect(kind, &Config { host, user, password })?.poll()?;
    Ok(format!("{status:#?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip() {
        for k in Kind::ALL {
            assert_eq!(Kind::parse(k.id()), Some(k));
        }
        assert_eq!(Kind::parse("other"), None);
    }
}
