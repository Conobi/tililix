from i18nlib import check_unmarked
from i18nlib.check_unmarked import looks_like_prose

GTK = "crates/tililix-gtk/src/x.rs"


def findings(repo, src, allow="", gui=""):
    root = repo(
        {
            GTK: src,
            "scripts/i18n/unmarked-allow.toml": allow,
            "scripts/i18n/gui-errors.toml": gui,
        }
    )
    return [(f.line, f.message) for f in check_unmarked.run(root)]


def test_prose_heuristic():
    assert looks_like_prose("Split Right") and looks_like_prose("not a directory")
    for not_prose in (
        "win.new-tab",
        "tililix-dock-symbolic",
        "/usr/share",
        "https://x.org/a b",
        "{x}: {y}",
        "OK",
        "a",
        "~/.config/tililix",
        "TililixWindow",
        "GetCapabilities",
        ".{c} popover {{ --window-bg-color: {bg}; }}",
        "accelerator.kbd { color: red; }",
        "",
    ):
        assert not looks_like_prose(not_prose), not_prose


def test_bare_gui_literal_is_flagged(repo):
    assert findings(repo, 'fn f() { b.set_label("Add Profile"); }') == [
        (1, "unmarked GUI-looking literal 'Add Profile'")
    ]


def test_keyword_log_panic_expect_and_attribute_arguments_are_skipped(repo):
    src = """
    #[derive(Debug)]
    #[doc = "Some doc text"]
    fn f() {
        b.set_label(&gettext("Add Profile"));
        let t = gettext_f("Tab {n}", &[("n", &n)]);
        log::warn!("Could not save it");
        panic!("Bad state here");
        x.expect("Always a window here");
        assert_eq!(a, "Split Right");
    }
    """
    assert findings(repo, src) == []


def test_cfg_test_module_is_skipped(repo):
    assert (
        findings(
            repo, '#[cfg(test)]\nmod tests {\n fn t() { find("Split Right"); }\n}\n'
        )
        == []
    )


def test_ignore_comment_needs_a_reason_and_covers_next_line(repo):
    src = '// i18n-ignore: GDK key name\nconst K: &str = "Page Up";\nlet x = "Page Down"; // i18n-ignore:\n'
    assert findings(repo, src) == [(3, "i18n-ignore needs a reason")]


def test_allowlist_glob_and_pattern(repo):
    allow = '[[allow]]\npath = "crates/tililix-gtk/src/*.rs"\npattern = "^Monospace"\nreason = "Pango font description"\n'
    assert findings(repo, 'let a = "Monospace 12"; let b = "Split Right";', allow) == [
        (1, "unmarked GUI-looking literal 'Split Right'")
    ]


def test_error_attribute_flagged_only_for_gui_reaching_enums(repo):
    src = 'enum A { #[error("Not shown anywhere")] X }\nenum B { #[error("Shown in a toast")] Y }\n'
    gui = '[[type]]\nname = "B"\npath = "crates/tililix-gtk/src/x.rs"\n'
    assert findings(repo, src, gui=gui) == [
        (2, "unmarked GUI-looking literal 'Shown in a toast'")
    ]


def test_gettextrs_rejected_outside_the_i18n_crate(repo):
    root = repo(
        {
            "crates/tililix-term/src/a.rs": "use gettextrs::gettext;\n",
            "crates/tililix-i18n/src/lib.rs": "use gettextrs::gettext;\n",
            "scripts/i18n/unmarked-allow.toml": "",
        }
    )
    out = check_unmarked.run(root)
    assert [(f.path, f.line) for f in out] == [("crates/tililix-term/src/a.rs", 1)]


def test_tests_rs_files_are_not_scanned(repo):
    root = repo(
        {
            "crates/tililix-gtk/src/tests.rs": 'find("Split Right");',
            "scripts/i18n/unmarked-allow.toml": "",
        }
    )
    assert check_unmarked.run(root) == []
