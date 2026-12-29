//! The dialog of a network change that waits to be kept (`server::safety`), over every page:
//! the router goes back by itself unless the user says "Keep" in time.
use crate::agent::Reply;
use crate::clock::Instant;
use crate::i18n::trf;
use crate::theme::{self, fs};
use crate::widgets::{button, button_as, rt, Variant};
use crate::widgets_controls::modal;
use crate::State;
use serde_json::{json, Value};
use std::time::Duration;

const PENDING: &str = "/api/safety";

#[derive(Default)]
pub struct SafetyState {
    /// The change last heard of, and when; kept while the router cannot be reached.
    pending: Option<(Value, Instant)>,
    error: Option<String>,
    /// Closed by the user; comes back for another change.
    hidden: Option<String>,
}

impl SafetyState {
    /// A change is known to wait.
    pub(super) fn heard(&self) -> bool {
        self.pending.is_some()
    }
}

pub fn dialog(ctx: &egui::Context, st: &mut State) {
    let every = Duration::from_secs(if st.safety.pending.is_some() { 1 } else { 5 });
    let mut reachable = true;
    match st.agent.get(PENDING, every) {
        Reply::Ready(v) if v["pending"] == true => {
            if st.safety.pending.as_ref().is_none_or(|p| p.0 != *v) {
                st.safety.pending = Some((v.clone(), Instant::now()));
            }
        }
        Reply::Ready(_) | Reply::Off => st.safety = SafetyState::default(),
        Reply::Failed(_) => reachable = false,
        Reply::Loading => {}
    }
    for path in ["/api/safety/keep", "/api/safety/revert", "/api/safety/dismiss"] {
        while let Some(result) = st.agent.take_result(path) {
            st.safety.error = result.err();
        }
    }
    let Some((change, heard)) = &st.safety.pending else { return };
    let id = change["id"].as_str().unwrap_or("").to_string();
    if st.safety.hidden.as_deref() == Some(id.as_str()) {
        return;
    }
    let flag = |k: &str| change[k] == true;
    let left = change["remaining"].as_u64().unwrap_or(0).saturating_sub(heard.elapsed().as_secs());
    let p = theme::pal_for(ctx.global_style().visuals.dark_mode);
    let mut ask = None;
    let moved = super::settings_net::setup_hint(st).filter(|_| !flag("manual"));
    let (_, close) = modal(ctx, egui::Id::unique("safety"), 420.0, "Keep these network settings?", |ui| {
        let text = if !reachable {
            "The router cannot be reached. It goes back to the old settings by itself.".to_string()
        } else if flag("manual") {
            "The old settings could not be restored by themselves. Check the router, then dismiss this.".to_string()
        } else if flag("restoring") {
            "Going back to the old settings…".to_string()
        } else {
            trf("The router goes back to the old settings in {} s unless you keep them.", &[&left.to_string()])
        };
        ui.label(rt(text, fs::BASE, p.ink2));
        if let Some(hint) = &moved {
            ui.label(crate::widgets::raw(hint.as_str(), fs::SM, p.ink3));
        }
        if let Some(e) = &st.safety.error {
            ui.label(rt(super::messages::error(e), fs::BASE, p.bad));
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if flag("manual") {
                if button(ui, "Dismiss", false).clicked() {
                    ask = Some("/api/safety/dismiss");
                }
            } else if !flag("restoring") {
                if ui.add_enabled_ui(flag("ready"), |ui| button_as(ui, "Keep", Variant::Primary)).inner.clicked() {
                    ask = Some("/api/safety/keep");
                }
                if button(ui, "Revert", false).clicked() {
                    ask = Some("/api/safety/revert");
                }
            }
        });
    });
    if let Some(path) = ask {
        st.safety.error = None;
        st.agent.post(path, json!({"id": id}));
    }
    // closing keeps nothing: without "Keep" the router goes back
    if close {
        st.safety.hidden = Some(id);
    }
    ctx.request_repaint_after(Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change that moved the router away: the dialog stays and says what happens.
    #[test]
    fn a_change_stays_shown_while_the_router_cannot_be_reached() {
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let mut st = State::default();
        st.agent.connect("http://127.0.0.1:1", "pw");
        st.safety.pending = Some((json!({"pending": true, "id": "a", "remaining": 30, "ready": true}), Instant::now()));
        for _ in 0..100 {
            let _ = crate::draw_frame(&ctx, egui::RawInput::default(), |ui| dialog(ui.ctx(), &mut st));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(st.safety.pending.is_some());
        // no agent any more: nothing to keep
        st.agent.connect("", "");
        let _ = crate::draw_frame(&ctx, egui::RawInput::default(), |ui| dialog(ui.ctx(), &mut st));
        assert!(st.safety.pending.is_none());
    }
}
