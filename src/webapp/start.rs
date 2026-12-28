//! Puts the window app on the page.
use wasm_bindgen::JsCast;

/// The language the browser asks for.
pub fn language() -> usize {
    let wanted = web_sys::window().and_then(|w| w.navigator().language()).unwrap_or_default();
    crate::i18n::from_locale(&wanted)
}

/// `index.html` has the canvas and the note that is there until the first picture.
pub fn run(app: impl FnOnce(&eframe::CreationContext<'_>) -> Box<dyn eframe::App> + 'static) {
    wasm_bindgen_futures::spawn_local(async move {
        let Some(page) = web_sys::window().and_then(|w| w.document()) else { return };
        let Some(canvas) = page.get_element_by_id("app").and_then(|c| c.dyn_into::<web_sys::HtmlCanvasElement>().ok()) else { return };
        let started = eframe::WebRunner::new().start(canvas, eframe::WebOptions::default(), Box::new(|cc| Ok(app(cc)))).await;
        let Some(root) = page.document_element() else { return };
        // the style sheet shows one note or the other
        root.set_class_name(if started.is_ok() { "running" } else { "failed" });
    });
}
