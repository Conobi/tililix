import check


def test_usage_error_exits_2(repo, capsys):
    assert check.main(["nonsense"], root=repo({})) == 2


def test_clean_tree_exits_0_and_findings_exit_1(repo):
    clean = repo(
        {
            "crates/tililix-gtk/src/a.rs": 'fn f() { b.set_label(&gettext("Add")); }\n',
            "scripts/i18n/unmarked-allow.toml": "",
        }
    )
    assert check.main(["unmarked"], root=clean) == 0
    (clean / "crates/tililix-gtk/src/b.rs").write_text(
        'fn g() { b.set_label("Add Profile"); }\n'
    )
    assert check.main(["unmarked"], root=clean) == 1


def test_file_arguments_limit_the_scan(repo, monkeypatch):
    root = repo(
        {
            "crates/tililix-gtk/src/a.rs": 'fn f() { b.set_label("Add Profile"); }\n',
            "crates/tililix-gtk/src/b.rs": "fn g() {}\n",
            "scripts/i18n/unmarked-allow.toml": "",
        }
    )
    monkeypatch.chdir(root)
    assert check.main(["unmarked", "crates/tililix-gtk/src/b.rs"], root=root) == 0
    assert check.main(["unmarked", "crates/tililix-gtk/src/a.rs"], root=root) == 1
    assert check.main(["unmarked", "crates/tililix-gtk/src/missing.rs"], root=root) == 2
