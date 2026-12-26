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
- **A control that is held or dragged also gets `data-gesture`**: `hold` (counts when the control has the class `active` as the finger leaves, so a new slider must use that class), `double-tap` (that, or a double tap that resets it), `press` (every press: Talk). The checker demands it where an element handles `pointerdown`, `touchstart` or `mousedown`.
- **A mixer page's events count by the login's cookie**; without one the server takes only the landing and login pages' events, and few of them a day (it is on the internet). `auth::log_out` waits for `usage::flushed()` before it ends the login; other code that leaves calls `usage::flush()`.
- An overlay whose click only closes a dialog is no control: its class goes into `NOT_CONTROLS` of the checker. Never give a container a `data-control`: every click inside it would count.
- **No person and no PIN in the log:** an id never holds a member, channel, preset or digit. All PIN digits are `pin-digit`. The login page is wstack's and its keys come without ids: `pages/login.rs` (`name_keys`) gives them, by what a reader calls each key.
- Keep an id when a control moves or is relabelled; its history hangs on it.
- **Before a UI change, read the data:** `GET /api/ui-usage?days=N` (the engineer; on the box `curl` with a pass of `iem-soakclient token` as the cookie `iemmixer`), or the files `<config dir>/ui-usage/YYYY-MM-DD.jsonl`. `check_ui_controls.py --list` minus the summary = the controls nobody used (the `tab-*` ids of the base categories and `pin-clear` are given at run time and not in the list).
- E2E: an automated browser records nothing; a spec that needs recording calls `asPerson` before the page loads (`e2e/tests/support/usage.ts`).
