from i18nlib import check_env


def lines(repo, files):
    return [(f.path, f.line) for f in check_env.run(repo(files))]


def test_locale_mutation_by_literal_or_const_is_rejected(repo):
    files = {
        "crates/tililix-gtk/src/a.rs": (
            'const KEY: &str = "LC_MESSAGES";\n'
            'fn f() { std::env::set_var("LANG", "C"); }\n'
            "fn g() { std::env::remove_var(KEY); }\n"
            'fn h() { cmd.env("LANGUAGE", "fr"); cmd.env_remove("LC_ALL"); }\n'
            'fn ok() { std::env::set_var("GDK_SCALE", "2"); cmd.env("TERM", "x"); }\n'
        ),
    }
    assert lines(repo, files) == [
        ("crates/tililix-gtk/src/a.rs", n) for n in (2, 3, 4, 4)
    ]


def test_i18n_harness_may_set_a_childs_locale(repo):
    files = {
        "crates/tililix-i18n/tests/init_locale.rs": 'fn c() { Command::new(x).env("LANG", "fr_FR.UTF-8"); }\n'
    }
    assert lines(repo, files) == []


def test_init_only_in_main_launch(repo):
    files = {
        "crates/tililix-gtk/src/main.rs": (
            "fn launch() { let i18n = tililix_i18n::init(); }\n"
            "fn main() { tililix_i18n::init(); logging::init(); }\n"
        ),
        "crates/tililix-gtk/src/other.rs": "use tililix_i18n::{gettext, init};\nfn f() { init(); }\n",
        "crates/tililix-gtk/src/third.rs": "fn f() { logging::init(); }\n",
        "crates/tililix-i18n/tests/t.rs": "fn t() { tililix_i18n::init_with(&[]); }\n",
    }
    assert lines(repo, files) == [
        ("crates/tililix-gtk/src/main.rs", 2),
        ("crates/tililix-gtk/src/other.rs", 2),
    ]
