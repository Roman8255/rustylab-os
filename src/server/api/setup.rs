//! Easy setup: what the router shall be (router, access point or bridge) and the few settings
//! that go with it, in one request.
//!
//! * `GET /api/setup`: what it is now. Never a password, only whether there is one;
//! * `POST /api/setup` (token `config.apply` for `setup`): only what differs is written.
//!
//! All files are changed together through `server::safety`, so one "Keep" covers everything and
//! without it the router goes back to how it was.

use super::gateway::{sections, valid_id, Section};
use super::{safety::confirmed, ubus, unavailable, Answer};
use crate::server::http::Reply;
use crate::server::{safety, Host, Shared};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

const ASK: Duration = Duration::from_secs(8);
/// Time to find the router again and keep the change, in seconds.
pub const WINDOW: u64 = 180;

pub(super) fn get(sh: &Shared, path: &str) -> Option<Answer> {
    (path == "/api/setup").then(|| {
        let v = match Now::read(&sh.host) {
            Ok(now) => now.json(&sh.host),
            Err(why) => unavailable(why),
        };
        Ok(Reply::json(v))
    })
}

pub(super) fn post(sh: &Shared, path: &str, body: &Value, from: IpAddr) -> Option<Result<(), String>> {
    (path == "/api/setup").then(|| change(sh, body, from))
}

/// The settings as they are.
struct Now {
    network: Vec<Section>,
    dhcp: Vec<Section>,
    /// `None` on a router without Wi-Fi.
    wireless: Option<Vec<Section>>,
}

fn find<'a>(all: &'a [Section], kind: &str, id: &str) -> Option<&'a Section> {
    all.iter().find(|s| s.kind == kind && s.id == id)
}

/// The values of an option that may be written as a list.
fn many<'a>(s: &'a Section, key: &str) -> Vec<&'a str> {
    s.lists.get(key).map(|l| l.iter().flat_map(|v| v.split_whitespace()).collect()).unwrap_or_default()
}

fn prefix_of(mask: Ipv4Addr) -> Option<u8> {
    let bits = u32::from(mask);
    (bits.leading_ones() + bits.trailing_zeros() == 32).then_some(bits.leading_ones() as u8)
}

fn mask_of(prefix: u8) -> Ipv4Addr {
    Ipv4Addr::from(u32::MAX.checked_shl(32 - u32::from(prefix.min(32))).unwrap_or(0))
}

/// Address and prefix of an interface, written `192.0.2.1/24` or with a `netmask` beside it.
fn address(s: &Section) -> Option<(Ipv4Addr, u8)> {
    let first = many(s, "ipaddr").first().copied()?;
    match first.split_once('/') {
        Some((ip, bits)) => Some((ip.parse().ok()?, bits.parse().ok().filter(|b| *b <= 32)?)),
        None => Some((first.parse().ok()?, s.get("netmask").parse().ok().and_then(prefix_of).unwrap_or(32))),
    }
}

