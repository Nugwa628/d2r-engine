# Shared engine changelog

## Unreleased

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
