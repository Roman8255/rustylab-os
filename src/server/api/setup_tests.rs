use super::super::testing::{post as send, put, Fake};
use super::*;
use crate::server::testkit::get_json;

const NETWORK: &str = "network.lan=interface
network.lan.device='br-lan'
network.lan.proto='static'
network.lan.ipaddr='192.168.1.1/24'
network.cfg030f15=device
network.cfg030f15.name='br-lan'
network.cfg030f15.type='bridge'
network.cfg030f15.ports='lan1' 'lan2'
network.wan=interface
network.wan.device='eth1'
network.wan.proto='pppoe'
network.wan.username='sample-user'
network.wan.password='sample-pppoe-secret'
network.wan6=interface
network.wan6.device='eth1'
network.wan6.proto='dhcpv6'
";
const DHCP: &str = "dhcp.lan=dhcp
dhcp.lan.interface='lan'
dhcp.lan.start='100'
dhcp.lan.limit='150'
dhcp.lan.leasetime='12h'
dhcp.lan.dhcpv6='server'
dhcp.lan.ra='server'
";
const WIRELESS: &str = "wireless.radio0=wifi-device
wireless.radio0.band='2g'
wireless.radio0.disabled='1'
wireless.default_radio0=wifi-iface
wireless.default_radio0.device='radio0'
wireless.default_radio0.mode='ap'
wireless.default_radio0.network='lan'
wireless.default_radio0.ssid='OpenWrt'
wireless.default_radio0.encryption='none'
wireless.radio1=wifi-device
wireless.radio1.band='6g'
";

fn now(network: &str, dhcp: &str, wireless: &str) -> Now {
    use super::super::gateway::parse_uci;
    Now { network: parse_uci("network", network), dhcp: parse_uci("dhcp", dhcp), wireless: (!wireless.is_empty()).then(|| parse_uci("wireless", wireless)) }
}

fn usual() -> Now {
    now(NETWORK, DHCP, WIRELESS)
}

/// The arguments per file, `set ` left out.
fn lines(plan: [(&str, Edits); 3]) -> Vec<String> {
    plan.into_iter().flat_map(|(_, e)| e.0).map(|(op, arg)| if op == "set" { arg } else { format!("{op} {arg}") }).collect()
}

fn planned(n: &Now, body: Value) -> Result<Vec<String>, String> {
    plan(n, &body).map(lines)
}

#[test]
fn an_access_point_joins_the_ports_and_stops_dhcp() {
    let body = json!({"mode": "ap", "lan": {"ip": "192.168.0.2", "netmask": "255.255.255.0", "gateway": "192.168.0.1", "dns": "192.168.0.1"},
        "wifi": {"on": true, "ssid": "Home net", "key": "a long passphrase"}});
    assert_eq!(planned(&usual(), body).unwrap(), [
        "dhcp.lan.ignore=1", "dhcp.lan.dhcpv6=disabled", "dhcp.lan.ra=disabled",
        "wireless.default_radio0.ssid=Home net", "wireless.default_radio0.encryption=psk2", "wireless.default_radio0.key=a long passphrase", "wireless.radio0.disabled=0",
        "wireless.rustylab_radio1=wifi-iface", "wireless.rustylab_radio1.device=radio1", "wireless.rustylab_radio1.mode=ap", "wireless.rustylab_radio1.network=lan",
        "wireless.rustylab_radio1.ssid=Home net", "wireless.rustylab_radio1.encryption=sae", "wireless.rustylab_radio1.key=a long passphrase",
        "add_list network.cfg030f15.ports=eth1", "network.wan.disabled=1", "network.wan6.disabled=1",
        "network.lan.netmask=255.255.255.0", "network.lan.ipaddr=192.168.0.2", "network.lan.gateway=192.168.0.1", "network.lan.dns=192.168.0.1",
    ]);
}

#[test]
fn a_bridge_switches_the_wifi_off_and_a_router_takes_its_port_back() {
    let n = usual();
    let got = planned(&n, json!({"mode": "bridge", "lan": {"gateway": "192.168.1.254"}, "wifi": {"ssid": "ignored"}})).unwrap();
    assert!(got.contains(&"wireless.default_radio0.disabled=1".to_string()) && !got.iter().any(|l| l.contains("ignored")), "{got:?}");

    let ap = now(
        &NETWORK.replace("'lan1' 'lan2'", "'lan1' 'lan2' 'eth1'").replace("network.wan.proto", "network.wan.disabled='1'\nnetwork.wan.proto").replace("network.wan6.proto", "network.wan6.disabled='1'\nnetwork.wan6.proto")
            .replace("network.cfg030f15=device", "network.lan.gateway='192.168.0.1'\nnetwork.cfg030f15=device"),
        &DHCP.replace("dhcpv6='server'", "dhcpv6='disabled'").replace("ra='server'", "ra='disabled'\ndhcp.lan.ignore='1'"),
        "",
    );
    assert_eq!(ap.mode(), "bridge");
    assert_eq!(planned(&ap, json!({"mode": "router"})).unwrap(), [
        "dhcp.lan.ignore=0", "dhcp.lan.dhcpv6=server", "dhcp.lan.ra=server",
        "del_list network.cfg030f15.ports=eth1", "network.wan.disabled=0", "network.wan6.disabled=0", "delete network.lan.gateway",
    ]);
}

