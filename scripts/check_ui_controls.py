#!/usr/bin/env python3
"""CI gate: every control of the UI has a `data-control` id (#150).

The usage log (`crates/iem-ui/src/usage.rs`) records a control by that id, so
a control without one would ship unmeasured. A control is a `<button>`,
`<input>`, `<select>`, `<textarea>` or `<a>` in a `view!`, and any other HTML
element that handles a press itself (`on:click`, `on:pointerdown`, …), except
the overlays and popups in NOT_CONTROLS, whose handler only closes something
or stops the event. One that handles the press's start is held or dragged and
needs `data-gesture` too. Not covered: the crash and load-failure screens'
Reload buttons, HTML strings shown when the app itself does not run.

    python3 scripts/check_ui_controls.py          # the gate
    python3 scripts/check_ui_controls.py --list   # the ids, one a line

`--list` against `GET /api/ui-usage` shows the controls nobody uses.
"""

from __future__ import annotations

import pathlib
import re
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
SCAN_ROOT = REPO_ROOT / "crates" / "iem-ui" / "src"

TAG = re.compile(r"<([a-z][a-z0-9]*)(?=[\s>/])")
NATIVE = {"a", "button", "input", "select", "summary", "textarea"}
HELD = re.compile(r"\bon:(?:mousedown|pointerdown|touchstart)\b")
PRESS = re.compile(
    r"\bon:(?:click|dblclick|change|input|submit|contextmenu"
    r"|mousedown|mouseup|pointerdown|pointerup|touchstart|touchend)\b"
)
# An id: a literal, or an expression (a component's prop, a format!).
CONTROL = re.compile(r'\bdata-control=(?:"([^"]*)"|[a-z])')
# A component's prop that becomes its element's id.
PROP = re.compile(r'<([A-Z]\w*)\s[^<>]*?(?<![-\w])control="([^"]*)"')
# A string, or a character literal that holds a quote.
STRING = r"""'(?:"|\\.)'|"(?:\\.|[^"\\])*\""""
ID = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
MAX_ID = 48
# `iem_core::usage::Gesture::of`.
GESTURES = ("press", "hold", "double-tap")

# Classes (the first in the element's `class`) of elements that handle a
# click without being a control.
NOT_CONTROLS = {
    "ch-menu-backdrop",
    "ch-menu-popup",
    "channel",
    "confirm-overlay",
    "eq-modal",
    "eq-overlay",
    "limiter-modal",
    "limiter-overlay",
    "modal-overlay",
    "pin-modal",
    "pin-modal-overlay",
}


def blank_comments(src: str) -> str:
    """`src` with line comments blanked (strings kept), same length."""
    pattern = re.compile(STRING + r"|//[^\n]*", re.S)
    return pattern.sub(
        lambda m: " " * len(m.group()) if m.group().startswith("//") else m.group(), src
    )


def opening_tag(src: str, start: int) -> str:
    """The opening tag at `start`, up to its own `>`: not one inside a string,
    a bracket (an attribute's closure) or an arrow."""
    depth = 0
    i = start
    while i < len(src):
        c = src[i]
        if c == '"':
            i += 1
            while i < len(src) and src[i] != '"':
                i += 2 if src[i] == "\\" else 1
        elif c in "({[":
            depth += 1
        elif c in ")}]":
            depth -= 1
        elif c == ">" and depth == 0 and src[i - 1] not in "=-":
            return src[start : i + 1]
        i += 1
    return src[start:]


def in_string(src: str) -> list[tuple[int, int]]:
    return [m.span() for m in re.finditer(STRING, src, re.S)]


def scan(src: str) -> tuple[list[tuple[int, str]], set[str]]:
    """The violations (line, what) and the literal ids of one file."""
    src = blank_comments(src)
    strings = in_string(src)
    bad: list[tuple[int, str]] = []
    ids: set[str] = set()
    for component, value in PROP.findall(src):
        # The dialog's prop is the prefix of its two buttons' ids.
        dialog = component == "ConfirmDialog"
        ids |= {f"{value}-confirm", f"{value}-cancel"} if dialog else {value}
    for m in TAG.finditer(src):
        if any(a < m.start() < b for a, b in strings):
            continue
        tag = opening_tag(src, m.start())
        line = src.count("\n", 0, m.start()) + 1
        control = CONTROL.search(tag)
        gesture = re.search(r'\bdata-gesture=(?:"([^"]*)")?', tag)
        if control and HELD.search(tag) and not gesture:
            bad.append((line, f"<{m.group(1)}> is held but has no data-gesture"))
        if gesture and gesture.group(1) is not None and gesture.group(1) not in GESTURES:
            bad.append((line, f"data-gesture {gesture.group(1)!r} is none of {GESTURES}"))
        if control:
            if control.group(1) is not None:
                ids.add(control.group(1))
            continue
        if m.group(1) not in NATIVE:
            if not PRESS.search(tag):
                continue
            css = re.search(r'\bclass=[^"]*"([\w-]+)', tag)
            if css and css.group(1) in NOT_CONTROLS:
                continue
        bad.append((line, f"<{m.group(1)}> has no data-control"))
    for i in sorted(ids):
        if not ID.fullmatch(i) or len(i) > MAX_ID:
            bad.append((1, f"{i!r} is no control id (lowercase words, dashes)"))
    return bad, ids


def main(argv: list[str]) -> int:
    files = sorted(SCAN_ROOT.rglob("*.rs"))
    if not files:
        print(f"::error::no sources in {SCAN_ROOT}", file=sys.stderr)
        return 2
    failed = False
    ids: set[str] = set()
    for path in files:
        bad, found = scan(path.read_text(encoding="utf-8"))
        ids |= found
        for line, what in bad:
            failed = True
            print(f"::error file={path.relative_to(REPO_ROOT)},line={line}::{what}")
    if failed:
        return 1
    if "--list" in argv:
        print("\n".join(sorted(ids)))
    else:
        print(f"OK: every UI control has a usage id ({len(ids)} literal ids)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
