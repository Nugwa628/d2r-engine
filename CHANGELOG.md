# Shared engine changelog

## Unreleased

- Missile, hammer and cast body models load on workers as soon as their effect is bound or their rows are registered; a first use that comes earlier waits for its own load.
- Main memory: definition expansions of areas before the last one are dropped, and the idle source file caches are also released while the Legacy 2D view draws.
- Graphics memory: monster kinds of areas the hero left leave the device (the hero's area, its neighbours and the area just left stay), as do the buffers of ground item models without an item. With little memory free only the current area stays. `D2R_KIND_UNLOAD=0` turns it off.
- Linux: the video memory budget and usage come from `VK_EXT_memory_budget`, so the limits that depend on them work there too.
- Legacy 2D: a player action plays the mode its skills.txt `anim` names (A1, A2, TH, KK, S1-S4, SC) or its sequence rows, for the length of the animation at the unit's attack or cast rate.
- Legacy 2D: sprites no longer keep stray pixels of the last pose at their edges (DCC "equal" cells of another size are transparent).
- The C++ baseline (`baseline/`) moved out of the repository to a local-only copy.
  Kept: the pinned vkd3d source build (`support/shader-compiler`, SPIRV-Headers submodule at its designed path),
  `tools/ngx-nr`, `THIRD_PARTY.md` (pruned to code still built). New `NOTICE.md` holds the full
  D2MOO and Redivivus MIT texts (the D2MOO text was only in the baseline).

## 0.1.0 baseline

- The engine workspace provides the shared original asset, map, game, animation, audio, rendering, shader and UI libraries.
- Exposes the scene host for the Evil Survivors viewer and the optional gameplay client world renderer.

[Component release process](../d2r-es/scripts/d2res_release/BUILD.md)