#[test]
fn a_router_changes_only_what_differs() {
    let n = usual();
    assert_eq!(n.mode(), "router");
    assert!(planned(&n, json!({"mode": "router", "wan": {"proto": "keep"}, "lan": {"ip": "192.168.1.1", "netmask": "255.255.255.0"}, "dhcp": {"on": true, "start": "100"}})).unwrap().is_empty());
    assert_eq!(planned(&n, json!({"mode": "router", "wan": {"proto": "dhcp"}, "dhcp": {"on": false}})).unwrap(), ["dhcp.lan.ignore=1", "network.wan.proto=dhcp"]);
    assert_eq!(planned(&n, json!({"mode": "router", "dhcp": {"start": "20", "limit": "50", "leasetime": "30m"}})).unwrap(), ["dhcp.lan.start=20", "dhcp.lan.limit=50", "dhcp.lan.leasetime=30m"]);
    // the password stays when none is typed
    assert_eq!(planned(&n, json!({"mode": "router", "wan": {"proto": "pppoe", "user": "other"}})).unwrap(), ["network.wan.username=other"]);
    let fixed = planned(&n, json!({"mode": "router", "wan": {"proto": "static", "ipaddr": "203.0.113.5", "netmask": "255.255.255.0", "gateway": "203.0.113.1", "dns": "198.51.100.53, 198.51.100.54"}})).unwrap();
    assert!(fixed.contains(&"network.wan.dns=198.51.100.53 198.51.100.54".to_string()) && fixed.last().unwrap() == "network.wan.proto=static", "{fixed:?}");
}

#[test]
fn bad_input_is_refused() {
    let n = usual();
    let no = |body: Value, part: &str| {
        let e = planned(&n, body.clone()).err().unwrap_or_default();
        assert!(e.contains(part), "{body}: {e:?}");
    };
    no(json!({"mode": "repeater"}), "unknown");
    no(json!({"mode": "router", "lan": {"ip": "192.168.1.0"}}), "cannot be given");
    no(json!({"mode": "router", "lan": {"ip": "example"}}), "not valid");
    no(json!({"mode": "router", "lan": {"netmask": "255.0.255.0"}}), "netmask");
    no(json!({"mode": "router", "lan": {"ip": "192.168.1.120"}}), "inside the address range");
    no(json!({"mode": "router", "dhcp": {"start": "200"}}), "does not fit");
    no(json!({"mode": "router", "dhcp": {"leasetime": "soon"}}), "lease time");
    no(json!({"mode": "router", "wan": {"proto": "static", "ipaddr": "203.0.113.5", "netmask": "255.255.255.0", "gateway": "192.0.2.1"}}), "same network");
    no(json!({"mode": "ap", "lan": {"gateway": "10.0.0.1"}}), "same network");
    no(json!({"mode": "router", "wifi": {"ssid": "x", "key": "short"}}), "8 to 63");
    no(json!({"mode": "router", "wifi": {"ssid": "a name that is far longer than thirty two bytes", "key": "a long passphrase"}}), "32");
    // the network is open now: it does not stay so
    no(json!({"mode": "router", "wifi": {"on": true, "ssid": "Home"}}), "type a Wi-Fi password");
    no(json!({"mode": "ap"}), "gateway of the other router");
    no(json!({"mode": "router", "wifi": {"ssid": "Home", "key": "a long passphrase", "country": "sk"}}), "country");
}

#[test]
fn a_router_it_cannot_switch_says_why() {
    let why = |network: &str| now(network, DHCP, "").cannot_switch().unwrap_or("");
    assert_eq!(why(NETWORK), "");
    assert!(why(&format!("{NETWORK}network.cfg1=bridge-vlan\n")).contains("VLAN"));
    assert!(why(&NETWORK.replace("type='bridge'", "type='8021q'")).contains("no bridge"));
    assert!(why(&NETWORK.replace("network.wan.device='eth1'", "network.wan.device='@lan'")).contains("cannot be told"));
    let n = now(&format!("{NETWORK}network.cfg1=bridge-vlan\n"), DHCP, "");
    assert!(planned(&n, json!({"mode": "ap"})).unwrap_err().contains("VLAN"));
    // it can still be set up as the router it is
    assert!(planned(&n, json!({"mode": "router", "dhcp": {"start": "50"}})).is_ok());
}

