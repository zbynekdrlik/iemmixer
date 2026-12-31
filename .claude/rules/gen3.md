---
paths:
  - "crates/iem-dante-dev/**"
  - "scripts/gen3/**"
  - "scripts/iem-pc/iempc_gen3.py"
  - "scripts/iem-pc/iempc_gen3_gate.py"
  - "scripts/iem-pc/test_iempc_gen3_gate.py"
  - "scripts/iem-pc/iempc_gen3_live.py"
  - "scripts/iem-pc/test_iempc_gen3_live.py"
  - "scripts/iem-pc/iempc_gen3_soak.py"
  - "scripts/iem-pc/test_iempc_gen3_soak.py"
  - "scripts/iem-pc/gen3_soak_judge.py"
  - "scripts/iem-pc/test_gen3_soak_judge.py"
  - "config/test-dante-device.toml"
  - "crates/iem-engine/src/dante.rs"
  - "crates/iem-engine/src/dante/**"
  - "crates/iem-engine/src/supervise.rs"
  - "crates/iem-engine/src/supervise/**"
  - "crates/iem-engine/src/control/tests/supervise.rs"
  - "crates/iem-engine/tests/common/dante.rs"
  - "crates/iem-engine/tests/dante_loopback.rs"
---

# Gen 3: our own Dante device and the engine on Linux (#72; design `docs/superpowers/specs/2026-10-24-gen3-linux-dante-design.md`)

