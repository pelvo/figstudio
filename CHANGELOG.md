# Changelog

## [0.5.0](https://github.com/pelvo/figstudio/compare/v0.4.0...v0.5.0) (2026-12-07)


### Features

* **edit:** implement full Figma editing engine, GUI editor, and MCP suite ([#89](https://github.com/pelvo/figstudio/issues/89)) ([#90](https://github.com/pelvo/figstudio/issues/90)) ([b6dcd62](https://github.com/pelvo/figstudio/commit/b6dcd62d2c8b037b2dbccec8679cef782f2215b6))

## [0.4.0](https://github.com/pelvo/figstudio/compare/v0.3.0...v0.4.0) (2026-11-12)


### Features

* **app,cli,mcp:** prototype preview in the app, browser, cli and mcp ([#71](https://github.com/pelvo/figstudio/issues/71)) ([58c9ed3](https://github.com/pelvo/figstudio/commit/58c9ed3db6b27863e842cae1e2e488dfa25571b7))


### Bug Fixes

* **app:** quit without freezing the window on big documents ([#87](https://github.com/pelvo/figstudio/issues/87)) ([166d7cb](https://github.com/pelvo/figstudio/commit/166d7cb9dedf7115e1796c151b44fbb4f8d0cc08))
* **ci:** pass the cloudflare secrets to a release's web deploy ([#86](https://github.com/pelvo/figstudio/issues/86)) ([e174e4d](https://github.com/pelvo/figstudio/commit/e174e4dac9ddc00163224849a924ea4c34e5d856))


### Performance Improvements

* **fig:** keep instance overrides encoded until the instance is entered ([#84](https://github.com/pelvo/figstudio/issues/84)) ([ff30184](https://github.com/pelvo/figstudio/commit/ff301843bd0c14aceb1fd327c2fc3530da290eb5))
* **fig:** keep stored glyph outlines encoded until first read ([#80](https://github.com/pelvo/figstudio/issues/80)) ([09d3083](https://github.com/pelvo/figstudio/commit/09d308351dc9c2445dbd8124cb69b20436148b6b))
* **fig:** store equal node field values once ([#82](https://github.com/pelvo/figstudio/issues/82)) ([5fdc847](https://github.com/pelvo/figstudio/commit/5fdc8475c297903f8c3be14a5077cbb3e0f14d76))
* **fig:** store object field names as one pointer ([#85](https://github.com/pelvo/figstudio/issues/85)) ([91e1107](https://github.com/pelvo/figstudio/commit/91e11078520c11f46d12f748b3cc737ae0dce1fe))

## [0.3.0](https://github.com/pelvo/figstudio/compare/v0.2.0...v0.3.0) (2026-11-11)


### Features

* **app:** canvas layers, automation ids and live regions for agents ([#68](https://github.com/pelvo/figstudio/issues/68)) ([e8e75ed](https://github.com/pelvo/figstudio/commit/e8e75eda77f773a6453771ebe79b7a9c358735d9))
* **app:** check for updates, show release notes and self-install ([#62](https://github.com/pelvo/figstudio/issues/62)) ([0809074](https://github.com/pelvo/figstudio/commit/0809074273aaf1bee50a62ef3c7e3f4415b06459))
* **mcp,app,render:** add Figma's missing MCP tools and their UI ([#66](https://github.com/pelvo/figstudio/issues/66)) ([5bf378a](https://github.com/pelvo/figstudio/commit/5bf378a71e08352aaecbccc91a06b8e1be6e30f1))
* **render:** draw layer and paint blend modes ([#72](https://github.com/pelvo/figstudio/issues/72)) ([cb337e2](https://github.com/pelvo/figstudio/commit/cb337e23fee62ecca8dcb91990b595c951cb6f70))


### Bug Fixes

* **app,web:** keep cloud relay calls answered in a background tab ([#54](https://github.com/pelvo/figstudio/issues/54)) ([b9c7531](https://github.com/pelvo/figstudio/commit/b9c75315e74cf7f3fb1b330eb03462db267214a3))
* **app,web:** make figstudio usable with screen readers and the keyboard ([#67](https://github.com/pelvo/figstudio/issues/67)) ([aa65158](https://github.com/pelvo/figstudio/commit/aa6515830aea0b3e934127da6d3778d6b77ad1d5))
* **app:** fix two flaky ui tests and re-request stranded tiles ([#79](https://github.com/pelvo/figstudio/issues/79)) ([901222e](https://github.com/pelvo/figstudio/commit/901222eb22da100ca3398129d1eedfff84f3d29a))
* **app:** keep settings notes clear of wide controls and name every control ([#81](https://github.com/pelvo/figstudio/issues/81)) ([0169b05](https://github.com/pelvo/figstudio/commit/0169b05996ad110c2cc37b3650d71ed791f2b7c7))
* **fig:** update zip to 9.3 for security fixes ([#74](https://github.com/pelvo/figstudio/issues/74)) ([eae104f](https://github.com/pelvo/figstudio/commit/eae104f0b65b29ac6914d4af87bdeaf407fc6b2e))
* **render,scripts:** clip shadows and blurs to masks; plan.sh on macOS ([#75](https://github.com/pelvo/figstudio/issues/75)) ([b2c67e4](https://github.com/pelvo/figstudio/commit/b2c67e4b5e6bba9d9023e33cecb3b5ddb3a1a8e6))
* **render:** use the renamed clip field in offscreen ([#76](https://github.com/pelvo/figstudio/issues/76)) ([0bf9f29](https://github.com/pelvo/figstudio/commit/0bf9f29dc2e2c62fd7cf05447165a5d39bdde5d4))


### Performance Improvements

* **fig:** cut decoded document memory by about half ([#73](https://github.com/pelvo/figstudio/issues/73)) ([5a36a61](https://github.com/pelvo/figstudio/commit/5a36a61a423505c86ab113baf434d95f4ef10691))

## [0.2.0](https://github.com/pelvo/figstudio/compare/v0.1.0...v0.2.0) (2026-10-24)


### Features

* **ci,docs:** linux release binaries and homebrew install docs ([#55](https://github.com/pelvo/figstudio/issues/55)) ([7fc6fb6](https://github.com/pelvo/figstudio/commit/7fc6fb670b6b410645de07b368831dac29f1902a))
* **compare:** screen-by-screen report and lossless WebP output ([#52](https://github.com/pelvo/figstudio/issues/52)) ([4bffd00](https://github.com/pelvo/figstudio/commit/4bffd00a17d7da61de3e50a361d812597fdb6d1a))
* **diff:** list edits of layers a recreated screen pairs by name ([#57](https://github.com/pelvo/figstudio/issues/57)) ([7a992f2](https://github.com/pelvo/figstudio/commit/7a992f227ce7084e772e66be7ed9a414c337c8fc))
* **mcp:** run with npx -y figstudio-mcp, open the public build by ([7a6f9b0](https://github.com/pelvo/figstudio/commit/7a6f9b08b320127d7c9e4617671872d8ffb5debb))
* **mcp:** run with npx -y figstudio-mcp, open the public build by default ([#43](https://github.com/pelvo/figstudio/issues/43)) ([7a6f9b0](https://github.com/pelvo/figstudio/commit/7a6f9b08b320127d7c9e4617671872d8ffb5debb))


### Bug Fixes

* **render,app,web:** draw boolean results, Figma-style canvas labels, browser text layout ([#50](https://github.com/pelvo/figstudio/issues/50)) ([1b46309](https://github.com/pelvo/figstudio/commit/1b46309ebdb092f0fa84bdaf102d9cd9a896c08c))
* **web:** draw cjk file names on the recents page ([#51](https://github.com/pelvo/figstudio/issues/51)) ([00a5e73](https://github.com/pelvo/figstudio/commit/00a5e73da555d2acf64a9e954d94ee89c5762dbb))

## 0.1.0 (2026-10-22)


### Features

* **app,mcp:** open figma.com links from local copies, add app icon ([#27](https://github.com/pelvo/figstudio/issues/27)) ([54d80d8](https://github.com/pelvo/figstudio/commit/54d80d8321a7b273aca121e4a97be5e6a84b825e))
* **app,render,web:** smooth tiled canvas and vello_gpu rendering ([#7](https://github.com/pelvo/figstudio/issues/7)) ([d22e4a8](https://github.com/pelvo/figstudio/commit/d22e4a8d47b25de1bc9184ba3b95d9e57b8b55cc))
* **app,render:** select layers and copy text like Figma ([#42](https://github.com/pelvo/figstudio/issues/42)) ([28f448e](https://github.com/pelvo/figstudio/commit/28f448e2f1597b1c0e1a7241f8787c59d4960e5a))
* **app,web:** hide cloud relay on a static-only deploy ([#39](https://github.com/pelvo/figstudio/issues/39)) ([536b331](https://github.com/pelvo/figstudio/commit/536b33186328cde2485b059999510a57fd015886))
* **app,web:** keep recents in the browser ([#47](https://github.com/pelvo/figstudio/issues/47)) ([115a4a5](https://github.com/pelvo/figstudio/commit/115a4a56f84447f35f67d4113041b4a8dfdb45ef))
* **app:** native menu bar on macos and windows with muda ([#17](https://github.com/pelvo/figstudio/issues/17)) ([42fdf7e](https://github.com/pelvo/figstudio/commit/42fdf7e102f4da728afc9a10e252f9c102e7d36a))
* **app:** onboarding and a recents page ([#44](https://github.com/pelvo/figstudio/issues/44)) ([c1295fd](https://github.com/pelvo/figstudio/commit/c1295fd0cffa6c79a6092536f928df52fce8269d))
* **app:** open internal pages from the sidebar ([#48](https://github.com/pelvo/figstudio/issues/48)) ([ab63661](https://github.com/pelvo/figstudio/commit/ab6366153effc947d74c06648dc982354f668f89))
* **app:** persist workspace and mcp access settings ([#36](https://github.com/pelvo/figstudio/issues/36)) ([feba1e4](https://github.com/pelvo/figstudio/commit/feba1e457defe65286ed57494fd9f6d5fd76c94b))
* **app:** redesign the UI in the Arc browser style ([#28](https://github.com/pelvo/figstudio/issues/28)) ([fa365f5](https://github.com/pelvo/figstudio/commit/fa365f5fa290c18a4e264afd2ecc33caa9148ed4))
* **diff:** add whole-file version compare CLI and MCP tools ([#19](https://github.com/pelvo/figstudio/issues/19)) ([786d11c](https://github.com/pelvo/figstudio/commit/786d11c46865357a5ccab046c8c112464c848e26))
* **mcp,app,web:** add zero-upload local browser proxy (--browser-proxy) ([#23](https://github.com/pelvo/figstudio/issues/23)) ([555b043](https://github.com/pelvo/figstudio/commit/555b0438b5a192018f5087fd1fe1bd4092a866d5))
* **mcp,app,web:** drive the browser app from MCP via a local bridge ([#16](https://github.com/pelvo/figstudio/issues/16)) ([352b3bc](https://github.com/pelvo/figstudio/commit/352b3bc04c0b4b160f37e9180bcfc10d0fe7af71))
* **mcp,app:** MCP inside the app, copy links and regions for agents ([#10](https://github.com/pelvo/figstudio/issues/10)) ([8754bd5](https://github.com/pelvo/figstudio/commit/8754bd50ed7082237b76344291ee1ca3c9c5fee7))
* **mcp,web:** execute browser tools through a hibernating relay ([#18](https://github.com/pelvo/figstudio/issues/18)) ([f3443bf](https://github.com/pelvo/figstudio/commit/f3443bfcf05a48c0e47fadf0ecfee1e6be79edb1))
* **mcp,web:** multi-device session routing for the cloud relay ([#21](https://github.com/pelvo/figstudio/issues/21)) ([0d99fb1](https://github.com/pelvo/figstudio/commit/0d99fb131f2dccf60f89a1c04646216c3c156eb3))
* **mcp:** add offline figstudio-mcp server for local .fig files ([#5](https://github.com/pelvo/figstudio/issues/5)) ([1cf2c89](https://github.com/pelvo/figstudio/commit/1cf2c892a19e32d93e58b8d665f4028f5514456e))
* **web:** deploy to Cloudflare with a selectable CJK font ([#14](https://github.com/pelvo/figstudio/issues/14)) ([dc816d4](https://github.com/pelvo/figstudio/commit/dc816d45431e93c6afd7fca81c8e827fe40c24f8))


### Bug Fixes

* **app:** keep the properties panel resizable and tint it per space ([#38](https://github.com/pelvo/figstudio/issues/38)) ([8ce51be](https://github.com/pelvo/figstudio/commit/8ce51bee9866d46fadc00b1fbbe1d39af3541c66))
* **fig:** follow parameterConsumptionMap property bindings ([#24](https://github.com/pelvo/figstudio/issues/24)) ([0f79e45](https://github.com/pelvo/figstudio/commit/0f79e45fed755e9220b887ef0ae3c49b8cfa50af))
* **mcp,web:** keep relay_keys verbatim for Copy link parity and cap label input at 64 chars ([#22](https://github.com/pelvo/figstudio/issues/22)) ([2de8c0b](https://github.com/pelvo/figstudio/commit/2de8c0bb83cda9ad6a02ab2d1a3fd836822a9304))
* **render,app:** close stroke, shadow, fill and nested-instance gaps ([#4](https://github.com/pelvo/figstudio/issues/4)) ([286a047](https://github.com/pelvo/figstudio/commit/286a0470a043dae4fb2d6a20a2e53f767c719c6c))
* **render,app:** draw symbol and emoji text via outline-capable fallback faces ([#41](https://github.com/pelvo/figstudio/issues/41)) ([e71a3f3](https://github.com/pelvo/figstudio/commit/e71a3f38c6c30c73041edcce3411d8117db87eeb))
* **render,web:** draw stored emoji glyphs and show symbols in browser names ([#46](https://github.com/pelvo/figstudio/issues/46)) ([0525713](https://github.com/pelvo/figstudio/commit/052571338f36df0576dc736fa214c0f4dc5c219b))


### Performance Improvements

* **ci:** run check slices in parallel and cache each target dir ([#35](https://github.com/pelvo/figstudio/issues/35)) ([2bb3ee0](https://github.com/pelvo/figstudio/commit/2bb3ee02e291e81008068d83b754fa5f49c5388d))
