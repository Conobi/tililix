from i18nlib import check_errors

GUI = '[[type]]\nname = "ProfileError"\npath = "crates/tililix-core/src/config.rs"\n[[type]]\nname = "ImportError"\npath = "crates/tililix-gtk/src/lib.rs"\n'
CORE = """
pub enum ProfileError { Empty, Taken(String) }
impl Config {
    pub fn rename_profile(&mut self, a: &str) -> Result<(), ProfileError> { Ok(()) }
}
"""


def run(repo, gtk_src, core=CORE, gtk_lib=""):
    root = repo(
        {
            "scripts/i18n/gui-errors.toml": GUI,
            "crates/tililix-core/src/config.rs": core,
            "crates/tililix-gtk/src/lib.rs": gtk_lib,
            "crates/tililix-gtk/src/x.rs": gtk_src,
        }
    )
    return [(f.path.rsplit("/", 1)[1], f.line) for f in check_errors.run(root)]


def test_display_of_typed_binding_is_rejected(repo):
    src = (
        "fn show(e: &ProfileError) {\n"
        "    label.set_text(&e.to_string());\n"
        '    label.set_text(&format!("{e}"));\n'
        '    label.set_text(&format!("x: {}", e));\n'
        '    log::warn!("rename failed: {e}");\n'
        "    label.set_text(&e.message(Lang::Ui));\n"
        "}\n"
    )
    assert run(repo, src) == [("x.rs", 2), ("x.rs", 3), ("x.rs", 4)]


def test_err_arm_of_an_indexed_call_is_typed(repo):
    src = (
        "fn f(cfg: &mut Config) {\n"
        '    match cfg.rename_profile("a") {\n'
        "        Ok(()) => {}\n"
        '        Err(e) => toast(&gettext_f("Rename failed: {why}", &[("why", &e)])),\n'
        "    }\n"
        '    if let Err(err) = cfg.rename_profile("b") { group.set_description(Some(&err.to_string())); }\n'
        '    let r = cfg.rename_profile("c").map_err(|bad| bad.to_string());\n'
        "}\n"
    )
    assert run(repo, src) == [("x.rs", 4), ("x.rs", 6), ("x.rs", 7)]


def test_err_mapped_after_an_untyped_let_is_typed(repo):
    src = (
        "fn f(cfg: &mut Config) {\n"
        '    let r = cfg.rename_profile("a");\n'
        "    let a = r.as_ref().err().map(ToString::to_string);\n"
        "    let b = r.as_ref().err().map(|e| e.to_string());\n"
        "    let c = r.err().map(|e| e.message(Lang::Ui));\n"
        "}\n"
    )
    assert run(repo, src) == [("x.rs", 3), ("x.rs", 4)]


def test_err_mapped_on_an_indexed_call_is_typed(repo):
    src = (
        "fn f(cfg: &mut Config) {\n"
        '    let a = cfg.rename_profile("a").err().map(|e| e.to_string());\n'
        '    let b = cfg.rename_profile("b").map_err(ToString::to_string);\n'
        "}\n"
    )
    assert run(repo, src) == [("x.rs", 2), ("x.rs", 3)]


def test_map_of_the_ok_value_is_not_an_error(repo):
    core = CORE.replace(
        "pub fn rename_profile(&mut self, a: &str) -> Result<(), ProfileError> { Ok(()) }",
        "pub fn rename_profile(&mut self, a: &str) -> Result<String, ProfileError> { Ok(String::new()) }",
    )
    src = (
        "fn f(cfg: &mut Config) {\n"
        '    let a = cfg.rename_profile("a").map(|name| name.to_string());\n'
        '    let r = cfg.rename_profile("b");\n'
        "    let b = r.as_ref().ok().map(ToString::to_string);\n"
        "}\n"
    )
    assert run(repo, src, core=core) == []


def test_annotation_types_an_unresolvable_binding(repo):
    src = (
        "fn f(result: Result<(), Box<dyn Error>>) {\n"
        "    // i18n-error: ProfileError\n"
        "    if let Err(e) = result { label.set_text(&e.to_string()); }\n"
        "}\n"
    )
    assert run(repo, src) == [("x.rs", 3)]


def test_nested_gui_error_inside_message_must_use_message_lang(repo):
    gtk_lib = (
        "pub enum ImportError { Bad(ProfileError), Io(String) }\n"
        "impl ImportError {\n"
        "    pub fn message(&self, lang: Lang) -> String {\n"
        "        match self {\n"
        '            Self::Bad(inner) => gettext_in_f(lang, "Bad name: {why}", &[("why", &inner)]),\n'
        '            Self::Io(text) => gettext_in_f(lang, "Disk error: {why}", &[("why", text)]),\n'
        "        }\n"
        "    }\n"
        "}\n"
    )
    assert run(repo, "", gtk_lib=gtk_lib) == [("lib.rs", 5)]


def test_correct_nesting_passes(repo):
    gtk_lib = (
        "pub enum ImportError { Bad(ProfileError) }\n"
        "impl ImportError {\n"
        "    pub fn message(&self, lang: Lang) -> String {\n"
        "        match self {\n"
        '            Self::Bad(inner) => gettext_in_f(lang, "Bad name: {why}", &[("why", &inner.message(lang))]),\n'
        "        }\n"
        "    }\n"
        "}\n"
    )
    assert run(repo, "", gtk_lib=gtk_lib) == []


def test_no_gui_errors_listed_means_no_findings(repo):
    root = repo(
        {
            "scripts/i18n/gui-errors.toml": "",
            "crates/tililix-gtk/src/x.rs": "fn f(e: E) { e.to_string(); }",
        }
    )
    assert check_errors.run(root) == []


def test_not_in_excludes_files_where_the_name_is_another_type(repo):
    gui = '[[type]]\nname = "LoadError"\npath = "crates/tililix-gtk/src/shader_loader.rs"\nnot_in = ["crates/tililix-gtk/src/ffi.rs"]\n'
    root = repo(
        {
            "scripts/i18n/gui-errors.toml": gui,
            "crates/tililix-gtk/src/ffi.rs": "fn load(e: &LoadError) { label.set_text(&e.to_string()); }\n",
            "crates/tililix-gtk/src/rules.rs": "fn show(e: &LoadError) { label.set_text(&e.to_string()); }\n",
        }
    )
    assert [f.path for f in check_errors.run(root)] == [
        "crates/tililix-gtk/src/rules.rs"
    ]
