//! `openwrt::Worker` in a browser: asks the agent this page came from.
use super::api;
use crate::clock::Instant;
use crate::openwrt::{cmd_label, Cmd, History, Msg};
use crate::pages::messages::{NOTE, NO_REPLY};
use crate::speedtest::Event;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};

/// Pause between two readings.
const EVERY_MS: i32 = 1000;
/// Longest wait for a reading, and for a command: restarting a service takes a while.
const READ_MS: u32 = 8_000;
const COMMAND_MS: u32 = 60_000;
/// A running speed test is asked about this often. It fills the line, so some questions may get
/// lost; only this many in a row, or this long a test, is given up.
const SPEED_EVERY_MS: i32 = 500;
const SPEED_MISSES: u32 = 20;
const SPEED_MOST: std::time::Duration = std::time::Duration::from_secs(120);

/// The connection table is large: it comes with every fifth reading of the page that shows it.
const TABLE_EVERY: u32 = 5;

/// The day's history changes every five minutes; an agent that has none is asked no more often.
const HISTORY_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// The latest history and when it came.
type Kept = Rc<RefCell<Option<(History, Instant)>>>;

/// Set by the window app: whether the open page shows the connection table.
pub static TABLE_WANTED: AtomicBool = AtomicBool::new(false);

const UNREACHABLE: &str = "cannot reach the router";

/// Dropping it ends the asking.
pub struct Worker {
    pub rx: Receiver<Msg>,
    tx: Sender<Msg>,
    stop: Rc<Cell<bool>>,
    repaint: Rc<dyn Fn()>,
    /// Readings since one with the connection table.
    since_table: Rc<Cell<u32>>,
}

impl Worker {
    /// The same call as on a computer. The browser signs in to the agent by itself, so neither an
    /// address nor a password is needed, and none is used.
    pub fn start(_url: String, _user: String, _pass: String, _wan_dev: String, repaint: impl Fn() + 'static) -> Worker {
        let (tx, rx) = channel();
        let (stop, repaint) = (Rc::new(Cell::new(false)), Rc::new(repaint) as Rc<dyn Fn()>);
        let since_table = Rc::new(Cell::new(0));
        let worker = Worker { rx, tx: tx.clone(), stop: stop.clone(), repaint: repaint.clone(), since_table: since_table.clone() };
        spawn_local(async move {
            let (kept, mut asked) = (Kept::default(), None::<Instant>);
            while !stop.get() {
                // Nothing is drawn in a hidden tab, so nobody would take the answers out.
                if !hidden() {
                    if asked.is_none_or(|t| t.elapsed() >= HISTORY_EVERY) {
                        asked = Some(Instant::now());
                        // beside the readings, which must not wait for it
                        let kept = kept.clone();
                        spawn_local(async move {
                            if let Some(h) = ask("GET", "/api/history", None, READ_MS).await.ok().and_then(|v| api::history(&v)) {
                                *kept.borrow_mut() = Some((h, Instant::now()));
                            }
                        });
                    }
                    // on another page the count stays at the start, so it comes at once on return
                    let wanted = TABLE_WANTED.load(Ordering::Relaxed);
                    let n = since_table.get();
                    since_table.set(if wanted { (n + 1) % TABLE_EVERY } else { 0 });
                    let path = if wanted && n == 0 { "/api/snapshot" } else { "/api/snapshot?conntrack=0" };
                    let answer = ask("GET", path, None, READ_MS).await;
                    let mut answer = answer.and_then(|v| api::snapshot(&v).ok_or_else(|| "the router's answer could not be read".into()));
                    if let Ok(snap) = &mut answer {
                        snap.history = kept.borrow().as_ref().map(|(h, at)| api::aged(h, at.elapsed().as_secs()));
                    }
                    if tx.send(Msg::Snapshot(answer)).is_err() {
                        break;
                    }
                    repaint();
                }
                sleep(EVERY_MS).await;
            }
        });
        worker
    }

