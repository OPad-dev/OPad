# Changelog

## [1.0.0-rc.7](https://github.com/OPad-dev/OPad/compare/firmware-v1.0.0-rc.6...firmware-v1.0.0-rc.7) (2026-12-19)


### Features

* **he:** rapid trigger goes down to the sensor's noise, 12 counts, and the app says what a hard press does below 48 ([78389e9](https://github.com/OPad-dev/OPad/commit/78389e9a48fa87c40ac45abdf16473a0f84b0610))
* **ui:** the firmware has no easter egg GIF, only the place for one ([66f62d9](https://github.com/OPad-dev/OPad/commit/66f62d9190867f87a4cb73d267ebfc0fc236a745))

## [1.0.0-rc.6](https://github.com/OPad-dev/OPad/compare/firmware-v1.0.0-rc.5...firmware-v1.0.0-rc.6) (2026-12-06)


### Features

* **opan:** stored pixels are coded by how likely their colour is, and the two clips take 37 % less ([305b96e](https://github.com/OPad-dev/OPad/commit/305b96e7293cd1b4a9bcdcdf31def50ba70a8f85))
* **ui:** the boot and update clips are 30 fps animations, played from OPAN ([710c9bb](https://github.com/OPad-dev/OPad/commit/710c9bb517cca38544cdabcf2631cf7d5f95c3a5))

## [1.0.0-rc.5](https://github.com/OPad-dev/OPad/compare/firmware-v1.0.0-rc.4...firmware-v1.0.0-rc.5) (2026-12-05)


### Features

* **debug:** the debug firmware's log says every minute which firmware, module and calibration wrote it ([d5898ba](https://github.com/OPad-dev/OPad/commit/d5898ba40a816b63ce1eae63df588f048ebad141))
* **he:** a pad whose keys rest far from their calibration suggests recalibrating (F3-I3) ([38abdd0](https://github.com/OPad-dev/OPad/commit/38abdd08911a4d92771e4f091f202662df2a24bb))
* **protocol:** the pad answers ClaimOwnership with whether the owner stuck, to a host that asks (F5-08) ([7437a19](https://github.com/OPad-dev/OPad/commit/7437a193fdf48b3ab786cd1c9ca70977fa9e4105))
* **ui:** animations decode twice as fast and no longer tear ([51b2b96](https://github.com/OPad-dev/OPad/commit/51b2b96d8fe3af2e2f65bba5369caa2ea0f875ea))
* **ui:** boot and update show stills, and the boot image fades into the main screen ([8d6a4a1](https://github.com/OPad-dev/OPad/commit/8d6a4a1762696414f145552418ddb38146fce6b5))
* **ui:** the boot and update stills are cleaned up and kept at full quality ([b0d627c](https://github.com/OPad-dev/OPad/commit/b0d627c39bd3cfad7821219f1b09178b84d82a38))


### Bug Fixes

* **config:** a deferred config flush can no longer land after a newer SetConfig, a failed ownership write no longer changes the owner, and the first HelloAck carries the stored counters (F5-04, F5-08, F5-10) ([5241158](https://github.com/OPad-dev/OPad/commit/524115832ea8a3882027aeb658609d507eb1fca7))
* **config:** one invalid stored field resets only that field, never the owner; NVS starts in one place (F5-02, F5-D3) ([f47377f](https://github.com/OPad-dev/OPad/commit/f47377fd96cdc9a0bd0d014c99dd6e7ea6e7f5c1))
* **counters:** a failed NVS write keeps the counts dirty and fails the sync; a sync cannot lower Key 3 (F5-03, F5-09) ([65add9b](https://github.com/OPad-dev/OPad/commit/65add9b71ccabac7d35d8971ba116b523813ae8f))
* **firmware:** small robustness fixes around config writes, the trial boot, the touch controller, the screen and memory (F5-I3, F6-14, F7-11, F7-13, F7-15, F6-11, F6-15, F6-17, F4-I2, F4-I3, F4-I4, F3-I4) ([0a12d5c](https://github.com/OPad-dev/OPad/commit/0a12d5cff4a88be80aef1147126daa38428eb3b1))
* **he-cal:** a step that cannot finish fails with an error instead of hanging, and a blip is not a press (F3-01, F3-03, F3-06) ([a42123e](https://github.com/OPad-dev/OPad/commit/a42123e8e062d10c0f1e3322c2b0f851d4ba10fd))
* **he:** a cut between the V3 calibration writes no longer mixes calibrations, and a finished run is saved during a map (F3-04, F3-05) ([5832c83](https://github.com/OPad-dev/OPad/commit/5832c83df84a143468d971eee63e30ffe09c82ef))
* **he:** a faulted key needs a run of valid frames to come back, the pause stops the source before releasing keys, and a late pause can no longer stick (F2-01, F2-03, F2-04, F2-10) ([8ea4324](https://github.com/OPad-dev/OPad/commit/8ea4324177ead63eaa7bf7eed73285666dc212e9))
* **he:** a headless HE pad can be calibrated from the app, and calibration no longer runs under the LVGL lock (F3-02, F3-I2) ([0ec11d1](https://github.com/OPad-dev/OPad/commit/0ec11d185b7e40432539a348102ccf1e1c0e67ea))
* **he:** the ADC's MISO is pulled low, so an absent module reads zeros and not noise (F2-01) ([b4e8e8d](https://github.com/OPad-dev/OPad/commit/b4e8e8d17c7b11e0431a95c238b075f4325bd2ee))
* **input:** a tap shorter than a busy report still reaches the host, and latency is measured from the real edge and only when the pad waited (F1-03, F2-05, F1-04, F1-05, F1-06) ([38013d6](https://github.com/OPad-dev/OPad/commit/38013d6cfccbd3c984184095d0bb72249292c36c))
* **input:** pin detection is refused outside IDLE, and a map starting ends a running scan (F5-05, F1-I2) ([36b5dd8](https://github.com/OPad-dev/OPad/commit/36b5dd8610159add3d76ed7aa314ddf837c7cf0f))
* **keypad:** a held Key 3 never changes usage or report; its config is staged until Key 3 is up (F1-01, F5-06) ([9ce3fa7](https://github.com/OPad-dev/OPad/commit/9ce3fa7b01a98db9693835c9008dbc82547c275f))
* **nvs:** an older firmware no longer erases NVS that a newer one wrote (F7-10) ([1c3e3aa](https://github.com/OPad-dev/OPad/commit/1c3e3aa4175c4643ed74b3b971b035103d899cee))
* **ota:** a finished update is not started over before the restart, and a map started meanwhile gets its screen back (F7-03) ([7aedd8c](https://github.com/OPad-dev/OPad/commit/7aedd8cf92e2dd857b11f9db107bd309e19647d0))
* **ota:** after an update from the app, the new image is kept only once the app says Hello to it (F7-05) ([804e0a3](https://github.com/OPad-dev/OPad/commit/804e0a385bed911c259f5c144fbb788a34166689))
* **protocol:** a frame cut short reopens the port, and a stale partial is timed from when it started on both sides (D1-01, F5-01, D1-03, D1-17) ([85d31aa](https://github.com/OPad-dev/OPad/commit/85d31aadd432b3a9997c0df9daa41357b465b62d))
* **protocol:** a SetConfig or SetLayout value the pad cannot hold is rejected instead of truncated to a valid one (F5-I2, F5-07) ([42901ea](https://github.com/OPad-dev/OPad/commit/42901ea0ab9163edd96507d4649ce7fba62a9f4a))
* **runtime:** nothing is written to flash on a timer while keys are in use, and Key 3 counts as a key (F1-02) ([55cfe1a](https://github.com/OPad-dev/OPad/commit/55cfe1a88620f708963b553b49cee0a09d456789))
* **touch:** a menu touch that lasts into a map sends nothing more, a moved touch never sends Quick Retry, and a failed read keeps the hold (F4-01, F4-02, F4-03) ([79fd702](https://github.com/OPad-dev/OPad/commit/79fd7020604a02beb3a76b5347a5cd9c4b45da5b))
* **touch:** the touch INT is off while a finger is down, so a resting finger no longer interrupts the key core (F4-04) ([84c1444](https://github.com/OPad-dev/OPad/commit/84c1444783ae9e1e91d3cb985b320350b49c9f33))
* **ui:** clips no longer share a decoder mid-frame, a short boot clip hands the screen back, a layout the pad cannot build is refused, and the egg has its own animation id (F6-02, F6-03, F6-04, F6-05, F6-06) ([ed31c45](https://github.com/OPad-dev/OPad/commit/ed31c45063cb91341322eab07ce8ae6f0d0a5ec1))
* **ui:** the easter egg is never drawn during a map, and it replaces a result animation instead of stacking (F6-01, F6-07) ([035e17f](https://github.com/OPad-dev/OPad/commit/035e17fec1192c859424f0d52988ed615ff52770))
* **ui:** the UI preview's stub uses the firmware's own source table, validation and default layouts, so it can no longer drift (F6-08, D8-11) ([c7d1dc7](https://github.com/OPad-dev/OPad/commit/c7d1dc7c69ad786bef03c20f358070857c61fcd3))
* **usb:** the pad reboots into download mode only in IDLE and saves its state first, and the flasher tells "busy" from "did not enumerate" (F7-01, F7-02, D1-14) ([551633f](https://github.com/OPad-dev/OPad/commit/551633fb5c49c8d2683118eb89e4d52b9ae6093d))

## [1.0.0-rc.4](https://github.com/OPad-dev/OPad/compare/firmware-v1.0.0-rc.3...firmware-v1.0.0-rc.4) (2026-12-02)


### Features

* **he:** a key presses where its slider says, and the slider turns yellow when the release distance had to shrink ([83c9bb0](https://github.com/OPad-dev/OPad/commit/83c9bb0f4a36b9bb46264fc0fb8ec0357c1878f1))
* **he:** reversed magnets work, HE health reaches the host, and the prototype modules are gone ([f0b4486](https://github.com/OPad-dev/OPad/commit/f0b448612fd172493d7eb12a85d160ad078d457e))
* **he:** the factory defaults are the middle of each slider ([503170d](https://github.com/OPad-dev/OPad/commit/503170d2bde7f192f582a53938f1397bcd16a1cd))
* **input:** the prototype MX module is no longer read ([f9bb74a](https://github.com/OPad-dev/OPad/commit/f9bb74af6dcdee04a5f02001c9d69b2d93a57933))


### Bug Fixes

* **counters:** only the game keys are counted, and any key puts off the flash write ([c8c94c1](https://github.com/OPad-dev/OPad/commit/c8c94c126c38b7ad8646d6d89c2dbee3c7f6d52c))
* **he:** a flash write no longer makes the pad let go of its keys ([5a3fe41](https://github.com/OPad-dev/OPad/commit/5a3fe41fffa5da2ce210bef3b3a6ef5160900d1e))
* **ui:** the easter egg no longer restarts the pad ([60055a0](https://github.com/OPad-dev/OPad/commit/60055a0131ed979a6d9a5c55b66aecc89be24b65))

## [1.0.0-rc.3](https://github.com/OPad-dev/OPad/compare/firmware-v1.0.0-rc.2...firmware-v1.0.0-rc.3) (2026-11-28)


### Features

* **config:** a setting from newer firmware is not overwritten by an older app ([0cd9f32](https://github.com/OPad-dev/OPad/commit/0cd9f32ec11f75fdc687c399b53dfdd600c624c9))
* **firmware:** an update comes over the pad's own USB connection and its animation carries on across the restart ([8de194c](https://github.com/OPad-dev/OPad/commit/8de194cd62a2f66928810d031209dcd5f00095f6))
* **firmware:** the flash after the app slots holds a coredump and two asset packs ([057183b](https://github.com/OPad-dev/OPad/commit/057183be8d7e006427c159524499b8b8cea236ff))
* **ui:** every boot plays the boot animation, and an update starts at once and survives a lost piece ([9694477](https://github.com/OPad-dev/OPad/commit/969447741a028ebbd473bf884ebd8072e8512360))
* **ui:** the pad plays its "updating" animation when it is asked to be flashed ([8353b32](https://github.com/OPad-dev/OPad/commit/8353b32079abc6f19a0f09e95f8801b2a0022a37))
* **usb:** the pad enumerates as 303a:8415, OPad's own PID from Espressif (0.9) ([b6c47ad](https://github.com/OPad-dev/OPad/commit/b6c47adf65853fcc0ef226292af42598af953cf9))


### Bug Fixes

* **usb:** a key changed while the host reads nothing is sent when it is back ([780862f](https://github.com/OPad-dev/OPad/commit/780862f4571cec246a063e261439fb785df72bb8))

## [1.0.0-rc.2](https://github.com/OPad-dev/OPad/compare/firmware-v1.0.0-rc.1...firmware-v1.0.0-rc.2) (2026-11-22)


### Features

* **diag:** the pad reports its free internal RAM, and the UI test its frame times ([632e839](https://github.com/OPad-dev/OPad/commit/632e8399cb455790cd921dde4cc15d57d582abb8))


### Bug Fixes

* **ui:** the desktop's UI preview builds ui_data.c without esp_attr.h ([7620152](https://github.com/OPad-dev/OPad/commit/7620152f8c57156ebbfee89a34f99da06653cbf3))


### Performance

* **display:** 40-line draw buffers, the largest caches, and at most 30 fps ([16e54fc](https://github.com/OPad-dev/OPad/commit/16e54fc2c5faeb7ed350762bfec6f50ca6f0dc77))
* **firmware:** only the keys, USB and DMA stay in internal RAM; the screen's memory moves to PSRAM ([b10de88](https://github.com/OPad-dev/OPad/commit/b10de88b0c99db1cd8d71334b47be85f204b126a))

## [1.0.0-rc.1](https://github.com/OPad-dev/OPad/compare/firmware-v1.0.0-rc...firmware-v1.0.0-rc.1) (2026-11-21)


### Features

* **app:** a Restart button restarts the pad, and a module change asks for it in red ([454593b](https://github.com/OPad-dev/OPad/commit/454593bafb273ebd571532096432c3d47e56a1f2))
* **backup:** JSON backups carry key 3 and the game keys ([7b883e1](https://github.com/OPad-dev/OPad/commit/7b883e1cc38ac2a6f56453101a768a77baeb8150))
* **config:** one or two game keys, never three ([c996ee6](https://github.com/OPad-dev/OPad/commit/c996ee6382a991bd6de4ff1921d2b88098b457af))
* **config:** per-key Hall Effect settings in device_config ([5f5b3b5](https://github.com/OPad-dev/OPad/commit/5f5b3b5526acbc5e1ba6cfcf7728f9390ac05a24))
* **diag:** a host message the pad cannot decode names the reason, payload and bytes ([5715b9f](https://github.com/OPad-dev/OPad/commit/5715b9fd3749da8fd98dd64a65ddc604278275f7))
* **diag:** the debug firmware logs MX taps the pad never sent ([3552df2](https://github.com/OPad-dev/OPad/commit/3552df2fe0ae5ced2dbd28cb4dfeece005eea293))
* **diag:** the Hall bench build shows both sensors live on the LCD ([aa450a8](https://github.com/OPad-dev/OPad/commit/aa450a8d8745cb4d3efb1516a97309a9fdd967f0))
* **display:** the default playing layout shows the tap rate in KPS ([1502499](https://github.com/OPad-dev/OPad/commit/15024993a03e300fa28714f00cbe90de55612b3f))
* **display:** the key cards and totals follow the game keys, and Diagnostics tests key 3 ([1f62d72](https://github.com/OPad-dev/OPad/commit/1f62d724d623df94640468f0c873afb3eac43274))
* **display:** the LCD runs at 80 MHz, so redraws keep up with the 30 Hz refresh ([80b421d](https://github.com/OPad-dev/OPad/commit/80b421dce91c14f63812bdd0e1241ac88cd08f3c))
* **display:** the tap rate reads KPM, and each widget can show it in KPS ([#8](https://github.com/OPad-dev/OPad/issues/8)) ([b955339](https://github.com/OPad-dev/OPad/commit/b9553395d4d424fe74625feea6fb083ca194c16c))
* **gui:** key pin settings show only on a pad without an input module ([6170048](https://github.com/OPad-dev/OPad/commit/61700487025cc1f364d40f7817659cf5fb0b6dbc))
* **he:** a Keys tab sets actuation and rapid trigger, with a live cut-away of each switch ([3f712a2](https://github.com/OPad-dev/OPad/commit/3f712a2119b193a715bb5b704fcf10b8517dd279))
* **he:** a trace build streams every raw HE conversion, and a replay tool counts false rapid-trigger events ([8f7b794](https://github.com/OPad-dev/OPad/commit/8f7b794a2c96aa5fb9a51c82f1a96077e99cdd3f))
* **he:** an HE debug firmware logs every press with the readings before it ([a2524f4](https://github.com/OPad-dev/OPad/commit/a2524f482ed98bdf10d0b9f0cdfb060a29499e2a))
* **he:** an HE pad notices its module unplugged or swapped for MX, and asks for a restart ([fb266c5](https://github.com/OPad-dev/OPad/commit/fb266c5fa0f2f7e042c8085fb0ee6a6c7bba7dcf))
* **he:** an HE pad reads both keys through ADC1 DMA and the decision engine (experimental, off by default) ([cea0b2a](https://github.com/OPad-dev/OPad/commit/cea0b2a241bd26f8453e39efcffbca88cfbc106f))
* **he:** calibration capture algorithm with median peak detection ([a922aa2](https://github.com/OPad-dev/OPad/commit/a922aa26a93d87879c653654ae93d9e5f1127aab))
* **he:** calibration record and A/B NVS storage ([459ff7e](https://github.com/OPad-dev/OPad/commit/459ff7ebba6b7e93095d9f16e7e812f19e3867b3))
* **he:** Hall Effect V3 modules read three keys over SPI, and key 3 is configurable ([9afb870](https://github.com/OPad-dev/OPad/commit/9afb870a62b78a1817f18398a74d310f5694fbc1))
* **he:** lock uncalibrated HE pads and add on-pad and app calibration UI ([276bcc3](https://github.com/OPad-dev/OPad/commit/276bcc3b34d8baac4ed60326eefaaa1808ca6db3))
* **he:** plain calibration screen texts, and no on-pad cancel or timeout (CAL[#13](https://github.com/OPad-dev/OPad/issues/13)) ([f59049f](https://github.com/OPad-dev/OPad/commit/f59049fc4a51a83a652c1352d1d7e771523a4da8))
* **he:** pure-C button hit detector and multi-stage calibration runner ([7fee807](https://github.com/OPad-dev/OPad/commit/7fee8079768d15c833e8d947289979577558efb7))
* **he:** the debug log times each press exactly and records the touchscreen ([150f667](https://github.com/OPad-dev/OPad/commit/150f667ae946bf7600e43d543105cc1cc114a0e7))
* **he:** the Hall Effect decision engine turns raw readings into key presses, host-tested ([d41deaa](https://github.com/OPad-dev/OPad/commit/d41deaa66ac41dc6e667fefec147d0972a5b8a9a))
* **he:** the V3 module is read at 20 kHz, five times V1's rate ([19b40fb](https://github.com/OPad-dev/OPad/commit/19b40fb40fa5211a13e4679de5a0ac4a7a75c86c))
* **he:** the V3 module's SPI link runs with the ADC's CRC, at 40 MHz, and a frame reads in 14 us ([4b7bc0f](https://github.com/OPad-dev/OPad/commit/4b7bc0f960e4429c58fd391c6f78f9678168d09b))
* **input:** an MX V3 module's key 3 is read on GPIO6 ([e989d7d](https://github.com/OPad-dev/OPad/commit/e989d7d3687e10e9e54fe95188a9415b3d28aa18))
* **protocol:** add Hall Effect calibration commands and live progress ([b5100ab](https://github.com/OPad-dev/OPad/commit/b5100ab59eaa81748ca0d0edee8f45d09582761a))
* **protocol:** Hall Effect capability flags, settings, and status ([e23a43e](https://github.com/OPad-dev/OPad/commit/e23a43ecee625e4185ec9365a9b8ecb2266ae5ae))
* **protocol:** pads are OPAD-&lt;MAC&gt; with their state under opad*, and frames carry a CRC (handoff [#1](https://github.com/OPad-dev/OPad/issues/1)) ([02756fc](https://github.com/OPad-dev/OPad/commit/02756fc8e1b1ed673dfb375e9da6430e37be5f12))
* **ui:** the pad plays an animation for the grade on osu!'s results screen ([#3](https://github.com/OPad-dev/OPad/issues/3)) ([cb03a0c](https://github.com/OPad-dev/OPad/commit/cb03a0cfef3c10d5f01c27b9f88495b5f73c2b53))


### Bug Fixes

* **board:** 100 % backlight is solid on instead of switching every 200 us ([49f7750](https://github.com/OPad-dev/OPad/commit/49f77503eb58bd958d798540f2496b1ea66834c5))
* **board:** the board test no longer leaves key 2 held on an MX pad ([1fab1fe](https://github.com/OPad-dev/OPad/commit/1fab1fe985c74c8f970bb7ffa8e498e600e415cf))
* **config:** store Hall Effect settings under their own NVS key ([f92c144](https://github.com/OPad-dev/OPad/commit/f92c144b572b6ca2ba03c5f474c0d37a2507af75))
* **diag:** release bounce is not logged as a missed MX tap ([24a7587](https://github.com/OPad-dev/OPad/commit/24a7587dcea94f61ad80bf362a2c25d52971cbc0))
* **display:** the tap rate starts over when the game keys change ([9e24f7a](https://github.com/OPad-dev/OPad/commit/9e24f7ab3197dfabac66a74f4da348910f5ede26))
* **he:** a calibrated HE pad boots instead of aborting in he_cal_init (CAL[#14](https://github.com/OPad-dev/OPad/issues/14)) ([a3de271](https://github.com/OPad-dev/OPad/commit/a3de271113000526f973434c7e804016a157e6a6))
* **he:** a failed calibration on a locked pad goes back to the lock screen ([9364e62](https://github.com/OPad-dev/OPad/commit/9364e6264afd54d38e41d3e6aafc1b9b0f31956e))
* **he:** a low actuation point presses where the app says, and a key can opt out of the noise floor ([24e4982](https://github.com/OPad-dev/OPad/commit/24e498219dff3c449c52fd7dda3f931fd89a3eae))
* **he:** calibration fails when a key was held during rest (CAL[#12](https://github.com/OPad-dev/OPad/issues/12)) ([32938dc](https://github.com/OPad-dev/OPad/commit/32938dc557776051e37740e15cd4d0a67fadd01a))
* **he:** calibration keeps old values until saving succeeds (CAL[#3](https://github.com/OPad-dev/OPad/issues/3)) ([ccd1714](https://github.com/OPad-dev/OPad/commit/ccd1714c66e10e9c2fd176e1486a4cd6acda6e3e))
* **he:** calibration progress reports raw 0, not 4294967295, before the first sample ([b4611a8](https://github.com/OPad-dev/OPad/commit/b4611a873680d8780d29d69fc6a6a448a742d9c3))
* **he:** calibration retains every frame in sample order (CAL[#1](https://github.com/OPad-dev/OPad/issues/1)) ([21ca183](https://github.com/OPad-dev/OPad/commit/21ca18343898f390f1f3ab5f92d8afbac1f539ab))
* **he:** calibration waits for reporting and USB callback fences (CAL[#11](https://github.com/OPad-dev/OPad/issues/11)) ([5518820](https://github.com/OPad-dev/OPad/commit/551882011976d9b5ce9920180f70cdf12006cc75))
* **he:** each key reads the median of its frame, so a short spike no longer presses it ([f146fb0](https://github.com/OPad-dev/OPad/commit/f146fb0abfae2ada818c216522cd82c07871b83d))
* **he:** reloads preserve the required fresh release (CAL[#8](https://github.com/OPad-dev/OPad/issues/8)) ([c6617ce](https://github.com/OPad-dev/OPad/commit/c6617ce366102b7f312a622d7e7c611ee4424a57))
* **he:** restore probe done behaviour to only refresh frame timestamp ([5b6c9e8](https://github.com/OPad-dev/OPad/commit/5b6c9e8856eab25ea656be698b347cc7da810ee9))
* **he:** unchanged HE settings are not rewritten, and a half-saved SetConfig says which half failed ([ba464f1](https://github.com/OPad-dev/OPad/commit/ba464f1629e0a3dfed1ffb8dfdde898aa9415031))
* **input:** a module plugged into a pad booted without one turns its keys off within milliseconds ([04ab60b](https://github.com/OPad-dev/OPad/commit/04ab60be0a51edade7c8728f410479cd9bfd1f5c))
* **input:** an MX pad reads its module ID once, at boot, and never again ([10b0434](https://github.com/OPad-dev/OPad/commit/10b0434cbaaad144a11d778379b3481da8eea725))
* **input:** one noisy module ID reading no longer turns the MX keys off ([56d4a47](https://github.com/OPad-dev/OPad/commit/56d4a47505e353b99f5c45be1fbd663be256e4a2))
* **input:** swapping in an HE module while powered no longer types thousands of keys ([2971f62](https://github.com/OPad-dev/OPad/commit/2971f62212ad2bf665faaf0e1a685287294b23f4))
* **keypad:** defer keycode changes until HE keys are released ([9b52e29](https://github.com/OPad-dev/OPad/commit/9b52e2931ab75150144c826cdbe780f8ddc135e9))
* **protocol:** a bottom dead zone of 0 can be set over the wire ([74c7519](https://github.com/OPad-dev/OPad/commit/74c75194981e18b152832a0e6a407ead4cf64e3e))
* **protocol:** do not advertise calibration until an entry point exists ([107835c](https://github.com/OPad-dev/OPad/commit/107835cc30946b22f1f4bbbeb32cffae608ebb2e))
* **touch:** calibration retains contact positions and clears held keys (CAL[#2](https://github.com/OPad-dev/OPad/issues/2)) ([f574658](https://github.com/OPad-dev/OPad/commit/f574658874c7e1aff48ccae4227db89338bc8473))
* **touch:** calibration waits for the current contact cleanup (CAL[#9](https://github.com/OPad-dev/OPad/issues/9)) ([3beb8c1](https://github.com/OPad-dev/OPad/commit/3beb8c1573f7a49cba85918b5db4446bfcb510bc))


### Performance

* **he:** the V3 sampler reports a key change itself, from IRAM ([08823ad](https://github.com/OPad-dev/OPad/commit/08823adbc45b14d222a90d4c127ada6cb3091e2f))
