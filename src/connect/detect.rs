//! Finds out what kind of router answers at an address. It never sends the user's password:
//! trying it against every connector could lock the account, so only the connector that
//! matches gets it afterwards.

use std::time::Duration;

use super::{connect, Config, Kind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    OpenWrt,
    Router(Kind),
}

pub fn detect(host: &str) -> Result<Found, String> {
    let host = super::host_of(host)?;
    let base = format!("http://{host}");
    let agent = crate::http::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(4)).build();
    let text = |r: Result<crate::http::Response, crate::http::Error>| match r {
        Ok(r) | Err(crate::http::Error::Status(_, r)) => {
            let mut bytes = Vec::new();
            let _ = std::io::Read::read_to_end(&mut std::io::Read::take(r.into_reader(), 1 << 20), &mut bytes);
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
        Err(_) => None,
    };
    let page = text(agent.get(&format!("{base}/")).call());
    if let Some(page) = &page {
        if super::huawei_ont::is_login_page(page) {
            return Ok(Found::Router(Kind::HuaweiOnt));
        }
        // the answers below are matched on their content: many routers say 200 to anything
        let ubus = r#"{"jsonrpc":"2.0","id":1,"method":"list","params":["00000000000000000000000000000000","*"]}"#;
        if text(agent.post(&format!("{base}/ubus")).send_string(ubus)).is_some_and(|t| t.contains("\"jsonrpc\"")) {
            return Ok(Found::OpenWrt);
        }
        if text(agent.post(&format!("{base}/cgi-bin/luci/;stok=/login?form=keys&operation=read")).call()).is_some_and(|t| t.contains("\"password\"") && t.contains("\"success\"")) {
            return Ok(Found::Router(Kind::TpLink));
        }
        if text(agent.get(&format!("{base}/api/webserver/SesTokInfo")).call()).is_some_and(|t| t.contains("<SesInfo>")) {
            return Ok(Found::Router(Kind::Huawei));
        }
    }
    // neither of these two needs the user's password
    for (kind, community) in [(Kind::Upnp, ""), (Kind::Snmp, "public")] {
        let config = Config { host: host.clone(), user: String::new(), password: community.into() };
        if connect(kind, &config).and_then(|mut r| r.poll()).is_ok() {
            return Ok(Found::Router(kind));
        }
    }
    Err(match page {
        Some(_) => "no supported router was recognised at this address".into(),
        None => "cannot reach the router".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::tests::serve;

    #[test]
    fn recognises_without_signing_in() {
        let (host, seen) = serve(|_, path, _| match path {
            "/" => (200, "", "url:'/asp/GetRandCount.asp'; action='/login.cgi'".into()),
            _ => (404, "", String::new()),
        });
        assert_eq!(detect(&host), Ok(Found::Router(Kind::HuaweiOnt)));
        assert_eq!(*seen.lock().unwrap(), ["GET /"]);

        let (host, seen) = serve(|_, path, _| match path {
            "/ubus" => (200, "", r#"{"jsonrpc":"2.0","id":1,"result":[]}"#.into()),
            _ => (200, "", "<html></html>".into()),
        });
        assert_eq!(detect(&host), Ok(Found::OpenWrt));
        assert!(!seen.lock().unwrap().iter().any(|r| r.contains("login")));
    }
}
