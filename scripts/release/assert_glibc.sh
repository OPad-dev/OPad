#!/usr/bin/env bash
# Fails when any FILE needs a glibc newer than MAX (or is missing), so a
# release runs on the oldest systems it promises. The one check the release
# workflows and the local release build share.
# Usage: scripts/release/assert_glibc.sh MAX FILE...
set -euo pipefail
max="$1"
shift
for bin in "$@"; do
    [ -f "$bin" ] || { echo "ERROR: $bin is missing" >&2; exit 1; }
    need="$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -n 1)"
    need="${need#GLIBC_}"
    echo "$bin: glibc ${need:-none}"
    if [ -n "$need" ] && [ "$(printf '%s\n%s\n' "$need" "$max" | sort -V | tail -n 1)" != "$max" ]; then
        echo "ERROR: $bin needs glibc $need, above $max" >&2
        exit 1
    fi
done
