"""Weblate's open pull request on GitHub, asked through `gh`."""

import json
import subprocess
import sys
from collections.abc import Callable

REPOSITORY = "Conobi/tililix"
FORK_OWNER = "weblate"
TIMEOUT_S = 20


class WeblateError(RuntimeError):
    """GitHub could not be asked, or its answer made no sense."""


def open_pull_request(run: Callable = subprocess.run) -> str | None:
    """The URL of the open pull request to main from Weblate's fork; None when there is none.

    The reply is untrusted: only the number is kept, and the URL is rebuilt from it.
    """
    argv = ["gh", "api", "--method", "GET", "--paginate", "--slurp", f"repos/{REPOSITORY}/pulls",
            "-f", "state=open", "-f", "base=main", "-f", "per_page=100"]
    try:
        done = run(argv, capture_output=True, text=True, timeout=TIMEOUT_S, check=False)
    except (OSError, subprocess.TimeoutExpired) as err:
        raise WeblateError(f"gh: {type(err).__name__}") from None
    if done.returncode != 0:
        raise WeblateError(f"gh failed: {done.stderr.strip()[-300:]}")
    try:
        pulls = [pull for page in json.loads(done.stdout) for pull in page]
        numbers = [int(pull["number"]) for pull in pulls if _owner(pull) == FORK_OWNER]
    except (ValueError, TypeError, KeyError, AttributeError) as err:
        raise WeblateError(f"unexpected reply from GitHub ({type(err).__name__})") from None
    return f"https://github.com/{REPOSITORY}/pull/{min(numbers)}" if numbers else None


def pending(find: Callable[[], str | None] = open_pull_request) -> str | None:
    """Why the PO files must not be rewritten now: Weblate's pull request is open. None when clear.

    An unreachable GitHub only warns: working offline stays possible, and the release gate asks again.
    """
    try:
        url = find()
    except WeblateError as err:
        print(f"warning: could not check for a Weblate pull request: {err}", file=sys.stderr)
        return None
    return f"merge Weblate's pull request first: {url} (--ignore-weblate to go on anyway)" if url else None


def _owner(pull: dict) -> str | None:
    """The login owning the head repository; None when that fork was deleted."""
    repo = pull["head"]["repo"]
    return repo["owner"]["login"] if repo else None
