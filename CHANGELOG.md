# Changelog

## [1.0.0-rc.15](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.14...v1.0.0-rc.15) (2026-12-19)


### Features

* **cli:** opadctl pad factory checks an assembled pad before it is sold ([8445dae](https://github.com/OPad-dev/OPad/commit/8445dae39f6463e5eb3542719d16074166134324))
* **ui:** the firmware has no easter egg GIF, only the place for one ([66f62d9](https://github.com/OPad-dev/OPad/commit/66f62d9190867f87a4cb73d267ebfc0fc236a745))


### Bug Fixes

* **release:** the Windows tosu build no longer needs npx, which Node 24.24.0 broke ([5b1c5bd](https://github.com/OPad-dev/OPad/commit/5b1c5bd3cf69ccd78cb2c3189572ed783300e191))

## [1.0.0-rc.14](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.13...v1.0.0-rc.14) (2026-12-19)


### Features

* **he:** rapid trigger goes down to the sensor's noise, 12 counts, and the app says what a hard press does below 48 ([78389e9](https://github.com/OPad-dev/OPad/commit/78389e9a48fa87c40ac45abdf16473a0f84b0610))


### Bug Fixes

* **tosu:** OPad gets tosu the offsets of a new osu!lazer when tosu cannot download them ([31b327a](https://github.com/OPad-dev/OPad/commit/31b327a89cd8d25e26e6c3b26f908d03486a8077))

## [1.0.0-rc.13](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.12...v1.0.0-rc.13) (2026-12-06)


### Features

* **opan:** stored pixels are coded by how likely their colour is, and the two clips take 37 % less ([305b96e](https://github.com/OPad-dev/OPad/commit/305b96e7293cd1b4a9bcdcdf31def50ba70a8f85))
* **ui:** the boot and update clips are 30 fps animations, played from OPAN ([710c9bb](https://github.com/OPad-dev/OPad/commit/710c9bb517cca38544cdabcf2631cf7d5f95c3a5))

## [1.0.0-rc.12](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.11...v1.0.0-rc.12) (2026-12-05)


### Bug Fixes

* **packaging:** the .rpm requires util-linux, so uninstalling deletes each user's data on a minimal Fedora too ([7f95066](https://github.com/OPad-dev/OPad/commit/7f95066148ce13e61cc1cb48f57a96ca06e4f6aa))

## [1.0.0-rc.11](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.10...v1.0.0-rc.11) (2026-12-05)


### Features

* **backup:** backups keep the Hall Effect key settings (D7-I4) ([0e7af3f](https://github.com/OPad-dev/OPad/commit/0e7af3fe50e74d315218125ba8ccd82b5a9a4253))
* **daemon:** the service installs and removes the debug firmware on request, and ends it after two newer versions ([63a0197](https://github.com/OPad-dev/OPad/commit/63a0197eeb19354aea2ac3021bf9c409237b8aad))
* **debug:** the debug firmware's log says every minute which firmware, module and calibration wrote it ([d5898ba](https://github.com/OPad-dev/OPad/commit/d5898ba40a816b63ce1eae63df588f048ebad141))
* **gui:** the app installs the debug firmware from Troubleshooting and saves a report GitHub takes as it is ([cf9a1ac](https://github.com/OPad-dev/OPad/commit/cf9a1ac0e077e01c6157d7c22e0468bf8b8c2217))
* **he:** a pad whose keys rest far from their calibration suggests recalibrating (F3-I3) ([38abdd0](https://github.com/OPad-dev/OPad/commit/38abdd08911a4d92771e4f091f202662df2a24bb))
* **protocol:** the pad answers ClaimOwnership with whether the owner stuck, to a host that asks (F5-08) ([7437a19](https://github.com/OPad-dev/OPad/commit/7437a193fdf48b3ab786cd1c9ca70977fa9e4105))
* **ui:** animations decode twice as fast and no longer tear ([51b2b96](https://github.com/OPad-dev/OPad/commit/51b2b96d8fe3af2e2f65bba5369caa2ea0f875ea))
* **ui:** boot and update show stills, and the boot image fades into the main screen ([8d6a4a1](https://github.com/OPad-dev/OPad/commit/8d6a4a1762696414f145552418ddb38146fce6b5))
* **ui:** the boot and update stills are cleaned up and kept at full quality ([b0d627c](https://github.com/OPad-dev/OPad/commit/b0d627c39bd3cfad7821219f1b09178b84d82a38))
* **update:** an automatic app update waits while the network is metered (D3-15) ([bebc603](https://github.com/OPad-dev/OPad/commit/bebc603d2c1d236060646c02ad4abced81fa3320))
* **update:** every firmware release also publishes its debug build, which no app takes as an update ([37223d3](https://github.com/OPad-dev/OPad/commit/37223d3bd23db23022da1099df1cd8e3fd5ced10))


### Bug Fixes

* **ci:** the firmware build and the release use the components dependencies.lock pins ([efafc5b](https://github.com/OPad-dev/OPad/commit/efafc5be2bf93007b1a8ed36b523d559ee1bb17b))
* **ci:** the lab gate needs every job listed; local builds stop on a stale pinned clone (X1-03, X1-08) ([eaac9a1](https://github.com/OPad-dev/OPad/commit/eaac9a1c759996d11b922ed4db142dbfcf0ba25c))
* **cli:** a second update check within a minute is refused at once, and refusals keep their exit codes (D6-04, D6-05) ([d9f5908](https://github.com/OPad-dev/OPad/commit/d9f59087bfa6227af6523a5e798283a4dbfa82d0))
* **cli:** flash without a daemon asks the pad for its slot; recover skips the daemon (D6-01, D6-02, D6-07) ([d3d9969](https://github.com/OPad-dev/OPad/commit/d3d9969a8ff2f1e1f64c829e94a3c21d99322d6e))
* **config:** a deferred config flush can no longer land after a newer SetConfig, a failed ownership write no longer changes the owner, and the first HelloAck carries the stored counters (F5-04, F5-08, F5-10) ([5241158](https://github.com/OPad-dev/OPad/commit/524115832ea8a3882027aeb658609d507eb1fca7))
* **config:** one invalid stored field resets only that field, never the owner; NVS starts in one place (F5-02, F5-D3) ([f47377f](https://github.com/OPad-dev/OPad/commit/f47377fd96cdc9a0bd0d014c99dd6e7ea6e7f5c1))
* **counters:** a failed NVS write keeps the counts dirty and fails the sync; a sync cannot lower Key 3 (F5-03, F5-09) ([65add9b](https://github.com/OPad-dev/OPad/commit/65add9b71ccabac7d35d8971ba116b523813ae8f))
* **daemon:** counter and backup commands wait for the pad before saving anything (D2-01, D2-02, D2-04, D2-07, D2-11) ([b4f8db4](https://github.com/OPad-dev/OPad/commit/b4f8db41e08c102e8906b7ce21938909e4bb1ffe))
* **daemon:** pin detection, the board test and the easter egg are refused during a map and on a guarded pad (D2-09) ([888b1d7](https://github.com/OPad-dev/OPad/commit/888b1d725ae2fa10c922d70aa457f6defb542508))
* **daemon:** sync triggers coalesce, RUST_LOG=debug works, the HE debug log cannot outgrow its limit (D2-06, D2-08, D2-12) ([d06988c](https://github.com/OPad-dev/OPad/commit/d06988c1abb8c25f6f6408087868bcce4fb09065))
* **daemon:** the daemon stops cleanly on SIGTERM or when the app asks, leaving no tosu behind (D2-05, D5-04, D2-13) ([ff358ae](https://github.com/OPad-dev/OPad/commit/ff358ae6a56e3929951f5da5a450dbe1305c8cf9))
* **daemon:** the replacement prompt names the pad it compared; deferred takeovers run after the map (D2-03, D2-10) ([1ec84b5](https://github.com/OPad-dev/OPad/commit/1ec84b567d78deaef5d44297b38fc720dd9632ef))
* **desktop:** a version mismatch is typed, a latency reset has its own answer, and the serial worker restarts after a panic (D1-12, D1-13, D1-16, D2-36, D4-33, D5-33, D6-15) ([412812f](https://github.com/OPad-dev/OPad/commit/412812f03465cdc7871466f8baa1756b27ca5081))
* **device:** discovery leaves other makers' ports alone; pause, flash and recover behave under load (D1-02, D1-04, D1-05, D1-06) ([43b5f9c](https://github.com/OPad-dev/OPad/commit/43b5f9ca51753d78e5f55bd92e235be815b209bc))
* **firmware:** small robustness fixes around config writes, the trial boot, the touch controller, the screen and memory (F5-I3, F6-14, F7-11, F7-13, F7-15, F6-11, F6-15, F6-17, F4-I2, F4-I3, F4-I4, F3-I4) ([0a12d5c](https://github.com/OPad-dev/OPad/commit/0a12d5cff4a88be80aef1147126daa38428eb3b1))
* **gui:** a dialog opens only when no other is up, so a late backup preview cannot cover the flashing dialog (D4-10) ([93b3d47](https://github.com/OPad-dev/OPad/commit/93b3d4705e635ceae5b98b05dab103b2f006b59b))
* **gui:** a restarted daemon's log entries are shown, not dropped as duplicates (D4-03, D4-34) ([9115b16](https://github.com/OPad-dev/OPad/commit/9115b16951aed585c3073fbb70029e8419aeafe7))
* **gui:** a silent client no longer blocks later launches from showing the window, and the Windows test uses its own names (D5-07, D5-10) ([e197d63](https://github.com/OPad-dev/OPad/commit/e197d63e68b321631d3fc0b00f6cea864ac56bfb))
* **gui:** closing the window before the tray probe decides hides it, and a restart keeps an open window (D4-13) ([2902613](https://github.com/OPad-dev/OPad/commit/29026130d5b9b88e30aaa1da8d9e9380e0936301))
* **gui:** dialog text is 13 px, the log list grows with the window, a disabled reset stays red, and the pin help points at the printed GPIO (D4-36, D5-31) ([a544ab3](https://github.com/OPad-dev/OPad/commit/a544ab3c0563ca21a27f21f20b5f50f34961484e))
* **gui:** dialogs say one plain sentence and keep raw errors, paths and CLI advice out (D4-07) ([01378d5](https://github.com/OPad-dev/OPad/commit/01378d5a1696397f2c18cc0ffbc1366beca8a111))
* **gui:** IPC requests give up after a deadline, and the status poll waits for the last one (D4-05, D6-13) ([cc127fc](https://github.com/OPad-dev/OPad/commit/cc127fc9267a3d8a2b56abcb2b91b41f6a1add93))
* **gui:** key test log lines carry their severity, so MX findings show red or yellow (D5-05) ([f00bb57](https://github.com/OPad-dev/OPad/commit/f00bb57763bde8854a5842e13b506601c6cb1137))
* **gui:** linked Hall Effect keys share key 3's floor, and a two-key pad opens linked after a linked save (D5-02, D5-03) ([a35f312](https://github.com/OPad-dev/OPad/commit/a35f3125c09db4376d73239f0c19156c655f963e))
* **gui:** nudging or duplicating a Designer widget keeps it on screen and inside what Apply accepts (D5-09) ([597c92d](https://github.com/OPad-dev/OPad/commit/597c92dcafb904fa71b406ac40a35773a9d1bed3))
* **gui:** the chatter beep writes its WAV into the app's state directory, never a fixed name in /tmp (D5-06) ([a640b43](https://github.com/OPad-dev/OPad/commit/a640b439d0452bd375cbc62ca413f5609f861777))
* **gui:** the key test listens for the saved bindings, and the carrier pin fix leaves the Keys draft alone (D4-12) ([39088a6](https://github.com/OPad-dev/OPad/commit/39088a643f1784b2fba525a6f4f0a43be0718aca))
* **gui:** the Keys page asks for display frames only while a stem moves, and not while minimised (D4-04, D5-30) ([2e7da94](https://github.com/OPad-dev/OPad/commit/2e7da9455753e1e5ea920a99ef20acdfd28e2647))
* **gui:** the Linux key test reads every pad interface, and key 3 on a three-key pad (D5-01) ([0bbe4ea](https://github.com/OPad-dev/OPad/commit/0bbe4eaf2576a429f567ecc13e9471d4aa8e432f))
* **gui:** the reset and recovery dialogs list Key 3 and show the Dashboard's total (D4-09) ([4634ac8](https://github.com/OPad-dev/OPad/commit/4634ac85be685786603bedb3dbcdcda804b513c2))
* **gui:** the screen sleep can be set to Never, and the Screen sliders take their ranges from opad-model (D4-14) ([81a2414](https://github.com/OPad-dev/OPad/commit/81a2414359e1d32b4a39ebc73d384e955cc0b8a3))
* **gui:** the Windows tray is retried until the notification area is ready (D5-08) ([450a751](https://github.com/OPad-dev/OPad/commit/450a7510d2a72ad45d979a331a641a83edb749f2))
* **gui:** unsaved pad settings survive the same pad coming back, an offline daemon shows no stale prompts, and quitting asks first (D4-02, D4-06, D4-11) ([d62ece3](https://github.com/OPad-dev/OPad/commit/d62ece311c0d7ce7629439842156bd49f4d44704))
* **he-cal:** a step that cannot finish fails with an error instead of hanging, and a blip is not a press (F3-01, F3-03, F3-06) ([a42123e](https://github.com/OPad-dev/OPad/commit/a42123e8e062d10c0f1e3322c2b0f851d4ba10fd))
* **he:** a cut between the V3 calibration writes no longer mixes calibrations, and a finished run is saved during a map (F3-04, F3-05) ([5832c83](https://github.com/OPad-dev/OPad/commit/5832c83df84a143468d971eee63e30ffe09c82ef))
* **he:** a faulted key needs a run of valid frames to come back, the pause stops the source before releasing keys, and a late pause can no longer stick (F2-01, F2-03, F2-04, F2-10) ([8ea4324](https://github.com/OPad-dev/OPad/commit/8ea4324177ead63eaa7bf7eed73285666dc212e9))
* **he:** a headless HE pad can be calibrated from the app, and calibration no longer runs under the LVGL lock (F3-02, F3-I2) ([0ec11d1](https://github.com/OPad-dev/OPad/commit/0ec11d185b7e40432539a348102ccf1e1c0e67ea))
* **input:** a tap shorter than a busy report still reaches the host, and latency is measured from the real edge and only when the pad waited (F1-03, F2-05, F1-04, F1-05, F1-06) ([38013d6](https://github.com/OPad-dev/OPad/commit/38013d6cfccbd3c984184095d0bb72249292c36c))
* **input:** pin detection is refused outside IDLE, and a map starting ends a running scan (F5-05, F1-I2) ([36b5dd8](https://github.com/OPad-dev/OPad/commit/36b5dd8610159add3d76ed7aa314ddf837c7cf0f))
* **ipc:** no "older daemon" paths are left, since the handshake only lets the same version answer (D4-20, D4-08, D6-08) ([43eb216](https://github.com/OPad-dev/OPad/commit/43eb21677357b81be5d7e45200b974d8cd993cc6))
* **ipc:** on Windows the app only talks to a pipe its own user created (D6-03) ([87cc796](https://github.com/OPad-dev/OPad/commit/87cc7961159ad43931c92cb6c69e93ad4579430b))
* **ipc:** the Unix socket directory stays private and clients talk only to their own user's daemon; flash uses its own temp dir (D6-03, D1-14) ([075d2bc](https://github.com/OPad-dev/OPad/commit/075d2bc7e9e504e006f097b7a8348b49586e7285))
* **keypad:** a held Key 3 never changes usage or report; its config is staged until Key 3 is up (F1-01, F5-06) ([9ce3fa7](https://github.com/OPad-dev/OPad/commit/9ce3fa7b01a98db9693835c9008dbc82547c275f))
* **model:** an HE setting of 0, which the pad reads as "keep current", is refused (D7-02) ([0c41b5a](https://github.com/OPad-dev/OPad/commit/0c41b5ac8d6df72596d07f494288e6efd3a76c35))
* **model:** calibration steps and modules newer than the app stay unknown (D7-01, D7-I5) ([4f5200e](https://github.com/OPad-dev/OPad/commit/4f5200e37882e4aa3d634bb7dfbd706ca7bcbea5))
* **model:** coarse tap timing neither inflates the average nor spikes the live rate; model mirrors the firmware again (D7-03, D7-04, D7-05, D7-06, D7-07, D7-08) ([59a7e09](https://github.com/OPad-dev/OPad/commit/59a7e09cdeca9d2c2d52945203c61730a1128ae1))
* **nvs:** an older firmware no longer erases NVS that a newer one wrote (F7-10) ([1c3e3aa](https://github.com/OPad-dev/OPad/commit/1c3e3aa4175c4643ed74b3b971b035103d899cee))
* **ota:** a finished update is not started over before the restart, and a map started meanwhile gets its screen back (F7-03) ([7aedd8c](https://github.com/OPad-dev/OPad/commit/7aedd8cf92e2dd857b11f9db107bd309e19647d0))
* **ota:** after an update from the app, the new image is kept only once the app says Hello to it (F7-05) ([804e0a3](https://github.com/OPad-dev/OPad/commit/804e0a385bed911c259f5c144fbb788a34166689))
* **packaging:** every Linux package carries the third-party notices, and an AppImage without tosu is not built (X1-34) ([92227c7](https://github.com/OPad-dev/OPad/commit/92227c79ee98bd2fcf26d98f3182573f6919fbb1))
* **packaging:** the unit and desktop entry are rendered at build time from one template each (X1-20) ([694d9b9](https://github.com/OPad-dev/OPad/commit/694d9b910e3112032f0c9ad1e5ebba80d5144631))
* **packaging:** uninstall cleanup deletes only through each user's own directories, as that user (X1-06, X1-11) ([700f8ab](https://github.com/OPad-dev/OPad/commit/700f8abdceed64902bb2493a884a3125c33bb933))
* **protocol:** a frame cut short reopens the port, and a stale partial is timed from when it started on both sides (D1-01, F5-01, D1-03, D1-17) ([85d31aa](https://github.com/OPad-dev/OPad/commit/85d31aadd432b3a9997c0df9daa41357b465b62d))
* **protocol:** a SetConfig or SetLayout value the pad cannot hold is rejected instead of truncated to a valid one (F5-I2, F5-07) ([42901ea](https://github.com/OPad-dev/OPad/commit/42901ea0ab9163edd96507d4649ce7fba62a9f4a))
* **runtime:** nothing is written to flash on a timer while keys are in use, and Key 3 counts as a key (F1-02) ([55cfe1a](https://github.com/OPad-dev/OPad/commit/55cfe1a88620f708963b553b49cee0a09d456789))
* **storage,tosu,layout:** a damaged opad.db is set aside, tosu sends only the key counters, tosu.env is replaced atomically (D8-08, D8-13, D8-15, D8-16) ([8eb99c2](https://github.com/OPad-dev/OPad/commit/8eb99c24486cf60091a9f9ad4992979de0090e9f))
* **tosu,storage:** replays are not a map for the pad, lazer mods parse, tosu.log and a newer opad.db are handled (D8-03, D8-04, D8-05, D8-06) ([af11072](https://github.com/OPad-dev/OPad/commit/af11072725fa994eff68879dc914e7c5b31f4dbd))
* **tosu:** osu! closing mid-map ends the map after 3 s of silence (D8-01) ([3c7f810](https://github.com/OPad-dev/OPad/commit/3c7f810944dfad63a289905e7c3be90aaaa009b3))
* **tosu:** tests no longer claim the developer's real tosu dirs (D8-02) ([389a70d](https://github.com/OPad-dev/OPad/commit/389a70d201f000250be1b01dc25f3ff13ae48cff))
* **tosu:** the tosu picked in Settings is the one the daemon runs, and Settings shows what it runs (D4-01, D4-22, D4-15) ([b210b14](https://github.com/OPad-dev/OPad/commit/b210b141e5e04d27c7b05e8b9b8e87097d60345b))
* **touch:** a menu touch that lasts into a map sends nothing more, a moved touch never sends Quick Retry, and a failed read keeps the hold (F4-01, F4-02, F4-03) ([79fd702](https://github.com/OPad-dev/OPad/commit/79fd7020604a02beb3a76b5347a5cd9c4b45da5b))
* **touch:** the touch INT is off while a finger is down, so a resting finger no longer interrupts the key core (F4-04) ([84c1444](https://github.com/OPad-dev/OPad/commit/84c1444783ae9e1e91d3cb985b320350b49c9f33))
* **ui:** clips no longer share a decoder mid-frame, a short boot clip hands the screen back, a layout the pad cannot build is refused, and the egg has its own animation id (F6-02, F6-03, F6-04, F6-05, F6-06) ([ed31c45](https://github.com/OPad-dev/OPad/commit/ed31c45063cb91341322eab07ce8ae6f0d0a5ec1))
* **ui:** the easter egg is never drawn during a map, and it replaces a result animation instead of stacking (F6-01, F6-07) ([035e17f](https://github.com/OPad-dev/OPad/commit/035e17fec1192c859424f0d52988ed615ff52770))
* **ui:** the UI preview's stub uses the firmware's own source table, validation and default layouts, so it can no longer drift (F6-08, D8-11) ([c7d1dc7](https://github.com/OPad-dev/OPad/commit/c7d1dc7c69ad786bef03c20f358070857c61fcd3))
* **update:** source installs are told about new versions, never updated with another build (D3-03, D3-04, D3-09, X1-07) ([8db02cb](https://github.com/OPad-dev/OPad/commit/8db02cbb620ac7623387469dbf4496f76366dc38))
* **update:** staged installers are re-hashed before they run, downloads stop at the signed size, firmware failures survive a restart (D3-05, D3-06, D3-07, D3-08, D3-12, D3-13) ([8465962](https://github.com/OPad-dev/OPad/commit/84659625bb4f7178a622c657de62c12e4bc583ab))
* **usb:** the pad reboots into download mode only in IDLE and saves its state first, and the flasher tells "busy" from "did not enumerate" (F7-01, F7-02, D1-14) ([551633f](https://github.com/OPad-dev/OPad/commit/551633fb5c49c8d2683118eb89e4d52b9ae6093d))


### Performance

* **desktop:** the log hub, the osu! check, the tray and the tosu parser do less work per call (D2-34, D2-35, D4-37, D8-09) ([6e13d15](https://github.com/OPad-dev/OPad/commit/6e13d1584c70893584f6a746a4bf30fcc9b38482))
* **storage:** a status poll no longer queries SQLite for the pad's counters (D2-32) ([55985b7](https://github.com/OPad-dev/OPad/commit/55985b73fb4d0c74777620a426c8e3fefc0b44b5))
* **storage:** the tap history is one scan of tap_attempts, not five (D8-14) ([3c664f6](https://github.com/OPad-dev/OPad/commit/3c664f6bed041c86de0590dd49c568f60471a30d))

## [1.0.0-rc.10](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.9...v1.0.0-rc.10) (2026-12-02)


### Features

* **cli:** opadctl --version prints the version ([e6e2fc5](https://github.com/OPad-dev/OPad/commit/e6e2fc5c360996913143dd1f3bf6ae7bd0c60178))
* **desktop:** HE reading health in opadctl status and Troubleshooting, and key 3 in the HE tools ([cd26070](https://github.com/OPad-dev/OPad/commit/cd260706633e34eac3cfb31a98f605c0cba7b529))
* **gui:** the "update installed" banner has a Restart OPad button ([aaabc1a](https://github.com/OPad-dev/OPad/commit/aaabc1a9fdbb098098333b755b92a8f464402a31))
* **he:** a key presses where its slider says, and the slider turns yellow when the release distance had to shrink ([83c9bb0](https://github.com/OPad-dev/OPad/commit/83c9bb0f4a36b9bb46264fc0fb8ec0357c1878f1))
* **he:** reversed magnets work, HE health reaches the host, and the prototype modules are gone ([f0b4486](https://github.com/OPad-dev/OPad/commit/f0b448612fd172493d7eb12a85d160ad078d457e))
* **he:** the factory defaults are the middle of each slider ([503170d](https://github.com/OPad-dev/OPad/commit/503170d2bde7f192f582a53938f1397bcd16a1cd))
* **input:** the prototype MX module is no longer read ([f9bb74a](https://github.com/OPad-dev/OPad/commit/f9bb74af6dcdee04a5f02001c9d69b2d93a57933))


### Bug Fixes

* **he:** a flash write no longer makes the pad let go of its keys ([5a3fe41](https://github.com/OPad-dev/OPad/commit/5a3fe41fffa5da2ce210bef3b3a6ef5160900d1e))
* **ui:** the easter egg no longer restarts the pad ([60055a0](https://github.com/OPad-dev/OPad/commit/60055a0131ed979a6d9a5c55b66aecc89be24b65))

## [1.0.0-rc.9](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.8...v1.0.0-rc.9) (2026-11-29)


### Features

* **firmware:** an update comes over the pad's own USB connection and its animation carries on across the restart ([8de194c](https://github.com/OPad-dev/OPad/commit/8de194cd62a2f66928810d031209dcd5f00095f6))
* **firmware:** the flash after the app slots holds a coredump and two asset packs ([057183b](https://github.com/OPad-dev/OPad/commit/057183be8d7e006427c159524499b8b8cea236ff))
* **gui:** the sidebar shows Pad, Daemon and tosu again, each with its state ([a0305ad](https://github.com/OPad-dev/OPad/commit/a0305ad37cc72761d684f082b85b887d63cd7bf4))
* **ui:** every boot plays the boot animation, and an update starts at once and survives a lost piece ([9694477](https://github.com/OPad-dev/OPad/commit/969447741a028ebbd473bf884ebd8072e8512360))
* **ui:** the pad plays its "updating" animation when it is asked to be flashed ([8353b32](https://github.com/OPad-dev/OPad/commit/8353b32079abc6f19a0f09e95f8801b2a0022a37))

## [1.0.0-rc.8](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.7...v1.0.0-rc.8) (2026-11-27)


### Bug Fixes

* **windows:** uninstalling leaves no daemon behind: the app waits before starting one again, and is stopped first ([a0a70fd](https://github.com/OPad-dev/OPad/commit/a0a70fd7976b9d56fc33672730af5a3abfa35c17))

## [1.0.0-rc.7](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.6...v1.0.0-rc.7) (2026-11-27)


### Features

* **case:** V4 puts the V3 case's inside in a faceted outside ([2abf596](https://github.com/OPad-dev/OPad/commit/2abf596d80548ad30b207f5c142f5123f6e3e72d))
* **config:** a setting from newer firmware is not overwritten by an older app ([0cd9f32](https://github.com/OPad-dev/OPad/commit/0cd9f32ec11f75fdc687c399b53dfdd600c624c9))
* **designer:** both screens apply at once, edits undo, and reset really returns to the pad's own layout ([0bd91e1](https://github.com/OPad-dev/OPad/commit/0bd91e1228061aa3e0cd9237eb855a176b98fab1))
* **gui:** results show as notices that go away by themselves ([01c9e3d](https://github.com/OPad-dev/OPad/commit/01c9e3dad21eb2300174549aba3baa9427997a1a))
* **gui:** Stats names each row by its real key and holds the key speed detail ([a961191](https://github.com/OPad-dev/OPad/commit/a96119147f39b4968e31697fecd2798d1c31856d))
* **gui:** the app keeps one connection to the service and is sent what changed ([0447047](https://github.com/OPad-dev/OPad/commit/0447047c1bebc4813ce1b7319e1df3ca668e60b7))
* **gui:** the menus are regrouped into Play, Your pad and App ([bfc19b2](https://github.com/OPad-dev/OPad/commit/bfc19b2eb949f8573516412ea1c73d410438dd0c))
* **gui:** the window has rounded corners, and its top bar is part of the page ([7bf724a](https://github.com/OPad-dev/OPad/commit/7bf724a09ac24cd9f6aa974631da70ebfdaeef55))
* **ipc:** a client can stay connected and be sent answers as they change ([fb75e78](https://github.com/OPad-dev/OPad/commit/fb75e788d28e32efbeb59ee9c7b5d65580142e35))
* **opadctl:** commands are grouped, results come as JSON on request, and each kind of failure has its exit code ([682a0e7](https://github.com/OPad-dev/OPad/commit/682a0e7b7e1c8c7e6f17efcdd0e4e899ce68c4cb))
* **opadctl:** flash and recover stay at the top level, and the docs use those names ([63f1476](https://github.com/OPad-dev/OPad/commit/63f147671be36346639a8f4257f1934e61cfdf90))
* **release:** an app release carries only files a user downloads, named for their system ([90f2b7a](https://github.com/OPad-dev/OPad/commit/90f2b7a89fc6340af6b78dc0d0db4761f662cc99))
* **update:** a pad speaking another protocol can still get its firmware update ([f11a599](https://github.com/OPad-dev/OPad/commit/f11a5998f2cd28ed158705b639a230724f69c3c9))
* **usb:** the pad enumerates as 303a:8415, OPad's own PID from Espressif (0.9) ([b6c47ad](https://github.com/OPad-dev/OPad/commit/b6c47adf65853fcc0ef226292af42598af953cf9))


### Bug Fixes

* **config:** settings are reported as saved only once the pad has confirmed them ([940a1aa](https://github.com/OPad-dev/OPad/commit/940a1aac3908a692c732dae6c5ab899de3c3066b))
* **daemon:** a counter reset during a sync is no longer undone by it ([fbf1a9f](https://github.com/OPad-dev/OPad/commit/fbf1a9fbf57bb83763e4d61abdce2d2ef7107b10))
* **daemon:** only one thing flashes the pad at a time ([ec4cb15](https://github.com/OPad-dev/OPad/commit/ec4cb157deaa42520c502ae7e5623cc7665847d6))
* **daemon:** two requests at once can no longer stop the daemon for good ([2f38dc7](https://github.com/OPad-dev/OPad/commit/2f38dc773764d557f901125d3fc9a21d06dc2c22))
* **flash:** opadctl flash with the running slot unknown boots what it wrote ([f645d41](https://github.com/OPad-dev/OPad/commit/f645d41e26557d3735ceef1e01232feb447cadca))
* **gui:** each action reports its own result, and Keys stays unsaved until the pad confirms ([4b8e47a](https://github.com/OPad-dev/OPad/commit/4b8e47aed1cd95872fa8c0a87de29c8e0ce16fcd))
* **gui:** nothing behind an open dialog can be clicked ([46537d7](https://github.com/OPad-dev/OPad/commit/46537d7116ba466e174738e2384d081d61e4e1df))
* **gui:** two launches at once no longer both become the instance on Linux ([ce32ed3](https://github.com/OPad-dev/OPad/commit/ce32ed3cd1af70d3468325c97fd6f316a6cfcc8f))
* **recover:** opadctl recover never writes a board that was already in download mode ([17c0320](https://github.com/OPad-dev/OPad/commit/17c03208cb4662aa2916af865f04f41875d86fc7))
* **update:** a failed automatic install waits a day, and the feed survives a restart ([c62a2cc](https://github.com/OPad-dev/OPad/commit/c62a2ccc060e9863503a7bb221af0302a52b5f31))
* **update:** the root update helper reads only the calling user's own files ([bff49d0](https://github.com/OPad-dev/OPad/commit/bff49d0d06bfea4006f7698794305a701b454560))

## [1.0.0-rc.6](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.5...v1.0.0-rc.6) (2026-11-23)


### Features

* **cli:** opadctl update shows, checks for and installs app updates ([c8acc14](https://github.com/OPad-dev/OPad/commit/c8acc14cedc067a165f22230421da309660da40b))
* **diag:** the pad reports its free internal RAM, and the UI test its frame times ([632e839](https://github.com/OPad-dev/OPad/commit/632e8399cb455790cd921dde4cc15d57d582abb8))
* **gui:** --page updates opens Settings on its Updates tab ([c6a71c7](https://github.com/OPad-dev/OPad/commit/c6a71c726629f67978d111a657e79686e2427894))
* **update:** every install updates itself silently; the new version runs from the next start ([3314389](https://github.com/OPad-dev/OPad/commit/3314389457d6abb73bcec6c2d992357851e4641e))
* **update:** the pad's firmware updates itself once the pad has gone 30 minutes unused ([a215e7a](https://github.com/OPad-dev/OPad/commit/a215e7a1766f9eccdbcb9d3ac7be079472739e0a))


### Bug Fixes

* **ci:** the update helper's signed test feed keeps its bytes on Windows checkouts ([a50b6ba](https://github.com/OPad-dev/OPad/commit/a50b6ba0812341d703842f9a5f013e8b3be9d9b2))
* **config:** the app no longer offers GPIO 8 as a key pin, which the firmware rejects (F7) ([03b64e6](https://github.com/OPad-dev/OPad/commit/03b64e642168ccb457e61bcd0f5a0e0cde446796))
* **gui:** the incompatible-pad banner names the pad protocol required, not the IPC version (F5) ([1b03691](https://github.com/OPad-dev/OPad/commit/1b03691db7c1467d1cd385dfd424befe7626fdcf))
* **gui:** the Updates tab knows tosu's version and packaging from the start, and says plainly when no pad is connected ([eadf0c6](https://github.com/OPad-dev/OPad/commit/eadf0c608b782cfcd329d8d575cb67736eca1154))
* **update:** a pad on ota_1 can take the next firmware update from the app (F3) ([7a22b53](https://github.com/OPad-dev/OPad/commit/7a22b5352e1bbc270e18b6a78e9f5d5ed4deaaef))
* **update:** a pad whose screen fell asleep before the daemon connected can update itself ([08b8113](https://github.com/OPad-dev/OPad/commit/08b8113e2cef60b61dd7d77a85ff09adf43150d2))
* **update:** the passwordless helper trusts only the feed key, never the public test key ([b01627a](https://github.com/OPad-dev/OPad/commit/b01627a39a9315f671346277179b5be9b23f98e9))
* **update:** the Windows installer is started outside the daemon's process tree ([852da31](https://github.com/OPad-dev/OPad/commit/852da31ea508b38e27399f8542f6d321e3beefc2))

## [1.0.0-rc.5](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.4...v1.0.0-rc.5) (2026-11-22)


### Bug Fixes

* **lab:** each file goes into the VM as its own path ([b1e79ae](https://github.com/OPad-dev/OPad/commit/b1e79aefe215741c58eff863d77bbdbbf81ed358))
* **lab:** the Linux VMs get their script with LF whatever the checkout has ([1b20a17](https://github.com/OPad-dev/OPad/commit/1b20a171f02a93c2b5661612a8939a61c3bdcb29))
* **lab:** the Windows install phase waits for the setup, not the daemon it starts ([711a96e](https://github.com/OPad-dev/OPad/commit/711a96e4f91d9560aa857d921c0672e4ca64d327))
* **packaging:** opad-bin installs the release's binaries unstripped ([17322a9](https://github.com/OPad-dev/OPad/commit/17322a900498fe326671167e960846fdac79f16c))

## [1.0.0-rc.4](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.3...v1.0.0-rc.4) (2026-11-22)


### Bug Fixes

* **aur:** opad-bin installs: the Vulkan loader is vulkan-icd-loader on Arch ([895da4f](https://github.com/OPad-dev/OPad/commit/895da4f9da8d91a77834ce44949857435b5cce29))
* **deps:** url 2.5.9 (RUSTSEC-2026-0592) ([ca0dd5d](https://github.com/OPad-dev/OPad/commit/ca0dd5dca9f7d064c3546fa890ed233c8496e360))
* **lab:** shell scripts reach the Linux VMs with LF line endings ([86f7bf0](https://github.com/OPad-dev/OPad/commit/86f7bf0dbb5e9aa8b681f75230f3e38bc3f8312c))
* **packaging:** uninstalling OPad leaves nothing of it behind ([3773c5a](https://github.com/OPad-dev/OPad/commit/3773c5a00bdf9c5f8ae2ecf3e753075de25cde36))
* **windows:** the programs start on a clean Windows without the VC++ runtime ([5eb8c03](https://github.com/OPad-dev/OPad/commit/5eb8c03251d16f552ae72ed3889ce1f954c8d2a5))

## [1.0.0-rc.3](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.2...v1.0.0-rc.3) (2026-11-21)


### Continuous Integration

* **release:** the package test's tosu.env lines no longer break its quoting ([1db55d4](https://github.com/OPad-dev/OPad/commit/1db55d49d9107512fba301db1776327a2853c617))

## [1.0.0-rc.2](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc.1...v1.0.0-rc.2) (2026-11-21)


### Bug Fixes

* **tosu:** the bundled tosu never updates itself; OPad's feed updates it ([076fe14](https://github.com/OPad-dev/OPad/commit/076fe143532bed2e4ac80aabc38b7aa7b9a89092))

## [1.0.0-rc.1](https://github.com/OPad-dev/OPad/compare/v1.0.0-rc...v1.0.0-rc.1) (2026-11-21)


### Features

* **app:** a Restart button restarts the pad, and a module change asks for it in red ([454593b](https://github.com/OPad-dev/OPad/commit/454593bafb273ebd571532096432c3d47e56a1f2))
* **backup:** JSON backups carry key 3 and the game keys ([7b883e1](https://github.com/OPad-dev/OPad/commit/7b883e1cc38ac2a6f56453101a768a77baeb8150))
* **case:** V3 case for the three-key modules and the carrier's rear USB-C ([d156d90](https://github.com/OPad-dev/OPad/commit/d156d90b52e75fddfcd183bc4ebbe41a969c76c7))
* **config:** one or two game keys, never three ([c996ee6](https://github.com/OPad-dev/OPad/commit/c996ee6382a991bd6de4ff1921d2b88098b457af))
* **desktop:** add Hall Effect calibration page and daemon auto-launch ([1c08dd2](https://github.com/OPad-dev/OPad/commit/1c08dd252d4902cb50899e4576c28186cc709f82))
* **diag:** a host message the pad cannot decode names the reason, payload and bytes ([5715b9f](https://github.com/OPad-dev/OPad/commit/5715b9fd3749da8fd98dd64a65ddc604278275f7))
* **diag:** the debug firmware logs MX taps the pad never sent ([3552df2](https://github.com/OPad-dev/OPad/commit/3552df2fe0ae5ced2dbd28cb4dfeece005eea293))
* **display:** the default playing layout shows the tap rate in KPS ([1502499](https://github.com/OPad-dev/OPad/commit/15024993a03e300fa28714f00cbe90de55612b3f))
* **display:** the key cards and totals follow the game keys, and Diagnostics tests key 3 ([1f62d72](https://github.com/OPad-dev/OPad/commit/1f62d724d623df94640468f0c873afb3eac43274))
* **display:** the tap rate reads KPM, and each widget can show it in KPS ([#8](https://github.com/OPad-dev/OPad/issues/8)) ([b955339](https://github.com/OPad-dev/OPad/commit/b9553395d4d424fe74625feea6fb083ca194c16c))
* **gui:** a still key is drawn perfectly still (jitter suppression) ([6027604](https://github.com/OPad-dev/OPad/commit/60276044a5a27c4bbc1e53700b39e28b5806e266))
* **gui:** Diagnostics counts HE phantom presses and quick double presses ([0f3cc04](https://github.com/OPad-dev/OPad/commit/0f3cc04dde23a8b5e2da8646d889a22af8747e24))
* **gui:** key pin settings show only on a pad without an input module ([6170048](https://github.com/OPad-dev/OPad/commit/61700487025cc1f364d40f7817659cf5fb0b6dbc))
* **gui:** separate key settings sit side by side, one column per key ([27ded5d](https://github.com/OPad-dev/OPad/commit/27ded5d8e4eea48e05562628107c01808d557aa5))
* **gui:** the actuation slider stops where the key really starts to press ([44fc49e](https://github.com/OPad-dev/OPad/commit/44fc49ee12fd22b7c1f1621f34ca2e4de63db0fb))
* **gui:** the Keys tab fits the default window, and Save stays in view ([fcd3326](https://github.com/OPad-dev/OPad/commit/fcd3326872c0504c5861fc08959083fb6598aa69))
* **gui:** the live switches glide at the display's frame rate, with stronger rest smoothing ([cd1a543](https://github.com/OPad-dev/OPad/commit/cd1a543b3470a72a7026536f5323d6afeae5150c))
* **gui:** the live switches move smoothly, and a fast press still shows at once ([3b967ad](https://github.com/OPad-dev/OPad/commit/3b967ad13fe52395300e6b2461e77695de045601))
* **gui:** the live view is a to-scale cut-away of a magnetic switch, with a travel gauge ([89b5866](https://github.com/OPad-dev/OPad/commit/89b5866bb97b8ddd7ac6b00268eff96624469cf1))
* **hardware:** a board checker rebuilds every trace from the fab files and fails HE V1.0 ([b044bdb](https://github.com/OPad-dev/OPad/commit/b044bdbb4e6cd96ce5a6154c5994aea155225217))
* **hardware:** the USB-C moves to its own board on an 8-way FFC ([f66ed9b](https://github.com/OPad-dev/OPad/commit/f66ed9bf8fa83725170ea4b36c5f62201c10f594))
* **hardware:** V3 carrier, MX and HE boards with one reversible FFC and the USB-C on the carrier ([5a7a7aa](https://github.com/OPad-dev/OPad/commit/5a7a7aa5c2796bca3c0663439f64009b93625e9a))
* **he:** a Keys tab sets actuation and rapid trigger, with a live cut-away of each switch ([3f712a2](https://github.com/OPad-dev/OPad/commit/3f712a2119b193a715bb5b704fcf10b8517dd279))
* **he:** a trace build streams every raw HE conversion, and a replay tool counts false rapid-trigger events ([8f7b794](https://github.com/OPad-dev/OPad/commit/8f7b794a2c96aa5fb9a51c82f1a96077e99cdd3f))
* **he:** an HE debug firmware logs every press with the readings before it ([a2524f4](https://github.com/OPad-dev/OPad/commit/a2524f482ed98bdf10d0b9f0cdfb060a29499e2a))
* **he:** an HE pad notices its module unplugged or swapped for MX, and asks for a restart ([fb266c5](https://github.com/OPad-dev/OPad/commit/fb266c5fa0f2f7e042c8085fb0ee6a6c7bba7dcf))
* **he:** an HE pad reads both keys through ADC1 DMA and the decision engine (experimental, off by default) ([cea0b2a](https://github.com/OPad-dev/OPad/commit/cea0b2a241bd26f8453e39efcffbca88cfbc106f))
* **he:** Hall Effect V3 modules read three keys over SPI, and key 3 is configurable ([9afb870](https://github.com/OPad-dev/OPad/commit/9afb870a62b78a1817f18398a74d310f5694fbc1))
* **he:** plain calibration screen texts, and no on-pad cancel or timeout (CAL[#13](https://github.com/OPad-dev/OPad/issues/13)) ([f59049f](https://github.com/OPad-dev/OPad/commit/f59049fc4a51a83a652c1352d1d7e771523a4da8))
* **he:** the Hall Effect decision engine turns raw readings into key presses, host-tested ([d41deaa](https://github.com/OPad-dev/OPad/commit/d41deaa66ac41dc6e667fefec147d0972a5b8a9a))
* **he:** the V3 module is read at 20 kHz, five times V1's rate ([19b40fb](https://github.com/OPad-dev/OPad/commit/19b40fb40fa5211a13e4679de5a0ac4a7a75c86c))
* **he:** the V3 module's SPI link runs with the ADC's CRC, at 40 MHz, and a frame reads in 14 us ([4b7bc0f](https://github.com/OPad-dev/OPad/commit/4b7bc0f960e4429c58fd391c6f78f9678168d09b))
* **input:** an MX V3 module's key 3 is read on GPIO6 ([e989d7d](https://github.com/OPad-dev/OPad/commit/e989d7d3687e10e9e54fe95188a9415b3d28aa18))
* **protocol:** add Hall Effect calibration commands and live progress ([b5100ab](https://github.com/OPad-dev/OPad/commit/b5100ab59eaa81748ca0d0edee8f45d09582761a))
* **protocol:** Hall Effect capability flags, settings, and status ([e23a43e](https://github.com/OPad-dev/OPad/commit/e23a43ecee625e4185ec9365a9b8ecb2266ae5ae))
* **protocol:** pads are OPAD-&lt;MAC&gt; with their state under opad*, and frames carry a CRC (handoff [#1](https://github.com/OPad-dev/OPad/issues/1)) ([02756fc](https://github.com/OPad-dev/OPad/commit/02756fc8e1b1ed673dfb375e9da6430e37be5f12))
* **release:** apt and dnf repositories, repository upgrades from the app, and AUR opad-bin ([9ed95d5](https://github.com/OPad-dev/OPad/commit/9ed95d5068259228b00995a3690918d24a187159))
* **ui:** the pad plays an animation for the grade on osu!'s results screen ([#3](https://github.com/OPad-dev/OPad/issues/3)) ([cb03a0c](https://github.com/OPad-dev/OPad/commit/cb03a0cfef3c10d5f01c27b9f88495b5f73c2b53))
* **update:** a signed feed per channel, gradual rollout, and Check now ([a083f06](https://github.com/OPad-dev/OPad/commit/a083f06c92cdb94be7097cc0630a2c43c6051b4c))
* **update:** the app reads its feed from updates.opad.dev, and a fork can point it at its own ([a8f6665](https://github.com/OPad-dev/OPad/commit/a8f666505aa1706af0ecf9556080997d84c97202))


### Bug Fixes

* **ci:** CI passes again: patched rustls, tokio, webpki and SQLite, and nanopb pinned ([827ceb0](https://github.com/OPad-dev/OPad/commit/827ceb059d2174ed3000f9ad53a96b41a04db873))
* **daemon:** key 3's count comes back after an erased NVS, and a counter reset zeroes it ([91d077a](https://github.com/OPad-dev/OPad/commit/91d077adc8905923bd316ba7b23fa0293a12be47))
* **desktop:** calibration is offered only when HelloAck says the pad can calibrate ([f63d0e6](https://github.com/OPad-dev/OPad/commit/f63d0e609337d10da433dc9dc943722a07da2506))
* **desktop:** calibration requests and progress follow the current pad (CAL[#4](https://github.com/OPad-dev/OPad/issues/4)) ([71dda42](https://github.com/OPad-dev/OPad/commit/71dda4222ff02a9c592a38492186c6c7e144c4bc))
* **docs:** REUSE passes again; the 2026-09-22 release readiness guide moves to docs/history ([d0b8682](https://github.com/OPad-dev/OPad/commit/d0b8682b99ac423e2ec9db196bbda53d7a36e42e))
* **gui:** an MX pad shows nothing about Hall Effect ([388e6bf](https://github.com/OPad-dev/OPad/commit/388e6bf36a37fad14c060b3aee15a1417b0d7a2b))
* **gui:** each live switch sits centred over its depth and status text ([bd74b8d](https://github.com/OPad-dev/OPad/commit/bd74b8d2381a3c637325ac9673105717ca4678ae))
* **gui:** the switch tester sees every press on Linux, so ghost taps beep ([1354c7a](https://github.com/OPad-dev/OPad/commit/1354c7ae7731eb8ba69d38891ea620f44b45c0c8))
* **gui:** two leftovers of the rename say what they mean again ([5c7ac49](https://github.com/OPad-dev/OPad/commit/5c7ac4928939faf7cad9963963acc9828694d2ce))
* **he:** a failed calibration on a locked pad goes back to the lock screen ([9364e62](https://github.com/OPad-dev/OPad/commit/9364e6264afd54d38e41d3e6aafc1b9b0f31956e))
* **he:** a low actuation point presses where the app says, and a key can opt out of the noise floor ([24e4982](https://github.com/OPad-dev/OPad/commit/24e498219dff3c449c52fd7dda3f931fd89a3eae))
* **he:** calibration fails when a key was held during rest (CAL[#12](https://github.com/OPad-dev/OPad/issues/12)) ([32938dc](https://github.com/OPad-dev/OPad/commit/32938dc557776051e37740e15cd4d0a67fadd01a))
* **he:** calibration keeps old values until saving succeeds (CAL[#3](https://github.com/OPad-dev/OPad/issues/3)) ([ccd1714](https://github.com/OPad-dev/OPad/commit/ccd1714c66e10e9c2fd176e1486a4cd6acda6e3e))
* **he:** calibration retains every frame in sample order (CAL[#1](https://github.com/OPad-dev/OPad/issues/1)) ([21ca183](https://github.com/OPad-dev/OPad/commit/21ca18343898f390f1f3ab5f92d8afbac1f539ab))
* **he:** calibration waits for reporting and USB callback fences (CAL[#11](https://github.com/OPad-dev/OPad/issues/11)) ([5518820](https://github.com/OPad-dev/OPad/commit/551882011976d9b5ce9920180f70cdf12006cc75))
* **he:** unchanged HE settings are not rewritten, and a half-saved SetConfig says which half failed ([ba464f1](https://github.com/OPad-dev/OPad/commit/ba464f1629e0a3dfed1ffb8dfdde898aa9415031))
* **input:** a module plugged into a pad booted without one turns its keys off within milliseconds ([04ab60b](https://github.com/OPad-dev/OPad/commit/04ab60be0a51edade7c8728f410479cd9bfd1f5c))
* **protocol:** a bottom dead zone of 0 can be set over the wire ([74c7519](https://github.com/OPad-dev/OPad/commit/74c75194981e18b152832a0e6a407ead4cf64e3e))
* **protocol:** do not advertise calibration until an entry point exists ([107835c](https://github.com/OPad-dev/OPad/commit/107835cc30946b22f1f4bbbeb32cffae608ebb2e))
* **release:** the app release PR brings Cargo.lock to its version ([d2689f8](https://github.com/OPad-dev/OPad/commit/d2689f8666ab5c2150d74ada989a06c2c946bcb9))