fn router() -> Fake {
    Fake::default()
        .on("uci -X show network", NETWORK)
        .on("uci -X show dhcp", DHCP)
        .on("uci -X show wireless", &format!("{WIRELESS}wireless.default_radio0.key='sample-wifi-secret'\n"))
        .on("ubus call network.interface.wan status", r#"{"ipv4-address": [{"address": "192.168.0.57", "mask": 24}], "route": [{"target": "0.0.0.0", "mask": 0, "nexthop": "192.168.0.1"}], "dns-server": ["192.168.0.1", "2001:db8::1"]}"#)
}

#[test]
fn the_answer_has_no_password_and_knows_the_other_router() {
    let (addr, _) = router().serve("api-setup");
    let v = get_json(addr, "/api/setup");
    assert_eq!((&v["mode"], &v["lan"]["ip"], &v["lan"]["netmask"], &v["dhcp"]["on"]), (&json!("router"), &json!("192.168.1.1"), &json!("255.255.255.0"), &json!(true)));
    assert_eq!(v["upstream"], json!({"ip": "192.168.0.57", "netmask": "255.255.255.0", "gateway": "192.168.0.1", "dns": "192.168.0.1"}));
    assert_eq!((&v["wan"]["hasPassword"], &v["wifi"]["radios"][0]["hasKey"], &v["wifi"]["radios"][1]["band"]), (&json!(true), &json!(true), &json!("6 GHz")));
    assert!(!v.to_string().contains("secret"), "{v}");
}

#[test]
fn nothing_is_written_without_a_yes_and_nothing_to_change_says_so() {
    let fake = router();
    let (addr, sh) = fake.serve("api-setup-token");
    put(&sh, "etc/config/network", "old\n");
    let (code, v) = send(addr, "/api/setup", json!({"mode": "router", "dhcp": {"on": false}}));
    assert!(code == 400 && v["error"].as_str().unwrap().contains("confirmation"), "{v}");
    let token = send(addr, "/api/confirm", json!({"op": "config.apply", "target": "setup"})).1["token"].clone();
    std::thread::sleep(Duration::from_millis(450));
    let v = send(addr, "/api/setup", json!({"mode": "router", "token": token}));
    assert!(v.1["error"].as_str().unwrap().contains("nothing would change"), "{v:?}");
    assert_eq!(fake.ran("uci -c"), 0);
}

#[test]
fn a_router_keeps_what_was_not_asked_about() {
    let n = now(
        &NETWORK.replace("network.cfg030f15=device", "network.lan.dns='192.168.1.53'\nnetwork.lan.gateway='192.168.1.254'\nnetwork.cfg030f15=device"),
        // an unusual range that does not fit, IPv6 switched off on purpose
        &DHCP.replace("limit='150'", "limit='900'").replace("ra='server'", "ra='disabled'"),
        "wireless.radio0=wifi-device\nwireless.a=wifi-iface\nwireless.a.device='radio0'\nwireless.a.mode='ap'\nwireless.a.network='lan'\nwireless.a.ssid='Home'\nwireless.a.encryption='psk2'\nwireless.a.key='sample-key'\nwireless.radio1=wifi-device\nwireless.radio1.disabled='1'\nwireless.b=wifi-iface\nwireless.b.device='radio1'\nwireless.b.mode='ap'\nwireless.b.network='lan'\nwireless.b.ssid='Home-5G'\nwireless.b.encryption='sae'\nwireless.b.key='sample-key'\n",
    );
    assert_eq!(planned(&n, json!({"mode": "router", "wifi": {"key": "a long passphrase"}})).unwrap(), ["wireless.a.key=a long passphrase", "wireless.b.key=a long passphrase"]);
}

#[test]
fn a_box_without_an_internet_port_only_changes_dhcp_and_address() {
    let alone = NETWORK.lines().filter(|l| !l.starts_with("network.wan")).collect::<Vec<_>>().join("\n");
    let n = now(&alone, DHCP, "");
    assert_eq!(n.cannot_switch(), None);
    assert_eq!(planned(&n, json!({"mode": "router", "dhcp": {"start": "50"}})).unwrap(), ["dhcp.lan.start=50"]);
    let got = planned(&n, json!({"mode": "bridge", "lan": {"ip": "192.168.0.2", "gateway": "192.168.0.1"}})).unwrap();
    assert!(got.contains(&"dhcp.lan.ignore=1".to_string()) && !got.iter().any(|l| l.contains("wan")), "{got:?}");
}
