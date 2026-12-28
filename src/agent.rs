//! The pages' way to the router agent's further requests, the same on a computer and in a
//! browser. A page asks for an address every time it is drawn and gets the latest answer; the
//! asking itself happens beside the drawing. No window code.
//!
//! ```ignore
//! match st.agent.get("/api/system", Duration::from_secs(5)) {
//!     Reply::Ready(v) => ...,          // parse the JSON and draw it
//!     Reply::Loading => ...,
//!     Reply::Failed(why) => ...,       // show why, keep nothing stale
//!     Reply::Off => ...,               // no agent address: say how to set one
//! }
//! st.agent.post("/api/action", json!({"name": "dns"}));   // the answer is in `take_result`
//! // a dangerous one: ask the user first, the one-use token is fetched and sent for you
//! st.agent.post_confirmed("/api/docker/action", body, "docker.stop", name);
//! ```
use crate::clock::Instant;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

/// Wakes the window when an answer has come.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What a page gets when it asks.
pub enum Reply<'a> {
    /// There is no agent to ask.
    Off,
    Loading,
    Ready(&'a Value),
    Failed(&'a str),
}

/// Answers nobody took are dropped beyond this many.
const KEPT: usize = 32;

/// The answer to a `post`.
struct Done {
    path: String,
    result: Result<Value, String>,
}

struct Slot {
    last: Option<Result<Value, String>>,
    asked: Instant,
    waiting: bool,
    /// Ask again at once, however fresh the answer is.
    stale: bool,
}

struct Answer {
    /// Which agent it was asked of; answers of an earlier one are dropped.
    generation: u64,
    path: String,
    post: bool,
    result: Result<Value, String>,
}

/// Address and password; a browser asks the agent it came from and needs neither.
#[derive(Clone, PartialEq, Default)]
struct Target {
    url: String,
    password: String,
}

pub struct Agent {
    target: Option<Target>,
    generation: u64,
    slots: HashMap<String, Slot>,
    results: Vec<Done>,
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    wake: Wake,
}

impl Default for Agent {
    fn default() -> Self {
        let (tx, rx) = channel();
        Agent { target: None, generation: 0, slots: HashMap::new(), results: Vec::new(), tx, rx, wake: Arc::new(|| {}) }
    }
}

impl Agent {
    pub fn set_wake(&mut self, wake: Wake) {
        self.wake = wake;
    }

    /// Which agent to ask; an empty address means none. Changing it forgets all answers.
    pub fn connect(&mut self, url: &str, password: &str) {
        let url = url.trim().trim_end_matches('/');
        let target = (!url.is_empty()).then(|| Target { url: url.into(), password: password.into() });
        self.set_target(target);
    }

    /// In a browser: the agent the page came from.
    pub fn connect_here(&mut self) {
        self.set_target(Some(Target::default()));
    }

    fn set_target(&mut self, target: Option<Target>) {
        if target != self.target {
            self.target = target;
            self.generation += 1;
            self.slots.clear();
            self.results.clear();
        }
    }

    /// Address and password, for requests that are not JSON (the LAN speed test). An empty
    /// address means the agent the page came from.
    pub fn target(&self) -> Option<(String, String)> {
        self.target.as_ref().map(|t| (t.url.clone(), t.password.clone()))
    }

    pub fn is_on(&self) -> bool {
        self.target.is_some()
    }

    /// Takes in what has come.
    fn pump(&mut self) {
        while let Ok(a) = self.rx.try_recv() {
            if a.generation != self.generation { continue; }
            if a.post {
                // it may have changed what any address says
                self.slots.values_mut().for_each(|s| s.stale = true);
                self.results.push(Done { path: a.path, result: a.result });
                if self.results.len() > KEPT {
                    self.results.remove(0);
                }
            } else if let Some(s) = self.slots.get_mut(&a.path) {
                s.waiting = false;
                s.last = Some(a.result);
            }
        }
    }

    /// The latest answer for `path` (a path of ours with its query), asked again when the
    /// answer is older than `every`. Only one question per address is on its way.
    pub fn get(&mut self, path: &str, every: Duration) -> Reply<'_> {
        self.pump();
        let Some(target) = &self.target else { return Reply::Off };
        let slot = self.slots.entry(path.to_string()).or_insert_with(|| Slot { last: None, asked: Instant::now(), waiting: false, stale: true });
        if !slot.waiting && (slot.stale || slot.asked.elapsed() >= every) {
            slot.waiting = true;
            slot.stale = false;
            slot.asked = Instant::now();
            send(target.clone(), self.generation, path.to_string(), None, None, self.tx.clone(), self.wake.clone());
        }
        match &slot.last {
            None => Reply::Loading,
            Some(Ok(v)) => Reply::Ready(v),
            Some(Err(e)) => Reply::Failed(e),
        }
    }

    /// Asks the agent to do something. `false`: there is no agent.
    pub fn post(&mut self, path: &str, body: Value) -> bool {
        self.start(path, body, None)
    }

    /// `post` for a request the agent wants a one-use token for (`server::safety::Tokens`):
    /// the token is asked for first and sent as `token`. Call it after the user said yes.
    pub fn post_confirmed(&mut self, path: &str, body: Value, op: &str, target: &str) -> bool {
        self.start(path, body, Some((op.into(), target.into())))
    }

    fn start(&mut self, path: &str, body: Value, confirm: Option<(String, String)>) -> bool {
        let Some(target) = &self.target else { return false };
        send(target.clone(), self.generation, path.to_string(), Some(body), confirm, self.tx.clone(), self.wake.clone());
        true
    }

    /// The oldest answer to a `post` to `path` that was not taken yet. Others stay for their pages.
    pub fn take_result(&mut self, path: &str) -> Option<Result<Value, String>> {
        self.pump();
        let i = self.results.iter().position(|d| d.path == path)?;
        Some(self.results.remove(i).result)
    }
}

