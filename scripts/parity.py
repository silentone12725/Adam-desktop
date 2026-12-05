#!/usr/bin/env python3
"""Go-to-Rust test parity ledger (engine-rs/PARITY.md).

  python3 -I scripts/parity.py sync            rewrite the ledger from go-tests.tsv
  python3 -I scripts/parity.py check [--no-cargo]   validate the ledger

`sync` regenerates the table from engine-rs/parity/go-tests.tsv (written by
scripts/go-test-inventory.sh). The manual columns (behaviour, status,
rust_tests, reason) of rows that still exist are kept; rows whose Go test has
gone are kept too but flagged in the file column so `check` fails until a
human deletes them.

`check` exits non-zero on any violation. Stdlib only.
"""

import argparse
import os
import subprocess
import sys

STATUSES = ("open", "ported", "covered-by-another-test", "inapplicable")
REASONS = (
    "go-runtime",
    "race-or-pprof",
    "build-tag-variant",
    "other-os-stub",
    "go-library-test",
    "benchmark",
)
COLUMNS = ("package", "test", "kind", "file", "behaviour", "status", "rust_tests", "reason")
REMOVED = "(removed from Go)"
HINT = "hint: "

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
DEFAULT_TSV = os.path.join(ROOT, "engine-rs", "parity", "go-tests.tsv")
DEFAULT_LEDGER = os.path.join(ROOT, "engine-rs", "PARITY.md")

HEADER = """# Go to Rust test parity

One row per Go test, fuzz target, benchmark and example in the `engine` module
(default build plus `-tags adamplay_backend`). The `package`, `test`, `kind` and
`file` columns are generated; `behaviour`, `status`, `rust_tests` and `reason`
are edited by hand and survive `sync`.

- Inventory: `scripts/go-test-inventory.sh` writes `engine-rs/parity/go-tests.tsv`.
- Update: `python3 -I scripts/parity.py sync`.
- Validate: `python3 -I scripts/parity.py check` (`--no-cargo` skips the Rust test lookup).

Statuses:

- `open`: not yet looked at or not yet ported. A `hint:` in `reason` notes a build constraint or a tag-only test.
- `ported`: has a Rust counterpart; list its id(s) in `rust_tests` (comma separated, as printed by `cargo test --workspace -- --list`).
- `covered-by-another-test`: the behaviour is asserted by other Rust test(s); list them in `rust_tests` and state the behaviour in `behaviour`.
- `inapplicable`: needs no Rust test; `reason` is one of `go-runtime`, `race-or-pprof`, `build-tag-variant`, `other-os-stub`, `go-library-test`, `benchmark`; `rust_tests` stays empty.

A file cell of `(removed from Go)` means the Go test no longer exists; delete the row once its Rust test is dealt with.
"""


# ---------------------------------------------------------------- inventory

def read_tsv(path):
    """Rows of go-tests.tsv as dicts."""
    out = []
    with open(path, encoding="utf-8") as f:
        for ln in f:
            ln = ln.rstrip("\n")
            if not ln:
                continue
            p = ln.split("\t")
            if len(p) != 7:
                raise ValueError("bad go-tests.tsv line: %r" % ln)
            out.append(dict(zip(("package", "test", "kind", "file", "line", "tag_only", "constraint"), p)))
    return out


def doc_first_line(root, rel, line):
    """First line of the comment block directly above the func at rel:line."""
    try:
        with open(os.path.join(root, rel), encoding="utf-8") as f:
            lines = f.read().split("\n")
    except OSError:
        return ""
    i = int(line) - 2  # zero-based index of the line above the func
    block = []
    while i >= 0 and lines[i].lstrip().startswith("//"):
        block.append(lines[i].lstrip())
        i -= 1
    for c in reversed(block):
        if c.startswith("//go:") or c.startswith("//nolint"):
            continue
        text = c[2:].strip()
        if text:
            return text
    return ""


def clean(s):
    return " ".join(s.replace("|", "/").split())


def hint_for(g):
    parts = []
    if g["tag_only"] == "1":
        parts.append("tag-only")
    if g["constraint"] != "-":
        parts.append("build: " + g["constraint"])
    return HINT + "; ".join(parts) if parts else ""


# ------------------------------------------------------------------- ledger

