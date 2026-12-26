//! Translations. English is the source language: the English text itself is the key.
//! Every other language lives in its own file in `lang/` (`English text => translation`,
//! one per line). To add a language, drop a new file there and add one line to `LANGS`.
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

pub struct Lang {
    pub code: &'static str,
    /// Shown in the language picker, always in the language itself.
    pub name: &'static str,
    text: &'static str,
}

#[cfg(test)]
impl Lang {
    pub fn text(&self) -> &'static str {
        self.text
    }
}

pub const LANGS: [Lang; 4] = [
    Lang { code: "en", name: "English", text: "" },
    Lang { code: "sk", name: "Slovenčina", text: include_str!("../lang/sk.txt") },
    Lang { code: "cs", name: "Čeština", text: include_str!("../lang/cs.txt") },
    Lang { code: "de", name: "Deutsch", text: include_str!("../lang/de.txt") },
];

#[cfg(not(test))]
static CURRENT: AtomicUsize = AtomicUsize::new(0);
// tests run side by side in threads: a test that changes the language must not disturb the others
#[cfg(test)]
thread_local!(static CURRENT: AtomicUsize = const { AtomicUsize::new(0) });
static TABLES: OnceLock<Vec<HashMap<&'static str, &'static str>>> = OnceLock::new();

/// Parse one language file. Lines starting with `#` and blank lines are ignored.
pub fn parse(text: &'static str) -> Vec<(&'static str, &'static str)> {
    text.lines()
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once(" => "))
        .collect()
}

fn tables() -> &'static Vec<HashMap<&'static str, &'static str>> {
    TABLES.get_or_init(|| LANGS.iter().map(|l| parse(l.text).into_iter().collect()).collect())
}

pub fn set(index: usize) {
    let index = index.min(LANGS.len() - 1);
    #[cfg(not(test))]
    CURRENT.store(index, Ordering::Relaxed);
    #[cfg(test)]
    CURRENT.with(|c| c.store(index, Ordering::Relaxed));
}

pub fn current() -> usize {
    #[cfg(not(test))]
    return CURRENT.load(Ordering::Relaxed);
    #[cfg(test)]
    CURRENT.with(|c| c.load(Ordering::Relaxed))
}

/// Pick a language from the system locale (`LANG=sk_SK.UTF-8` and the like).
pub fn from_locale(locale: &str) -> usize {
    let l = locale.to_lowercase();
    LANGS.iter().position(|x| x.code != "en" && l.starts_with(x.code)).unwrap_or(0)
}

fn lookup(key: &str) -> Option<&'static str> {
    let i = current();
    if i == 0 {
        return None;
    }
    tables()[i].get(key).copied()
}

/// Translate a fixed text. Unknown text comes back unchanged.
pub fn tr(key: &str) -> String {
    lookup(key).unwrap_or(key).to_string()
}

/// Translate a template with `{}` holes and fill the holes in order.
pub fn trf(key: &str, args: &[&str]) -> String {
    let mut out = String::new();
    let mut it = args.iter();
    let mut rest = lookup(key).unwrap_or(key);
    while let Some(p) = rest.find("{}") {
        out.push_str(&rest[..p]);
        out.push_str(it.next().copied().unwrap_or(""));
        rest = &rest[p + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn keys(i: usize) -> HashSet<&'static str> {
        parse(LANGS[i].text).into_iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn every_language_has_the_same_texts() {
        let base = keys(1);
        assert!(base.len() > 250, "Slovak file looks too small: {}", base.len());
        for i in 2..LANGS.len() {
            let k = keys(i);
            let missing: Vec<_> = base.difference(&k).collect();
            let extra: Vec<_> = k.difference(&base).collect();
            assert!(missing.is_empty() && extra.is_empty(), "{}: missing {:?}, extra {:?}", LANGS[i].code, missing, extra);
        }
    }

    #[test]
    fn placeholders_survive_translation() {
        for i in 1..LANGS.len() {
            for (k, v) in parse(LANGS[i].text) {
                assert_eq!(k.matches("{}").count(), v.matches("{}").count(), "{}: placeholder count differs for {k:?}", LANGS[i].code);
                assert!(!v.trim().is_empty(), "{}: empty translation for {k:?}", LANGS[i].code);
            }
        }
    }

    #[test]
    fn all_navigation_texts_are_translated() {
        use crate::pages::console::ACTIONS;
        use crate::search::SETTINGS;
        let mut need: Vec<&str> = Vec::new();
        for m in crate::Module::ALL {
            need.push(m.name());
            need.extend(m.tabs());
        }
        for (t, s, _, _) in SETTINGS {
            need.push(t);
            need.push(s);
        }
        for (n, d, _, _) in ACTIONS {
            need.push(n);
            need.push(d);
        }
        for i in 1..LANGS.len() {
            let k = keys(i);
            for n in &need {
                assert!(k.contains(n), "{}: no translation for {n:?}", LANGS[i].code);
            }
        }
    }

    #[test]
    fn templates_and_fallback_work() {
        set(1);
        assert_eq!(tr("Overview"), "Prehľad");
        assert_eq!(tr("Something never translated"), "Something never translated");
        assert_eq!(trf("{} / {} running", &["3", "8"]), "3 / 8 beží");
        set(3);
        assert_eq!(tr("Overview"), "Übersicht");
        set(0);
        assert_eq!(tr("Overview"), "Overview");
        assert_eq!(trf("{} / {} running", &["3", "8"]), "3 / 8 running");
        assert_eq!(from_locale("sk_SK.UTF-8"), 1);
        assert_eq!(from_locale("de-DE"), 3);
        assert_eq!(from_locale("fr_FR"), 0);
    }
}
