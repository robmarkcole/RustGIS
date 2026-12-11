#!/usr/bin/env python3
"""Build a cargo-nextest filter expression for tests that call GDAL/DuckDB `test_runs()`.

Scans `crates/data` and `crates/engine` for Rust `#[test]` functions whose body calls
`test_runs()`, so renaming or adding a GDAL/DuckDB test with any name is picked up
automatically without hardcoding test names in workflow YAML. Fails if a `test_runs()`
call sits inside a non-`#[test]` helper function so callers cannot be skipped silently.
"""

from __future__ import annotations

import pathlib
import re
import sys

FN_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\b")
ATTR_RE = re.compile(r"^\s*#\[")
TEST_ATTR_RE = re.compile(r"^\s*#\[(?:[^\]]*::)?test(?:\b|\s*\()")
TEST_RUNS_CALL_RE = re.compile(r"\btest_runs\s*\(")
# Definitions of `test_runs` themselves live in these modules; skip their own `fn test_runs`.
SKIP_FNS = {"test_runs"}


def find_test_runs_functions(roots: list[pathlib.Path]) -> list[str]:
    names: set[str] = set()
    non_test_callers: list[str] = []
    for root in roots:
        if not root.exists():
            continue
        for path in sorted(root.rglob("*.rs")):
            text = path.read_text(encoding="utf-8", errors="replace")
            if "test_runs(" not in text:
                continue
            current_fn: str | None = None
            current_is_test = False
            saw_test_attr = False
            for lineno, line in enumerate(text.splitlines(), 1):
                stripped = line.strip()
                if TEST_ATTR_RE.match(line):
                    saw_test_attr = True
                    continue
                if ATTR_RE.match(line) or stripped == "" or stripped.startswith("//"):
                    continue
                m = FN_RE.match(line)
                if m:
                    current_fn = m.group(1)
                    current_is_test = saw_test_attr
                    saw_test_attr = False
                else:
                    saw_test_attr = False
                if current_fn and current_fn not in SKIP_FNS and TEST_RUNS_CALL_RE.search(line):
                    if current_is_test:
                        names.add(current_fn)
                    else:
                        non_test_callers.append(f"{path}:{lineno} ({current_fn})")
    if non_test_callers:
        joined = ", ".join(non_test_callers)
        raise RuntimeError(
            "Found test_runs() called outside a #[test] function: "
            f"{joined}. Call test_runs() directly in each #[test] function so "
            "PR CI's GDAL/DuckDB filter selects it."
        )
    return sorted(names)


def build_filter(roots: list[pathlib.Path]) -> str:
    names = find_test_runs_functions(roots)
    if not names:
        raise RuntimeError("No test_runs() callers found under crates/data or crates/engine")
    # Exact function-name suffix match (`::name` or bare `name`) so each caller is selected
    # regardless of module path, unioned with gdal/duckdb/filegdb module matches.
    escaped = "|".join(re.escape(n) for n in names)
    return (
        "(package(rustgis-data) | package(rustgis-engine)) & "
        f"(test(/(?:^|::)(?:{escaped})$/) | test(/gdal|duckdb|filegdb/))"
    )


def main(argv: list[str]) -> int:
    repo = pathlib.Path(argv[1]) if len(argv) > 1 else pathlib.Path(".")
    roots = [repo / "crates" / "data", repo / "crates" / "engine"]
    print(build_filter(roots))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