/// The agent's own words for a refusal, or what the status says.
fn refusal(code: u16, body: &str) -> String {
    match code {
        401 => "the agent refused the password".into(),
        404 => "the agent is too old for this page".into(),
        _ => serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| v["error"].as_str().map(String::from))
            .unwrap_or_else(|| format!("the agent answered HTTP {code}")),
    }
}

const CONFIRM: &str = "/api/confirm";

/// Puts the token of the agent's answer into `body`; how long to wait before sending it.
fn add_token(body: &mut Value, answer: &Value) -> Result<u64, String> {
    body["token"] = answer["token"].as_str().ok_or(BAD_ANSWER)?.into();
    Ok(answer["notBeforeMs"].as_u64().unwrap_or(400).min(5000) + 50)
}

const BAD_ANSWER: &str = "bad answer from the agent";
const UNREACHABLE: &str = "cannot reach the agent";

#[cfg(not(target_arch = "wasm32"))]
fn send(target: Target, generation: u64, path: String, body: Option<Value>, confirm: Option<(String, String)>, tx: Sender<Answer>, wake: Wake) {
    let spawned = std::thread::Builder::new().spawn({
        let (tx, wake, path) = (tx.clone(), wake.clone(), path.clone());
        move || {
            let post = body.is_some();
            let result = match (body, confirm) {
                (Some(mut body), Some((op, of))) => ask(&target, CONFIRM, Some(serde_json::json!({"op": op, "target": of}))).and_then(|v| {
                    std::thread::sleep(Duration::from_millis(add_token(&mut body, &v)?));
                    ask(&target, &path, Some(body))
                }),
                (body, _) => ask(&target, &path, body),
            };
            let _ = tx.send(Answer { generation, path, post, result });
            wake();
        }
    });
    if spawned.is_err() {
        let _ = tx.send(Answer { generation, path, post: false, result: Err(UNREACHABLE.into()) });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn ask(target: &Target, path: &str, body: Option<Value>) -> Result<Value, String> {
    use crate::http;
    // a sleeping disk takes long to answer
    let time = if body.is_some() {
        60
    } else if path.starts_with("/api/files/") || path.starts_with("/api/disks") {
        30
    } else {
        10
    };
    // a redirect could carry the password elsewhere
    let agent = http::AgentBuilder::new().timeout_connect(Duration::from_secs(3)).timeout(Duration::from_secs(time)).redirects(0).build();
    let url = format!("{}{path}", target.url);
    let mut request = if body.is_some() { agent.post(&url) } else { agent.get(&url) };
    if !target.password.is_empty() {
        request = request.set("Authorization", &format!("Basic {}", crate::server::b64_encode(format!("admin:{}", target.password).as_bytes())));
    }
    let answer = match body {
        Some(b) => request.send_json(b),
        None => request.call(),
    };
    match answer {
        Ok(r) => r.into_json().map_err(|_| BAD_ANSWER.into()),
        Err(http::Error::Status(code, r)) => Err(refusal(code, &r.into_string().unwrap_or_default())),
        Err(http::Error::Transport(_)) => Err(UNREACHABLE.into()),
    }
}

#[cfg(target_arch = "wasm32")]
fn send(_: Target, generation: u64, path: String, body: Option<Value>, confirm: Option<(String, String)>, tx: Sender<Answer>, wake: Wake) {
    wasm_bindgen_futures::spawn_local(async move {
        let post = body.is_some();
        let result = match (body, confirm) {
            (Some(mut body), Some((op, of))) => match ask(CONFIRM, Some(serde_json::json!({"op": op, "target": of}))).await.and_then(|v| Ok((add_token(&mut body, &v)?, v))) {
                Ok((wait, _)) => {
                    crate::webapp::worker::sleep(wait as i32).await;
                    ask(&path, Some(body)).await
                }
                Err(e) => Err(e),
            },
            (body, _) => ask(&path, body).await,
        };
        let _ = tx.send(Answer { generation, path, post, result });
        wake();
    });
}

#[cfg(target_arch = "wasm32")]
async fn ask(path: &str, body: Option<Value>) -> Result<Value, String> {
    let (method, time) = if body.is_some() { ("POST", 60_000) } else { ("GET", 10_000) };
    match crate::webapp::worker::request(method, path, body, time).await {
        Ok((200, text)) => serde_json::from_str(&text).map_err(|_| BAD_ANSWER.into()),
        Ok((code, text)) => Err(refusal(code, &text)),
        Err(()) => Err(UNREACHABLE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::testkit::up;
    use serde_json::json;

    fn wait(agent: &mut Agent, path: &str) -> Result<Value, String> {
        for _ in 0..500 {
            match agent.get(path, Duration::from_secs(60)) {
                Reply::Ready(v) => return Ok(v.clone()),
                Reply::Failed(e) => return Err(e.into()),
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        panic!("no answer");
    }

    #[test]
    fn pages_get_the_answers_of_the_agent() {
        let (addr, _, _) = up("agent-link", "pw");
        let mut agent = Agent::default();
        assert!(matches!(agent.get("/api/status", Duration::ZERO), Reply::Off));
        assert!(!agent.post("/api/action", json!({"name": "dns"})));
        let url = format!("http://{addr}/");
        agent.connect(&url, "wrong");
        assert_eq!(wait(&mut agent, "/api/status"), Err("the agent refused the password".into()));
        // another password: nothing of the old answers stays
        agent.connect(&url, "pw");
        assert!(wait(&mut agent, "/api/status").unwrap().is_object());
        assert_eq!(wait(&mut agent, "/api/nothing"), Err("the agent is too old for this page".into()));
        assert!(agent.post("/api/action", json!({"name": "no such action"})));
        for _ in 0..500 {
            assert!(agent.take_result("/api/other").is_none());
            if let Some(result) = agent.take_result("/api/action") {
                assert!(result.is_err());
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no result");
    }
}
