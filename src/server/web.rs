//! The files of the web page, built into the program. They need the password like everything else.

const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";

/// Content type and text of a page file.
pub(super) fn asset(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match path {
        // `/` is the console when it is installed (`console.rs`), this one is always there
        "/light" => (HTML, include_str!("../web/index.html")),
        // the addresses of the console's pages show it too while the console is not installed
        p if crate::route::is_page(p) => (HTML, include_str!("../web/index.html")),
        "/app.css" => ("text/css; charset=utf-8", include_str!("../web/app.css")),
        "/core.js" => (JS, include_str!("../web/core.js")),
        "/overview.js" => (JS, include_str!("../web/overview.js")),
        "/clients.js" => (JS, include_str!("../web/clients.js")),
        "/console.js" => (JS, include_str!("../web/console.js")),
        "/lists.js" => (JS, include_str!("../web/lists.js")),
        "/speed.js" => (JS, include_str!("../web/speed.js")),
        "/containers.js" => (JS, include_str!("../web/containers.js")),
        "/traffic.js" => (JS, include_str!("../web/traffic.js")),
        "/network.js" => (JS, include_str!("../web/network.js")),
        "/system.js" => (JS, include_str!("../web/system.js")),
        "/start.js" => (JS, include_str!("../web/start.js")),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every script, so that a new one cannot be forgotten in the checks below.
    fn scripts() -> Vec<(&'static str, &'static str)> {
        let html = asset("/").unwrap().1;
        let list: Vec<_> = html.split("<script src=\"").skip(1).map(|s| s.split('"').next().unwrap()).map(|p| (p, asset(p).unwrap_or_else(|| panic!("{p} is not served")).1)).collect();
        let on_disk = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/web")).unwrap().filter(|f| f.as_ref().unwrap().path().extension().is_some_and(|e| e == "js")).count();
        assert_eq!(list.len(), on_disk, "a script in src/web is not on the page");
        list
    }

    #[test]
    fn outside_text_never_becomes_markup() {
        for (name, text) in scripts() {
            for bad in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function"] {
                assert!(!text.contains(bad), "{name} uses {bad}");
            }
        }
    }

    /// All scripts share one scope: a name used twice stops a whole file or replaces a function.
    /// Page files keep their names inside braces; what stands outside must be there only once.
    #[test]
    fn scripts_do_not_share_names() {
        let mut names = std::collections::HashMap::new();
        for (file, text) in scripts() {
            assert!(!text.contains("confirm(") && !text.contains("alert("), "{file} opens a dialog of the browser");
            if text.lines().any(|l| l == "{") {
                continue;
            }
            for line in text.lines() {
                let line = line.strip_prefix("async ").unwrap_or(line);
                let Some(rest) = ["const ", "let ", "function ", "class "].iter().find_map(|k| line.strip_prefix(k)) else { continue };
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || "_$".contains(*c)).collect();
                if let Some(other) = names.insert(name.clone(), file) {
                    panic!("{name} is in {other} and in {file}");
                }
            }
        }
        assert!(names.contains_key("page") && names.contains_key("getJson"));
    }

    #[test]
    fn every_page_has_its_container_and_icon() {
        let html = asset("/").unwrap().1;
        for id in ["overview", "clients", "traffic", "network", "speed", "containers", "console", "system"] {
            assert!(html.contains(&format!("<div class=\"page\" id=\"{id}\" hidden>")) && html.contains(&format!("<symbol id=\"i-{id}\"")), "{id}");
        }
    }

    #[test]
    fn the_drawn_router_has_no_sockets_of_its_own() {
        let page = asset("/").unwrap().1;
        assert!(page.contains(r#"<g id="sockets"></g>"#));
        assert!(!page.contains(r##"y="54.5""##), "sockets come from the ports the router reports");
        assert!(asset("/overview.js").unwrap().1.contains("/api/ports"));
    }

    #[test]
    fn nothing_is_loaded_from_elsewhere() {
        let mut all = scripts();
        all.push(("index.html", asset("/").unwrap().1));
        all.push(("app.css", asset("/app.css").unwrap().1));
        for (name, text) in all {
            let text = text.replace("http://www.w3.org/2000/svg", "");
            assert!(!text.contains("http://") && !text.contains("https://") && !text.contains("url(//") && !text.contains("src=\"//"), "{name} names another server");
        }
        // the security policy allows scripts only as files
        let html = asset("/").unwrap().1;
        assert!(!html.contains("<script>") && !html.contains(" onclick="));
    }
}
