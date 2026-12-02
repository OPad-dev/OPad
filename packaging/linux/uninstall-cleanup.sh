#!/bin/sh
# Run as root by the .deb's prerm, the .rpm's %preun and opad-bin's
# pre_remove when OPad is uninstalled (never on an upgrade), while its files
# are still in place. It leaves nothing of OPad behind:
#
#  - stops OPad and the bundled tosu in every session;
#  - deletes each user's OPad data and logs (the database with settings,
#    layouts and the PC's play statistics; the pad's own counters live on the
#    pad and are not touched), the autostart entry the GUI may have written,
#    and an enabled user service link;
#  - deletes the update helper's package cache (/var/cache/opad-update);
#  - deletes tosu's directories only where OPad created them
#    (opad-tosu's OWNED_MARKER), never those of a tosu the user installed.
#
# A user's files are deleted as that user, and only through directories the
# user really owns: a ~/.local/share or ~/.config that is a symlink, or
# belongs to someone else, is left alone, so a user cannot point root at
# another directory to delete (X1-06).
#
# Paths are the XDG defaults: a user's custom $XDG_*_HOME is not visible here.
# Installed as /usr/lib/opad/uninstall-cleanup.
#
# For packaging/linux/test/test_uninstall_cleanup.sh only:
#   OPAD_CLEANUP_PASSWD     a passwd file read instead of `getent passwd`
#   OPAD_CLEANUP_USERS_ONLY skip stopping processes and the system cache

if [ -z "${OPAD_CLEANUP_USERS_ONLY:-}" ]; then
    for name in opad-gui opad-daemon opadctl; do
        pkill -x "$name" 2>/dev/null || true
    done
    pkill -f '^/usr/lib/opad/tosu/tosu' 2>/dev/null || true

    # Where the update helper copies a package before installing it
    # (normally already gone: it removes its copy afterwards)
    rm -rf /var/cache/opad-update
fi

passwd() {
    if [ -n "${OPAD_CLEANUP_PASSWD:-}" ]; then
        cat "$OPAD_CLEANUP_PASSWD"
    else
        getent passwd
    fi
}

# True when every directory from $home down to $1 is a real directory (not a
# symlink) owned by uid $2
owned_dirs() {
    path=$1
    while [ "$path" != "$home" ]; do
        [ -d "$path" ] && [ ! -L "$path" ] || return 1
        [ "$(stat -c %u "$path")" = "$2" ] || return 1
        path=$(dirname "$path")
    done
}

# Runs a command as the user, so it can delete nothing the user could not.
# Root's own home and a non-root caller (the test) run it directly.
as_user() {
    user=$1
    gid=$2
    shift 2
    if [ "$(id -u)" -ne 0 ] || [ "$user" = root ]; then
        "$@"
    elif command -v runuser >/dev/null 2>&1; then
        runuser -u "$user" -- "$@"
    elif command -v setpriv >/dev/null 2>&1; then
        setpriv --reuid="$user" --regid="$gid" --init-groups -- "$@"
    else
        return 1
    fi
}

# Deletes $4 (a path under $home) as user $1 (uid $2, gid $3), if its
# parents are the user's own
remove() {
    owned_dirs "$(dirname "$4")" "$2" || return 0
    as_user "$1" "$3" rm -rf "$4" 2>/dev/null || true
}

# Every account with a home directory (users from 1000 up, and root)
passwd | while IFS=: read -r user _ uid gid _ home _; do
    [ "$uid" -ge 1000 ] || [ "$uid" -eq 0 ] || continue
    [ "$uid" -ne 65534 ] || continue
    case "$home" in /|"") continue ;; esac
    [ -d "$home" ] || continue

    remove "$user" "$uid" "$gid" "$home/.local/share/opad"
    remove "$user" "$uid" "$gid" "$home/.local/state/opad"
    remove "$user" "$uid" "$gid" "$home/.config/autostart/opad-gui.desktop"
    link="$home/.config/systemd/user/default.target.wants/opad-daemon.service"
    if [ -L "$link" ] && [ "$(readlink "$link")" = /usr/lib/systemd/user/opad-daemon.service ]; then
        remove "$user" "$uid" "$gid" "$link"
    fi
    for dir in "$home/.config/tosu" "$home/.local/share/tosu" "$home/.cache/tosu"; do
        if [ -f "$dir/.created-by-opad" ] && [ ! -L "$dir" ]; then
            remove "$user" "$uid" "$gid" "$dir"
        fi
    done
done
exit 0
