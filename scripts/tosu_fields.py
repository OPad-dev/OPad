#!/usr/bin/env python3
"""Does a tosu source tree still have every field OPad reads?

OPad reads tosu's v2 WebSocket with JSON pointers, all of them in
`parse_tosu_v2_json` and `parse_precise_keys` of
desktop/crates/opad-tosu/src/lib.rs. This takes those pointers and walks
each one through the TypeScript types tosu declares its answer with
(packages/tosu/src/api/types/v2.ts and what it imports), so a tosu upgrade
that renames or drops a field fails here, before a release, instead of
showing as a blank value on the pad.

Run by .github/workflows/tosu-watch.yml on every new upstream release, and by
hand:

    python3 scripts/tosu_fields.py build/tosu-src

Exit status 1 names each pointer that no longer resolves.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
LIB = REPO / "desktop/crates/opad-tosu/src/lib.rs"

# The functions whose pointers are read, and the root type each one reads
READERS = {
    "parse_tosu_v2_json": "TosuAPi",
    "parse_precise_keys": "TosuPreciseAnswer",
}
# Pointers read from an element of an array rather than from the root
# (the `m.pointer("/acronym")` of each mod in /play/mods/array)
RELATIVE = {"/acronym": "/play/mods/array/0"}
# `format!("/keys/{key}/count")`, called for these keys
PLACEHOLDERS = {"{key}": ["k1", "k2"]}

PRIMITIVES = {"string", "number", "boolean", "any", "unknown", "null", "undefined", "bigint"}


def function_body(source: str, name: str) -> str:
    start = source.index(f"pub fn {name}(")
    end = source.index("\n}\n", start)
    return source[start:end]


def pointers(source: str) -> dict[str, list[str]]:
    """Root type -> the pointers read from it"""
    found: dict[str, list[str]] = {}
    for function, root in READERS.items():
        body = function_body(source, function)
        for ptr in re.findall(r'"(/[A-Za-z0-9_{}/]+)"', body):
            if ptr in RELATIVE:
                ptr = RELATIVE[ptr] + ptr
            expanded = [ptr]
            for placeholder, values in PLACEHOLDERS.items():
                if placeholder in ptr:
                    expanded = [p.replace(placeholder, v) for p in expanded for v in values]
            found.setdefault(root, [])
            for p in expanded:
                if p not in found[root]:
                    found[root].append(p)
    return found


def matching_brace(text: str, open_at: int) -> int:
    depth = 0
    for i in range(open_at, len(text)):
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return i
    raise ValueError("unbalanced braces")


def split_top(text: str, sep: str) -> list[str]:
    """Splits on `sep` outside braces, brackets, parentheses and angle brackets"""
    parts, depth, current = [], 0, []
    for ch in text:
        if ch in "{[(<":
            depth += 1
        elif ch in "}])>":
            depth -= 1
        if ch == sep and depth == 0:
            parts.append("".join(current))
            current = []
        else:
            current.append(ch)
    parts.append("".join(current))
    return [p.strip() for p in parts if p.strip()]


def fields_of(body: str) -> dict[str, str]:
    """`{ a: T; 'b'?: U }` -> {"a": "T", "b": "U"}"""
    fields = {}
    inner = body.strip()[1:-1]
    for member in split_top(inner.replace("\n", ";"), ";"):
        m = re.match(r"""^(?:readonly\s+)?['"]?([A-Za-z0-9_$]+)['"]?\??\s*:\s*(.+?),?$""", member)
        if m:
            fields[m.group(1)] = m.group(2).strip()
    return fields


def declarations(tree: Path) -> dict[str, str]:
    """Every `interface X {...}` and `type X = ...;` in the tree, by name.
    The v2 types file goes first: v1.ts declares other types by the same
    names (`Beatmap`), for the old gosumemory-shaped answer."""
    decls: dict[str, str] = {}
    for path in sorted(tree.rglob("*.ts"), key=lambda p: (p.name != "v2.ts", p)):
        if "node_modules" in path.parts or path.name.endswith(".d.ts") and "dist" in path.parts:
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        text = re.sub(r"//[^\n]*", "", text)
        text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
        for m in re.finditer(r"\binterface\s+([A-Za-z0-9_]+)(?:<[^>]*>)?(?:\s+extends\s+([^{]+))?\s*\{", text):
            end = matching_brace(text, m.end() - 1)
            body = text[m.end() - 1 : end + 1]
            extends = m.group(2)
            # Fields of the interfaces it extends come first, its own win
            decls.setdefault(m.group(1), (extends.strip() + " & " if extends else "") + body)
        for m in re.finditer(r"\btype\s+([A-Za-z0-9_]+)(?:<[^>]*>)?\s*=\s*", text):
            i, depth = m.end(), 0
            while i < len(text):
                ch = text[i]
                if ch in "{[(<":
                    depth += 1
                elif ch in "}])>":
                    depth -= 1
                elif ch == ";" and depth == 0:
                    break
                elif ch == "\n" and depth == 0 and not text[i + 1 :].lstrip().startswith(("|", "&")):
                    if text[m.end() : i].strip():
                        break
                i += 1
            decls.setdefault(m.group(1), text[m.end() : i].strip())
    return decls


