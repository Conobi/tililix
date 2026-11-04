#!/usr/bin/env python3
"""Offline stand-in for an LLM command backend.

Reads a request (prompt mode or request-json) on stdin and prints a reply on
stdout. `--mode` selects well-formed or adversarial behaviour; `--record`
saves what it received (stdin, cwd, cwd listing, environment names) as JSON for assertions.
"""

import argparse
import json
import os
import sys
import time


def read_request(text: str) -> dict:
    """The request JSON from prompt-mode or request-json stdin."""
    if "<request>\n" in text:
        text = text.split("<request>\n", 1)[1].rsplit("\n</request>", 1)[0]
    return json.loads(text)


def translate(request: dict, prefix: str) -> dict:
    """A valid reply: each form is the source text prefixed with `≈ `."""
    code, nplurals = request["language"]["code"], request["language"]["nplurals"]
    out = []
    for e in request["entries"]:
        sources = [e["msgid"]] if e["msgid_plural"] is None else [
            e["msgid"] if i == 0 else e["msgid_plural"] for i in range(nplurals)]
        out.append({"key": e["key"], "msgstr": [f"{prefix}{s}" for s in sources]})
    return {"schema": "tililix-i18n-response/1", "language": code, "translations": out}


def review(request: dict, verdict: str) -> dict:
    """A review reply giving every entry the same verdict."""
    return {"schema": "tililix-i18n-review-response/1", "language": request["language"]["code"],
            "reviews": [{"key": e["key"], "back_translation": e["msgstr"], "verdict": verdict,
                         "difference": ""}
                        for e in request["entries"]]}


def catalogue_review(request: dict, corrections: list[dict]) -> dict:
    """Corrections given as {msgid, forms, reason}, keyed by the request entry with that msgid
    (an unknown msgid becomes an unknown key)."""
    keys = {e["msgid"]: e["key"] for e in request["entries"]}
    return {"schema": "tililix-i18n-catalogue-review-response/1", "language": request["language"]["code"],
            "corrections": [{"key": keys.get(c["msgid"], "ffffffffffffffff"), "forms": c["forms"],
                             "reason": c["reason"]} for c in corrections]}


def wrap(reply: dict, mode: str) -> dict:
    """Shape a reply like `claude -p --output-format json` (fenced text under /result)."""
    if mode != "claude-wrap":
        return reply
    return {"type": "result", "subtype": "success", "result": "```json\n" + json.dumps(reply) + "\n```"}


def main() -> int:
    """Answer one request according to `--mode`."""
    parser = argparse.ArgumentParser()
    parser.add_argument("--mode", default="ok")
    parser.add_argument("--forms", default="[]")
    parser.add_argument("--record")
    parser.add_argument("--sleep", type=float, default=0.0)
    parser.add_argument("--verdict", default="same")
    parser.add_argument("--corrections", default="[]")
    args = parser.parse_args()
    raw = sys.stdin.read()
    if args.record:
        with open(args.record, "a", encoding="utf-8") as f:
            f.write(json.dumps({"stdin": raw, "cwd": os.getcwd(), "listing": os.listdir("."),
                                "env": sorted(os.environ)}) + "\n")
    request = read_request(raw)
    if request["schema"] == "tililix-i18n-catalogue-review-request/1" and args.mode not in ("fail", "garbage"):
        print(json.dumps(catalogue_review(request, json.loads(args.corrections)), ensure_ascii=False))
        return 0
    if request["schema"] == "tililix-i18n-review-request/1":
        print(json.dumps(wrap(review(request, args.verdict), args.mode)))
        return 0
    if args.sleep:
        time.sleep(args.sleep)
    reply = translate(request, "≈ ")
    match args.mode:
        case "ok":
            pass
        case "fixed":
            for t in reply["translations"]:
                t["msgstr"] = json.loads(args.forms)
        case "claude-wrap":
            reply = wrap(reply, args.mode)
        case "garbage":
            print("I cannot help with that.")
            return 0
        case "huge":
            sys.stdout.write("x" * 5_000_000)
            return 0
        case "fail":
            print("boom", file=sys.stderr)
            return 4
        case "wrong-language":
            reply["language"] = "de"
        case "bad-schema":
            reply["schema"] = "tililix-i18n-response/0"
        case "drop-first":
            reply["translations"] = reply["translations"][1:]
        case "duplicate-first":
            reply["translations"].append(reply["translations"][0])
        case "extra-key":
            reply["translations"].append({"key": "ffffffffffffffff", "msgstr": ["x"]})
    print(json.dumps(reply, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
