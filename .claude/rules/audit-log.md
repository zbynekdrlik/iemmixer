---
paths:
  - "crates/iem-server/src/audit*"
  - "crates/iem-server/src/audit/**"
  - "crates/iem-server/src/lib.rs"
  - "crates/iem-server/src/mixer_ws.rs"
  - "crates/iem-server/src/preset_routes.rs"
  - "crates/iem-server/src/snapshot_routes.rs"
  - "crates/iem-server/src/backup_routes.rs"
  - "crates/iem-server/src/lineup_routes.rs"
  - "crates/iem-server/src/roster_watch.rs"
  - "crates/iem-server/src/auth.rs"
---

# Audit log of mix changes (#153)

- **Who changed which mix setting, when, with which login, from which device.** `audit.rs` (Actor, Device, the cookie, `GET /api/audit`), `audit/fields.rs` (control names, values, the import diff), `audit/recorder.rs` (coalescing), `audit/store.rs` (files, retention, cap, query). Tests: `audit/tests.rs` (unit + `live` against the real engine), `auth/login_tests.rs::a_successful_login_is_audited_with_its_device`, `lineup_routes/tests.rs::the_switch_answers_by_its_outcome`.
- **Every mix-changing path passes an `audit::Actor`.** `AppState::apply(page, cmds, origin, actor)` requires one: the mixer socket (`state.audit.ws_actor(session, viewer)`, the device registered at connect by `Audit::connected`, removed by `cleanup` → `AppState::audit_end`), the preset and history ramp (`apply_ramp(.., actor)`, `Via::Preset` / `Via::Snapshot`, one `Actor::http` per request so the five ramp steps coalesce), Mute All (`Via::MuteAll`). An `ImportState` is compared whole: `mirror.state.clone()` before, `AppState::audit_import(actor, &before)` after it applied (backup restore `Via::Restore`, the roster's import `Actor::server(.., Via::Roster)`). The band switch is one `lineup` entry (old → new lineup id), a successful login one `login` entry (`new` = the tile typed on). A new path that changes a mix adds its own `Via` and passes an actor; a new route that does it takes the `audit::Device` extractor.
- **Not recorded:** the solo clean-up 10 s after a person's last socket (`console::janitor_task`, the server's own transient reset, an info line), listen start/stop, limiter statistics resets. A command whose socket closes while it waits for the engine is not recorded (the worker task is aborted before its `apply` notes it).
- **Controls** use engine ids: `level/<mix>/<source>/{gain_db,pan,muted}`, `mix/<mix>/{volume_db,muted,eq,limiter_enabled,limit_db}`, `group/<mix>/<group>/{gain_db,muted,eq}`, `input/<input>/{trim_db,muted,processing,eq}`, `solo/<mix>`. Values are the engine's (dB, pan −1…1, an EQ as its JSON, a solo as its id list); a field the mirror does not hold is `null`. Each entry also has `page` (where the change came from), `person` (who wears the changed mix in the band that played, `SiteView::member_of_mix`), `lineup`, `via`, `sub`, `engineer`, `session`, `device`.
- **Coalescing:** per (actor context, control), first old and last new, written once the control was quiet for `recorder::QUIET` (1.5 s), at the session's end, at the server's stop (`start_server_until` → `audit_flush`), or when the engineer reads. A gesture back where it started is no entry; `Via::Restore`/`Via::Roster` entries and events (`Recorder::now`) are written as they are.
- **Storage:** `<config dir>/audit/YYYY-MM-DD.jsonl`, UTC days, `KEEP_DAYS` 90, `MAX_DAY_BYTES` 4 MiB (then one warn line a day, entries dropped). Written by a 250 ms tick (`audit::spawn`) through `spawn_blocking`; the engine (another process) and its RT thread are never touched. A line a power cut left unfinished is skipped and never swallows the next.
- **Device:** `addr` and `origin` (`lan`/`tunnel`) as `audit::client_addr` decides (`CF-Connecting-IP` only from this host, the login guard's rule, but the whole IPv6 address, not its /64), `network` (`local`/`remote`), `agent` (User-Agent, 200 chars), `id`: the `iemdev` cookie, 32 hex, `HttpOnly; SameSite=Lax; Max-Age` 400 days, set by the `audit::device_cookie` middleware on any response to a request without one (that request already carries it). A page framed by another site sends no cookie: its id is new per request.
- **Read:** `GET /api/audit?person=&control=&from=&to=&limit=` (engineer token, `routes::require_engineer`; a member 403): `person` matches `person` or `page`, `control` a substring, `from`/`to` Unix ms inclusive, newest first, `limit` 500 by default, 1…5000. On the box: `iem-soakclient token` mints an engineer token; or read the files.
- **P6:** addresses, browsers and real names live only in the box's files and journal, never in the repo, a ticket or a test (tests use documentation addresses).
