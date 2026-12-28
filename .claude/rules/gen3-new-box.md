---
paths:
  - "scripts/gen3/provision.sh"
  - "scripts/gen3/provision-root.sh"
  - "scripts/gen3/verify_box.py"
  - "scripts/gen3/install-dantesync.sh"
  - "scripts/gen3/install-dmdns.sh"
  - "scripts/gen3/dmdns.service"
  - "scripts/gen3/install-cloudflared.sh"
  - "scripts/gen3/deploy.sh"
  - "scripts/gen3/napi-priority"
  - "scripts/gen3/hardcut/**"
  - "scripts/gen3/test_hardcut.py"
---

# A Gen 3 box from zero (#72; the cookbook)

**One command:** `iempc gen3-new-box --host <admin@fresh> --bundle <gen3-bundle-<sha>> --sha <sha> [--iface <name>] [--from-backup <stamp>]` runs sections 2, 3, 5 and 6 in order; a rerun resumes. It needs sections 0 and 1 done by hand (the admin with a passwordless sudo rule of its own, which provision needs too) and `GEN3_DANTESYNC_CONFIG`, `GEN3_DANTESYNC_VERSION`, `GEN3_DANTESYNC_SHA256`, `GEN3_DMDNS_VERSION`, `GEN3_DMDNS_SHA256`, `GEN3_CLOUDFLARED_VERSION`, `GEN3_CLOUDFLARED_SHA256` in iempc's private env, beside the deploy's keys. `pump_cpu` and `io_cpu` of the device config must fit the new box first (section 4). It refuses GEN3_HOST. The result is a spare: its units stay disabled, and its device runs under the ops config's name plus `-spare` with a state file of its own (the serving name beside the serving box would be a second device on the band's network). A band data set comes from the running box, or from `--from-backup` when that box no longer answers.

**Off-box copy:** `iempc gen3-backup` (the stack keeps running) writes `~/.config/iemmixer/box-backup/<stamp>/` (0700; band.zip, manifest.json, pepper, 0600). It keeps the newest 30 stamps (`KEEP_BACKUPS`) and deletes older ones; anything else in that folder stays. It holds the band's secrets and stays there: never in this repo, never in the ops repo. The box needs a deploy that carries `band_send.py`, and a provision for the rule of `systemd-creds decrypt`. **Older backups (#189):** one that 3.5.0 to 3.7.1 made holds the PINs twice; `iempc_gen3_data.unpack` leaves the older files out and it restores as any. One of a server before 3.5.0 (`pin_hashes.json` without `pins.json`) is refused before a box is touched: restore it with the checkout and a build of `v3.5.0`, start that once, then deploy the newer build.

**Drift:** `iempc gen3-drift` compares the box with this checkout: the units, the helpers, the sudo template provision left in its stage, the device config, the build (a commit after it that changes no crate is no drift), `verify_box.py`, the units that start at boot, the pinned dantesync, dmdns and cloudflared. Exit 1 names each difference.

**What it does not carry:** the Dante state file (`state.toml`, our RX subscriptions) stays behind on purpose: to keep them, copy it from the old box with the stack stopped, before the first start under the band's name.

**A spare takes the band over:** stop the old box if it still runs, set `GEN3_HOST` to the spare, run `iempc gen3-deploy` (it installs the ops device config and enables the units), put the tunnel's token into the box's credential by hand (the value only on stdin of `sudo -n systemd-creds encrypt --name=tunnel --with-key=auto - /etc/credstore.encrypted/iemmixer-tunnel`, then `chmod 0600`), `systemctl enable --now iem-tunnel`, then prove it (section 7).

Everything below was worked out on the first box (Intel N100, 4 cores, Realtek r8169, Ubuntu 26.04) in phases D–F; the details and numbers live in `.claude/rules/gen3.md` and on #72. Real names, addresses and the ops files' contents never enter this repo (P6): they are in `iemmixer-ops` and iempc's private env. Every step is dev time only (never while `EVENT-NOW` exists).

## 0. Hardware