class Unchecked(Exception):
    """A type this reader cannot follow (imported from a package, generic)"""


def alternatives(expr: str, decls: dict[str, str], seen: frozenset = frozenset()) -> list[str]:
    """The concrete shapes a type expression can be: object bodies `{...}`,
    `ARRAY:<element>` or a primitive name"""
    expr = expr.strip()
    while expr.startswith("(") and expr.endswith(")"):
        expr = expr[1:-1].strip()
    union = split_top(expr, "|")
    if len(union) > 1:
        return [a for part in union for a in alternatives(part, decls, seen)]
    intersection = split_top(expr, "&")
    if len(intersection) > 1:
        merged: dict[str, str] = {}
        for part in intersection:
            for shape in alternatives(part, decls, seen):
                if shape.startswith("{"):
                    merged.update(fields_of(shape))
        return ["{" + "; ".join(f"{k}: {v}" for k, v in merged.items()) + "}"]
    if expr.endswith("[]"):
        return ["ARRAY:" + expr[:-2]]
    m = re.match(r"^(?:Array|ReadonlyArray)<(.+)>$", expr)
    if m:
        return ["ARRAY:" + m.group(1)]
    if expr.startswith("{"):
        return [expr]
    if expr in PRIMITIVES or re.match(r"""^(['"]).*\1$|^-?\d""", expr):
        return [expr]
    m = re.match(r"^(Partial|Required|Readonly)<(.+)>$", expr)
    if m:
        return alternatives(m.group(2), decls, seen)
    name = re.match(r"^([A-Za-z0-9_.]+)", expr)
    if name and name.group(1) in decls and name.group(1) not in seen:
        return alternatives(decls[name.group(1)], decls, seen | {name.group(1)})
    raise Unchecked(expr)


def resolve(root: str, pointer: str, decls: dict[str, str]) -> str | None:
    """None when every segment exists, else what is missing"""
    shapes = [root]
    walked = ""
    for segment in pointer.strip("/").split("/"):
        nxt = []
        for shape in shapes:
            for alt in alternatives(shape, decls):
                if alt.startswith("ARRAY:") and segment.isdigit():
                    nxt.append(alt[len("ARRAY:") :])
                elif alt.startswith("{"):
                    field = fields_of(alt).get(segment)
                    if field is not None:
                        nxt.append(field)
        walked += "/" + segment
        if not nxt:
            return f"{walked} is not in tosu's types"
        shapes = nxt
    return None


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("tosu_src", type=Path, help="a tosu checkout (the repository root)")
    ap.add_argument("--lib", type=Path, default=LIB, help="opad-tosu's lib.rs")
    args = ap.parse_args()

    decls = declarations(args.tosu_src / "packages")
    for root in READERS.values():
        if root not in decls:
            print(f"error: no `{root}` in {args.tosu_src}/packages: tosu's API types moved", file=sys.stderr)
            return 1

    missing, unchecked, total = [], [], 0
    for root, ptrs in pointers(args.lib.read_text(encoding="utf-8")).items():
        for ptr in ptrs:
            total += 1
            try:
                problem = resolve(root, ptr, decls)
            except Unchecked as e:
                unchecked.append(f"{ptr} (through `{e}`)")
                continue
            if problem:
                missing.append(f"{ptr}: {problem}")

    for line in unchecked:
        print(f"unchecked: {line}")
    for line in missing:
        print(f"MISSING:   {line}")
    print(f"{total - len(missing) - len(unchecked)} of {total} fields found, "
          f"{len(missing)} missing, {len(unchecked)} not checkable")
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main())