def parse_ledger(text):
    """Return (rows, malformed_lines). Rows are dicts keyed by COLUMNS."""
    rows, bad = [], []
    in_table = False
    for ln in text.split("\n"):
        s = ln.strip()
        if not s.startswith("|"):
            continue
        cells = [c.strip() for c in s.strip("|").split("|")]
        if tuple(cells) == COLUMNS:
            in_table = True
            continue
        if not in_table or set(s) <= set("|-: "):
            continue
        if len(cells) != len(COLUMNS):
            bad.append(s)
            continue
        rows.append(dict(zip(COLUMNS, cells)))
    return rows, bad


def split_ids(s):
    return [x.strip() for x in s.replace(";", ",").split(",") if x.strip()]


def summarize(rows):
    """{package: counts} in package order."""
    out = {}
    for r in rows:
        c = out.setdefault(r["package"], dict(total=0, open=0, ported=0, covered=0, inapplicable=0))
        c["total"] += 1
        st = r["status"]
        key = {"covered-by-another-test": "covered"}.get(st, st)
        if key in c:
            c[key] += 1
    return dict(sorted(out.items()))


def totals(summary):
    t = dict(total=0, open=0, ported=0, covered=0, inapplicable=0)
    for c in summary.values():
        for k in t:
            t[k] += c[k]
    return t


def summary_lines(summary):
    lines = ["| package | total | open | ported | covered | inapplicable |", "|---|---|---|---|---|---|"]
    for p, c in summary.items():
        lines.append("| %s | %d | %d | %d | %d | %d |" % (p, c["total"], c["open"], c["ported"], c["covered"], c["inapplicable"]))
    t = totals(summary)
    lines.append("| **all** | %d | %d | %d | %d | %d |" % (t["total"], t["open"], t["ported"], t["covered"], t["inapplicable"]))
    return lines


def render(rows):
    out = [HEADER.rstrip("\n"), "", "## Summary", ""]
    out += summary_lines(summarize(rows))
    out += ["", "## Ledger", "", "| " + " | ".join(COLUMNS) + " |", "|" + "---|" * len(COLUMNS)]
    for r in rows:
        out.append("| " + " | ".join(r[c] for c in COLUMNS) + " |")
    return "\n".join(out) + "\n"


def merge(go, old_rows, root=ROOT):
    """New ledger rows from inventory `go` and the previous ledger rows."""
    old = {(r["package"], r["test"]): r for r in old_rows}
    seen, rows = set(), []
    for g in sorted(go, key=lambda g: (g["package"], g["test"])):
        key = (g["package"], g["test"])
        if key in seen:
            continue
        seen.add(key)
        prev = old.get(key)
        hint = hint_for(g)
        r = dict(package=g["package"], test=g["test"], kind=g["kind"],
                 file="%s:%s" % (g["file"], g["line"]),
                 behaviour="", status="open", rust_tests="", reason=hint)
        if prev:
            for c in ("behaviour", "status", "rust_tests", "reason"):
                r[c] = prev[c]
            if r["status"] == "open" and (not r["reason"] or r["reason"].startswith(HINT)):
                r["reason"] = hint
        if not r["behaviour"]:
            r["behaviour"] = clean(doc_first_line(root, g["file"], g["line"]))
        rows.append(r)
    gone = [dict(r, file=REMOVED) for k, r in sorted(old.items()) if k not in seen]
    return rows + gone


# -------------------------------------------------------------------- check

def check(rows, go, cargo_ids=None, malformed=()):
    """Return a list of violation strings. cargo_ids None skips the lookup."""
    v = ["malformed ledger row: %s" % b for b in malformed]
    seen = {}
    for r in rows:
        key = (r["package"], r["test"])
        name = "%s %s" % key
        if key in seen:
            v.append("%s: duplicate row" % name)
        seen[key] = r
        st, ids = r["status"], split_ids(r["rust_tests"])
        if r["file"] == REMOVED:
            v.append("%s: Go test no longer exists; delete the row" % name)
        if st not in STATUSES:
            v.append("%s: status %r is not one of %s" % (name, st, "/".join(STATUSES)))
            continue
        if st in ("ported", "covered-by-another-test"):
            if not ids:
                v.append("%s: %s needs at least one id in rust_tests" % (name, st))
            elif cargo_ids is not None:
                for i in ids:
                    if i not in cargo_ids:
                        v.append("%s: rust test %r not in cargo test --list" % (name, i))
        if st == "covered-by-another-test" and not r["behaviour"]:
            v.append("%s: covered-by-another-test needs a behaviour statement" % name)
        if st == "inapplicable":
            if r["reason"] not in REASONS:
                v.append("%s: inapplicable needs a reason from {%s}, got %r" % (name, ", ".join(REASONS), r["reason"]))
            if ids:
                v.append("%s: inapplicable must not list rust_tests" % name)
    for g in go:
        if (g["package"], g["test"]) not in seen:
            v.append("%s %s: Go test has no ledger row (run sync)" % (g["package"], g["test"]))
    return v