    pub fn send(&self, cmd: Cmd) {
        let (tx, repaint, stop) = (self.tx.clone(), self.repaint.clone(), self.stop.clone());
        let since_table = self.since_table.clone();
        spawn_local(async move {
            let done = match api::request(&cmd) {
                Ok((path, body)) => ask("POST", path, Some(body), COMMAND_MS).await,
                Err(e) => Err(e),
            };
            since_table.set(0);
            if cmd == Cmd::SpeedTest {
                return follow_speed(done.err(), tx, repaint, stop).await;
            }
            let done = match done {
                // what it did not manage although the rest worked
                Ok(v) => Ok(v["note"].as_str().map_or("done".into(), |note| format!("{NOTE}{note}"))),
                // these two can take the connection down before the answer is out
                Err(e) if e == UNREACHABLE && matches!(cmd, Cmd::Reboot | Cmd::ReconnectWan) => Err(NO_REPLY.into()),
                Err(e) => Err(e),
            };
            let _ = tx.send(Msg::Done(cmd_label(&cmd), done));
            repaint();
        });
    }
}

/// Passes on how the router's speed test goes until it is over.
async fn follow_speed(refused: Option<String>, tx: Sender<Msg>, repaint: Rc<dyn Fn()>, stop: Rc<Cell<bool>>) {
    let tell = |e| {
        let _ = tx.send(Msg::Speed(e));
        repaint();
    };
    // one that already runs (started before a reload, or elsewhere) is just as good to watch
    if let Some(e) = refused.filter(|e| e != "a speed test is already running") {
        return tell(Event::Done(Err(e)));
    }
    let (began, mut misses) = (Instant::now(), 0);
    while !stop.get() {
        sleep(SPEED_EVERY_MS).await;
        match ask("GET", "/api/status", None, READ_MS).await.ok().and_then(|v| api::speed(&v)) {
            Some(event) => {
                let over = matches!(event, Event::Done(_));
                tell(event);
                if over {
                    return;
                }
                misses = 0;
            }
            None => misses += 1,
        }
        if misses >= SPEED_MISSES || began.elapsed() > SPEED_MOST {
            return tell(Event::Done(Err(UNREACHABLE.into())));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.set(true);
    }
}

pub(super) fn hidden() -> bool {
    web_sys::window().and_then(|w| w.document()).is_some_and(|d| d.hidden())
}

pub(crate) async fn sleep(ms: i32) {
    let timer = js_sys::Promise::new(&mut |done, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&done, ms);
        }
    });
    let _ = JsFuture::from(timer).await;
}

/// One request to the agent. `path` is always one of our own, so nothing leaves this address.
/// Status and text of one request to the agent the page came from, for `agent.rs`.
pub(crate) async fn request(method: &str, path: &str, body: Option<Value>, ms: u32) -> Result<(u16, String), ()> {
    fetch(method, path, body, ms).await.map_err(|_| ())
}

async fn ask(method: &str, path: &str, body: Option<Value>, ms: u32) -> Result<Value, String> {
    let (code, text) = fetch(method, path, body, ms).await.map_err(|_| UNREACHABLE.to_string())?;
    if code != 200 {
        return Err(api::refusal(code, &text));
    }
    serde_json::from_str(&text).map_err(|_| "the router's answer could not be read".into())
}

async fn fetch(method: &str, path: &str, body: Option<Value>, ms: u32) -> Result<(u16, String), JsValue> {
    let options = web_sys::RequestInit::new();
    options.set_method(method);
    options.set_signal(Some(&web_sys::AbortSignal::timeout_with_u32(ms)));
    if let Some(body) = body {
        let headers = web_sys::Headers::new()?;
        headers.set("Content-Type", "application/json")?;
        options.set_headers(&headers);
        options.set_body(&JsValue::from_str(&body.to_string()));
    }
    let window = web_sys::window().ok_or(JsValue::NULL)?;
    // The whole address: a page opened as http://user:password@… may not ask for a relative one.
    let url = window.origin() + path;
    let answer: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(&url, &options)).await?.dyn_into()?;
    let text = JsFuture::from(answer.text()?).await?;
    Ok((answer.status(), text.as_string().unwrap_or_default()))
}
