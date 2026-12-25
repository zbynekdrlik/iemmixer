# S1b goldens

The DSP baseline: measured on REAPER 7.65 (offline renders, D7). The generator and its renders are gone with Gen 1 and Gen 2 (git history keeps them): these files are frozen, read through `iem-golden` by the limiter's golden test and by the engine's `site_eq` test. The equaliser's vectors, the pan laws and their formulas are in [astack](https://github.com/zbynekdrlik/astack) with their tests (#186). Vectors are float64 little-endian, offsets in `index.json`.

| Law | Verdict | Max residual | Cases |
|---|---|---|---|
| `limiter_ceiling` | confirmed | 0 | 5 |
| `site_eq_linearity` | confirmed | 2.92e-12 | 15 |

## Not covered by offline renders

- live input duplication of mono inputs (RECMON) — Method B
- hardware-output mono downmix (TRANSLATOR) — the send-to-mono law stands in; Method B/C
- FX processing on muted tracks (norunmute) — Method C
- live plugin delay compensation — Method B/C
- REAPER volume/pan/mute ramps — not reproduced (X15)
