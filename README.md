# d2r-engine

[![License](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue.svg)](https://github.com/5andr0/d2r-engine/blob/main/LICENSE)
[![Discord](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fdiscord.com%2Fapi%2Fv10%2Finvites%2FSaaFAgVAN5%3Fwith_counts%3Dtrue&query=%24.approximate_presence_count&suffix=%20online&label=&logo=discord&logoColor=ffffff&color=7389D8&labelColor=6A7EC2)](https://discord.gg/SaaFAgVAN5)
![Status](https://img.shields.io/badge/status-work%20in%20progress-yellow)
![Development](https://img.shields.io/badge/development-alpha-orange)

Shared Rust libraries for asset loading, scenes and maps, animation, motion,
particles, rendering, shaders, and audio. The offline viewer and launcher live in the Evil Survivors workspace.

The patched graphics and shader crates come from our forks, pinned by git rev
(`tools/iridia-source-bootstrap/README.md`); Cargo fetches them. The installed game storage is read by
[casc-reader](https://github.com/5andr0/casc-reader-rs) (MIT), also pinned by git rev.

~~~sh
cargo build --locked
~~~

Viewer builds and packaging are documented in d2r-es and in the parent
checkout's release build guide. Renderer assets and SDKs are supplied at build or
run time. Engine sources do not need either product checkout.

The graphics builds use the same Cargo target and profile settings as the
products. Set CARGO_TARGET_DIR to a machine-local directory outside the
workspace roots to reuse compatible units across builds.

For the edit, build and test loop, build with `--profile iter`. It is incremental
and uses more codegen units for the workspace crates, so an edit in d2r-render
rebuilds in about 25 s instead of about 3.5 minutes. Its exes land in
`target/<triple>/iter/`. ZIPs, release gates, GPU gates and performance
measurements use `release` only. `docs/BUILD-PROFILES.md` describes the profiles
and the measurements.

## First play-test UI

The shared UI crate provides a lower bar and an inventory panel driven by
snapshots from either game. Inventory interaction emits move requests for
the product to apply and confirm. The preview uses synthetic data.

~~~sh
cargo run --locked -p d2r-ui --bin ui-layout-audit -- --installed
cargo run --locked -p d2r-ui --bin ui-preview -- --screen playtest-inventory --out playtest-ui.png
~~~

The layout audit reports widget types, event fields and structural errors.
It can also read an extracted layout directory.

## Checkout layout

The repositories build side by side under one layout root:

~~~text
d2/
  .cargo/config.toml   [net] only (a [patch] here would reach every workspace below d2/)
  d2r-engine/          shared engine libraries
  d2r-client/          connected client (depends on d2r-engine)
  d2r-es/              Evil Survivors and the offline viewer (depends on d2r-engine)
~~~

Products pin d2r-engine as a git dependency by `rev`. The `[patch]` section in the committed
`.cargo/config.toml` of d2r-client and d2r-es builds the sibling checkout instead, one line per engine
crate. Their `Cargo.lock` is resolved that way, so they need the sibling `d2r-engine` checkout:

~~~toml
[patch."https://github.com/5andr0/d2r-engine"]
d2r-render = { path = "../d2r-engine/crates/d2r-render" }
~~~

The same files (and d2r-engine's) carry commented `[patch.crates-io]` lines for editing a fork checkout in
`d2/forks/`.

Some tests read run-time inputs relative to the layout root (`.local/extracted`, `artifacts/`).

The earlier C++ implementation (`baseline/`, with its tools, tests and build scripts) was moved out of this
repository. A local copy is kept outside Git. It is no build or runtime input. Source comments that cite root-relative `native/...`,
`native/src/*.h` or `tools/*.py` files refer to that baseline. Kept from it:

- `support/shader-compiler`: the pinned, source-only build of the replaceable LGPL vkd3d 2.1 compiler module
  that `d2r-shader` loads from an explicit path (with the Khronos SPIRV-Headers submodule);
- `tools/ngx-nr`: the NVIDIA NGX SDK fetch and verify script for `D2R_NGX_SDK` (`d2r-ngx-nr`,
  `d2r-ngx-sr`) and its two DLSS NR comparison helpers;
- `THIRD_PARTY.md`: the provenance of code that is still built. The D2MOO MIT text that was only in the
  baseline is now in `NOTICE.md`, with the Redivivus MIT text.

## Special thanks

- [D2MOO](https://github.com/ThePhrozenKeep/D2MOO) provided our classic server reference for skill execution, missile paths, monster AI and frame timing.
- [diablo-2-recompilation](https://github.com/IgorKonovalov/diablo-2-recompilation) documented the seeds and placement rules we cross-checked for Act I outdoor maps.
- [Reimagined Level Editor](https://github.com/D2R-Reimagined/reimagined-level-editor) provided reference readers for D2R models, textures, skeletons and animations.
- [Reimagined Mod Studio](https://github.com/D2R-Reimagined/reimagined-d2r-mod-studio) helped us cross-check the structure of D2R particle files.
- [WhiteoutFlakes](https://github.com/FernandoS27/WhiteoutFlakes) helped us read compiled particle programs and interpret their instructions.
- [OpenDiablo2](https://github.com/OpenDiablo2/OpenDiablo2) provided a reference parser for Diablo II's DT1 map tiles.
- [d2r-cdn](https://github.com/jaenster/d2r-cdn) documented the layout of D2R's resource pools.
- [CascLib](https://github.com/ladislav-zezula/CascLib) and [cascette-rs](https://github.com/wowemulation-dev/cascette-rs) documented the CASC storage formats that [casc-reader](https://github.com/5andr0/casc-reader-rs), our pure-Rust reader for Diablo II: Resurrected archives, implements.
- [Kalmarv/iridia](https://github.com/Kalmarv/iridia) deserves special mention for the native Rust shader crates we use to translate D2R's original Direct3D shaders.

See [CREDITS.md](CREDITS.md) for actual use, pinned licence evidence and documented-reference percentages.

### Classic Warlock

Special thanks to **Legbreak** ([CaptainLegbreak](https://github.com/CaptainLegbreak)) for the Warlock / Reign of the Warlock backport reference work ([Iblis-2R](https://github.com/CaptainLegbreak/Iblis-2R) / [Iblis-2R-Debug](https://github.com/CaptainLegbreak/Iblis-2R-Debug)) that the classic Warlock work builds on. `Iblis-2R` and `Iblis-2R-Debug` are used strictly as a read-only reference for Reign of the Warlock rules, formulas, timing, and UI behavior; no Iblis-2R code is included.

## Licence

Copyright (C) 2026 the d2r-engine contributors

Licensed under the GNU Affero General Public License v3.0 or later (`AGPL-3.0-or-later`, see `LICENSE`).
Third-party components keep their own licences; see `CREDITS.md`, `STRUCTURED-ZSTD-NOTICE`, `tools/iridia-source-bootstrap/NOTICES.md`, `NOTICE.md`, `THIRD_PARTY.md`, `support/shader-compiler/notices/` and the licence files next to the retained code (for example `crates/d2r-assets/codec/`, `crates/d2r-animation/LICENSE.lslib`).

The licence covers this repository's source code. It does not cover Diablo II: Resurrected content
read from a local game installation or proprietary components loaded at run time.