The full text of this rule is in `.claude/rules-reference/gen3.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 5: **The crate.** `iem-dante` is GPL-3.0-or-later (parts adapted from teodly/inferno at `9767558`; each adapted file names its origin in its…
- 6: ARC (`arc.rs`, inferno's `arc_server.rs` and `proto_arc.rs`).
- 27: The gap guard (`arc/gaps.rs`).
- 28: Info and heartbeat (`info.rs`, inferno's `info_mcast_server.rs`).
- 29: **The daemon.** `iem-dante-dev --config <path> (--iface <name> | --ip <IPv4>) [--control <socket path>]`, `--version` (`iem-dante-dev…
- 30: The running audio side (`daemon/media.rs`).
- 31: The control socket (`ctl.rs`).
- 32: Reading `ctl status`'s `rx` list:
- 33: **Logs** name counts, ports, opcodes and channel numbers, never a device or channel name, an address or a MAC (our own lines). dstack's own…
- 34: **The service.** `scripts/gen3/iem-dante.service`: `/opt/iemmixer/bin/iem-dante-dev --config /etc/iemmixer/dante-device.toml --iface…
- 35: The stack's units (phase C).
- 36: The service user and the alarm (phase D).
- 37: The CI build: the Gen 3 bundle (phase C).
- 38: **Deploy** (dev time, from the dev box; phases C and D: two slots, attested, from one commit): `scripts/gen3/deploy.sh --host <user@host>…
- 39: `iempc gen3-deploy` (#72, #86; `scripts/iem-pc/iempc_gen3_deploy.py`).
- 40: The box's clock (phase B).
- 41: RX lateness: channel vs flow (dstack v0.6.44, #72); resend on request (dstack v0.6.313, #165).
- 42: Flow control on UDP 4455 and our TX flows (phase B; `flows/control.rs`, `flows/server.rs`, `media/tx.rs`, inferno's `flows_control.rs`…
- 43: Our RX (phase B; `device.rs` subscriptions, `subscribe.rs`, `subscribe/resolve.rs`, `flows/client.rs`, `media/rx.rs`, inferno's…
- 44: Resolving through ARC (phase B; `arc/client.rs`, `subscribe/directory.rs`, ours: inferno resolves through `_netaudio-chan` only).
- 45: The engine's pump (phase C; `stream.rs`, ours).
- 46: The device as a library (phase C; `host.rs`, Linux only, ours).
- 47: The engine hosts the device (phase C; `crates/iem-engine/src/dante.rs`, the engine's side in `.claude/rules/engine.md`).
- 48: The supervisor client (phase H; `crates/iem-engine/src/supervise.rs`).
- 49: The box's HIL gate (phase H; `scripts/iem-pc/iempc_gen3_gate.py`, the call site in iempc.py).
- 50: The box's live gate (phase H; `scripts/iem-pc/iempc_gen3_live.py`, its call site `iempc_gen3_gate.run`).
- 51: The box's soak gate (phase H; `scripts/iem-pc/iempc_gen3_soak.py`, its call site `iempc_gen3_gate.run`).
- 52: The box's reboot and reset gates (#72, `scripts/iem-pc/iempc_gen3_reboot.py`, its call site `iempc_gen3_gate.run`).
- 53: The mic-to-ear latency guard (#122; `scripts/iem-pc/gen3_latency.py`, `iempc_gen3_gate.latency`).
- 54: The box's gates on a build (phase H; `.claude/rules/gen3-new-box.md` section 7).
- 55: Run `iempc gen3-gate` from a worktree at the deployed build's SHA
- 56: A release's soak gate is `iempc gen3-gate soak --minutes 10`
- 57: The live guard (phase B; `scripts/gen3/live_guard.py`).
- 58: Phase B on the band's network (Live 1–3, #72 2026-10-26; the numbers are on #72).
- 63: Phase C on the box (Live 1–3, #72 2026-10-26; the numbers are on #72).
- 68: Measuring latency on the box (phase F, #72 2026-10-28).
- 69: The receivers of our TX (#72, the gate item of comment 6547006064; `crates/iem-dante-dev/src/receivers.rs`…
- 70: The packets' judge (phase D; `media/rx.rs`, `ctl.rs`, `info.rs`, `live_guard.py`).
- 71: Health (phase D; `crates/iem-dante-dev/src/health.rs`, iemmixer's own since dstack v0.2.0, #72 2026-10-30: the stack keeps `Clock`, `Pump`…
- 72: Provision and verify (phase D).
- 73: The band's tunnel connector on the box (phase E, #72).
- 74: A site file the build refuses.
- 75: **The event flag.** `iempc event` (`iempc_event.py`) writes `~/.config/iemmixer/EVENT-NOW` and nothing else: the box keeps serving, nothing…
- 76: **`[guard] hil_tx`** is HIL's spare outputs, never a channel a band member hears: the only key of `[guard]` anything reads, the table keeps…
- 77: A roster reaches the box only through a deploy:
- 78: `check-site` before the stop:
- 79: A renamed TX channel drops its receivers:
- 80: **P6.** The device's test name and its channel names live only in the ops repository's device config…
- 81: **Dante rule.** Our device only: the tool never sends a command that changes another Dante device; reads of other devices (mDNS browsing…
- 82: Gates need the stage rack on (#115, 2026-11-12).
- 83: A roster-only change (a lineup's sets, inputs, leaders) goes to the box with `iempc gen3-roster`, never a deploy: no engine restart, so the…

<!-- rules-split 13ee1b6d a4e743e6 215f7a55 cf893965 53cec071 2bc9c043 f7ae21ff 7e188f2d b59c8060 c3d980d6 446239c5 e855fb97 -->

## Newest sections, in full

- **The band's tunnel connector on the box (phase E, #72).** `scripts/gen3/install-cloudflared.sh --host <user@host> --version <X.Y.Z> --sha256 <the release .deb's sha256>` (dev time, from the dev box; 2026.2.0 was current when it was written and has `tunnel run --token-file`): the pinned release's `cloudflared-linux-amd64.deb` from cloudflared's GitHub releases (no "v" in its tags; `$CLOUDFLARED_RELEASE_BASE` the test seam; no apt source added to the box), its sha256 checked on the dev box before anything is sent and again staged on the box; refused with nothing changed while `EVENT-NOW` exists (at the start and right before the install); then from `~/.cache/cloudflared-install` (overwritten, never deleted) `sudo -n dpkg -i` (the binary `/usr/bin/cloudflared`; its postinst starts nothing), `apt-mark hold cloudflared`, `install -D -m 0644` of `scripts/gen3/iem-tunnel.service` to `/etc/systemd/system/iem-tunnel.service`, `systemctl daemon-reload` (its three `sudo-lines.txt` lines; daemon-reload is deploy's); **never `enable` or `start`**; read back `cloudflared --version`, `apt-mark showhold` and the installed unit's sha256. **`iem-tunnel.service`:** `DynamicUser=yes`; `Type=notify`, `TimeoutStartSec=15` (cloudflared's own unit's: ready at its first registered edge connection); `ExecStart=/usr/bin/cloudflared tunnel --no-autoupdate --protocol http2 --metrics 127.0.0.1:20241 run --token-file %d/tunnel` (`tunnel-watchdog.md`); the token only as the systemd credential `LoadCredentialEncrypted=tunnel:/etc/credstore.encrypted/iemmixer-tunnel`, made on the box by a later tool as the pepper is (never in clear on disk, on a command line or in the environment); the stack's restart backoff with no start limit (`StartLimitIntervalSec=0`: it keeps trying) and no alarm; `TimeoutStopSec=45` (cloudflared's grace period is up to 30 s), `SendSIGKILL=no` (I8); no capability, the stack's hardening; `[Install]` for a later enable. **One connector of the band's tunnel serves at a time** (two share the tunnel's traffic): a takeover starts the new one first and stops the old one only once the new one is connected (the box's unit is Type=notify), so the URL never has none; a few seconds with two are accepted. Tests: `scripts/gen3/test_install_cloudflared.py` (a stand-in ssh and scp playing the box with dpkg and apt-mark, a `file://` release: the exact remote commands, nothing enabled or started, its four `sudo -n` lines in the template, each refusal and read-back failure; `TunnelUnitTests` on the unit's keys); `systemd-analyze verify` is clean on it (by hand, a scratch root with a `/usr/bin/cloudflared` stub).
- **A site file the build refuses.** `Config` refuses unknown keys, so a key this build no longer knows would stop the server after the stack was stopped: deploy.sh runs the new slot's `iem-server check-site` and `iem-engine check-site` over the staged site before the stop, a `--back`'s slot too (no sudo, read only). `toml`'s own error text quotes the file's line and a wrongly typed value, so `parse_error` (the server's and the engine's) reports the line number and the message with quoted values blanked. A validity problem (`ConfigError::Invalid`, a `SiteError`) names ids.
- **`--back` across 3.4.0 needs the copy of the data first** when you come forward again, or volumes with a pan are lowered twice (`.claude/rules/engine.md`, "Volumes name their pan law").
- **The event flag.** `iempc event` (`iempc_event.py`) writes `~/.config/iemmixer/EVENT-NOW` and nothing else: the box keeps serving, nothing is stopped or started. The flag only freezes dev time: every command that changes something refuses while it exists (`Spec.dev_time`) and every wait sees a new flag within 2 s; a flag that cannot be written is a warning, never a stop. A reboot of the box serves the band: the units are enabled.
- **`[guard] hil_tx`** is HIL's spare outputs, never a channel a band member hears: the only key of `[guard]` anything reads, the table keeps its name. `iem-engine check-site` refuses a mix's TX, channel 0, a repeat, or more than 8 (`.claude/rules/engine.md`); `gen3-gate` reads it from the installed site.
- **A roster reaches the box only through a deploy:** `deploy.sh --roster-file` (`iempc gen3-deploy`, `GEN3_ROSTER_FILE`) installs it as `/var/lib/iemmixer/site/roster.toml`, the service user's. The running server polls that file every 2 s and applies a valid change (`.claude/rules/server-engine.md`, roster reload; `roster.status.json` says what became of it). `iem-server roster check` is the read-only check, its `removes` the people a roster would delete: their PIN, photo and files go once it applies, nothing kept. deploy.sh does not run it.
- **`check-site` before the stop:** deploy.sh runs the new slot's `iem-server check-site` and `iem-engine check-site` over the staged site (read only, no sudo): a site the new build refuses stops the deploy with the stack still serving.
- **A renamed TX channel drops its receivers:** Dante subscribes an RX to a TX by the channel's name, so the owner remakes those subscriptions in Dante Controller. An RX rename keeps its own subscription. From dstack 1.5.3 a channel name changed in the device config wins at the next start (before, it was ignored), over a name given in Dante Controller too; the names given there stay while the config keeps its own.
- **P6.** The device's test name and its channel names live only in the ops repository's device config (`iemmixer-ops/site/gen3-device.toml`), the fleet's NTP master and the audio grandmaster only in its dantesync config (`iemmixer-ops/site/gen3-dantesync.json`), the box's address and user only in the private env and the deploy's arguments; the stack's test PINs (`GEN3_ENGINEER_PIN`, `GEN3_MEMBER_PIN`) and `GEN3_UI_URL` only in the private env. A `--new-box --pins` deploy runs the public synthetic test band (`config/test-site.toml`, `config/test-roster.toml`); the box that serves has the band's site and roster from the ops repository. This repository holds the synthetic `config/test-dante-device.toml` (`test-device`, `RX 1`…`RX 32`, `TX 1`…`TX 16`) and synthetic addresses in tests (`10.0.0.10`, locally administered MACs `02:00:00:00:00:0a` / `…:01`); a captured packet goes into a test only with its MAC replaced.
- **Dante rule.** Our device only: the tool never sends a command that changes another Dante device; reads of other devices (mDNS browsing, ARC reads) are allowed (CLAUDE.md, Dante).
- **Gates need the stage rack on (#115, 2026-11-12).** Most required RX channels come from the stage rack, not from the FOH PC: with the rack off, `gen3-gate` refuses ("required RX channels not receiving", 11 not Receiving). That is the owner's physical step (`needs-owner-action`), never a dasio/FOH wait. A soak started a few minutes after the rack's flows come up can catch one upstream gap (`dstack::media::late` with `socket_drops=0`, every flow from one transmitter at once): read the journal for that window, then rerun the soak once; a second failure is real.
- A roster-only change (a lineup's sets, inputs, leaders) goes to the box with `iempc gen3-roster`, never a deploy: no engine restart, so the receivers' flows stay up (26.11: a deploy's restart left a receiver's flow slot empty, dstack#504). It fails, naming the problems, when the server refused the roster (its `roster.status.json`), and when a receiver of our live flows subscribes a TX channel of ours that no live flow carries. `gen3-deploy` runs the same two reads after deploy.sh. A lineup leader's set needs `peers` in the site's `[[engine.mixes]]` (F30), or the roster is refused.
- **The stage rack can skip packets of one flow of ours, steadily (#195, 27.12.2026: 15 % for 48 minutes, a slot in every 16 frames), when another receiver of it comes.** Missing at our NIC with `socket_drops=0`, and the box hangs on the rack's own second port, so no switch is involved. New flow requests end it (an engine restart outside an event); health names it `rx_losing`. The other receivers of the rack are not ours to touch.
