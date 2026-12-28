//! The browser's address bar follows the page that is shown, and Back, Forward and a typed or
//! reloaded address open that page. The addresses themselves are in `route.rs`.
use crate::route::{self, Route};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};

#[derive(Default)]
pub struct Address {
    /// What the bar said when it was last read or written.
    last: String,
    /// The next write only tidies the address just read, it is no new step back.
    tidy: bool,
    listening: bool,
}

/// The name of the machine that handed out the page.
pub fn hostname() -> Option<String> {
    web_sys::window()?.location().hostname().ok().filter(|h| !h.is_empty())
}

/// `http://host:port` of the agent that handed out the page.
pub fn origin() -> Option<String> {
    web_sys::window()?.location().origin().ok().filter(|o| !o.is_empty())
}

fn here() -> Option<(String, String)> {
    let location = web_sys::window()?.location();
    Some((location.pathname().ok()?, location.search().ok()?))
}

impl Address {
    /// The page to open, when the browser has gone to another address by itself.
    pub fn read(&mut self, ctx: &egui::Context) -> Option<Route> {
        if !self.listening {
            self.listening = true;
            let ctx = ctx.clone();
            let again = Closure::<dyn FnMut()>::new(move || ctx.request_repaint());
            if let Some(w) = web_sys::window() { w.set_onpopstate(Some(again.as_ref().unchecked_ref())); }
            again.forget();
        }
        let (path, query) = here()?;
        let url = format!("{path}{query}");
        if url == self.last { return None; }
        self.last = url;
        self.tidy = true;
        route::parse(&path, &query)
    }

    /// Writes the address of the page that is shown.
    pub fn write(&mut self, shown: &Route) {
        let url = route::build(shown);
        let tidy = std::mem::take(&mut self.tidy);
        if url == self.last { return; }
        let Some(history) = web_sys::window().and_then(|w| w.history().ok()) else { return };
        let done = if tidy { history.replace_state_with_url(&JsValue::NULL, "", Some(&url)) } else { history.push_state_with_url(&JsValue::NULL, "", Some(&url)) };
        if done.is_ok() { self.last = url; }
    }
}
