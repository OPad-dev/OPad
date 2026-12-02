# Security policy

## Reporting a vulnerability

Report it privately through GitHub: **Security → Report a vulnerability** on
<https://github.com/OPad-dev/OPad/security/advisories/new>. Please do not open
a public issue, post it on Discord, or share an exploit before a fix is out.

You get an answer within 7 days. A fix for a confirmed issue ships in the next
release of the part it affects (app, firmware or bundled tosu), and you are
credited in the advisory unless you ask not to be.

## What is in scope

- The update path: the signed feed, its signature check, downloads, and how
  the app and the firmware are installed (`desktop/crates/opad-update`).
- The desktop daemon's local IPC (who may talk to it) and the serial
  protocol between the app and the pad.
- The firmware: anything that makes a pad send a key nobody pressed, stop
  working as a keyboard, or fail to recover over USB.
- The release workflows in `.github/workflows/`.

## What the pad trusts

The pad trusts the computer it is plugged into. It installs any firmware
sent over its USB connection, whether over the protocol (`OtaBegin`, which
checks a SHA-256 the sender also supplies: that catches a corrupted
transfer, not a forged image) or through the ROM bootloader, which
`opadctl recover` reaches at every power-on so a pad can always be recovered
with no buttons (`AGENTS.md` §1.5). Secure Boot and flash encryption are off,
and images are not signed for the pad. So any program on that computer that
can open the pad's serial port (on Linux a user in `dialout` or `uucp`, on
Windows any program of the logged-in user while `opad-daemon` is not holding
the port) can install firmware that does anything, including sending keys
nobody pressed. A pad is as trustworthy as the computer it is plugged into;
plug it only into computers you trust.

What is signed is the update feed: the app checks the release signature
before it downloads and installs app or firmware updates
(`desktop/crates/opad-update`). Reports that the pad accepts unsigned
firmware over USB are known and out of scope; anything that gets a pad to
install firmware without a local program asking for it is in scope.

The committed test key in `desktop/crates/opad-update/test-key/` is public on
purpose and protects nothing; it is replaced by the release key before the
first stable release (`docs/specs/release-and-updates.md` §5.4).

## Supported versions

Only the latest app release and the latest firmware release get fixes.
