//! SNMP connector.
use super::{Config, Connector};

pub fn connect(_config: &Config) -> Result<Box<dyn Connector>, String> {
    Err("SNMP is not supported yet".into())
}