- x86-64 with **at least 4 and at most 32 CPUs** (`nproc --all`): provisioning isolates the last three for the engine and refuses anything else.
- A wired NIC on the band's Dante network, its link up at 1 Gbit/s. The r8169 holds phase F's timing on the realtime kernel; an Intel i210/i225/i226 is the upgrade path only if a measurement shows the NIC is the limit (owner: buy nothing unless a measurement says so).
- No screen needed. The display GPU stays out of runtime suspend (provision's `display` step): the i915 driver polls a screenless box's outputs while its GPU is suspended, each poll wakes it, and that wake held the NIC's core for 0.4–2 ms (245–637 RX packets a flow late in 30 minutes, 2026-10-28). Kept awake, no poll runs (2026-11-10).

## 1. The operating system

- Ubuntu 26.04 server on the internal disk (the first box: a clean install from a USB stick; the stock HWE kernel is fine, provisioning adds the realtime one).
- The admin user with the dev box's SSH key, `sshd` enabled at boot, DHCP or a fixed address on the Dante subnet.
- Host name: the site's role-venue pattern (the owner rejected `devN`).
- Put the host into iempc's private env (`GEN3_HOST`, `GEN3_DANTE_IP`, `GEN3_DANTE_NAME`, ...) as the first box has it.

## 2. Time: dantesync

The program is dsync since v1.25.0 (releases `zbynekdrlik/dsync`, asset `dsync-linux-amd64`, nothing older installs); on this box its file, unit and config keep the name dantesync. `scripts/gen3/install-dantesync.sh --host <user@host> --version <vX.Y.Z> --sha256 <asset sha256> --config <ops follower config.json>`: the owner of the box's system clock, a follower only, `system.gm_allowlist` the audio network's subnet. Only the engine's in-process follower listens to PTP beside it (`CAP_NET_BIND_SERVICE` in `iem-engine.service`, dstack v0.6.23); nothing else may own time or PTP (provision refuses another PTP daemon and disables NTP).

The box's one Dante mDNS process is dstack's hub (#179, dstack#612): `scripts/gen3/install-dmdns.sh --host <user@host> --version <vX.Y.Z> --sha256 <asset sha256> --machine <machine.name of the dantesync config>`. A device without it runs its own mDNS and moves to the hub within 10 s of finding one (3.3.16, dstack 1.0.5; an older engine only at its next start), so no install needs an engine restart; `dmdns.service` counts as started once its port listens and the engine's unit starts after it, by order only, which spares the move at a boot. Read `curl <box>:8712/api/status`: `iem-engine` in `apps`, health `ok` (`verify_box.py`'s `mdns_hub`); for a minute after an engine start it is `warn` with `queries_refused`: the box's own mDNS cap (#127) drops part of the first lookups, the device asks again, and the flows are back all the same.

## 3. Provisioning, then one reboot

`scripts/gen3/provision.sh --host <user@host> --ntp-from <ops>/site/gen3-dantesync.json --band-roster <ops>/site/roster.toml` (stack stopped; `--band-roster` puts the band's ids into the sudo rule's `{member}` beside the test roster's: the live gate mints a band member's token). It does, idempotently, with a read-back and `verify_box.py` at the end:

- service user `iemmixer`, folders, state ownership, the PIN pepper credential (`systemd-creds`, never in clear);
- journald on disk; apt: kernel meta packages held, unattended upgrades masked; sleep masked; swap;
- dantesync as the only clock;
- **`realtime`:** `linux-image-realtime` (Ubuntu's PREEMPT_RT, in the normal archive) as grub's saved default, the generic kernel kept as a menu entry; the kernel command line isolates the last three CPUs, one each for the pump, RX and TX (`isolcpus=domain,managed_irq`, `nohz_full`, `rcu_nocbs`, `irqaffinity` on the rest); unbound kernel work off them (tmpfiles); `update-grub` again whenever `grub.cfg` lacks the line or the entry. Check `/etc/default/grub.d/*.cfg` sets neither key (it would win);
- **CPU 0 is shared by everything that is not audio** (the NIC, dantesync, the server, the tunnel, every login), and with all transmitters on it is only 30 to 45 % idle. A login fills it for up to a second, which froze the listen and the meters (#171). So the stack runs in `iem.slice` (`CPUWeight=1000`, installed by the deploy); a new unit or gate client that must keep going through a login names `Slice=iem.slice` too. The tunnel's unit comes from `install-cloudflared.sh`, which does not write the read-only root: run it before a deploy (whose persist copies every unit), then restart `iem-tunnel`. Judge the box with the FOH card's flow on: without it CPU 0 has room and the fault does not show.
- **`nic-standard`:** dstack's NIC standard (pinned by tag in `scripts/gen3/nic-standard.ref`, #148) on every wired NIC, up or down: **EEE off**, pause off, TSO/GSO off (the `low_latency` profile) and the chip's other values, each set only when it differs, at provision and at every boot (`iem-napi.service`); a new chip without an entry in the standard fails verify until dstack measures and adds it;
- **`napi`:** the Dante NIC's packet priority at every boot (`iem-napi.service`): threaded NAPI at SCHED_FIFO 60 on core 0, its interrupt on core 0 (it waits up to 20 s for the interface to be opened);
- **`napi` also shapes the Dante interface** (`iem-napi.service`): root `prio` with `tbf` 100 Mbit on the non-audio bands, PTP (UDP 319/320) in the unlimited band; audio goes past the qdisc through AF_PACKET (`CAP_NET_RAW` on the engine). Without it 300 kB of TCP from the box read 650 µs at a receiver and no counter of ours saw it. Read a receiver's Latency tab, not the box's counters;
- **`idle`:** C6, C8 and C10 off at every boot (a receiver read 490 µs against 240 µs with them on, no counter of ours sees it; the state numbers are the N100's);
- **`display`:** a udev rule keeping every PCI display device out of runtime suspend (`power/control` on), applied now and at every boot; the old poll-off tmpfiles file removed;
- `iem-dante.service` disabled at boot (the engine and the server are the deploy's to enable); the sudoers rule.

Then reboot once (`# airuleset:destructive-ok <reason>` on the command) and run verify again: every check 1, `realtime_running` 1 (`uname -r` ends `-realtime`, `/sys/devices/system/cpu/isolated` the last three CPUs).

## 3b. Hard power cuts (#155): read-only root, data partition

The box must survive any power cut, also one in the middle of a write (owner, 16.12: technicians switch sockets at events; a Companion shutdown is only an extra). provision.sh runs `scripts/gen3/hardcut/harden-root.sh` after provision-root.sh; it never reboots, its `reboot:` lines say when one is due, then provision runs again:

- **First run:** grub's `$iem_once` and `fsck.repair=yes` on the kernel line (`/etc/default/grub.d/99-iemmixer-hardcut.cfg`, `GRUB_RECORDFAIL_TIMEOUT=0`), then the split: `repart-hook`/`repart-premount` into the initramfs and grubenv `iem_once=iem.repart=24`. The next boot shrinks the root (the last partition) to 24 GiB and makes the rest `iem-data` (log `/run/iem-repart.log`; any refused check boots unsplit).
- **Second run:** `/data` mounted; the state folders (the stack's, `/var/lib/iem-dante`, `/etc/dantesync` with its `drift.json`, `/var/lib/fleetbackup`, `/etc/remoteos-mcp`, `/opt/remoteos-mcp-venvs`, `/var/log/journal`) copied once to `/data/<name>` and bound over their paths in fstab; swap moves to `/data/swapfile` as `data-swapfile.swap` (overlayroot comments out every swap file of fstab: the fleet's swap rule holds through the unit); overlayroot `tmpfs:swap=1,recurse=0`, `/boot/efi` ro, `iem-root` and `iem-root-once.service`. The reboot after it runs protected: verify's `root_protected` 1.
- **What survives a boot:** only `/data` and what `iem-root persist` copied. deploy.sh runs `sudo -n /usr/local/sbin/iem-root persist /opt/iemmixer /etc/iemmixer /etc/systemd/system` after health reads healthy (each file and link synced beside its target, renamed over it; nothing deleted), so a build that never got healthy is gone at the next boot. install-dantesync.sh does the same for dantesync's binary, unit and enable link, install-dmdns.sh for the mDNS hub's; a roll by dsync itself does not: iemmixer runs that persist after dsync's lock read (dstack#602). Everything else written on the box (apt, `/etc` by hand, an admin's home) is gone at the next boot.
- **Changing the system:** `sudo iem-root maint`, reboot: that one boot is writable (grub's `overlayroot=disabled`, cleared at that boot), provision or apt there, reboot again. provision-root.sh and harden-root.sh refuse to run on the overlay. `iem-root status` says `protected` or `writable`.
- **What the real box taught (3.3.2, after the VM passed):** the box boots its saved entry from grub's "Advanced options" submenu, and a submenu sees only exported variables: `/etc/grub.d/01_iem_once` exports `iem_once`, and `step_grub` refuses a menu without `export iem_once` after `load_env` (unexported, the split never ran). The initramfs's busybox has no `head` (`sed -n 1p`; the plan's test runs on the initramfs's own tool set). `grub2-common.service` and `grub-initrd-fallback.service` write grubenv and fail on the overlay: drop-ins skip them while `/media/root-ro` is mounted. `grub-editenv list` fails under the overlay root ("failed to get canonical path of `overlayroot'"): read `grub-editenv /media/root-ro/boot/grub/grubenv list` (verify does). Files copied to the box before a maint boot are gone after it: copy after.
- **Proven in a VM** (Ubuntu 26.04, initramfs-tools, `kill -9` of qemu during synced writes into `/var/lib/iemmixer` and during `iem-root persist`): every boot came up protected, no ext4 error, the last synced value kept, a cut mid-persist left the old file and one `*.iem-root-new` beside it (the next persist replaces it). The box's proof is real socket cuts (section 7's BIOS line).

## 4. The device config (ops)

Copy the shape of `iemmixer-ops/site/gen3-device.toml`: the device name, RX/TX channel names, and the timing proven on the first box (build 3b18f30: `soak/gen3` 2 h with 19 listen gaps counted, `hil/gen3` and `live/gen3` green; numbers on #72, 2026-10-29):

```
latency_ns = 250000      # P: the RX playout (0.25 ms, 24 samples; the stage's worst packet 13 late)
block = 16               # B (167 us); W must be at least the block
work_margin = 16         # W in samples (the longest block 88 us)
tx_latency_ns = 250000   # what our TX advertises: receivers play us at it (the IEM card's 0.25 ms)
tx_margin_ns = 30000     # a packet leaves 30 us after its last sample
tx_fpp_max = 8           # the most frames a receiver may ask per packet
arc_rx_fpp = 4           # frames per packet asked of the stage devices (ARC-resolved): 16 left P at 36
pump_cpu = <N-1>         # N = nproc --all: the three CPUs provisioning isolated
io_cpu = <N-2>           # TX
tx_priority = 61         # above the NAPI thread's 60 (#177)
rx_cpu = <N-3>           # RX, never with TX or on a housekeeping CPU (#167)
```

D = B + P + W = 16 + 24 + 16 = 56 samples; mic to ear with the rack's 24 is 80 samples, 0.83 ms at 96 kHz (phase F's 32 + 36 + 48 was 140, 1.46 ms).

- `sample_rate` must be there (96000): the latency guard's budget is 1 ms at it, and deploy.sh refuses a config without it (#122).
- `pump_cpu`, `io_cpu` and `rx_cpu` must be exactly the three isolated CPUs, one each, or the engine runs on housekeeping cores and the timing breaks.
- The config refuses `tx_latency_ns` shorter than `tx_fpp_max` frames + `tx_margin_ns` + 50 µs.
- `block` is 16 or 32 (left out: 32); 16 halves B (167 µs a block) and lets `work_margin` go down to 16, a W below the block is refused. Back to 32 is a config change and a restart, no build; a build before `block` refuses a config that has it.
- `rx_fpp_override = { "<tx device>" = 8 }` (dstack 0.6.331, #175) asks one transmitter for its own frames per packet, 2 to 32, in place of `arc_rx_fpp`: for a card that drops single packets at 4 while its `playout_override` leaves room. A value above that playout is refused at the config check; a transmitter that refuses it gets its record's size (read `fpp` of its flow in `ctl status`). The key goes by the device name, so a rename needs the new one here too. A build before 3.3.11 refuses a config that has it: `--back` to such a build needs the key out first.
- `tx_priority = 61` (dstack 0.6.333, #177): the TX thread takes the NIC's transmit lock itself, and a holder on CPU 0 is lifted only to the TX thread's priority; below the NAPI thread's 60 (`napi-priority`) a send waited up to 4.3 ms whenever ssh or the page sent, above it 26 µs. Keep it above that 60 when either changes, and at most the units' `LimitRTPRIO`. Read the engine's start line `runs SCHED_FIFO thread="TX thread" priority=61`. A build before 3.3.12 refuses a config that has the key: `--back` to such a build needs it out first.
- On different hardware, prove the timing again before the band hears it (section 7): the values are measured, not universal.

## 5. Deploy

`scripts/gen3/deploy.sh --host <user@host> --bundle <CI's gen3-bundle-<sha>> --sha <sha> --config <ops device config> --iface <Dante NIC> --new-box --start engine`, plus `--site-file <ops site.toml> --roster-file <ops roster.toml>` for the band, or `--pins` for the synthetic test band. The checkout must be exactly `<sha>`, clean. Two slots; `--back` returns to the other.

The box that serves the band: `iempc gen3-deploy --bundle <gen3-bundle-<sha>> --sha <sha>` (`.claude/rules/gen3.md`). Without `--new-box`, deploy.sh needs the band's site and roster and enables the units.

A provision needs a short stop on the box that serves: it refuses a running `iem-engine` or `iem-server`. Stop both, run it, start both; its `stack` step leaves them enabled (it disables only the retired `iem-dante.service`), so a reboot still serves the band and no deploy has to follow. A change to `sudo-lines.txt` reaches the box only this way.

## 6. The band's data and URL

- `iempc gen3-new-box` carries the band's files and the pepper from the running box or from a backup, read back by sha256.
- `scripts/gen3/install-cloudflared.sh --host ... --version <X.Y.Z> --sha256 <deb sha256>`: the box's tunnel connector, installed and not enabled (the spare's takeover above does that).

## 7. Prove it (before the band)

A build the box serves is proven by the box's three gates, run from the dev box in dev time (each refused with `EVENT-NOW`). `deploy.sh`, so `iempc gen3-deploy` too, closes with one line naming them. Each posts a commit status on the box's build (its engine's `--version` SHA). Phase G's confirmation needs `soak/gen3`, `hil/gen3` and `live/gen3` all green on the build the box runs.

1. `iempc gen3-gate soak [--minutes 10|30|60|120]` (default 120), right after the deploy: `iem-soakclient` on the box beside the dev box's reads of `ctl status`, health and the stack's units. No HIL job and no engine restart. It proves the engine as it serves runs an event's length clean: the pump never late, missed, overrun or re-bootstrapped, the clock ready with no holdover or re-anchor, no late RX packet, no TX hole, the listen stream complete with no gap and no reconnect (#88). Status `soak/gen3`.
2. `iempc gen3-gate hil`, at least ten minutes after the deploy's start. A HIL job (the engine restarted with `--test-signal --fault-injection`): the builds, health, the RX flows back, the D5(b) loop through our own device, one -30 dBFS burst on the spare outputs then silence, the alarm path's reach, then the panic (the engine's own injected RT fault, systemd's one restart, healthy again, the alarm unit not started), then the job's end. Three engine starts. Status `hil/gen3`.
3. `iempc gen3-gate live`, at least ten minutes after the HIL gate ended (its three starts span its run, its end's restart the last). The live E2E specs in a real browser through the band's public URL, a 30 s burst every 60 s, the client-error marker, the push count. Two engine starts. Status `live/gen3`.

The waits are the engine's restart budget: the unit starts it at most three times in ten minutes (`StartLimitBurst=3`), and the gates keep their own starts and `iempc gen3-deploy`'s in iempc's `gen3-gate.json` and refuse a run that would pass it, naming the seconds to wait (a deploy.sh run by hand is not counted). During a burst every in-ear is silent (every mix TX is written as zero), so the HIL and live gates are dev time only. Their rules: `.claude/rules/gen3.md`, the box's HIL, live and soak gates.

Besides the gates, on new hardware or after a timing change:

- `scripts/gen3/live_guard.py --rate 96000 --seconds <n>` as a background task for the whole session.
- 30 minutes with the stage on, reading `ctl status` each second: expect late / missed / overruns 0, the longest block well under one block's time (167 µs at block 16: 88 µs on the N100), every RX flow's worst `lateness` under P (13 against 24 at `arc_rx_fpp` 4).
- How to measure each part (RX lateness, block time, a receiver's flow latency through its ARC 0x3200, our TX send spread with `tcpdump -p --time-stamp-precision=nano`, never without `-p`): `.claude/rules/gen3.md`, "Measuring latency on the box".

**Reboot and sudden loss (#72).** After the three gates: `iempc gen3-gate reboot`, then `iempc gen3-gate reset` (magic SysRq `b` under 20 Hz level writes, no sync). Each restarts the box for real and fails on a late or wide clock, our TX late after the clock is ready (`tx_late`, a 300 s watch), a failed unit, a filesystem error, a lost state, a changed file. The first boot of a new box has no `/etc/dantesync/drift.json`: run dantesync locked for 10 minutes first (it saves every 10 minutes), else `phase` fails with about -700 us until dsync#146.

**The BIOS must power the box up by itself** after a power cut (the setting's name differs by board; look for restore on AC power, Power On). Set it before the box serves: a box that stays off is an event without in-ears. Software cannot read it, so a real power cut proves it.

**Real power cuts (#155):** `iempc gen3-gate powercut` is the reset gate's writes and checks with the box's socket switched off for 10 s and on again through `GEN3_POWER_OFF_URL` / `GEN3_POWER_ON_URL` of iempc's private env (the site's switch keys, never in this repo); the ON press is retried, and the box must boot by itself. Status `powercut/gen3`. The serving box sits on the stage rack's switched socket (owner 16.12.2026), so a cut also powers the stage devices off: the gate's RX wait covers their boot.

## Gotchas that cost time once

- At most two `iem-engine` restarts in ten minutes: a third hits the start limit and runs the alarm unit (which notifies people only while the box serves the band). `reset-failed` before a deliberate start resets that count, as deploy.sh and the gates do; the gates' own budget still waits ten minutes between runs (section 7).
- Measure with the stage devices on: otherwise those flows come from other devices and P is judged on the wrong sources.
- Dante receivers play our flows at our advertised latency, never their own lower setting: a 1 ms `latency_ns` used for TX cost 0.75 ms at the rack.
- The display poll cannot be tested by setting `drm_kms_helper.poll` back to Y at runtime (it does not re-arm); test it with a boot. With the GPU kept awake it never runs: `power/control` `on` and `runtime_suspended_time` 0 on the GPU's PCI device after a boot show the rule took. `/usr/bin/rtla` is a wrapper that finds no rtla for the realtime kernel: run `/usr/lib/linux-tools-<version>/rtla`.
- systemd gives `MONITOR_*` only to ExecStartPre=/ExecStart=, never to ExecCondition=.
- `iem-dante-dev health` stays degraded (`restarted`) after any automatic restart of a unit until its next deliberate start (`reset-failed` and `restart`, or a deploy): a check right after a crash or a panic reads degraded, not failed.
- A timing key changed on the box by hand is checked against `device.rs`'s bounds first: a device config the engine cannot load keeps it down (exit 2, no restart) and the alarm notifies people (2026-10-28 22:26: `work_margin = 24` with the block at 32, 3 min 41 s down). Keep the previous config and put it back at once when the engine is not healthy within seconds.
- `tcpdump` on the Dante NIC only with `-p`: entering promiscuous mode on the r8169 stalled RX once for ~2.7 ms, every flow late at the same moment (2026-10-28: 63 packets at fpp 4, 17 at fpp 16; the kernel's "entered promiscuous mode" line); with `-p` the capture added no late packet.
- dantesync steps the box's date by +1.6 s at 03:00 every day (the fleet's coordinated step): the engine holds its clock ~5.6 s around it (`holdover`, then back) with no pump fault, but a soak spanning 03:00 counts that holdover and fails. Run the gates outside it (#72, 2026-10-29).
- The soak's listen `gaps` (#88): on build 3b18f30 they came with the dev box's ssh reads beside it (more reads, more gaps; the in-ear path untouched). On 3ef3e6ce, 30 min at three times the gate's reads had none (2026-11-08). The gate fails any listen gap; a run with a gap is a failure.
