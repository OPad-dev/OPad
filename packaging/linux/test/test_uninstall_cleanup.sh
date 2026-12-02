#!/bin/sh
# X1-06: uninstall-cleanup deletes only inside a user's own directories. A
# user who points ~/.local/share or ~/.config somewhere else must not make
# it delete what is there. Runs as any user, on a fake home and passwd file.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
script="$here/../uninstall-cleanup.sh"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

# Never against the real system: a script that does not read these
# overrides would kill OPad and delete the real homes' data
for knob in OPAD_CLEANUP_PASSWD OPAD_CLEANUP_USERS_ONLY; do
    grep -q "$knob" "$script" || { echo "✗ $script ignores $knob; not running it" >&2; exit 1; }
done

uid=$(id -u)
user=$(id -un)
fail() { echo "✗ $*" >&2; exit 1; }

# A home with OPad's data in the real places
home="$root/home"
mkdir -p "$home/.local/share/opad" "$home/.local/state/opad" "$home/.cache/tosu" \
    "$home/.config/autostart"
touch "$home/.local/share/opad/opad.db" "$home/.cache/tosu/.created-by-opad" \
    "$home/.config/autostart/opad-gui.desktop"

# A second home whose ~/.local/share and ~/.config lead elsewhere
evil="$root/evil"
outside="$root/outside"
mkdir -p "$evil/.local" "$outside/opad" "$outside/tosu" "$outside/autostart"
touch "$outside/opad/keep" "$outside/tosu/.created-by-opad" "$outside/autostart/opad-gui.desktop"
ln -s "$outside" "$evil/.local/share"
ln -s "$outside" "$evil/.config"

passwd="$root/passwd"
printf '%s:x:%s:%s::%s:/bin/sh\n' "$user" "$uid" "$uid" "$home" > "$passwd"
printf '%s:x:%s:%s::%s:/bin/sh\n' "$user" "$uid" "$uid" "$evil" >> "$passwd"

OPAD_CLEANUP_PASSWD="$passwd" OPAD_CLEANUP_USERS_ONLY=1 sh "$script"

[ ! -e "$home/.local/share/opad" ] || fail "the user's data was left behind"
[ ! -e "$home/.local/state/opad" ] || fail "the user's logs were left behind"
[ ! -e "$home/.cache/tosu" ] || fail "OPad's tosu cache was left behind"
[ ! -e "$home/.config/autostart/opad-gui.desktop" ] || fail "the autostart entry was left behind"
[ -e "$outside/opad/keep" ] || fail "deleted through a symlinked ~/.local/share"
[ -e "$outside/tosu/.created-by-opad" ] || fail "deleted through a symlinked ~/.config"
[ -e "$outside/autostart/opad-gui.desktop" ] || fail "deleted through a symlinked ~/.config"
echo "✓ uninstall-cleanup stays inside each user's own directories"
