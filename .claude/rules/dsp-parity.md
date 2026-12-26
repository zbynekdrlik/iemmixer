---
paths:
  - "crates/iem-limiter-mga/**"
  - "crates/iem-golden/**"
---

# DSP and limiter parity

- The equaliser, ramps, meters, sanitiser and pan law are astack's (#186): `astack-core`, `astack-eq`, `astack-pan` (`constant_power`; `reaper` only to move older files over) by git tag. A fault or a change of theirs goes there; its CHANGELOG says for each release whether the sound changes. The limiter is proven here against `goldens/s1b`: ≤ 1e-12 in any block size; the 15 site EQs in `iem-engine/tests/site_eq.rs`: ≤ 1e-9. A miss is a design bug: never loosen a tolerance, never special-case a golden.
- `goldens/s1b` is frozen: nothing regenerates it, the dev-only crate `iem-golden` reads it for those two tests, and it is never edited by hand; `committed_s1b_vectors_are_complete_and_non_blank` guards against the S1b zero-vector bug.
- `iem-limiter-mga` is GPL-3.0-or-later (D1): only the engine links it. The fixture `fixtures/MGA_JSLimiterST` stays byte-exact (CRLF, `-text` in `.gitattributes`); `tests/golden.rs` pins the literal translation to it.
- RT: library code denies indexing, `unwrap`, `expect`, `panic` (crate attributes); every process path is exercised in `tests/rt.rs` under `assert_no_alloc` (its own test binary, because it installs the global allocator).
- Clippy traps: `approx_constant` (write `SQRT_2`, not its digits), `excessive_precision` (paste Python `repr` values), `should_implement_trait` (no method named `next`).
