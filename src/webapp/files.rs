//! Files in a browser: there are no paths, only what the user hands over and downloads.
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{HtmlAnchorElement, HtmlElement, HtmlInputElement};

const PICKER: &str = "rustylab-file";
/// How long a download keeps its data before it is let go.
const DOWNLOAD_MS: i32 = 60_000;

/// What became of reading a file: its bytes, or why there are none (untranslated).
pub type Read = Result<Vec<u8>, String>;

/// Reads a file the user chose or dropped. The size is checked before anything is read.
pub fn read(file: web_sys::File, max: u64, done: impl FnOnce(String, Read) + 'static) {
    spawn_local(async move {
        let name = file.name();
        let bytes = if file.size() > max as f64 {
            Err("The file is larger than 64 MB.".to_string())
        } else {
            match JsFuture::from(file.array_buffer()).await {
                Ok(buffer) => Ok(js_sys::Uint8Array::new(&buffer).to_vec()),
                Err(e) => Err(why(&e)),
            }
        };
        done(name, bytes);
    });
}

fn why(e: &JsValue) -> String {
    let said = e.dyn_ref::<js_sys::Error>().map(|e| String::from(e.message()));
    said.unwrap_or_else(|| "the browser could not do it".into())
}

/// Shows the browser's file dialog. Call it straight from the click: a browser opens the
/// dialog only for something the user just did. Nothing happens when the user cancels.
pub fn pick(accept: &str, done: impl FnOnce(web_sys::File) + 'static) -> Result<(), String> {
    let open = || -> Result<(), JsValue> {
        let page = web_sys::window().and_then(|w| w.document()).ok_or(JsValue::NULL)?;
        if let Some(old) = page.get_element_by_id(PICKER) {
            old.remove();
        }
        let input: HtmlInputElement = page.create_element("input")?.dyn_into()?;
        input.set_id(PICKER);
        input.set_type("file");
        input.set_accept(accept);
        input.set_hidden(true);
        let chosen = input.clone();
        let change = Closure::once_into_js(move || {
            if let Some(file) = chosen.files().and_then(|f| f.get(0)) {
                done(file);
            }
            chosen.remove();
        });
        input.set_onchange(Some(change.unchecked_ref()));
        page.body().ok_or(JsValue::NULL)?.append_child(&input)?;
        input.click();
        Ok(())
    };
    open().map_err(|e| why(&e))
}

/// Hands `bytes` to the browser as a download called `name`.
pub fn download(name: &str, mime: &str, bytes: &[u8]) -> Result<(), String> {
    let start = || -> Result<(), JsValue> {
        let window = web_sys::window().ok_or(JsValue::NULL)?;
        let page = window.document().ok_or(JsValue::NULL)?;
        let kind = web_sys::BlobPropertyBag::new();
        kind.set_type(mime);
        let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &kind)?;
        let url = web_sys::Url::create_object_url_with_blob(&blob)?;
        let link: HtmlAnchorElement = page.create_element("a")?.dyn_into()?;
        link.set_href(&url);
        link.set_download(name);
        let body: HtmlElement = page.body().ok_or(JsValue::NULL)?;
        body.append_child(&link)?;
        link.click();
        link.remove();
        let release = Closure::once_into_js(move || {
            let _ = web_sys::Url::revoke_object_url(&url);
        });
        window.set_timeout_with_callback_and_timeout_and_arguments_0(release.unchecked_ref(), DOWNLOAD_MS)?;
        Ok(())
    };
    start().map_err(|e| why(&e))
}

/// Sends the file the user chose to the agent the page came from, as it is: the browser streams it.
pub fn upload(path: String, file: web_sys::File, done: impl FnOnce(Result<(), String>) + 'static) {
    spawn_local(async move {
        let send = async {
            let options = web_sys::RequestInit::new();
            options.set_method("POST");
            let headers = web_sys::Headers::new()?;
            headers.set("Content-Type", "application/octet-stream")?;
            options.set_headers(&headers);
            options.set_body(&file);
            let window = web_sys::window().ok_or(JsValue::NULL)?;
            let url = window.origin() + &path;
            let answer: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(&url, &options)).await?.dyn_into()?;
            Ok::<u16, JsValue>(answer.status())
        };
        done(match send.await {
            Ok(200) => Ok(()),
            Ok(_) => Err("the agent refused the file".into()),
            Err(e) => Err(why(&e)),
        });
    });
}