def cargo_test_ids(engine_rs):
    """Test ids from `cargo test --workspace -- --list`, or raise."""
    p = subprocess.run(["cargo", "test", "--workspace", "--", "--list"], cwd=engine_rs,
                       capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError("cargo test --list failed:\n" + p.stderr[-2000:])
    ids = set()
    for ln in p.stdout.splitlines():
        for suffix in (": test", ": benchmark"):
            if ln.endswith(suffix):
                ids.add(ln[: -len(suffix)])
    return ids


# --------------------------------------------------------------------- main

def cmd_sync(a):
    go = read_tsv(a.tsv)
    old = []
    if os.path.exists(a.ledger):
        with open(a.ledger, encoding="utf-8") as f:
            old, _ = parse_ledger(f.read())
    rows = merge(go, old, a.root)
    with open(a.ledger, "w", encoding="utf-8") as f:
        f.write(render(rows))
    print("wrote %d rows to %s" % (len(rows), a.ledger))
    return 0


def cmd_check(a):
    go = read_tsv(a.tsv)
    with open(a.ledger, encoding="utf-8") as f:
        rows, bad = parse_ledger(f.read())
    cargo_ids = None
    engine_rs = os.path.join(a.root, "engine-rs")
    if a.no_cargo:
        print("warning: --no-cargo, rust_tests ids not verified", file=sys.stderr)
    elif not os.path.exists(os.path.join(engine_rs, "Cargo.toml")):
        print("warning: engine-rs/Cargo.toml not found, rust_tests ids not verified", file=sys.stderr)
    else:
        try:
            cargo_ids = cargo_test_ids(engine_rs)
        except (RuntimeError, OSError) as e:
            print("error: %s" % e, file=sys.stderr)
            return 1
    viol = check(rows, go, cargo_ids, bad)
    print("\n".join(summary_lines(summarize(rows))))
    t = totals(summarize(rows))
    print("\n%d open of %d" % (t["open"], t["total"]))
    if viol:
        print("\n%d violation(s):" % len(viol), file=sys.stderr)
        for x in viol:
            print("  " + x, file=sys.stderr)
        return 1
    return 0


def cmd_apply(a):
    """Applies engine-rs/parity/ported.tsv (package, test, status, rust_tests, behaviour[, reason]) to the ledger."""
    with open(a.ledger, encoding="utf-8") as f:
        rows, _ = parse_ledger(f.read())
    by = {(r["package"], r["test"]): r for r in rows}
    n = 0
    with open(a.ported, encoding="utf-8") as f:
        for ln in f:
            ln = ln.rstrip("\n")
            if not ln or ln.startswith("#"):
                continue
            c = (ln.split("\t") + [""] * 6)[:6]
            r = by.get((c[0], c[1]))
            if r is None:
                print("error: no ledger row for %s %s" % (c[0], c[1]), file=sys.stderr)
                return 1
            r["status"], r["rust_tests"] = c[2], c[3]
            if c[4]:
                r["behaviour"] = clean(c[4])
            if c[5]:
                r["reason"] = c[5]
            if r["status"] != "open" and r["reason"].startswith(HINT):
                r["reason"] = ""
            n += 1
    with open(a.ledger, "w", encoding="utf-8") as f:
        f.write(render(rows))
    print("applied %d rows" % n)
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--root", default=ROOT)
    ap.add_argument("--tsv", default=None)
    ap.add_argument("--ledger", default=None)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("sync")
    sub.add_parser("apply")
    ap.add_argument("--ported", default=None)
    c = sub.add_parser("check")
    c.add_argument("--no-cargo", action="store_true")
    a = ap.parse_args(argv)
    a.tsv = a.tsv or os.path.join(a.root, "engine-rs", "parity", "go-tests.tsv")
    a.ledger = a.ledger or os.path.join(a.root, "engine-rs", "PARITY.md")
    a.ported = a.ported or os.path.join(a.root, "engine-rs", "parity", "ported.tsv")
    return {"sync": cmd_sync, "apply": cmd_apply, "check": cmd_check}[a.cmd](a)


if __name__ == "__main__":
    sys.exit(main())
