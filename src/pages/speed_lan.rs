//! The LAN test: this app (or browser) against the router agent, over the home network.
//! of a small request, jitter the mean change between two of them.

use crate::speedtest::Part;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

const PINGS: usize = 8;
/// Asked for in one download request; the agent sends at most this much.
const DOWN_BYTES: usize = 4 << 20;
const UP_BYTES: usize = 1 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measured {
    pub latency: Option<f32>,
    pub jitter: Option<f32>,
    pub down: Option<f32>,
    pub up: Option<f32>,
}

pub enum Msg {
    /// The part, and its speed so far.
    Progress(Part, Option<f32>),
    Done(Result<Measured, String>),
}

#[derive(Clone, Copy)]
pub struct Plan {
    pub seconds: f32,
}

impl Default for Plan {
    fn default() -> Self {
        Plan { seconds: 4.0 }
    }
}

/// Mean and jitter of round trip times in milliseconds.
pub fn summarize(times: &[f32]) -> (Option<f32>, Option<f32>) {
    let mean = |v: &[f32]| (!v.is_empty()).then(|| v.iter().sum::<f32>() / v.len() as f32);
    let steps: Vec<f32> = times.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    (mean(times), mean(&steps))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn start(url: String, password: String, plan: Plan, stop: Arc<AtomicBool>, tx: Sender<Msg>, wake: impl Fn() + Send + 'static) {
    let spawned = std::thread::Builder::new().spawn({
        let tx = tx.clone();
        move || {
            let result = run(&url, &password, plan, &stop, &mut |m| {
                let _ = tx.send(m);
                wake();
            });
            let _ = tx.send(Msg::Done(result));
            wake();
        }
    });
    if spawned.is_err() {
        let _ = tx.send(Msg::Done(Err("cannot reach the agent".into())));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run(url: &str, password: &str, plan: Plan, stop: &AtomicBool, on: &mut dyn FnMut(Msg)) -> Result<Measured, String> {
    use crate::http;
    use crate::speedtest::mbps;
    use std::time::{Duration, Instant};

    let agent = http::AgentBuilder::new().timeout_connect(Duration::from_secs(3)).timeout(Duration::from_secs(15)).redirects(0).build();
    let auth = (!password.is_empty()).then(|| format!("Basic {}", crate::server::b64_encode(format!("admin:{password}").as_bytes())));
    let signed = |r: http::Request| match &auth {
        Some(a) => r.set("Authorization", a),
        None => r,
    };
    let why = |e: http::Error| match e {
        http::Error::Status(401, _) => "the agent refused the password".to_string(),
        http::Error::Status(404, _) => "the agent is too old for this page".to_string(),
        http::Error::Status(c, _) => format!("the agent answered HTTP {c}"),
        http::Error::Transport(_) => "cannot reach the agent".to_string(),
    };
    on(Msg::Progress(Part::Latency, None));
    let mut times = Vec::new();
    for _ in 0..PINGS {
        let t = Instant::now();
        let r = signed(agent.get(&format!("{url}/api/lan-speed/ping"))).call().map_err(why)?;
        let _ = r.into_string();
        times.push(t.elapsed().as_secs_f32() * 1000.0);
    }
    let (latency, jitter) = summarize(&times);
    let mut measured = Measured { latency, jitter, ..Measured::default() };

    // as text: it goes out with its length, which the agent needs (it reads no chunks)
    let body = "x".repeat(UP_BYTES);
    let mut failed = None;
    for part in [Part::Download, Part::Upload] {
        on(Msg::Progress(part, None));
        let (began, mut bytes) = (Instant::now(), 0u64);
        while began.elapsed().as_secs_f32() < plan.seconds && !stop.load(Ordering::Relaxed) {
            let one = if part == Part::Download {
                signed(agent.get(&format!("{url}/api/lan-speed/down?bytes={DOWN_BYTES}")))
                    .call()
                    .map_err(why)
                    .and_then(|r| std::io::copy(&mut r.into_reader(), &mut std::io::sink()).map_err(|_| "cannot reach the agent".to_string()))
            } else {
                signed(agent.post(&format!("{url}/api/lan-speed/up")))
                    .set("Content-Type", "application/json")
                    .send_string(&body)
                    .map_err(why)
                    .map(|_| body.len() as u64)
            };
            match one {
                Ok(n) => bytes += n,
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
            on(Msg::Progress(part, Some(mbps(bytes, began.elapsed().as_secs_f64()))));
        }
        let speed = (bytes > 0).then(|| mbps(bytes, began.elapsed().as_secs_f64()));
        if part == Part::Download { measured.down = speed } else { measured.up = speed }
    }
    match (measured.down, measured.up) {
        (None, None) => Err(failed.unwrap_or_else(|| "nothing was measured".into())),
        _ => Ok(measured),
    }
}

/// The browser asks the agent it came from and signs in by itself.
#[cfg(target_arch = "wasm32")]
pub fn start(url: String, _: String, plan: Plan, stop: Arc<AtomicBool>, tx: Sender<Msg>, wake: impl Fn() + 'static) {
    wasm_bindgen_futures::spawn_local(async move {
        let result = run(&url, plan, &stop, &mut |m| {
            let _ = tx.send(m);
            wake();
        })
        .await;
        let _ = tx.send(Msg::Done(result));
        wake();
    });
}

#[cfg(target_arch = "wasm32")]
async fn run(url: &str, plan: Plan, stop: &AtomicBool, on: &mut dyn FnMut(Msg)) -> Result<Measured, String> {
    use crate::clock::Instant;
    use crate::speedtest::mbps;

    on(Msg::Progress(Part::Latency, None));
    let mut times = Vec::new();
    for _ in 0..PINGS {
        let t = Instant::now();
        ask(&format!("{url}/api/lan-speed/ping"), None).await?;
        times.push(t.elapsed().as_secs_f32() * 1000.0);
    }
    let (latency, jitter) = summarize(&times);
    let mut measured = Measured { latency, jitter, ..Measured::default() };
    let body = vec![0x5a_u8; UP_BYTES];
    let mut failed = None;
    for part in [Part::Download, Part::Upload] {
        on(Msg::Progress(part, None));
        let (began, mut bytes) = (Instant::now(), 0u64);
        while began.elapsed().as_secs_f32() < plan.seconds && !stop.load(Ordering::Relaxed) {
            let one = if part == Part::Download {
                ask(&format!("{url}/api/lan-speed/down?bytes={DOWN_BYTES}"), None).await
            } else {
                ask(&format!("{url}/api/lan-speed/up"), Some(&body)).await.map(|_| body.len() as u64)
            };
            match one {
                Ok(n) => bytes += n,
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
            on(Msg::Progress(part, Some(mbps(bytes, began.elapsed().as_secs_f64()))));
        }
        let speed = (bytes > 0).then(|| mbps(bytes, began.elapsed().as_secs_f64()));
        if part == Part::Download { measured.down = speed } else { measured.up = speed }
    }
    match (measured.down, measured.up) {
        (None, None) => Err(failed.unwrap_or_else(|| "nothing was measured".into())),
        _ => Ok(measured),
    }
}

/// One request; how many bytes came back.
#[cfg(target_arch = "wasm32")]
async fn ask(url: &str, body: Option<&[u8]>) -> Result<u64, String> {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    let fetch = async {
        let options = web_sys::RequestInit::new();
        options.set_signal(Some(&web_sys::AbortSignal::timeout_with_u32(15_000)));
        if let Some(body) = body {
            options.set_method("POST");
            let headers = web_sys::Headers::new()?;
            headers.set("Content-Type", "application/json")?;
            options.set_headers(&headers);
            options.set_body(&js_sys::Uint8Array::from(body));
        }
        let window = web_sys::window().ok_or(JsValue::NULL)?;
        let response: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(url, &options)).await?.dyn_into()?;
        let data = JsFuture::from(response.array_buffer()?).await?;
        Ok::<_, JsValue>((response.status(), js_sys::Uint8Array::new(&data).length()))
    };
    match fetch.await {
        Ok((200, length)) => Ok(u64::from(length)),
        Ok((401, _)) => Err("the agent refused the password".into()),
        Ok((404, _)) => Err("the agent is too old for this page".into()),
        Ok((code, _)) => Err(format!("the agent answered HTTP {code}")),
        Err(_) => Err("cannot reach the agent".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::testkit::up;

    #[test]
    fn jitter_is_the_mean_change() {
        assert_eq!(summarize(&[2.0, 4.0, 3.0]), (Some(3.0), Some(1.5)));
        assert_eq!(summarize(&[]), (None, None));
    }

    #[test]
    fn the_app_measures_against_an_agent_on_this_computer() {
        let (addr, _, _) = up("speed-lan-client", "pw");
        let url = format!("http://{addr}");
        let plan = Plan { seconds: 0.4 };
        let m = run(&url, "pw", plan, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert!(m.down.unwrap() > 1.0 && m.up.unwrap() > 1.0 && m.latency.unwrap() > 0.0, "{m:?}");
        assert_eq!(run(&url, "no", plan, &AtomicBool::new(false), &mut |_| {}), Err("the agent refused the password".into()));
    }
}
