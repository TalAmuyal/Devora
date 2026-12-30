"""Fails on an XCTAssertTrue or XCTAssertFalse in the UI tests that has no message.

Without one, a failure logs only "XCTAssertTrue failed", without the step, and a flake that is rare enough can't be
traced back from it: a stress failure of the prompt sections test was lost that way, before anyone read its result
bundle. A grep can't tell, since calls span lines and messages interpolate code (with parentheses, commas and
strings of their own), so this masks strings and comments first and then counts each call's top-level arguments.
Known limit: a generic type's comma at the top level of a condition (`x is Dictionary<String, Int>`) counts as a second
argument, so such a call passes without a message; `<` and `>` aren't counted as brackets since they are also comparisons.

Usage: lint-ui-assert-messages.py [file.swift ...]; by default, every Swift file in project-macos-app/UITests.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CALL = re.compile(r"\bXCTAssert(?:True|False)\(")
CLOSING = {"(": ")", "[": "]", "{": "}"}


def mask(source: str) -> str:
    """The source with every comment and every string literal's contents (interpolations too) turned into spaces.

    The quotes stay, so a string is still seen as an argument; newlines stay, so offsets keep their line numbers.
    """
    out = list(source)
    i, n = 0, len(source)

    def blank(start: int, end: int) -> None:
        for k in range(start, end):
            if out[k] != "\n":
                out[k] = " "

    def string_end(i: int) -> int:
        """Where the string literal opening at i ends (just past its closing quote)."""
        hashes = 0
        while source[i] == "#":
            hashes += 1
            i += 1
        multiline = source.startswith('"""', i)
        quote = '"""' if multiline else '"'
        closing = quote + "#" * hashes
        escape = "\\" + "#" * hashes
        i += len(quote)
        while i < n:
            if source.startswith(escape, i):
                i += len(escape)
                if i < n and source[i] == "(":
                    i = code_end(i + 1)
                else:
                    i += 1
            elif source.startswith(closing, i):
                return i + len(closing)
            else:
                i += 1
        return n

    def code_end(i: int) -> int:
        """Where the code starting at i reaches its unmatched closing parenthesis (just past it), skipping strings and comments."""
        depth = 0
        while i < n:
            c = source[i]
            if source.startswith("//", i):
                i = source.find("\n", i)
                i = n if i < 0 else i
            elif source.startswith("/*", i):
                i = source.find("*/", i + 2)
                i = n if i < 0 else i + 2
            elif c == '"' or (c == "#" and re.match(r'#+"', source[i:])):
                i = string_end(i)
            else:
                if c == "(":
                    depth += 1
                elif c == ")":
                    if depth == 0:
                        return i + 1
                    depth -= 1
                i += 1
        return n

    while i < n:
        c = source[i]
        if source.startswith("//", i):
            end = source.find("\n", i)
            end = n if end < 0 else end
            blank(i, end)
            i = end
        elif source.startswith("/*", i):
            end = source.find("*/", i + 2)
            end = n if end < 0 else end + 2
            blank(i, end)
            i = end
        elif c == '"' or (c == "#" and re.match(r'#+"', source[i:])):
            end = string_end(i)
            blank(i, end)
            out[i] = '"'
            out[end - 1] = '"'
            i = end
        else:
            i += 1
    return "".join(out)


def arguments(code: str, start: int) -> int:
    """How many top-level arguments the call whose opening parenthesis is just before `start` has."""
    depth, count = 1, 1
    for c in code[start:]:
        if c in CLOSING:
            depth += 1
        elif c in CLOSING.values():
            depth -= 1
            if depth == 0:
                break
        elif c == "," and depth == 1:
            count += 1
    return count


def missing(path: Path) -> list[int]:
    """The lines of the calls in `path` that pass only a condition."""
    code = mask(path.read_text(encoding="utf-8"))
    return [
        code.count("\n", 0, m.start()) + 1 for m in CALL.finditer(code) if arguments(code, m.end()) < 2
    ]


def main() -> int:
    paths = [Path(p) for p in sys.argv[1:]] or sorted((ROOT / "project-macos-app/UITests").glob("*.swift"))
    shown = lambda p: p.resolve().relative_to(ROOT) if p.resolve().is_relative_to(ROOT) else p
    found = [f"{shown(p)}:{line}" for p in paths for line in missing(p)]
    for where in found:
        print(where)
    if found:
        print(
            "ERROR: give each XCTAssertTrue/XCTAssertFalse a message naming its step, so a failure says which one failed",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
