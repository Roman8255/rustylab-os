//! The password of the router, kept in the macOS Keychain between starts, and connecting again
//! with it. On other systems nothing is kept. Passwords never go into the settings file.
//!
//! The Keychain may ask the user and block until answered, so it is read and written on a thread
//! of its own.
use crate::{connect, settings, State};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

pub trait Vault: Send + Sync + 'static {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, password: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

#[cfg(target_os = "macos")]
struct Keychain;

#[cfg(target_os = "macos")]
impl Vault for Keychain {
    fn get(&self, key: &str) -> Option<String> {
        security_framework::passwords::get_generic_password(SERVICE, key).ok().and_then(|p| String::from_utf8(p).ok()).filter(|p| !p.is_empty() && p != NOTHING)
    }
    fn set(&self, key: &str, password: &str) -> Result<(), String> {
        security_framework::passwords::set_generic_password(SERVICE, key, password.as_bytes()).map_err(|e| e.to_string())
    }
    fn delete(&self, key: &str) -> Result<(), String> {
        /// errSecItemNotFound: there was nothing to delete.
        const NOT_FOUND: i32 = -25300;
        match security_framework::passwords::delete_generic_password(SERVICE, key) {
            // macOS lets another build of the app change the item but not remove it: overwrite it instead
            // (an empty value would be ignored and the old one stay)
            Err(e) if e.code() != NOT_FOUND => self.set(key, NOTHING),
            _ => Ok(()),
        }
    }
}

#[cfg(target_os = "macos")]
const SERVICE: &str = "RustyLab OS";
/// Stands in an item that could not be removed. No password can be typed like this.
#[cfg(target_os = "macos")]
const NOTHING: &str = "\0";

/// The system's safe for passwords, where this program knows one.
pub fn system() -> Option<Arc<dyn Vault>> {
    #[cfg(target_os = "macos")]
    return Some(Arc::new(Keychain));
    #[cfg(not(target_os = "macos"))]
    None
}

enum Job {
    Get(String),
    Set(String, String),
    Delete(String),
}

struct Keeper {
    jobs: Sender<Job>,
    found: Receiver<(String, Option<String>)>,
}

impl Keeper {
    fn new(vault: Arc<dyn Vault>, repaint: impl Fn() + Send + 'static) -> Keeper {
        let (jobs, todo) = mpsc::channel();
        let (tell, found) = mpsc::channel();
        std::thread::spawn(move || {
            for job in todo {
                let done = match job {
                    Job::Get(key) => {
                        let password = vault.get(&key);
                        let _ = tell.send((key, password));
                        repaint();
                        Ok(())
                    }
                    Job::Set(key, password) => vault.set(&key, &password),
                    Job::Delete(key) => vault.delete(&key),
                };
                if let Err(e) = done { eprintln!("could not change the Keychain: {e}"); }
            }
        });
        Keeper { jobs, found }
    }
}

/// One password belongs to one kind of router, user and address, and is never tried elsewhere.
fn key(st: &State, kind: Option<connect::Kind>) -> String {
    let (name, user, address) = match kind {
        None => ("openwrt", &st.ow_user, &st.ow_url),
        Some(k) => (k.id(), &st.rt_user, &st.rt_host),
    };
    format!("{name}|{}|{}", user.trim(), settings::without_password(address.trim()).trim_end_matches('/'))
}

/// The kind chosen in Settings; `None` while it is still "Auto".
fn chosen(st: &State) -> Option<Option<connect::Kind>> {
    match st.rt_kind {
        0 => None,
        1 => Some(None),
        i => connect::Kind::ALL.get(i - 2).map(|k| Some(*k)),
    }
}

fn typed(st: &mut State, kind: Option<connect::Kind>) -> &mut String {
    if kind.is_none() { &mut st.ow_pass } else { &mut st.rt_pass }
}

/// A router that said no to the password. Asking again could lock the account.
fn refused(error: &str) -> bool {
    ["access denied", "login failed", "refused the login", "refused the sign-in", "locked sign-in"].iter().any(|s| error.contains(s))
}

struct Attempt {
    key: String,
    password: String,
    /// With the saved password, at the start of the app.
    restored: bool,
}

/// What is remembered about the sign-in. `default()` remembers nothing (tests, screenshots).
#[derive(Default)]
pub struct Memory {
    keeper: Option<Keeper>,
    /// The password asked for at the start.
    asked: Option<String>,
    restoring: bool,
    attempt: Option<Attempt>,
    /// The sign-in that last worked.
    good: Option<(String, String)>,
    remember: bool,
}

impl Memory {
    /// At the start of the app: brings back the password of the chosen router and, unless the
    /// user had disconnected, connects to it.
    pub fn start(vault: Option<Arc<dyn Vault>>, st: &mut State, repaint: impl Fn() + Send + 'static) -> Memory {
        let mut m = Memory { keeper: vault.map(|v| Keeper::new(v, repaint)), remember: st.remember, ..Memory::default() };
        st.keychain = m.keeper.is_some();
        let (Some(keeper), Some(kind), false) = (&m.keeper, chosen(st), st.sample) else { return m };
        if kind == Some(connect::Kind::Upnp) {
            if st.reconnect {
                st.rt_connect = Some(true);
                m.restoring = true;
            }
        } else if st.remember {
            let key = key(st, kind);
            let _ = keeper.jobs.send(Job::Get(key.clone()));
            m.asked = Some(key);
        }
        m
    }

