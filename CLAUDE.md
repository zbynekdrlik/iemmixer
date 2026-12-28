# iemmixer

An in-ear-monitor mixer for a band: a native Rust audio engine with its own Dante device, a server and a phone UI, on one Linux box (Gen 3). **Public repository** — site data never enters it (program spec P6).

- Design: `docs/superpowers/specs/2026-10-24-gen3-linux-dante-design.md`; the principles and invariants the code cites (P6, I7, I8 …) are in `docs/superpowers/specs/2026-09-24-iemmixer-gen2-program.md`. A new sub-project gets a design note and a plan in `docs/superpowers/` before code; a finished plan is removed.
- Tickets: this repository's issues. Predecessor issues are written `reaperiem#N`; that repository is deleted (2026-12-28), so `gh` does not answer for them: read them in the private copy in `~/.claude/work-products/reaperiem-tickets-*.md` (internal data, never into this repository). `#N` always means this repository.

<!-- airuleset:tray=n/a a server on a headless Linux box, no desktop -->

## Playbook router

- Public-repo hygiene, denylist → `.claude/rules/public-repo-hygiene.md`
- Login (`wstack-login`: cookie, PINs, passes of the gates), pepper, secrets, provisioning → `.claude/rules/security-baseline.md`
- Playwright E2E (console guard, env PINs, login budgets) → `.claude/rules/e2e.md`
- CI Rust toolchain, `--locked`, mutation gate → `.claude/rules/ci-rust-toolchain.md`
- Leptos `view!` gotchas, disposal safety, fingers on a control (`Grip`), what is `wstack-look`'s → `.claude/rules/leptos-view-macro.md`
- UI usage log: every control's `data-control` id, the summary endpoint, reading it before a UI change → `.claude/rules/ui-usage.md`
- Audit log of mix changes (who, login, device, old/new; `GET /api/audit`, every mix-changing path passes an `audit::Actor`) → `.claude/rules/audit-log.md`
- Engine core, RT contract at B = 32, site `[engine]` table, protocol, persistence, pipes, rtsan/bench → `.claude/rules/engine.md`
- Server ↔ engine: ids, pan/dB domains, echoes, solo, talk lock, listening in the browser (wstack-listen) → `.claude/rules/server-engine.md`
- Cloudflare tunnel watchdog, LAN URL / public host → `.claude/rules/tunnel-watchdog.md`
- HTTPS and its certificate (wstack's keeper, `[acme]`, the Cloudflare token, certificates put there by hand) → `.claude/rules/https-acme.md`
- DSP parts from astack, limiter parity, the frozen goldens and `iem-golden` → `.claude/rules/dsp-parity.md`
- Soak harness, verdict → `.claude/rules/soak.md`
- Live E2E on the band's public URL, live verdict → `.claude/rules/live.md`
- A box from zero (new hardware, OS, provisioning with the realtime kernel and isolated cores, the hard-cut layout (read-only root, /data, `iem-root`), the device config's timing, deploy, proving it) → `.claude/rules/gen3-new-box.md`
- The Gen 3 stack: our own Dante device and the engine on Linux (the engine's Dante backend, the units run as the service user `iemmixer`, `scripts/gen3/deploy.sh` into two slots with `--back`, `provision.sh`/`verify_box.py`, `iem-dante-dev health`, `iempc gen3-gate`, `sudo-lines.txt`, the event flag; real device and channel names only in the ops repo's device config) → `.claude/rules/gen3.md`

## Always-apply rules

**Owner event signals.** The owner's signals are the only gate: never ask whether an event is running. Nothing is ever force-killed. The box serves the band at every event, and a reboot serves the band. "ide event" → `python3 scripts/iem-pc/iempc.py event`: it writes `~/.config/iemmixer/EVENT-NOW`, which freezes dev-time work, and leaves the box alone. "event skončil" → remove the flag.

**Predecessor boundary.** The repository `reaperiem` is deleted on GitHub; `~/devel/reaperiem` is the copy of its code that is left. Never change or delete it; read it at a pinned SHA.

**Site data (P6).** Never commit names, hosts, IPs, Dante channel numbers, real track names, PINs, keys or tokens. Real site values live only in the private `zbynekdrlik/iemmixer-ops` (credential strings not even there: only in `~/.config/iemmixer/` and the CI secret). Every clone installs the pre-push hook (gitleaks + private denylist + allowed commit identities); CI repeats all three.

**Dante.** Never change Dante subscriptions or any Dante device other than our own device on the box.

**Versions and releases.** One version for the workspace: `[workspace.package].version` in `Cargo.toml`, a release `X.Y.Z` (3.x is Gen 3; no `-dev` suffix). Every merge to main is a release: each dev→main PR bumps it first (patch for fixes, minor for features), and CI's `release` job tags `v<version>` and publishes the GitHub release once every main job is green (#111). `scripts/check_version.py` enforces consistency, dev > main and no pre-release on PRs to main.
