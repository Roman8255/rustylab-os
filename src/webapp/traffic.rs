//! `traffic::remote` in a browser: the same questions to the agent this page came from, with
//! `fetch` instead of a thread. The answers are read by `traffic::remote`.
use super::worker::{hidden, sleep};
use crate::traffic::capture::Preset;
use crate::traffic::remote::{self, RemoteCmd, RemoteMsg, MAX_PCAP, POLL};
use serde_json::Value;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};

/// How soon a command is noticed, and how often a full queue is tried again.
const STEP_MS: i32 = 100;
const ANSWER_MS: u32 = 10_000;
/// The connection table of a busy router is far longer than the other answers.
const MAX_JSON: u64 = 4 << 20;
const UNREACHABLE: &str = "cannot reach the agent";

struct Answer {
    body: Vec<u8>,
    next: Option<String>,
    missed: Option<String>,
}

impl Answer {
    fn json(&self) -> Result<Value, String> {
        serde_json::from_slice(&self.body).map_err(|_| remote::BAD_ANSWER.into())
    }
}

/// One request. `path` is always one of our own, so nothing leaves this address.
async fn ask(path: &str, post: Option<Value>, max: u64) -> Result<Answer, String> {
    let (code, answer) = fetch(path, post, max).await.map_err(|_| UNREACHABLE.to_string())?;
    let answer = answer.ok_or("the agent's answer is too large")?;
    if code != 200 {
        return Err(remote::refusal(code, &String::from_utf8_lossy(&answer.body)));
    }
    Ok(answer)
}

/// The status code and the answer, or `None` for one longer than `max`.
async fn fetch(path: &str, post: Option<Value>, max: u64) -> Result<(u16, Option<Answer>), JsValue> {
    let options = web_sys::RequestInit::new();
    options.set_signal(Some(&web_sys::AbortSignal::timeout_with_u32(ANSWER_MS)));
    if let Some(body) = post {
        options.set_method("POST");
        let headers = web_sys::Headers::new()?;
        headers.set("Content-Type", "application/json")?;
        options.set_headers(&headers);
        options.set_body(&JsValue::from_str(&body.to_string()));
    }
    let window = web_sys::window().ok_or(JsValue::NULL)?;
    // the whole address, as in `worker.rs`
    let url = window.origin() + path;
    let r: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(&url, &options)).await?.dyn_into()?;
    let headers = r.headers();
    if headers.get("Content-Length")?.and_then(|n| n.parse::<u64>().ok()).is_some_and(|n| n > max) {
        return Ok((r.status(), None));
    }
    let body = js_sys::Uint8Array::new(&JsFuture::from(r.array_buffer()?).await?);
    if u64::from(body.length()) > max {
        return Ok((r.status(), None));
    }
    let answer = Answer { body: body.to_vec(), next: headers.get("X-Next-Seq")?, missed: headers.get("X-Missed")? };
    Ok((r.status(), Some(answer)))
}

async fn command(cmd: RemoteCmd) -> Result<(), String> {
    let Some(body) = remote::command_body(cmd) else { return Ok(()) };
    // an agent without presets would ignore them and capture everything
    if matches!(cmd, RemoteCmd::Start(p) if p != Preset::All) && ask("/api/traffic/status", None, MAX_JSON).await?.json()?["preset"].is_null() {
        return Err(remote::TOO_OLD.into());
    }
    ask("/api/traffic", Some(body), MAX_JSON).await.map(|_| ())
}

/// Ends, when the `Remote` is dropped, at the next command check or message.
struct Link<F: Fn()> {
    out: SyncSender<RemoteMsg>,
    repaint: F,
    since: u64,
}

impl<F: Fn()> Link<F> {
    /// Waits while the queue is full. False: nobody listens any more.
    async fn send(&self, mut m: RemoteMsg) -> bool {
        loop {
            match self.out.try_send(m) {
                Ok(()) => break,
                Err(TrySendError::Full(back)) => m = back,
                Err(TrySendError::Disconnected(_)) => return false,
            }
            sleep(STEP_MS).await;
        }
        (self.repaint)();
        true
    }

    /// Status, then new packets; true when more are waiting. `None`: the `Remote` is gone.
    async fn poll(&mut self) -> Option<Result<bool, String>> {
        let read = async {
            let v = ask("/api/traffic/status", None, MAX_JSON).await?.json()?;
            remote::status(&v, &mut self.since)
        };
        let (msg, newest) = match read.await {
            Ok(x) => x,
            Err(e) => return Some(Err(e)),
        };
        if !self.send(msg).await {
            return None;
        }
        let read = async {
            let a = ask(&remote::pcap_path(self.since), None, MAX_PCAP).await?;
            remote::batch(&a.body, a.next.as_deref(), a.missed.as_deref(), newest, &mut self.since)
        };
        let (messages, more) = match read.await {
            Ok(x) => x,
            Err(e) => return Some(Err(e)),
        };
        for m in messages {
            if !self.send(m).await {
                return None;
            }
        }
        Some(Ok(more))
    }
}

pub fn run(cmds: Receiver<RemoteCmd>, out: SyncSender<RemoteMsg>, repaint: impl Fn() + 'static) {
    spawn_local(async move {
        let mut link = Link { out, repaint, since: 0 };
        let (mut wait, mut waited) = (0, 0);
        loop {
            match cmds.try_recv() {
                Ok(RemoteCmd::Table) => {
                    let read = ask("/api/traffic/flows", None, MAX_JSON).await.and_then(|a| a.json());
                    let table = match read {
                        Ok(v) => remote::table(&v),
                        Err(e) => Some(Err(e)),
                    };
                    if let Some(table) = table {
                        if !link.send(RemoteMsg::Table(table)).await {
                            return;
                        }
                    }
                    continue;
                }
                Ok(cmd) => {
                    if let Err(e) = command(cmd).await {
                        if !link.send(RemoteMsg::Refused(e)).await {
                            return;
                        }
                    }
                    wait = 0; // further commands first, then a fresh look
                    continue;
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            // Nothing is drawn in a hidden tab; the agent keeps the packets and says what it dropped.
            if waited >= wait && !hidden() {
                waited = 0;
                wait = match link.poll().await {
                    None => return,
                    Some(Ok(true)) => 0,
                    Some(Ok(false)) => POLL.as_millis() as i32,
                    Some(Err(e)) => {
                        if !link.send(RemoteMsg::Error(e)).await {
                            return;
                        }
                        POLL.as_millis() as i32
                    }
                };
                // lets the page draw between two full batches
                if wait == 0 {
                    sleep(0).await;
                }
                continue;
            }
            sleep(STEP_MS).await;
            waited += STEP_MS;
        }
    });
}