    /// Called every frame: takes the password that arrived and follows the switch in Settings.
    pub fn poll(&mut self, st: &mut State) {
        let Some(keeper) = &self.keeper else { return };
        if let Ok((got, password)) = keeper.found.try_recv() {
            let wanted = self.asked.take() == Some(got.clone());
            // not when the user was quicker: another router, another address, or typing already
            if let (true, Some(password), Some(kind)) = (wanted, password, chosen(st)) {
                if key(st, kind) == got && st.rt.is_none() && st.remember && typed(st, kind).is_empty() {
                    *typed(st, kind) = password;
                    if st.reconnect {
                        if kind.is_none() { st.ow_connect = Some(true); } else { st.rt_connect = Some(true); }
                        self.restoring = true;
                    }
                }
            }
        }
        if st.remember != self.remember {
            self.remember = st.remember;
            let now = chosen(st).map(|k| key(st, k));
            if st.remember {
                if let Some((key, password)) = self.good.clone() { let _ = keeper.jobs.send(Job::Set(key, password)); }
            } else {
                for key in self.good.iter().map(|g| g.0.clone()).chain(now) { let _ = keeper.jobs.send(Job::Delete(key)); }
            }
        }
    }

    /// A connection is being opened; what it signs in with is kept once it works.
    pub fn connecting(&mut self, st: &State, kind: Option<connect::Kind>) {
        let restored = std::mem::take(&mut self.restoring);
        self.asked = None;
        let password = if kind.is_none() { &st.ow_pass } else { &st.rt_pass };
        self.attempt = self.keeper.is_some().then(|| Attempt { key: key(st, kind), password: password.clone(), restored });
    }

    /// The router answered.
    pub fn worked(&mut self, st: &mut State) {
        let (Some(keeper), Some(a)) = (&self.keeper, self.attempt.take()) else { return };
        st.reconnect = true;
        if a.password.is_empty() { return; }
        let _ = keeper.jobs.send(if st.remember { Job::Set(a.key.clone(), a.password.clone()) } else { Job::Delete(a.key.clone()) });
        self.good = Some((a.key, a.password));
    }

    /// The router did not answer. True: stop trying, the saved password was refused.
    pub fn failed(&mut self, st: &mut State, error: &str) -> bool {
        let stop = self.attempt.as_ref().is_some_and(|a| a.restored) && refused(error);
        if stop {
            self.attempt = None;
            st.reconnect = false;
        }
        stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Stands in for the Keychain: no test touches the real one.
    #[derive(Default)]
    struct Fake(Mutex<HashMap<String, String>>);
    impl Vault for Fake {
        fn get(&self, key: &str) -> Option<String> { self.0.lock().unwrap().get(key).cloned() }
        fn set(&self, key: &str, password: &str) -> Result<(), String> { self.0.lock().unwrap().insert(key.into(), password.into()); Ok(()) }
        fn delete(&self, key: &str) -> Result<(), String> { self.0.lock().unwrap().remove(key); Ok(()) }
    }

    const KEY: &str = "openwrt|root|http://192.0.2.1";

    fn state() -> State {
        State { rt_kind: 1, ow_url: "http://192.0.2.1/".into(), remember: true, ..State::default() }
    }
    fn start(vault: &Arc<Fake>, st: &mut State) -> Memory {
        Memory::start(Some(vault.clone()), st, || {})
    }
    fn wait(mut done: impl FnMut() -> bool) -> bool {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(5) {
            if done() { return true; }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }
    fn holding(password: &str) -> Arc<Fake> {
        let v = Arc::new(Fake::default());
        v.set(KEY, password).unwrap();
        v
    }

    #[test]
    fn only_a_password_that_worked_is_kept() {
        let v = Arc::new(Fake::default());
        let mut st = state();
        let mut m = start(&v, &mut st);
        st.ow_pass = "wrong".into();
        m.connecting(&st, None);
        assert!(!m.failed(&mut st, "access denied (wrong password or missing permission)"), "typed now, not restored");
        st.ow_pass = "right".into();
        m.connecting(&st, None);
        st.ow_pass = "typed after Connect".into();
        m.worked(&mut st);
        assert!(st.reconnect);
        assert!(wait(|| v.get(KEY).as_deref() == Some("right")));
        // switching the memory off removes it
        st.remember = false;
        m.poll(&mut st);
        assert!(wait(|| v.get(KEY).is_none()));
    }

    #[test]
    fn the_start_brings_it_back_and_connects() {
        let v = holding("secret");
        for reconnect in [true, false] {
            let mut st = State { reconnect, ..state() };
            let mut m = start(&v, &mut st);
            assert!(wait(|| { m.poll(&mut st); !st.ow_pass.is_empty() }));
            assert_eq!((st.ow_pass.as_str(), st.ow_connect), ("secret", reconnect.then_some(true)));
        }
    }

    #[test]
    fn it_is_not_given_to_another_address() {
        let v = holding("secret");
        let mut st = State { reconnect: true, ow_url: "http://192.0.2.9".into(), ..state() };
        let mut m = start(&v, &mut st);
        assert!(!wait_briefly(&mut m, &mut st));
    }

    fn wait_briefly(m: &mut Memory, st: &mut State) -> bool {
        for _ in 0..40 {
            m.poll(st);
            std::thread::sleep(Duration::from_millis(5));
        }
        !st.ow_pass.is_empty() || st.ow_connect.is_some()
    }

    #[test]
    fn a_refused_saved_password_is_not_tried_again() {
        let v = holding("old");
        let mut st = State { reconnect: true, ..state() };
        let mut m = start(&v, &mut st);
        assert!(wait(|| { m.poll(&mut st); st.ow_connect == Some(true) }));
        m.connecting(&st, None);
        assert!(!m.failed(&mut st, "cannot reach the router"), "an unreachable router is tried again");
        assert!(m.failed(&mut st, "access denied (wrong password or missing permission)"));
        assert!(!st.reconnect);
    }
}
