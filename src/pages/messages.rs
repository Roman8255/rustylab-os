//! Finished English sentences from the parts without a window (`openwrt`, `connect`), translated
//! where they are drawn. They arrive with their values filled in, so they are matched against
//! the templates below; the templates are the translation keys. An unknown text stays as it is.
use crate::i18n::{tr, trf};

const TEMPLATES: &[&str] = &[
    // server/api/proxy.rs, autopilot.rs, pages/proxy.rs
    "A test or update is already running.",
    "The autopilot is not set up.",
    "Nikki's settings file cannot be read.",
    "The rules were changed elsewhere, look at them again.",
    "A rule is TYPE,VALUE,POLICY.",
    "There are too many rules.",
    "Nikki did not do that.",
    "Nikki's switch could not be written.",
    "A name needs a domain and an IPv4 or IPv6 address.",
    "There are too many local names.",
    "The list of local names cannot be written.",
    "dnsmasq could not be told to read the names.",
    "Nikki's settings have names of their own that have to be merged by hand.",
    "Nikki's settings have no list for names that skip fake addresses.",
    "The proxy core does not answer.",
    "The proxy core refused the request.",
    "There is no such group or node.",
    "Set the router agent's address in Settings.",
    "a preferred node is well again",
    "changed elsewhere",
    "chosen by hand",
    "locked",
    "set by hand",
    "the node does not answer",
    "the node is too slow",
    "the node was bad",
    "unlocked",
    "the address is not in the home network",
    // the agent: devices, device control, firewall zones
    "until restored",
    "device control is not enabled: create /etc/rustylab/ctl-armed on the router",
    "a limit is at most 2500 Mbps",
    "download limits need the program tc (package tc-tiny) on the router",
    "the home network already has another queue, it is left as it is",
    "the router's clock could not be read",
    "too many devices are restricted",
    "this device cannot be restricted",
    "speed limits do not work with flow offloading, switch it off in the firewall",
    "there is no fixed address for this device",
    "bad IP address",
    "this address belongs to another device",
    "the home network has no IPv4 address",
    "the wake packet was not sent: {}",
    "the address of the device is not known",
    "the name is too long or has characters that cannot be used",
    "too many names",
    "only rules made here can be changed",
    "there is no such zone",
    "the rule needs a name",
    "bad protocol or port",
    "{} did not take over the device rules",
    // server/api/drive.rs, disks.rs
    "bad request",
    "bad list of names",
    "no file named",
    "no random numbers",
    "renaming stopped half way, look at the folder",
    "moving stopped half way, look at both folders",
    "a disk is mounted in this folder, or it is too deep",
    "no such disk",
    "no such share",
    "bad user name",
    "a share name has 1 to 32 letters, digits, dots, - or _",
    "the idle time is 1 to 240 minutes",
    "there are unsaved changes of hd-idle",
    "hd-idle has no settings section",
    "the setting was not saved",
    "saved, but the service did not take it over",
    "the router has no room for this",
    "SMART needs the program smartctl (package smartmontools).",
    "The disk told no SMART attributes.",
    "Shares need the package samba4-server on the router.",
    "not found",
    "a file or folder with this name is already there",
    "the agent may not do this",
    "the disk is read-only",
    "the disk is full",
    "the folder is not empty",
    "links are not followed",
    "the disk did not do it",
    "this path is not allowed",
    "this name is not allowed",
    "this entry is protected",
    "a disk is mounted in this folder",
    "the disk of this folder is not there, nothing is written",
    "another disk is mounted in this folder",
    "no such shared folder",
    "another file operation is still running",
    "the disk is too full for this file",
    "the upload broke off",
    "two of the names are the same",
    "a folder cannot be moved into itself",
    "this is not a text file",
    "a scan is already running",
    "only folders inside the shared folders can be shared",
    "a share without guests needs the users who may open it",
    "a share with this name is already there",
    "the file cannot be read",
    "the file cannot be saved",
    "the agent refused the file",
    // server/api/speed.rs, pages/speed_lan.rs
    "There is no speed test group in the proxy settings.",
    "The proxy core has no HTTP port for the test.",
    "The proxy rules do not send the test through the speed test group.",
    "nothing was measured",
    "a speed test is already running",
    // openwrt.rs
    "cannot reach router: {}",
    "router refused: {}",
    "access denied (wrong password or missing permission)",
    "not available on this router",
    "ubus error code {}",
    "bad reply",
    "login failed",
    "{} exited with code {}",
    // the router agent, as the browser gets it
    "{} exited with {}",
    "{} did not finish in time",
    "the agent refused the password",
    "the agent is too old for this page",
    "the agent answered HTTP {}",
    "too many wrong passwords, try again in {} s",
    "this request comes from another web page",
    "bad MAC address",
    "bad container request",
    "Docker is not available on this router.",
    "There is no such container.",
    "The log could not be read.",
    "That is not a domain name.",
    "The upstream must be a private address or a container name, with a port.",
    "This domain already has a route.",
    "This container needs a second confirmation.",
    "The management entry is protected.",
    "Docker could not do that.",
    // server/safety.rs
    "the confirmation has expired, try again",
    "a network change is waiting to be kept or reverted",
    "the settings were changed elsewhere, nothing was written over them",
    "this change is over or not ready yet",
    "the old settings are back, but the services have to be checked by hand",
    "the recovery record is damaged",
    "the guard did not start, nothing was changed",
    "cannot reach the agent",
    "bad answer from the agent",
    "unknown action",
    "a speed test is already running",
    "cannot start the speed test: {}",
    "the speed test was lost",
    "saved, but the firewall did not take it over: {}",
    "Paused. Connections that are already open may go on: {}",
    "the address of the device is not known.",
    "they could not be ended ({}). The program conntrack is needed for that.",
    // connect/
    "cannot reach the router: {}",
    "cannot reach the router",
    "cannot read the answer: {}",
    "cannot find {}: {}",
    "cannot find {}",
    "the router address is not valid",
    "the router address is missing",
    "router address is missing",
    "bad router address: {}",
    "no supported router was recognised at this address",
    "the reply from the router could not be read",
    "the router's answer could not be read",
    "the router's reply broke off: {}",
    "the router did not answer the request",
    "the router wants a login (set a user and password)",
    // UPnP
    "give the router's address alone, or the full http:// address of its description",
    "the router did not hand out its UPnP description",
    "this device offers no UPnP internet gateway service",
    "the router answered none of the UPnP requests",
    "UPnP discovery failed: {}",
    "no UPnP answer from the router (is UPnP switched on?); you can also give the description URL",
    // TP-Link
    "HTTPS is not supported for TP-Link yet; give the address without https://",
    "the router password is missing",
    "the password is too long for this router's key",
    "the router's web page only answers over HTTPS, which is not supported yet",
    "this TP-Link firmware uses a login this connector does not support",
    "this TP-Link firmware uses a login this connector does not support (2048-bit key)",
    "the router refused the login: check the password",
    "the router refused the login: check the password ({} attempts left)",
    "the router did not accept the login; this TP-Link firmware uses a login this connector does not support, or someone else is signed in",
    // Huawei LTE
    "HTTPS routers are not supported",
    "the router does not support this request (not a HiLink device?)",
    "the router answered error {}",
    "the router answered HTTP {} (HTTPS only, or not a HiLink device?)",
    "the router answered HTTP {} (not a HiLink device?)",
    "the answer is not HiLink XML (not a HiLink device?)",
    "this router uses a login method that is not supported yet",
    "someone else is logged in to the router; try again later",
    "the router refused the login: {}",
    "wrong user or password",
    "too many attempts, wait before trying again",
    "error {}",
    "the router reported nothing",
    // Huawei fibre
    "the router refused the sign-in (check user and password, and close its web page if it is open)",
    "this is not the sign-in page of a Huawei fibre unit",
    "the router has locked sign-in for a while after wrong passwords",
    "the router did not give a sign-in token",
    "signed in, but the pages of this firmware were not understood (see the log)",
    "the router ends the session right away (is its web page open elsewhere?)",
    // SNMP
    "no SNMP reply: is SNMP v2c enabled on the router, and is the community string right?",
    "the router has no SNMP service on that port",
    "SNMP network error: {}",
    "the router answers SNMP but shows no system information to this community",
    "malformed SNMP reply",
    "malformed SNMP number",
    "malformed SNMP counter",
    "malformed SNMP object id",
    "reply is not SNMP v2c",
];

