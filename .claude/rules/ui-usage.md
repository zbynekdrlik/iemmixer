---
paths:
  - "crates/iem-ui/src/**"
  - "crates/iem-core/src/usage.rs"
  - "crates/iem-server/src/ui_usage*"
  - "crates/iem-server/src/ui_usage/**"
  - "scripts/check_ui_controls.py"
---

# UI usage log (#150)

- **A new control gets `data-control="<words-with-dashes>"`**, nothing else: `usage.rs` listens on the document. `scripts/check_ui_controls.py` (the `integrity` job) fails a control without one. A component that is a control takes the id as a required `control` prop (`Fader`, `EqSlider`, `ConfirmDialog`).
- **A control that is held and dragged also gets `data-gesture=""`**: it counts once per held press or double tap, never by click or change. Its activation delay is `iem_core::usage::HOLD_MS`.
- An overlay whose click only closes a dialog is no control: its class goes into `NOT_CONTROLS` of the checker. Never give a container a `data-control`: every click inside it would count.
- **No person and no PIN in the log:** an id never holds a member, channel, preset or digit. All PIN digits are `pin-digit`.
- Keep an id when a control moves or is relabelled; its history hangs on it.
- **Before a UI change, read the data:** `GET /api/ui-usage?days=N` (engineer token; on the box `iem-soakclient token` mints one), or the files `<config dir>/ui-usage/YYYY-MM-DD.jsonl`. `check_ui_controls.py --list` minus the summary = the controls nobody used (ids built at run time, `tab-*` and the dialogs' `*-confirm` / `*-cancel`, are not in the list).
- E2E: an automated browser records nothing; a spec that needs recording calls `asPerson` before the page loads (`e2e/tests/support/usage.ts`).
