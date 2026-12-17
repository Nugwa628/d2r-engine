# Patched crates

The engine builds ten crates.io packages with authored edits: naga, wgpu, wgpu-core, wgpu-hal,
wgpu-types (fork `5andr0/wgpu`), iridia, iridia-dxbc, iridia-ir (fork `5andr0/iridia`), primase-naga
(fork `5andr0/primase-naga`) and rusty_alloc (fork `5andr0/rusty_alloc`; used by the world client
only). Each fork has a branch `d2r`: the upstream release commit the crates.io archive was published
from, plus one commit per authored edit set, with the provenance in the commit message, and a last
commit that removes the fork's CI workflows (`.github/workflows`; no CI runs on the forks, and every
pushed head commit carries `[skip ci]`). The `[patch.crates-io]` blocks of d2r-engine, d2r-client
and d2r-es pin each fork by `rev`; all crates of a fork come from one commit. d2r-engine also pins
the unmodified naga sibling `naga-types` to the wgpu fork: naga takes it from the fork by path,
primase-naga asks crates.io for it, and the pin keeps one copy (its source equals the crates.io
30.0.1 archive).

| Fork | Base | `d2r` rev |
| --- | --- | --- |
| `5andr0/wgpu` | `v30.0.1` (`40f4a34eb`) | `3860a3c309e1bf0d5e2750df2e00018d006470e8` |
| `5andr0/iridia` | `v0.5.0` (`14aeb7dbf`) | `703d49f9da1f276868b06e67c7e7ffc4c1ecaabd` |
| `5andr0/primase-naga` | `325c9c539` (30.0.1 release commit) | `daf648d48c185bffee2b619637166009022630a2` |
| `5andr0/rusty_alloc` | `rusty_alloc-v2.7.0` (`155e3c0f7`) | `91567967d349808ababad4165b46fd09dfe8b673` |

Until the switch (D2RES `int` `435c88e98`) the same edits were replayed from `*.edits.json`
over the checksum-pinned crates.io archives into a generated `.patched/` folder
(`patched_crates.py`, `replay.py`, `dependencies.json`; see git history). The crate sources on the
`d2r` branches equal those generated trees byte for byte, except the normalised `Cargo.toml`,
`.cargo_vcs_info.json`, `Cargo.lock` and `.cargo-ok` of the archives, the root README that wgpu's
archive carries as `README.md`, the line endings of primase-naga (its archive was packed with CRLF, its
repository stores LF), and primase-naga's `.github/workflows/ci.yml` (in its archive, removed from
the fork; not a build input).

## Changing a patched crate

1. Edit the fork checkout (`d2\forks\<fork>`) on a branch from `d2r`. For a local build, point the
   crates of the whole fork at that checkout in `d2\.cargo\config.toml` (`[patch.crates-io]`
   entries there override the manifests; see the commented lines in that file). Never mix a local
   and a git-pinned crate of the same fork: Cargo would build two copies of the shared crates.
2. Commit, push to the fork's `d2r` branch (the pushed head commit message carries `[skip ci]`),
   and bump the `rev` in all three manifests.
   The rev is part of the translator identity (`lift::patched_crates_block`), so cached lifts
   and pairs are rebuilt once.

Upstream fix branches stay separate from `d2r`, one fix per branch.

The package licences and the provenance of the edit sets are in [NOTICES.md](NOTICES.md).
