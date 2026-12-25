//! TP-Link connector.
use super::{Config, Connector};

pub fn connect(_config: &Config) -> Result<Box<dyn Connector>, String> {
    Err("TP-Link is not supported yet".into())
}