/// The parts of `text` that stand in the holes of `template`.
fn holes<'a>(template: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let mut parts = template.split("{}");
    let mut rest = text.strip_prefix(parts.next()?)?;
    let parts: Vec<&str> = parts.collect();
    let mut found = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let end = if i + 1 == parts.len() { rest.strip_suffix(part)?.len() } else { rest.find(part)? };
        found.push(&rest[..end]);
        rest = &rest[end + part.len()..];
    }
    rest.is_empty().then_some(found)
}

/// Translates an error of a router.
pub fn error(text: &str) -> String {
    // the most exact template wins: "cannot find {}: {}" before "cannot find {}"
    let best = TEMPLATES.iter().filter_map(|t| Some((t, holes(t, text)?))).max_by_key(|(t, _)| t.replace("{}", "").len());
    let Some((template, values)) = best else { return text.into() };
    let values: Vec<String> = values.into_iter().map(error).collect();
    trf(template, &values.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Translates what `openwrt::cmd_label` calls a command. Names and addresses in it stay.
pub fn command(label: &str) -> String {
    for (start, text) in [("Pause ", "Pause internet"), ("Resume ", "Resume internet")] {
        if let Some(mac) = label.strip_prefix(start) {
            return format!("{} ({mac})", tr(text));
        }
    }
    if let Some((name, action)) = label.strip_prefix("Container ").and_then(|l| l.rsplit_once(": ")) {
        let action = match action {
            "start" => tr("Start"),
            "stop" => tr("Stop"),
            "restart" => tr("Restart"),
            other => other.into(),
        };
        return format!("{action} ({name})");
    }
    tr(label)
}

/// Before the text of an answer that the user should read although the command worked.
pub const NOTE: &str = "note:";
/// The "error" of a command that may well have been carried out.
pub const NO_REPLY: &str = "no reply";

/// What to say when the router has carried out a command, or has not.
pub fn done(label: &str, result: &Result<String, String>) -> String {
    match result {
        Ok(_) if label == super::console::SNAPSHOT => trf("Settings saved on the router in {}. Lost when it restarts.", &[super::console::SNAPSHOT_FILE]),
        Ok(text) => {
            let done = trf("{}: done on the router", &[&command(label)]);
            match text.strip_prefix(NOTE) {
                Some(note) => format!("{done}. {}", error(note)),
                None => done,
            }
        }
        Err(e) if e == NO_REPLY => trf("{}: no answer came back, it may have been carried out", &[&command(label)]),
        Err(e) => trf("{} failed: {}", &[&command(label), &error(e)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openwrt::{cmd_label, Cmd};

    #[test]
    fn every_template_is_translated() {
        for i in 1..crate::i18n::LANGS.len() {
            crate::i18n::set(i);
            for t in TEMPLATES {
                assert_ne!(tr(t), *t, "{}", crate::i18n::LANGS[i].code);
            }
        }
    }

    #[test]
    fn errors_are_translated_with_their_values() {
        assert_eq!(error("cannot find gw: no address"), "cannot find gw: no address");
        crate::i18n::set(1);
        let shown = error("the router refused the login: wrong user or password");
        assert!(shown.contains(&tr("wrong user or password")) && !shown.contains("refused"), "{shown}");
        assert!(error("cannot reach router: timeout 7").ends_with("timeout 7"));
        assert!(error("cannot find gw: no address").contains("gw: no address"));
        assert_eq!(error("something new"), "something new");
        assert_eq!(error(""), "");
    }

    #[test]
    fn commands_are_translated_but_not_the_names_in_them() {
        crate::i18n::set(1);
        let of = |c: Cmd| command(&cmd_label(&c));
        assert_eq!(of(Cmd::Reboot), tr("Restart gateway"));
        assert_eq!(of(Cmd::ReconnectWan), tr("Reconnect WAN"));
        assert_eq!(of(Cmd::Pause { mac: "02:00:00:00:00:01".into(), pause: true }), "Pozastaviť internet (02:00:00:00:00:01)");
        assert_eq!(of(Cmd::Docker { name: "Console".into(), action: "stop".into() }), "Zastaviť (Console)");
        assert!(done(super::super::console::SNAPSHOT, &Ok(String::new())).contains("/tmp/"));
        assert!(done("Restart gateway", &Err("bad reply".into())).contains(&tr("bad reply")));
        // what the agent in a browser adds
        let note = format!("{NOTE}Paused. Connections that are already open may go on: the address of the device is not known.");
        let shown = done("Pause 02:00:00:00:00:01", &Ok(note));
        assert!(shown.contains("(02:00:00:00:00:01)") && !shown.contains("Paused.") && !shown.contains("the address"), "{shown}");
        let lost = done("Restart gateway", &Err(NO_REPLY.into()));
        assert!(lost.contains(&tr("Restart gateway")) && !lost.contains(NO_REPLY) && lost != done("Restart gateway", &Err("x".into())), "{lost}");
    }
}
