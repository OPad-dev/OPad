#!/usr/bin/env python3
"""REUSE compliance: every file says whose it is and under which licence.

    python3 scripts/check_reuse.py      (needs `reuse` on PATH, or pipx)
"""
import json
import shutil
import subprocess
import sys

cmd = ["reuse", "lint", "--json"] if shutil.which("reuse") else ["pipx", "run", "reuse", "lint", "--json"]
report = json.loads(subprocess.run(cmd, capture_output=True, text=True).stdout)

problems = {kind: items for kind, items in report["non_compliant"].items() if items}
if problems:
    for kind, items in problems.items():
        print(f"{kind}:")
        for item in items:
            print(f"  {item}")
    sys.exit(1)
print(f"REUSE: {len(report['files'])} files OK")
