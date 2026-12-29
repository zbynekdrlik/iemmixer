---
paths:
  - "crates/iem-ui/**/*.rs"
---

# Leptos `view!` macro gotchas (iem-ui)

## Never put a bare comparison inline in a `view!` attribute or `when=`

The `view!` macro tokenizes `>` / `>=` / `<` as tag boundaries. An inline comparison such as `<Show when=move || snapshots.get().len() >= 50>` does not fail to parse — it mis-tokenizes and surfaces as an unrelated `E0308 mismatched types` deep in the expansion (reaperiem#206, `snapshot_modal.rs`). Bind the predicate to a named closure first (`let at_limit = move || snapshots.get().len() >= MAX_SNAPSHOTS;`), then write `<Show when=at_limit>`. Same for `class:=`, `style:=` and any attribute expression with `<`, `>`, `>=`, `<=`.

## Signal writes after an await or in a JS callback use `try_*`

`scripts/check_disposal_safety.py` (the `integrity` CI job) rejects `.set()` / `.update()` inside `spawn_local` blocks and `Closure::wrap` callbacks — the component may already be disposed. Use `try_set` / `try_update`.

## Write `connected` before a view change that unmounts the mixer

Effects run after the turn, in the order they were woken. A write that unmounts a subtree (the notice's view takes the mixer's place, `<Show>` drops its children) followed in the same turn by a write the subtree reads (`connected`) wakes the subtree's render effects after the unmount was scheduled: they run on disposed locals (`is_fader_active`) and panic, "Tried to access a reactive value that has already been disposed", then "RefCell already borrowed" (#61 second review C1, CI run 39700306928). So write `connected` before the view (`pages/mixer/helpers.rs` `lineup_writes`, pinned by its test), and make no write that changes nothing: `try_set` notifies even when the value is the same. That order is what reactive_graph does (0.1.8, and 0.2.16 of Leptos 0.8: a closure's or `<Show>`'s old scope goes at once, only a route's at the end of the queue), not a documented guarantee, so the fader class closures also read their own `is_fader_active` with `try_get().unwrap_or(false)`: a closure that outlives its fader reads nothing instead of panicking. Re-check both whenever Leptos is upgraded; the 4003 E2E (`lineups.spec.ts`, `expectNotice`) catches a recurrence.

## What Leptos 0.8 does otherwise than 0.7 (#189)

- An event handler runs in its component's scope: a signal made in one lives until the component goes, no longer.
- `prop:value` reaches the element in a microtask of its own, after the effects of the turn.
- Navigating to the address that the router itself went to last adds nothing to the history.

## A control that a finger drags asks `Grip` (`components/grip.rs`, #190)

- **Never read `ev.touches().get(0)`:** it is the first finger on the whole glass. With two fingers on two faders the second fader went by the first finger, and jumped by the way between them when that one was lifted. `Grip` follows the finger that took the control, ignores a second one on it, and knows a swipe from a tap (two quick swipes over a fader were a double tap and took it to 0 dB). A slider with pointer events (`LimiterSlider`) asks its `pointer_*` calls. `changedTouches` may name fingers of another control too; `Grip` keeps those whose target is in the same `[data-control]`.
- **An interval ends in `on_cleanup`:** a tab opened while a double tap took a fader or pan home left its timer reading disposed signals, and that panic ended the whole page.
- **`touchcancel` ends a hold like `touchend`,** with the 150 ms timer: a timer that outlives its finger leaves the control `active` with nobody on it.
- **A drag against an end sets nothing.** The value may lie outside the control's way (an EQ gain of −40 dB on a slider from −12 dB), and the end is another value. A hold that moved nothing sends nothing at release either: the server switches a band on with any gain it gets (FG-2).
- **Two fingers never zoom the page (`no_zoom.rs`):** a phone may overrule `user-scalable=no` and `touch-action`, so the document cancels each further finger. A first finger that scrolls already makes moves that cannot be cancelled, therefore `touchstart` too. A touch handler calls `keep_from_browser`, never `prevent_default` itself (Chrome logs an error for a move that cannot be cancelled).
- **From `wstack-look`:** `PinPage` (the login page), `Fall` (the meters) and `Scale` (the EQ's ways). `look()` (called once in `lib.rs`, #199) brings the colours and the letters of every page as variables (`--accent`, `--panel`, `--ui`, `--mono` …): `style.css` names no tone that wstack has, and only what it has no name for stands on its `:root`. The look lies in the layer `ws`, so each rule of ours wins over it. `index.html`, `manifest.json` and the `rgba()` of the accent repeat its tones (the first two are there before the app): a new tone in wstack changes them too. Not its `finger`: that one has no hold of 150 ms, a double tap within 250 ms where ours has 500, a glide of its own and steps of 0.1 dB. Not `Setting` (0.1 dB) and not `Held`: the server does not answer the session that made a change, so nothing would ever let it go.