impl Now {
    fn read(h: &Host) -> Result<Now, &'static str> {
        let network = sections(h, "network")?;
        if find(&network, "interface", "lan").is_none() {
            return Err("This router has no home network called lan.");
        }
        Ok(Now { network, dhcp: sections(h, "dhcp")?, wireless: sections(h, "wireless").ok().filter(|w| w.iter().any(|s| s.kind == "wifi-device")) })
    }

    fn lan(&self) -> Option<&Section> {
        find(&self.network, "interface", "lan")
    }

    fn wan(&self) -> Option<&Section> {
        find(&self.network, "interface", "wan")
    }

    fn pool(&self) -> Option<&Section> {
        self.dhcp.iter().find(|s| s.kind == "dhcp" && s.get("interface") == "lan")
    }

    /// The device section of the bridge the home network is on.
    fn bridge(&self) -> Option<&Section> {
        let name = self.lan()?.get("device");
        self.network.iter().find(|s| s.kind == "device" && s.get("type") == "bridge" && s.get("name") == name && valid_id(&s.id))
    }

    /// The device the internet cable is plugged into.
    fn wan_port(&self) -> Option<&str> {
        let port = self.wan()?.get("device");
        let fine = !port.is_empty() && port.len() <= 15 && port.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) && !port.starts_with(['-', '.']);
        (fine && Some(port) != self.lan().map(|l| l.get("device"))).then_some(port)
    }

    fn wan_off(&self) -> bool {
        self.wan().is_none_or(|w| w.get("disabled") == "1")
    }

    fn dhcp_off(&self) -> bool {
        self.pool().is_none_or(|p| p.get("ignore") == "1")
    }

    fn radios(&self) -> impl Iterator<Item = &Section> {
        self.wireless.iter().flatten().filter(|s| s.kind == "wifi-device" && valid_id(&s.id))
    }

    /// The network a radio gives the home: the first access point on `lan`.
    fn ap(&self, radio: &str) -> Option<&Section> {
        self.wireless.iter().flatten().find(|s| s.kind == "wifi-iface" && s.get("device") == radio && s.get("mode") == "ap" && many(s, "network").contains(&"lan") && valid_id(&s.id))
    }

    fn wifi_on(&self) -> bool {
        self.radios().any(|r| r.get("disabled") != "1" && self.ap(&r.id).is_some_and(|a| a.get("disabled") != "1"))
    }

    fn mode(&self) -> &'static str {
        match (self.wan_off(), self.dhcp_off()) {
            (false, false) => "router",
            (true, true) if self.wifi_on() => "ap",
            (true, true) => "bridge",
            _ => "other",
        }
    }

    /// An internet port that is taken out of use: this is an access point or bridge.
    fn set_aside(&self) -> bool {
        self.wan().is_some() && self.wan_off()
    }

    /// Why this router cannot be turned into an access point or bridge, or back.
    fn cannot_switch(&self) -> Option<&'static str> {
        // no internet line: there is no port to move, only DHCP and the address change
        self.wan()?;
        if self.network.iter().any(|s| s.kind == "bridge-vlan") {
            Some("The home network uses VLAN filtering. Change the mode in LuCI.")
        } else if self.bridge().is_none() {
            Some("The home network of this router is no bridge. Change the mode in LuCI.")
        } else if self.wan_port().is_none() {
            Some("The internet port of this router cannot be told. Change the mode in LuCI.")
        } else {
            None
        }
    }

    fn json(&self, h: &Host) -> Value {
        let lan = self.lan().and_then(address);
        let option = |s: Option<&Section>, k: &str| s.map(|s| s.get(k).to_string()).unwrap_or_default();
        let wan = self.wan();
        let radios: Vec<Value> = self
            .radios()
            .map(|r| {
                let ap = self.ap(&r.id);
                json!({"id": r.id, "band": band(r), "country": r.get("country"), "ssid": option(ap, "ssid"),
                    "on": r.get("disabled") != "1" && ap.is_some_and(|a| a.get("disabled") != "1"),
                    "hasKey": ap.is_some_and(|a| !a.get("key").is_empty()), "encryption": option(ap, "encryption")})
            })
            .collect();
        json!({
            "available": true,
            "mode": self.mode(),
            "cannotSwitch": self.cannot_switch(),
            "wan": wan.map(|w| json!({"proto": w.get("proto"), "user": w.get("username"), "hasPassword": !w.get("password").is_empty(),
                "ipaddr": address(w).map(|a| a.0.to_string()), "netmask": address(w).map(|a| mask_of(a.1).to_string()),
                "gateway": w.get("gateway"), "dns": many(w, "dns").join(" ")})),
            "lan": {"ip": lan.map(|a| a.0.to_string()), "netmask": lan.map(|a| mask_of(a.1).to_string()),
                "gateway": option(self.lan(), "gateway"), "dns": self.lan().map(|l| many(l, "dns").join(" ")).unwrap_or_default()},
            "dhcp": {"on": !self.dhcp_off(), "start": option(self.pool(), "start"), "limit": option(self.pool(), "limit"), "leasetime": option(self.pool(), "leasetime")},
            "upstream": upstream(h),
            "wifi": {"available": self.wireless.is_some(), "radios": radios},
        })
    }
}

fn band(radio: &Section) -> Option<&'static str> {
    match (radio.get("band"), radio.get("hwmode")) {
        ("2g", _) | ("", "11b" | "11g") => Some("2.4 GHz"),
        ("5g", _) | ("", "11a") => Some("5 GHz"),
        ("6g", _) => Some("6 GHz"),
        ("60g", _) => Some("60 GHz"),
        _ => None,
    }
}

