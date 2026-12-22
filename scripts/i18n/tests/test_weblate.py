"""Finding Weblate's pull request through a fake `gh`."""

import json
import subprocess

import pytest

from i18nlib.weblate import WeblateError, open_pull_request, pending


def _pull(number, owner, ref="weblate-tililix-app"):
    repo = {"owner": {"login": owner}} if owner else None
    return {"number": number, "html_url": "https://evil.example/", "head": {"ref": ref, "repo": repo}}


def _gh(stdout="", code=0, error=None):
    def run(argv, **kwargs):
        assert argv[0] == "gh" and "shell" not in kwargs and kwargs["timeout"] > 0
        if error:
            raise error
        return subprocess.CompletedProcess(argv, code, stdout, "HTTP 403")
    return run


def test_no_pull_request():
    assert open_pull_request(_gh("[[]]")) is None


def test_weblates_pull_request_on_a_later_page_and_its_url_is_rebuilt():
    pages = [[_pull(3, "someone")], [_pull(9, "weblate")]]
    assert open_pull_request(_gh(json.dumps(pages))) == "https://github.com/Conobi/tililix/pull/9"


@pytest.mark.parametrize("owner", ["someone", "weblate-fan", "Conobi", None])
def test_another_owner_with_weblates_branch_name_is_ignored(owner):
    assert open_pull_request(_gh(json.dumps([[_pull(3, owner)]]))) is None


@pytest.mark.parametrize("reply", ["", "nope", "{}x", "[1]", '[[{"number": 1}]]', '[["x"]]', "null",
                                   '[[{"number": "a", "head": {"repo": {"owner": {"login": "weblate"}}}}]]'])
def test_a_malformed_reply_is_an_error(reply):
    with pytest.raises(WeblateError):
        open_pull_request(_gh(reply))


@pytest.mark.parametrize("run", [_gh(code=1), _gh(error=FileNotFoundError("gh")),
                                 _gh(error=subprocess.TimeoutExpired("gh", 20))])
def test_a_failing_gh_is_an_error(run):
    with pytest.raises(WeblateError):
        open_pull_request(run)


def test_the_local_guard_refuses_on_a_pull_request_and_only_warns_when_github_is_unreachable(capsys):
    assert "pull/9" in pending(lambda: "https://github.com/Conobi/tililix/pull/9")
    assert pending(lambda: None) is None

    def unreachable():
        raise WeblateError("gh: TimeoutExpired")
    assert pending(unreachable) is None
    assert "warning" in capsys.readouterr().err
