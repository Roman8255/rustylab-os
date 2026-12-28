#!/usr/bin/env python3
"""Offline tests of translate.py:  python3 scripts/translate_test.py"""
import contextlib
import io
import tempfile
import unittest
from pathlib import Path

import translate as t


class Translate(unittest.TestCase):
    def test_finds_fixed_labels_only(self):
        code = '''
            ui.label(rt("Zone matrix", 18.0, p.ink)); kv(ui, "Say \\"hi\\"", x); crate::i18n::trf("{} nodes", &[n]);
            muted(ui, "Dash \\u{2014} here"); val(ui, "16 GB"); rt(format!("Up {}", x), 1.0); rt("100.00%", 1.0); x.title("No");
            rt("174 GB", 1.0); trf("{} / {}", &[]);
        ''' + '\n#[cfg(test)]\nmod tests { fn a() { tr("Only in a test"); } }'
        self.assertEqual(t.texts_in_code(code), ["Zone matrix", 'Say "hi"', "{} nodes", "Dash — here"])

    def test_finds_labels_after_other_arguments(self):
        code = '''
            search_field(ui, &mut st.query, "Filter me", 240.0); checkbox(ui, &mut a[i].on, "Tick me");
            select(ui, "salt", &mut s, &["One", "Two"], 9.0); empty_state(ui, Icon::X, "Nothing", Some("Add"));
            widgets_controls::confirm(ctx, Id::unique("confirm-id"), x.is_some(), name, text, "Yes please", false);
            table_header(ui, &[("Column", 1.0)]); st.confirm("not this");
        '''
        found = t.texts_in_code(code)
        for text in ["Filter me", "Tick me", "One", "Two", "Nothing", "Add", "Yes please", "Column"]:
            self.assertIn(text, found)
        for text in ["salt", "not this", "confirm-id"]:
            self.assertNotIn(text, found)

    def test_bad_translations_are_refused(self):
        self.assertIsNone(t.problem("{} of {}", "{} z {}"))
        for bad in ["", "  ", "{} z", "{} z {}\n", "{} → {}"]:
            self.assertIsNotNone(t.problem("{} of {}", bad), bad)

    def test_asks_again_only_for_what_is_wrong(self):
        asked = []

        def ask(_system, items):
            asked.append(dict(items))
            return {0: "Prehľad", 1: "bez diery"} if len(asked) == 1 else {1: "{} uzlov", 99: "extra"}

        with contextlib.redirect_stderr(io.StringIO()):
            pairs = t.translate(ask, "Slovenčina", "sk", {}, ["Overview", " {} nodes"])
        self.assertEqual(asked, [{0: "Overview", 1: " {} nodes"}, {1: " {} nodes"}])
        self.assertEqual(pairs, [("Overview", "Prehľad"), (" {} nodes", " {} uzlov")])

    def test_gives_up_instead_of_writing_nonsense(self):
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            t.translate(lambda _s, _i: {}, "Deutsch", "de", {}, ["Overview"])

    def test_adds_lines_and_keeps_the_rest(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "src").mkdir()
            (root / "lang").mkdir()
            (root / "src/a.rs").write_text('rt("New one", 1.0)', encoding="utf-8")
            (root / "lang/sk.txt").write_text("# x\nA => Á\n (b) =>  (bé)\n", encoding="utf-8")
            (root / "lang/de.txt").write_text("# y\nA => Ä", encoding="utf-8")
            _, missing = t.missing_texts(root)
            self.assertEqual(missing, {"de": [" (b)", "New one"], "sk": ["New one"]})
            t.append(root / "lang/de.txt", [(" (b)", " (be)"), ("New one", "Neu")])
            t.append(root / "lang/sk.txt", [("New one", "Nový")])
            self.assertEqual((root / "lang/de.txt").read_text(encoding="utf-8"), f"# y\nA => Ä\n{t.HEADER}\n (b) =>  (be)\nNew one => Neu\n")
            _, missing = t.missing_texts(root)
            self.assertEqual(missing, {"de": [], "sk": []})


if __name__ == "__main__":
    unittest.main()
