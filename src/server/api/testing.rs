//! A router for the tests of these requests: every command has a fixed answer.

use crate::server::testkit::host;
use crate::server::{start, Runner, Shared};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Fake {
    answers: Arc<Mutex<HashMap<String, Result<String, String>>>>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    pub fn on(self, cmd: &str, answer: &str) -> Self {
        self.answers.lock().unwrap().insert(cmd.into(), Ok(answer.into()));
        self
    }

    pub fn fail(self, cmd: &str, error: &str) -> Self {
        self.answers.lock().unwrap().insert(cmd.into(), Err(error.into()));
        self
    }

    /// How often a command ran that starts like this.
    pub fn ran(&self, start: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|l| l.starts_with(start)).count()
    }

    pub fn serve(&self, tag: &str) -> (SocketAddr, Arc<Shared>) {
        start(host(tag, Box::new(self.clone()), Default::default()), "pw".into(), "127.0.0.1:0").unwrap()
    }
}

impl Runner for Fake {
    fn run(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
        let line = [&[cmd], args].concat().join(" ");
        self.log.lock().unwrap().push(line.clone());
        self.answers.lock().unwrap().get(&line).cloned().unwrap_or_else(|| Err(format!("{cmd}: No such file or directory (os error 2)")))
    }
}

/// Writes a file below the made-up machine's root.
pub fn put(sh: &Shared, path: &str, text: &str) {
    let f = sh.host.root.join(path);
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(f, text).unwrap();
}

/// The same request as `testkit::get`, with a JSON body. Gives the code and the answer.
pub fn post(addr: SocketAddr, path: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    let r = crate::http::post(&format!("http://{addr}{path}")).set("Authorization", &crate::server::testkit::auth("pw")).send_json(body);
    let r = match r {
        Ok(r) => r,
        Err(crate::http::Error::Status(_, r)) => r,
        Err(e) => panic!("{path}: {e}"),
    };
    (r.status(), r.into_json().unwrap())
}