/// The address the router has from another one, when that is a private network: what an access
/// point behind it can go on using.
fn upstream(h: &Host) -> Value {
    let Ok(v) = ubus(h, "network.interface.wan", "status", None, ASK, "") else { return Value::Null };
    let first = &v["ipv4-address"][0];
    let Some((ip, prefix)) = first["address"].as_str().and_then(|a| a.parse::<Ipv4Addr>().ok()).zip(first["mask"].as_u64().and_then(|m| u8::try_from(m).ok()).filter(|m| *m <= 32)) else {
        return Value::Null;
    };
    if !ip.is_private() {
        return Value::Null;
    }
    let gateway = v["route"].as_array().into_iter().flatten().find(|r| r["target"] == "0.0.0.0" && r["mask"] == 0).and_then(|r| r["nexthop"].as_str()).filter(|n| n.parse::<Ipv4Addr>().is_ok());
    let dns: Vec<&str> = v["dns-server"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|d| d.parse::<Ipv4Addr>().is_ok()).collect();
    json!({"ip": ip.to_string(), "netmask": mask_of(prefix).to_string(), "gateway": gateway, "dns": dns.join(" ")})
}

// ---- the change

/// The commands for one settings file.
#[derive(Default)]
struct Edits(Vec<(&'static str, String)>);

impl Edits {
    /// Sets an option, unless it says that already.
    fn set(&mut self, file: &str, s: &Section, key: &str, value: &str) {
        if s.get(key) != value {
            self.0.push(("set", format!("{file}.{}.{key}={value}", s.id)));
        }
    }

    fn delete(&mut self, file: &str, s: &Section, key: &str) {
        if s.options.contains_key(key) {
            self.0.push(("delete", format!("{file}.{}.{key}", s.id)));
        }
    }
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v[key].as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn ip(value: &str, what: &'static str) -> Result<Ipv4Addr, String> {
    value.parse::<Ipv4Addr>().ok().filter(|a| !a.is_unspecified() && !a.is_loopback() && !a.is_multicast() && !a.is_broadcast()).ok_or_else(|| what.into())
}

fn netmask(value: &str) -> Result<u8, String> {
    value.parse::<Ipv4Addr>().ok().and_then(prefix_of).filter(|p| (8..=30).contains(p)).ok_or_else(|| "the netmask is not valid".into())
}

/// An address for a machine in a network: not the network itself and not its broadcast address.
fn host_in(address: Ipv4Addr, prefix: u8) -> Result<(), String> {
    let rest = u32::from(address) & !u32::from(mask_of(prefix));
    (rest != 0 && rest != !u32::from(mask_of(prefix))).then_some(()).ok_or_else(|| "this address cannot be given to a device".into())
}

fn same_network(a: Ipv4Addr, b: Ipv4Addr, prefix: u8) -> bool {
    u32::from(a) & u32::from(mask_of(prefix)) == u32::from(b) & u32::from(mask_of(prefix))
}

/// A gateway and name servers that go with `address`; empty when not given.
fn way_out(v: &Value, address: Ipv4Addr, prefix: u8) -> Result<(String, String), String> {
    let gateway = match text(v, "gateway") {
        Some(g) => {
            let g = ip(g, "the gateway is not a valid address")?;
            if g == address || !same_network(g, address, prefix) {
                return Err("the gateway has to be another address in the same network".into());
            }
            g.to_string()
        }
        None => String::new(),
    };
    let dns = text(v, "dns").unwrap_or("").split([' ', ',']).filter(|d| !d.is_empty()).map(|d| ip(d, "a DNS server is not a valid address").map(|d| d.to_string())).collect::<Result<Vec<_>, _>>()?;
    if dns.len() > 4 {
        return Err("too many DNS servers".into());
    }
    Ok((gateway, dns.join(" ")))
}

/// A user name or password of a provider: printable, not too long.
fn secret(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

/// The internet line, for a router.
fn internet(now: &Now, want: &Value, net: &mut Edits) -> Result<(), String> {
    let proto = text(want, "proto").unwrap_or("keep");
    if proto == "keep" {
        return Ok(());
    }
    let wan = now.wan().ok_or("The router has no interface called wan.")?;
    match proto {
        "dhcp" => {}
        "pppoe" => {
            let user = text(want, "user").unwrap_or(wan.get("username"));
            let password = want["password"].as_str().filter(|p| !p.is_empty());
            if !secret(user) {
                return Err("type the user name your provider gave you".into());
            }
            if !password.map_or(!wan.get("password").is_empty(), secret) {
                return Err("type the password your provider gave you".into());
            }
            net.set("network", wan, "username", user);
            if let Some(p) = password {
                net.set("network", wan, "password", p);
            }
        }
        "static" => {
            let address = ip(text(want, "ipaddr").unwrap_or(""), "the internet address is not valid")?;
            let prefix = netmask(text(want, "netmask").unwrap_or(""))?;
            host_in(address, prefix)?;
            let (gateway, dns) = way_out(want, address, prefix)?;
            if gateway.is_empty() {
                return Err("type the gateway your provider gave you".into());
            }
            net.set("network", wan, "ipaddr", &address.to_string());
            net.set("network", wan, "netmask", &mask_of(prefix).to_string());
            net.set("network", wan, "gateway", &gateway);
            if !dns.is_empty() {
                net.set("network", wan, "dns", &dns);
            }
        }
        _ => return Err("unknown kind of internet connection".into()),
    }
    net.set("network", wan, "proto", proto);
    Ok(())
}

/// The address of the router in the home network.
fn home(now: &Now, mode: &str, want: &Value, net: &mut Edits) -> Result<(Ipv4Addr, u8), String> {
    let lan = now.lan().ok_or("This router has no home network called lan.")?;
    let before = address(lan);
    let (given_ip, given_mask) = (text(want, "ip"), text(want, "netmask"));
    // an access point that asks another router for its address may go on doing so
    if mode != "router" && given_ip.is_none() && given_mask.is_none() && before.is_none() {
        return Ok((Ipv4Addr::UNSPECIFIED, 24));
    }
    let address = match given_ip {
        Some(a) => ip(a, "the router address is not valid")?,
        None => before.ok_or("type an address for the router")?.0,
    };
    let prefix = match given_mask {
        Some(m) => netmask(m)?,
        None => before.map_or(24, |a| a.1),
    };
    if given_ip.is_some() || given_mask.is_some() {
        host_in(address, prefix)?;
        if before != Some((address, prefix)) {
            if many(lan, "ipaddr").len() > 1 {
                return Err("The home network has several addresses. Change them in LuCI.".into());
            }
            // the netmask first: the old way of writing the address with its prefix goes away
            net.set("network", lan, "netmask", &mask_of(prefix).to_string());
            net.0.push(("set", format!("network.lan.ipaddr={address}")));
        }
    }
    if given_ip.is_some() {
        net.set("network", lan, "proto", "static");
    }
    let asks = given_ip.is_none() && lan.get("proto") == "dhcp";
    // behind another router it has to know the way out, or it is likely to take that one's address
    if mode != "router" && !now.dhcp_off() && !asks && text(want, "gateway").is_none() && lan.get("gateway").is_empty() {
        return Err("type the gateway of the other router".into());
    }
    if mode == "router" && now.set_aside() {
        // left over from being an access point: they would send the traffic back into the home
        net.delete("network", lan, "gateway");
        net.delete("network", lan, "dns");
    } else if mode != "router" {
        let (gateway, dns) = way_out(want, address, prefix)?;
        if want.get("gateway").is_some() {
            if gateway.is_empty() {
                net.delete("network", lan, "gateway");
            } else {
                net.set("network", lan, "gateway", &gateway);
            }
        }
        if want.get("dns").is_some() {
            if dns.is_empty() {
                net.delete("network", lan, "dns");
            } else if many(lan, "dns").join(" ") != dns {
                net.set("network", lan, "dns", &dns);
            }
        }
    }
    Ok((address, prefix))
}

fn valid_lease(s: &str) -> bool {
    if s == "infinite" {
        return true;
    }
    let (digits, unit) = s.split_at(s.len().saturating_sub(1));
    let number = digits.parse::<u32>().ok().filter(|_| digits.bytes().all(|b| b.is_ascii_digit()));
    matches!((number, unit), (Some(n), "m") if (2..=100_000).contains(&n)) || matches!((number, unit), (Some(n), "h") if (1..=10_000).contains(&n))
}

/// The DHCP server of a router.
fn pool(now: &Now, want: &Value, address: Ipv4Addr, prefix: u8, dhcp: &mut Edits) -> Result<(), String> {
    let Some(p) = now.pool() else {
        return if want["on"] == false { Ok(()) } else { Err("The router has no DHCP settings for the home network.".into()) };
    };
    let on = want["on"].as_bool().unwrap_or(!now.dhcp_off() || now.wan_off());
    if !on {
        dhcp.set("dhcp", p, "ignore", "1");
        return Ok(());
    }
    let number = |key: &str, fallback: u32| match text(want, key).or_else(|| Some(p.get(key)).filter(|v| !v.is_empty())) {
        Some(v) => v.parse::<u32>().map_err(|_| "the address range is not a number".to_string()),
        None => Ok(fallback),
    };
    let (start, limit) = (number("start", 100)?, number("limit", 150)?);
    // checked also when only the router moved: the range is counted from the start of its network
    let hosts = !u32::from(mask_of(prefix));
    let end = u64::from(start) + u64::from(limit);
    if start == 0 || limit == 0 || end > u64::from(hosts) {
        return Err("the address range does not fit into the network".into());
    }
    let own = u32::from(address) & hosts;
    if own >= start && u64::from(own) < end {
        return Err("the address of the router is inside the address range".into());
    }
    if text(want, "start").is_some() || p.get("start").is_empty() {
        dhcp.set("dhcp", p, "start", &start.to_string());
    }
    if text(want, "limit").is_some() || p.get("limit").is_empty() {
        dhcp.set("dhcp", p, "limit", &limit.to_string());
    }
    if let Some(t) = text(want, "leasetime") {
        if !valid_lease(t) {
            return Err("write the lease time like 12h or 30m".into());
        }
        dhcp.set("dhcp", p, "leasetime", t);
    }
    if p.options.contains_key("ignore") {
        dhcp.set("dhcp", p, "ignore", "0");
    }
    for key in ["dhcpv6", "ra"] {
        // switched off by being an access point; else somebody wanted it off
        if now.set_aside() && p.get(key) == "disabled" {
            dhcp.set("dhcp", p, key, "server");
        }
    }
    Ok(())
}

/// Turns the internet port into one more home port, or back.
fn switch(now: &Now, mode: &str, net: &mut Edits, dhcp: &mut Edits) -> Result<(), String> {
    let away = mode != "router";
    if now.wan().is_none() {
        if let Some(p) = now.pool().filter(|_| away) {
            dhcp.set("dhcp", p, "ignore", "1");
        }
        return Ok(());
    }
    // a router that is one already keeps its ports and its internet line as they are
    if !away && !now.wan_off() {
        return Ok(());
    }
    if let Some(why) = now.cannot_switch() {
        // one set up as an access point elsewhere can still get its Wi-Fi from here
        return if away && now.wan_off() && now.dhcp_off() { Ok(()) } else { Err(why.into()) };
    }
    let (Some(bridge), Some(port), Some(wan)) = (now.bridge(), now.wan_port(), now.wan()) else { return Err("this router cannot change its mode".into()) };
    let inside = many(bridge, "ports").contains(&port);
    if away && !inside {
        net.0.push(("add_list", format!("network.{}.ports={port}", bridge.id)));
    } else if !away && inside {
        net.0.push(("del_list", format!("network.{}.ports={port}", bridge.id)));
    }
    let off = if away { "1" } else { "0" };
    net.set("network", wan, "disabled", off);
    if let Some(wan6) = find(&now.network, "interface", "wan6") {
        net.set("network", wan6, "disabled", off);
    }
    if let Some(p) = now.pool().filter(|_| away) {
        dhcp.set("dhcp", p, "ignore", "1");
        for key in ["dhcpv6", "ra"] {
            if p.options.contains_key(key) {
                dhcp.set("dhcp", p, key, "disabled");
            }
        }
    }
    Ok(())
}

/// Network name and password, the same on every radio.
fn wifi(now: &Now, mode: &str, want: &Value, out: &mut Edits) -> Result<(), String> {
    // a bridge is cables only
    if mode == "bridge" {
        for r in now.radios() {
            for a in now.wireless.iter().flatten().filter(|a| a.kind == "wifi-iface" && a.get("device") == r.id && a.get("mode") == "ap" && many(a, "network").contains(&"lan") && valid_id(&a.id)) {
                out.set("wireless", a, "disabled", "1");
            }
        }
        return Ok(());
    }
    if want.is_null() {
        return Ok(());
    }
    if now.radios().next().is_none() {
        return Err("This router has no Wi-Fi.".into());
    }
    // without `on` what is switched off stays off, and no network is added
    let enable = want["on"] == true;
    if want["on"] == false {
        for a in now.radios().filter_map(|r| now.ap(&r.id)) {
            out.set("wireless", a, "disabled", "1");
        }
        return Ok(());
    }
    // the spaces of a name and a password are part of them
    let ssid = want["ssid"].as_str().filter(|s| !s.is_empty());
    if ssid.is_some_and(|s| s.len() > 32 || s.chars().any(char::is_control)) {
        return Err("the network name needs 1 to 32 characters".into());
    }
    let key = want["key"].as_str().filter(|k| !k.is_empty());
    if key.is_some_and(|k| !(8..=63).contains(&k.len()) || !k.bytes().all(|b| (0x20..=0x7e).contains(&b))) {
        return Err("the Wi-Fi password needs 8 to 63 characters without accents".into());
    }
    let country = text(want, "country");
    if country.is_some_and(|c| c.len() != 2 || !c.bytes().all(|b| b.is_ascii_uppercase())) {
        return Err("the country is two capital letters".into());
    }
    for r in now.radios() {
        let six = r.get("band") == "6g";
        let ap = now.ap(&r.id);
        if ap.is_none() && !enable {
            continue;
        }
        let has_key = ap.is_some_and(|a| !a.get("key").is_empty());
        let old = ap.map_or("", |a| a.get("encryption"));
        let guarded = old.starts_with("psk") || old.starts_with("sae") || old.starts_with("wpa");
        // never a network that is open to everyone
        if enable && key.is_none() && !(has_key && guarded) {
            return Err("type a Wi-Fi password".into());
        }
        // a network that signs in against a server keeps doing so until a password is typed
        let encryption = match () {
            () if six && !old.starts_with("sae") && (enable || key.is_some()) => Some("sae"),
            () if key.is_some() && !(old.starts_with("psk2") || old.starts_with("sae")) => Some("psk2"),
            () => None,
        };
        let new;
        let a = match ap {
            Some(a) => a,
            None => {
                let id = format!("rustylab_{}", r.id);
                if ssid.is_none() {
                    return Err("type a network name".into());
                }
                out.0.push(("set", format!("wireless.{id}=wifi-iface")));
                new = Section { id, kind: "wifi-iface".into(), options: Default::default(), lists: Default::default() };
                out.set("wireless", &new, "device", &r.id);
                out.set("wireless", &new, "mode", "ap");
                out.set("wireless", &new, "network", "lan");
                &new
            }
        };
        if let Some(s) = ssid {
            out.set("wireless", a, "ssid", s);
        }
        if let Some(e) = encryption {
            out.set("wireless", a, "encryption", e);
        }
        if let Some(k) = key {
            out.set("wireless", a, "key", k);
        }
        if enable && a.get("disabled") == "1" {
            out.set("wireless", a, "disabled", "0");
        }
        if enable && r.get("disabled") == "1" {
            out.set("wireless", r, "disabled", "0");
        }
        if let Some(c) = country {
            out.set("wireless", r, "country", c);
        }
    }
    Ok(())
}

/// The commands a request comes to, per file.
fn plan(now: &Now, body: &Value) -> Result<[(&'static str, Edits); 3], String> {
    let mode = body["mode"].as_str().unwrap_or("");
    if !["router", "ap", "bridge"].contains(&mode) {
        return Err("unknown request".into());
    }
    let [mut dhcp, mut wireless, mut net] = <[Edits; 3]>::default();
    switch(now, mode, &mut net, &mut dhcp)?;
    let (address, prefix) = home(now, mode, &body["lan"], &mut net)?;
    if mode == "router" {
        internet(now, &body["wan"], &mut net)?;
        // a range that nobody touched is left alone, however unusual it is
        if now.set_aside() || !body["dhcp"].is_null() || !body["lan"].is_null() {
            pool(now, &body["dhcp"], address, prefix, &mut dhcp)?;
        }
    }
    wifi(now, mode, &body["wifi"], &mut wireless)?;
    Ok([("dhcp", dhcp), ("wireless", wireless), ("network", net)])
}

fn change(sh: &Shared, body: &Value, from: IpAddr) -> Result<(), String> {
    confirmed(sh, body, "config.apply", "setup", from)?;
    let h = &sh.host;
    let now = Now::read(h)?;
    let (mut edits, mut services) = (Vec::new(), Vec::new());
    for (file, commands) in plan(&now, body)? {
        if commands.0.is_empty() {
            continue;
        }
        let commands: Vec<(&str, &str)> = commands.0.iter().map(|(op, arg)| (*op, arg.as_str())).collect();
        edits.push(safety::stage_uci(h, file, &commands)?);
        if file == "dhcp" {
            services.extend(["dnsmasq", "odhcpd"].into_iter().filter(|s| h.read(&format!("/etc/init.d/{s}")).is_some()));
        }
    }
    if edits.is_empty() {
        return Err("nothing would change".into());
    }
    // The network last: with a new address of the router the agent is restarted, and nothing
    // may be left to do after that. It also takes up the Wi-Fi.
    if edits.iter().any(|e| e.file != "dhcp") {
        services.push("network");
    }
    safety::apply_within(h, &edits, &services, WINDOW)?;
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "setup_tests.rs"]
mod tests;
