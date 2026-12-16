"""`iempc gen3-gate hil` (#72 phase H): the Gen 3 box's own HIL gate, driven from the dev box over ssh on the box
that serves the band, its verdict posted as the commit status `hil/gen3` on the
box's build.

Dev time, locked, a box command (iempc's Spec: refused while EVENT-NOW
exists). The box has no guard: the dev box's flag is the event gate, and
"ide event" leaves the box running.

**The box's HIL job** (shared by the later `live` and `soak` gates:
`begin_job` / `end_job`). The engine's HIL mode is its `--test-signal` flag
(every mix TX written as zero during a burst, the sine only on the site's
`[guard] hil_tx` spare outputs, their D5(b) returns opened). The job is a
runtime drop-in, DROPIN in /run (gone at the next boot), whose `ExecStart=`
is reset and set to the installed unit's own line plus the job's flags
(`Job.flags`: TEST_FLAGS for the live gate; PANIC_FLAGS, `--fault-injection`
beside it, for this gate's panic check):
- begin: the drop-in written to the admin's stage over ssh's stdin, `sudo -n
  install` into place, read back byte for byte, `daemon-reload`,
  `reset-failed iem-engine`, `restart iem-engine`, then bounded waits for
  `iem-dante-dev health` healthy and for every RX channel that was Receiving
  before the restart to be Receiving again;
- end: `sudo -n rm -f` of the drop-in, `daemon-reload`, and, once the begin
  restarted the engine, `reset-failed` and `restart` again, the same waits,
  and the engine read back without spare outputs (the test flag off).
Every call is one line of scripts/gen3/sudo-lines.txt. An end always runs to
its end ("ignore": a flag never cuts a change of it); its waits are cut by a
flag. `deploy.sh` ends a job a dead run left before its own start; this
command ends one first too (with a restart only when the engine still runs
with its spare outputs).

**The restart budget** (I8; the unit's `StartLimitBurst` starts within
`StartLimitIntervalSec`, read from the installed unit). systemd's counter is
reset (`reset-failed`) before each deliberate start, so a job never meets the
unit's own limit; on top of that, every engine start this command asks for is
kept in iempc's state (`gen3-gate.json`, wall-clock times; `iempc
gen3-deploy` keeps its own there too, `note_starts`)
and a plan whose
starts, with those of the unit's last interval, would pass the burst is
refused before anything changes (a left job's end counts one; this run
three: the begin, the panic's restart and the end; the live gate's two). The
engine's automatic restarts during a run (its `NRestarts`) are added and fail
the verdict, but for the panic's one, which is the panic check's.

**Before any change** (each a refusal, nothing changed): `GEN3_HOST`,
`GEN3_DANTE_IP` and `GEN3_DEVICE_CONFIG` in the private env; a job left over (`test -e` of the
drop-in); no other drop-in on the engine's unit (`DropInPaths`); the
installed unit's ExecStart of the expected shape and its start limit; the
installed device config's RX and TX counts and the installed site's `[guard]
hil_tx` (read as the service user, numbers kept, nothing of either printed:
the preflight), every spare output within the device's TX count and its
D5(b) return within the RX count (else `--test-signal` exits 3 and the unit
stays down with an alarm), and `iem-engine check-site` of that site exit 0
(hil_tx against the topology, else exit 2); the box healthy; our device's RX
table and the first spare output's TX name read over ARC by
`GEN3_DANTE_IP` (gen3_arc), and its name the ops device config's (any case:
the loop never writes another device's subscription); a left job's end (its engine status unreadable: refused, the
drop-in kept); the budget.

**The checks**, in the job: health healthy and the RX flows back;
the engine's spare outputs open (`supervise status`); versions (the
engine's `--version`, the device's `--version` and the server's
`/api/version` `git_hash` on the box, one SHA); the D5(b) loop (our spare
return self-subscribed to our own first spare output over ARC 0x3010 unless
it already is, waited Receiving); one burst (`supervise test-signal mic1 -30
10`, the flag checked first; `supervise status` polled until the spare
outputs carried it and a later status shows them silent, within
BURST_LIMIT_S): every spare output's loudest peak at -30 dBFS within 0.5 dB,
the last status silent, `loopback_samples` above 0; the loop's computed
round trip (`loop_expected`, one `ctl status` read before our own loop is
put back: D plus the delay of the RX flow carrying the return, gen3_latency's
helpers) read and the measured one within LOOP_TOLERANCE_SAMPLES of it; the
return's subscription put back as it was (or none) and read back; the alarm path's
count (`iem-server notify --count alarm` as the service user, at least one
device; never a notice) and the engine enabled at boot (the alarm unit's
gate); no automatic restart so far; then, only while the engine is healthy,
its RX flows back, its spare outputs open and it never restarted by itself
(else `panic` reads skipped: the gate fails on that other word), the panic
(`panic`:
the engine's own injected RT fault, `supervise inject-fault` once the flag
is checked; systemd's own restart: within PANIC_WAIT_S the engine active as
a new process with `NRestarts` exactly one higher, healthy, the RX flows
back, the alarm unit not started (RestartMode=direct: a restart never runs
it), the faulted process's panic in the engine's journal). Then the job's
end.

**The verdict:** one line `{"gen3_gate": {"hil": {...}}}`, numbers and the
fixed words of FAILURES only (no name, address, channel number or build
hash), then the commit status `hil/gen3` on the engine's build SHA through
`gh api repos/<repo>/statuses/<sha>` (success or failure, a fixed
description naming the failed checks' words). Exit 0 only when it passes,
the job ended and the status was posted.

**A flag mid-run:** the burst is stopped (`supervise stop-test-signal`), the
return's subscription put back, no fault injected, the job ended without its
waits, and the event path runs (EventNow: iempc main). No verdict and no
status then.

P6: GEN3_HOST, GEN3_DANTE_IP, the device's and its channels' names, the
spare outputs' numbers and the site never reach stdout or stderr; a box call
ssh itself failed (exit 255, its stderr names the host) is quoted as fixed
words (`box_error`).

`iempc gen3-gate live` is iempc_gen3_live.py: it builds on this
module (the preflight without the ARC reads, the job, the budget, the status
post) and `run` passes the call on to it. `iempc gen3-gate soak [--minutes
N] [--restart-clock]` is iempc_gen3_soak.py: no HIL job (a left one is
ended first), the Box, the status post; `--minutes` and `--restart-clock`
are the soak's only.

iempc.py passes itself in (`ip`), so this module never imports it (#36)."""
from __future__ import annotations

import json
import math
import re
import struct
import sys
import time
import tomllib
from dataclasses import dataclass, field

import gen3_arc
import gen3_latency
import iempc_gen3 as g3

WORDS = g3.Words("gen3-gate")
CONTEXT = "hil/gen3"
# The HIL job: a runtime drop-in of the engine's unit (gone at the next boot).
DROPIN = "/run/systemd/system/iem-engine.service.d/iem-hil.conf"
STAGE = ".cache/iem-gen3-gate"
STAGED = f"{STAGE}/iem-hil.conf"
UNIT = "iem-engine.service"
UNIT_FILE = f"/etc/systemd/system/{UNIT}"
DEVICE_CONFIG = "/etc/iemmixer/dante-device.toml"
GUARD_FILE = "/etc/iemmixer/latency-guard.json"   # deploy.sh's, read by iem-dante-dev health (#122)
SITE = "/var/lib/iemmixer/site/iemmixer.toml"
ENGINE_BIN = g3.ENGINE_BIN
SERVER_BIN = "/opt/iemmixer/bin/iem-server"
EXEC_HEAD = f"{ENGINE_BIN} run "
# The engine's flags for a job. By default (the live gate's job) the test
# signal only: no step of it drives a fault, and an engine under
# --fault-injection takes one from any supervisor. The HIL gate's job adds the
# fault injection for its panic check; the job's end restarts
# the engine without either.
TEST_FLAGS = ("--test-signal",)
PANIC_FLAGS = ("--test-signal", "--fault-injection")
FLAG_WORDS = ("--test-signal", "--fault-injection")
AS_SERVICE = g3.AS_SERVICE
SUDO = ("sudo", "-n")
SUPERVISE = (*AS_SERVICE, ENGINE_BIN, "supervise")
# The gate's one burst: fixed, as the sudo rule names it.
BURST_INPUT, BURST_DBFS, BURST_SECONDS = "mic1", -30, 10
LEVEL_DB = 0.5   # the tolerance for the spare outputs' level
# The measured self-loop round trip against the computed one (#122), either
# way: the probe's onset (the first sample at or above latency.rs's ONSET,
# about -60 dBFS, on the output and on its return; the return carries the
# output quantized at the device's encoding, so a sample right at the
# threshold can fall on its other side, the arrival one sample early or
# late). The computed side is exact: `engine.offset` is the pump's own D in
# samples and a flow's `delay` whole samples (dstack rounds it up to whole
# blocks). A real change of the path (a block, a playout or work margin
# step) is 16 samples or more.
LOOP_TOLERANCE_SAMPLES = 1
CALL_S = 30   # one ssh call: the connect, then the box's own bounded command
RESTART_S = 60   # `systemctl restart`: the engine's bounded stop (10 s), then its start
HEALTH_WAIT_S = 90.0   # healthy after a restart: the clock's 30 s grace and more
RX_WAIT_S = 180.0   # the RX flows again: the FOH card grants one flow about every 9 s
LOOP_WAIT_S = 30.0   # our own self-loop's flow, Receiving
BURST_LIMIT_S = BURST_SECONDS + 30.0   # the burst heard and ended
# The panic: the engine active again as a new process after its injected
# fault. Its own end first (the fault's save, the device's stop within 7 s,
# the goodbyes), then the unit's RestartSec=1 (RestartSteps grow it only from
# the second restart).
PANIC_WAIT_S = 30.0
# The engine's injected panic, rt.rs's inject_fault: the engine logs it in
# its fault line ("the RT callback faulted: ..."), Rust's panic hook too.
PANIC_TEXT = "fault injection: panic on the RT thread"
ENGINE_PROPS = "ActiveState,MainPID,NRestarts"
# The engine unit's OnFailure=iem-alarm@%n.service; it leaves inactive (this
# timestamp moves) whenever it starts. RestartMode=direct: a restart never
# starts it, only a unit that stays down.
ALARM_UNIT = "iem-alarm@iem-engine.service.service"
ALARM_PROP = "InactiveExitTimestampMonotonic"
# The engine's journal as root (the admin's journal access is not assumed):
# each entry's process and message; the faulted process's lines lie within
# the last 2000 (the new engine logs its start and the RX flows meanwhile).
ENGINE_JOURNAL = (*SUDO, "journalctl", "-u", UNIT, "-o", "json", "--output-fields=_PID,MESSAGE", "-n", "2000",
                  "--no-pager", "-q")
LEDGER = "gen3-gate.json"
LEDGER_KEEP = 64
VERSION_LINE = re.compile(r"iem-dante-dev \S+ ([0-9a-f]{40})")
HASH = re.compile(r"[0-9a-f]{7,40}")
COUNT = re.compile(r"[0-9]{1,6}")
DESC_PASS = "the Gen 3 box's HIL passed (iempc gen3-gate hil)"
DESC_FAIL = "the Gen 3 box's HIL failed: "
# The failures a verdict names, in its order.
FAILURES = ("health", "rx_not_back", "hil_not_on", "versions", "loop", "not_heard", "level", "not_silent",
            "no_loopback", "loop_latency_mismatch", "loop_latency_unread", "loop_not_restored", "alarm_count",
            "alarm_not_armed", "restarted", "restarts_unread", "panic", "job_end")
# The server's build, read on the box (python3 -I on ssh's stdin, no file left
# there): its `git_hash` only.
VERSION_SCRIPT = """import json, sys, urllib.request
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
with opener.open("http://127.0.0.1/api/version", timeout=5) as reply:
    doc = json.load(reply)
value = doc.get("git_hash") if isinstance(doc, dict) else None
print(value if isinstance(value, str) else "")
"""


def wall() -> float:
    """The wall clock of the restart budget (tests replace it)."""
    return time.time()


# ---- pure: the unit, the drop-in, the counts, the budget ----

def unit_lines(text: str) -> dict[str, list[tuple[str, str, bool]]]:
    """A unit file's (key, value, continued) lines by section."""
    out: dict[str, list[tuple[str, str, bool]]] = {}
    section = ""
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line[0] in "#;":
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1]
            continue
        key, sep, value = line.partition("=")
        if sep:
            out.setdefault(section, []).append((key.strip(), value.strip(), raw.rstrip().endswith("\\")))
    return out


def exec_start(text: str) -> str:
    """The installed unit's one ExecStart line, checked for the drop-in to
    repeat it; ValueError names what is wrong (never its words)."""
    lines = [(v, cont) for k, v, cont in unit_lines(text).get("Service", []) if k == "ExecStart"]
    if len(lines) != 1:
        raise ValueError("the installed engine unit has not exactly one ExecStart")
    value, continued = lines[0]
    if continued or not value.startswith(EXEC_HEAD):
        raise ValueError(f"the installed engine unit's ExecStart is not one line '{EXEC_HEAD}...'")
    if any(word in FLAG_WORDS for word in value.split()):
        raise ValueError("the installed engine unit's ExecStart already holds a HIL flag")
    return value


def start_limit(text: str) -> tuple[int, int]:
    """(StartLimitBurst, StartLimitIntervalSec in s) of the unit's [Unit]
    table; ValueError when either is not a plain number there."""
    keys = {k: v for k, v, _ in unit_lines(text).get("Unit", [])}
    burst, interval = keys.get("StartLimitBurst", ""), keys.get("StartLimitIntervalSec", "")
    if not (burst.isdigit() and interval.isdigit() and int(burst) > 0 and int(interval) > 0):
        raise ValueError("the installed engine unit names no StartLimitBurst and StartLimitIntervalSec in seconds")
    return int(burst), int(interval)


def dropin_text(line: str, flags: tuple[str, ...] = TEST_FLAGS) -> str:
    """The HIL job's drop-in: ExecStart reset, then the unit's own line and
    the job's flags."""
    return ("# iempc gen3-gate's HIL job on the Gen 3 box (#72 phase H): the engine's ExecStart with its\n"
            "# HIL test flags for one run. The job's end removes this file; in /run a reboot does too.\n"
            "[Service]\nExecStart=\n" f"ExecStart={line} {' '.join(flags)}\n")


def device_counts(text: str) -> tuple[int, int]:
    """(RX, TX) channel counts of a device config; ValueError otherwise."""
    doc = tomllib.loads(text)
    rx, tx = doc.get("rx"), doc.get("tx")
    if not (isinstance(rx, list) and isinstance(tx, list) and rx and tx):
        raise ValueError("the installed device config has no rx and tx lists")
    return len(rx), len(tx)


def site_hil_tx(text: str) -> list[int]:
    """The site's `[guard] hil_tx`; ValueError when it is none or not channel numbers."""
    guard = tomllib.loads(text).get("guard")
    hil = guard.get("hil_tx") if isinstance(guard, dict) else None
    if not isinstance(hil, list) or not hil or not all(type(n) is int and 1 <= n <= 65535 for n in hil):
        raise ValueError("the installed site names no [guard] hil_tx spare outputs")
    return hil


def counts_refusal(hil_tx: list[int], rx: int, tx: int) -> str | None:
    """Why the engine could not open the site's spare outputs and their D5(b)
    returns on the box's device (pure); None when it can. No number named."""
    if max(hil_tx) > tx:
        return ("the site's [guard] hil_tx names a spare output the box's device has no TX channel for "
                "(an engine started with --test-signal would exit 3 and stay down)")
    if max(hil_tx) > rx:
        return ("the site's [guard] hil_tx names a spare output whose D5(b) return the box's device has no RX "
                "channel for (an engine started with --test-signal would exit 3 and stay down)")
    return None


def budget_refusal(times: list[float], now: float, interval: int, burst: int, planned: int) -> str | None:
    """Why `planned` more engine starts would pass the unit's `burst` within
    `interval` s with those already asked at `times` (pure); None when not."""
    recent = sorted(t for t in times if now - interval < t <= now)
    over = len(recent) + planned - burst
    if over <= 0:
        return None
    if planned > burst:
        return f"it needs {planned} engine starts, more than the unit's {burst} in {interval} s"
    wait = math.ceil(recent[over - 1] + interval - now)
    return (f"{len(recent)} engine starts in the last {interval} s and {planned} more would pass the unit's "
            f"{burst}: run it again in {wait} s")


def receiving(status: dict) -> set[int]:
    """The RX channels a device status shows Receiving (pure)."""
    try:
        rows = g3.rows(status, "channels")
    except ValueError:
        return set()
    return {c["rx"] for c in rows if type(c.get("rx")) is int and g3.is_receiving(c.get("status"))}


def optional_rx(ip, env: dict) -> frozenset[int]:
    """GEN3_OPTIONAL_RX in iempc's private env, RX channels by number with
    commas: sources a musician carries away (owner, 2026-10-31 on #72). They
    fail no gate, off or with holes."""
    words = [w.strip() for w in env.get("GEN3_OPTIONAL_RX", "").split(",") if w.strip()]
    if not all(w.isdecimal() for w in words):
        raise ip.Refused("gen3-gate: GEN3_OPTIONAL_RX is not a list of RX channel numbers (nothing was called)")
    return frozenset(int(w) for w in words)


def not_receiving(status: dict, optional: frozenset[int] = frozenset()) -> set[int]:
    """The required RX channels with a subscription that do not show Receiving
    (pure): a required source that is off or gone; 0 is a channel without one."""
    try:
        rows = g3.rows(status, "channels")
    except ValueError:
        return set()
    return {c["rx"] for c in rows if type(c.get("rx")) is int and c.get("status") not in (0, None)
            and not g3.is_receiving(c.get("status")) and c["rx"] not in optional}


def hil_peaks(status) -> dict[int, float] | None:
    """The engine's spare outputs and their peaks from a supervise status
    (`Status.hil`); None without that list."""
    return g3.spare_peaks(status)


def last_line(text: str) -> str:
    lines = [line.strip() for line in text.splitlines() if line.strip()]
    return lines[-1] if lines else ""


def versions_judged(engine_out: str, device_out: str, server_out: str) -> tuple[str | None, bool]:
    """The engine's build SHA (None when it names none) and whether the
    device and the server are that build too (pure; each answer's last
    line)."""
    m = g3.BUILD_LINE.fullmatch(last_line(engine_out))
    sha = m.group(1) if m else None
    d = VERSION_LINE.fullmatch(last_line(device_out))
    server = last_line(server_out)
    ok = (sha is not None and d is not None and d.group(1) == sha and HASH.fullmatch(server) is not None
          and sha.startswith(server))
    return sha, ok


def db(peak: float) -> float:
    return 20 * math.log10(peak) if peak > 0 else -150.0


def show_keys(text: str) -> dict[str, str]:
    """`systemctl show`'s KEY=value lines of one unit (pure; systemd prints
    them in its own order, not the one asked for)."""
    out = {}
    for line in text.splitlines():
        key, sep, value = line.strip().partition("=")
        if sep:
            out[key] = value
    return out


@dataclass(frozen=True)
class EngineUnit:
    """The engine's unit as systemd shows it: active, its main process, its
    automatic restarts."""
    active: bool
    pid: int
    restarts: int


def engine_unit(text: str) -> EngineUnit | None:
    """ENGINE_PROPS read (pure); None when MainPID or NRestarts is no number."""
    keys = show_keys(text)
    pid, restarts = keys.get("MainPID", ""), keys.get("NRestarts", "")
    if not (pid.isdigit() and restarts.isdigit()):
        return None
    return EngineUnit(keys.get("ActiveState") == "active", int(pid), int(restarts))


def back(now: EngineUnit | None, before: EngineUnit) -> bool:
    """The engine runs again after the fault (pure): active, another process
    than the faulted one, started by systemd's restart (NRestarts rose)."""
    return now is not None and now.active and now.pid != before.pid and now.restarts > before.restarts


def panic_logged(text: str, pid: int) -> bool:
    """Whether the engine's journal (`journalctl -o json`, one entry a line)
    holds PANIC_TEXT from process `pid`, the faulted engine (pure). journald
    gives a message with a control character (tracing's colours) as its bytes,
    a list of numbers."""
    for raw in text.splitlines():
        try:
            entry = json.loads(raw)
        except ValueError:
            continue
        if not isinstance(entry, dict) or entry.get("_PID") != str(pid):
            continue
        message = entry.get("MESSAGE")
        if isinstance(message, list) and all(type(b) is int and 0 <= b < 256 for b in message):
            message = bytes(message).decode("utf-8", "replace")
        if isinstance(message, str) and PANIC_TEXT in message:
            return True
    return False


@dataclass
class Burst:
    """What one burst showed: refused (the engine took no signal), the
    statuses that carried it, the silent one after, its round trip."""
    refused: bool = False
    during: list[dict[int, float]] = field(default_factory=list)
    after: dict[int, float] | None = None
    loopback: int = 0


def signal_judged(outputs: list[int], b: Burst) -> dict:
    """The spare outputs' level and silence (pure):
    each one's loudest peak over the statuses that carried the burst, the
    last status silent."""
    loudest = {tx: max((p.get(tx, 0.0) for p in b.during), default=0.0) for tx in outputs}
    levels = [db(loudest[tx]) for tx in outputs]
    still = sum(1 for tx in outputs if (b.after or {}).get(tx, 1.0) != 0) if b.after is not None else len(outputs)
    return {"heard": 1 if b.during else 0, "outputs": len(outputs),
            "lowest_dbfs": round(min(levels), 2) if levels and b.during else None,
            "highest_dbfs": round(max(levels), 2) if levels and b.during else None,
            "level_ok": bool(levels) and all(abs(v - BURST_DBFS) <= LEVEL_DB for v in levels),
            "still": still}


@dataclass
class Checks:
    """What the job measured."""
    health: bool = False
    rx_back: bool = False
    rx_channels: int = 0
    hil_on: bool = False
    versions: bool = False
    sha: str | None = None
    loop: str = "none"   # kept (already our own loop), set, refused, none
    burst: Burst | None = None
    # The loop's computed round trip (loop_expected); None when not read.
    loop_expected: int | None = None
    loop_restored: bool = True
    alarm_devices: int | None = None
    alarm_armed: bool = False
    unit_restarts: int = 0
    panic: bool = False
    # No fault injected: the job's engine was not healthy, its RX flows not
    # back, its spare outputs not open or it restarted by itself (each its own
    # failure word, so the verdict is never green).
    panic_skipped: bool = False
    restarts_unread: bool = False   # NRestarts not read after the job's checks: the job's state not known
    panic_restarts: int | None = None   # NRestarts' rise after the fault; None when not read
    starts: int = 0
    end_ok: bool = False
    hil_off: bool = False


def loop_expected(status: dict | None, ret: int) -> int | None:
    """The D5(b) self-loop's computed round trip in samples (pure, #122): D
    (`ctl status` `engine.offset`) plus the worst `delay` of the RX flows
    whose `rx_channels` hold the return `ret` (gen3_latency's helpers, the
    latency guard's model); None when either cannot be read (no status, no
    engine object, no flow carrying the return)."""
    if not isinstance(status, dict):
        return None
    d, delay = gen3_latency.offset(status), gen3_latency.flow_delay(status, ret)
    return None if d is None or delay is None else d + delay


def verdict(c: Checks, outputs: list[int], left: bool) -> dict:
    """The gate's verdict (pure): numbers and the fixed words of FAILURES."""
    failed = []
    signal = signal_judged(outputs, c.burst or Burst(refused=True))
    if not c.health:
        failed.append("health")
    if not c.rx_back:
        failed.append("rx_not_back")
    if not c.hil_on:
        failed.append("hil_not_on")
    if not c.versions:
        failed.append("versions")
    if c.loop not in ("kept", "set"):
        failed.append("loop")
    if not signal["heard"]:
        failed.append("not_heard")
    elif not signal["level_ok"]:
        failed.append("level")
    if signal["heard"] and signal["still"]:
        failed.append("not_silent")
    loopback = c.burst.loopback if c.burst else 0
    if loopback <= 0:
        failed.append("no_loopback")
    delta = loopback - c.loop_expected if loopback > 0 and c.loop_expected is not None else None
    if delta is not None and abs(delta) > LOOP_TOLERANCE_SAMPLES:
        failed.append("loop_latency_mismatch")
    if loopback > 0 and c.loop_expected is None:   # a round trip measured, none to hold it against
        failed.append("loop_latency_unread")
    if not c.loop_restored:
        failed.append("loop_not_restored")
    if c.alarm_devices is None or c.alarm_devices < 1:
        failed.append("alarm_count")
    if not c.alarm_armed:
        failed.append("alarm_not_armed")
    if c.unit_restarts:
        failed.append("restarted")
    if c.restarts_unread:
        failed.append("restarts_unread")
    if not c.panic and not (c.panic_skipped and failed):   # skipped: another word fails it already
        failed.append("panic")
    if not (c.end_ok and c.hil_off):
        failed.append("job_end")
    return {
        "pass": 0 if failed else 1,
        "health": int(c.health), "rx_back": int(c.rx_back), "rx_channels": c.rx_channels, "hil_on": int(c.hil_on),
        "versions": int(c.versions),
        "outputs": signal["outputs"], "dbfs": BURST_DBFS, "seconds": BURST_SECONDS,
        "lowest_dbfs": signal["lowest_dbfs"], "highest_dbfs": signal["highest_dbfs"], "still": signal["still"],
        "loop": c.loop, "loopback_samples": loopback, "loop_expected_samples": c.loop_expected,
        "loop_delta_samples": delta, "loop_restored": int(c.loop_restored),
        "alarm_devices": c.alarm_devices, "alarm_armed": int(c.alarm_armed), "unit_restarts": c.unit_restarts,
        "panic": "skipped" if c.panic_skipped else int(c.panic), "panic_restarts": c.panic_restarts,
        "starts": c.starts, "left_job": int(left),
        "job_end": int(c.end_ok), "hil_off": int(c.hil_off),
        "failed": failed,
    }


# ---- the box ----

# ssh's own failure (exit 255: no connection, a refused key, a lost session):
# its stderr names the box's address, so the gates say these words instead (P6).
SSH_FAILED = g3.SSH_FAILED


def box_error(ip, e: Exception) -> Exception:
    """A failed box call as the gates may quote it: ssh's own failure (exit
    255, iempc_core.guarded's words) as SSH_FAILED; any other as it is (the
    box's command's own words, which name no address)."""
    if isinstance(e, ip.StepError) and str(e).startswith(f"{g3.SSH[0]} failed (exit 255)"):
        return ip.StepError(SSH_FAILED)
    return e


class Box:
    """One ssh call per command on the Gen 3 box, the flag watched as
    iempc_core.guarded watches it: reads `abandon`, changes `finish` unless
    a caller says otherwise. `name` heads its refusals ("no HIL gate", "no
    live gate")."""

    def __init__(self, ip, ctx, host: str, name: str = "HIL") -> None:
        self.ip, self.ctx, self.host, self.name = ip, ctx, host, name
        self.optional = optional_rx(ip, ctx.env)

    def call(self, words: list[str], *, change: bool = False, event: str | None = None, stdin: str = "",
             timeout: float = CALL_S) -> str:
        mode = event or self.ctx.watch(abandon=not change)
        try:
            return self.ip.guarded([*g3.SSH, self.host, *words], stdin, timeout, mode)
        except self.ip.StepError as e:
            raise box_error(self.ip, e) from None

    def last_json(self, out: str) -> dict:
        lines = [line for line in out.splitlines() if line.strip()]
        try:
            doc = json.loads(lines[-1]) if lines else None
        except ValueError:
            doc = None
        if not isinstance(doc, dict):
            raise self.ip.StepError("gen3-gate: a box command's answer is not a JSON object")
        return doc

    def engine_status(self, event: str | None = None) -> dict | None:
        """The engine's Status (`supervise status`), None when it gave none."""
        try:
            doc = self.last_json(self.call([*SUPERVISE, "status"], event=event))
        except self.ip.StepError:
            return None
        status = doc.get("status")
        return status if isinstance(status, dict) else None

    def healthy(self) -> bool:
        try:
            self.call([g3.DANTE_BIN, "health"])
        except self.ip.StepError:
            return False
        return True

    def healthy_but_restarted(self) -> bool:
        """Health after the panic's own restart: degraded for the one reason
        `restarted` (health.rs counts any unit restart since its start,
        Reason::Restarted), nothing else; healthy is as good. `|| true`
        keeps health's answer when it exits 1 for degraded."""
        try:
            doc = self.last_json(self.call([g3.DANTE_BIN, "health", "||", "true"]))
        except self.ip.StepError:
            return False
        health = doc.get("health") if isinstance(doc, dict) else None
        if not isinstance(health, dict):
            return False
        state, reasons = health.get("state"), health.get("reasons")
        return (state, reasons) in (("healthy", []), ("degraded", ["restarted"]))

    def device_status(self) -> dict | None:
        try:
            return g3.device_status(self.ip, self.ctx, self.host, WORDS)
        except self.ip.StepError:
            return None

    def wait(self, test, limit: float) -> bool:
        """`test()` polled every POLL_S until true, at most `limit` s."""
        deadline = time.monotonic() + limit
        while True:
            if test():
                return True
            if time.monotonic() > deadline:
                return False
            self.ip.pause(self.ctx, self.ip.POLL_S)

    def wait_receiving(self, want: set[int], limit: float) -> bool:
        return self.wait(lambda: want <= receiving(self.device_status() or {}), limit)


# ---- the restart budget ----

def ledger_times(ip, name: str = "HIL") -> list[float]:
    try:
        doc = ip.read_json(ip.state_dir() / LEDGER, {})
    except ip.StepError:
        raise ip.Refused(f"no {name} gate: {LEDGER} in iempc's state cannot be read: check it by hand (the engine "
                         "starts this command asked for)") from None
    times = doc.get("restarts", [])
    if not isinstance(times, list) or not all(type(t) in (int, float) for t in times):
        raise ip.Refused(f"no {name} gate: {LEDGER} in iempc's state is not a list of times: check it by hand")
    return [float(t) for t in times]


def note_starts(ip, n: int = 1) -> None:
    """Keeps `n` engine starts at now (a sent restart counts, answered or
    not). Never stops a start: a record that cannot be kept is a warning (and
    the next run's read of it refuses)."""
    try:
        times = (ledger_times(ip) + [wall()] * n)[-LEDGER_KEEP:]
        ip.write_json(ip.state_dir() / LEDGER, {"restarts": times})
    except (ip.StepError, OSError) as e:
        warn(f"{LEDGER} in iempc's state was not updated ({type(e).__name__}): the next run cannot count this "
             "engine start")


def refuse_over_budget(ip, facts: "Facts", planned: int, what: str, name: str = "HIL") -> None:
    why = budget_refusal(ledger_times(ip, name), wall(), facts.interval, facts.burst, planned)
    if why:
        raise ip.Refused(f"no {name} gate: the engine's restart budget: {why} ({what})")


# ---- before any change ----

@dataclass
class Facts:
    left: bool
    line: str
    burst: int
    interval: int
    hil_tx: list[int]
    dante: str
    own: str
    ret_before: dict | None   # the return's subscription before the run (gen3_arc.read_rx's row)
    ret_tx_name: str
    receiving: set[int]
    # own, ret_before and ret_tx_name are the HIL gate's ARC reads: "", None and "" for the live gate.


def dante_ip(ip, env: dict[str, str]) -> str:
    value = env.get("GEN3_DANTE_IP", "")
    if not re.fullmatch(r"[0-9]{1,3}(\.[0-9]{1,3}){3}", value):
        raise ip.Refused("gen3-gate: no GEN3_DANTE_IP in the private env (our device's IPv4 address on the Dante "
                         "network: the D5(b) loop's self-subscription goes to it over ARC)")
    return value


def own_name(ip, env: dict[str, str]) -> str:
    """Our device's name, the `name` of the ops device config GEN3_DEVICE_CONFIG:
    the D5(b) loop writes only to the device answering at GEN3_DANTE_IP with
    it. Its value is never printed."""
    path = env.get("GEN3_DEVICE_CONFIG", "")
    if not path:
        raise ip.Refused("gen3-gate: no GEN3_DEVICE_CONFIG in the private env (the ops device config: the D5(b) "
                         "loop's self-subscription goes only to the device answering with its name)")
    try:
        with open(path, "rb") as f:
            value = tomllib.load(f).get("name")
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise ip.Refused(f"gen3-gate: GEN3_DEVICE_CONFIG could not be read as TOML ({type(e).__name__})") from None
    if not isinstance(value, str) or not value:
        raise ip.Refused("gen3-gate: GEN3_DEVICE_CONFIG names no device (its `name`)")
    return value


def refuse_foreign(ip, facts: Facts, name: str) -> None:
    """Before any change: the device at GEN3_DANTE_IP must be our own (its
    ARC name `name`, any case), else the loop would change another Dante
    device's RX subscription. Neither name is printed."""
    if facts.own.casefold() != name.casefold():
        raise ip.Refused("no HIL gate: the device answering at GEN3_DANTE_IP is not our own (its name is not "
                         "the ops device config's): check "
                         "GEN3_DANTE_IP; no subscription was written (nothing was changed)")


def read_box(box: Box, what: str, words: list[str]) -> str:
    try:
        return box.call(words)
    except box.ip.StepError as e:
        raise box.ip.Refused(f"no {box.name} gate: {what} could not be read ({e}) (nothing was changed)") from None


def preflight(box: Box, dante: str | None) -> Facts:
    """Every check before any change; `dante` None reads nothing over ARC
    (the live gate drives no D5(b) loop)."""
    ip, no = box.ip, f"no {box.name} gate"
    left = read_box(box, "the HIL job's drop-in", ["test", "-e", DROPIN, "&&", "echo", "left", "||", "echo",
                                                    "none"]).strip()
    if left not in ("left", "none"):
        raise ip.Refused(f"{no}: the look for a left HIL job answered neither left nor none (nothing was "
                         "changed)")
    shown = read_box(box, "the engine unit's drop-ins", ["systemctl", "show", "--property=DropInPaths", UNIT])
    paths = shown.strip().removeprefix("DropInPaths=").split()
    if any(p != DROPIN for p in paths):
        raise ip.Refused(f"{no}: another drop-in changes the engine's unit (systemctl show "
                         f"--property=DropInPaths {UNIT} on the box): the job's ExecStart would not be the one "
                         "it runs (nothing was changed)")
    unit = read_box(box, "the installed engine unit", ["cat", UNIT_FILE])
    try:
        line = exec_start(unit)
        burst, interval = start_limit(unit)
        rx_count, tx_count = device_counts(read_box(box, "the installed device config", ["cat", DEVICE_CONFIG]))
        hil_tx = site_hil_tx(read_box(box, "the installed site", [*AS_SERVICE, "cat", SITE]))
    except (ValueError, tomllib.TOMLDecodeError) as e:
        why = str(e) if not isinstance(e, tomllib.TOMLDecodeError) else "a file is not TOML"
        raise ip.Refused(f"{no}: {why} (nothing was changed)") from None
    why = counts_refusal(hil_tx, rx_count, tx_count)
    if why:
        raise ip.Refused(f"{no}: {why} (nothing was changed)")
    try:
        box.call([*AS_SERVICE, ENGINE_BIN, "check-site", "--site", SITE])
    except ip.StepError:   # its words may name the site's ids and channels: never quoted
        raise ip.Refused(f"{no}: iem-engine check-site refuses the installed site (its [guard] hil_tx "
                         "against the topology: an engine started with --test-signal would exit 2 and stay down) "
                         "(nothing was changed)") from None
    if not box.healthy():
        raise ip.Refused(f"{no}: the box is not healthy (iem-dante-dev health on the box says why) (nothing "
                         "was changed" + ("; a HIL job a dead run left is still there" if left == "left" else "")
                         + ")")
    before = box.device_status()
    if before is None:
        raise ip.Refused(f"{no}: the Gen 3 device's status could not be read (nothing was changed)")
    off = not_receiving(before, box.optional)
    if off:   # owner, 2026-10-31 on #72: a required device off is a failure, never a pass
        raise ip.Refused(f"{no}: {len(off)} subscribed RX channels are not receiving: a required device is off or "
                         "gone, get it switched on (nothing was changed)")
    facts = Facts(left=left == "left", line=line, burst=burst, interval=interval, hil_tx=hil_tx, dante=dante or "",
                  own="", ret_before=None, ret_tx_name="", receiving=receiving(before))
    if dante is None:
        return facts
    ret = hil_tx[0]
    try:
        table = gen3_arc.read_rx(dante)
        name = gen3_arc.tx_name(dante, ret)
    except (OSError, ValueError, struct.error) as e:
        raise ip.Refused(f"{no}: our device did not answer its ARC reads ({type(e).__name__}) (nothing "
                         "was changed)") from None
    facts.own, facts.ret_before, facts.ret_tx_name = table["name"], table["rx"].get(str(ret)), name
    return facts


# ---- the mic-to-ear latency (#122) ----

LATENCY_DESC = ("latency: every engine input's path but the exempt ones, D + its RX flow's delay + the in-ear "
                "receiver's latency, against 1 ms at the device's rate (gen3_latency.py)")


def latency(box: Box, dante: str, event: str | None = None) -> dict:
    """The latency guard's doc (gen3_latency.verdict): the private env's
    exemptions, one `ctl status`, our RX subscriptions over ARC
    (`gen3_arc.read_rx`), the installed device config's rate and the
    installed site's inputs and in-ear outputs (every mix's TX but the
    engineer's; read as the service user, kept in memory). A read that fails is a failing doc naming which
    (`unread`), never a pass. `event` "ignore" for the read-only command an
    event allows."""
    ip = box.ip

    def unread(what: str) -> dict:
        return {"pass": 0, "budget_samples": None, "rate": None, "paths": [], "tx": [], "unread": what}

    try:
        exempt = gen3_latency.parse_exempt(box.ctx.env.get("GEN3_LATENCY_EXEMPT", ""))
        budgets = gen3_latency.parse_budgets(box.ctx.env.get("GEN3_LATENCY_BUDGET", ""))
        optional = optional_rx(ip, box.ctx.env)
    except (ValueError, ip.Refused):
        return unread("env")
    try:
        status = box.last_json(box.call([g3.DANTE_BIN, "ctl", "status"], event=event))
    except ip.StepError:
        return unread("status")
    try:
        subscriptions = gen3_arc.read_rx(dante)["rx"]
    except (OSError, ValueError, struct.error):
        return unread("subscriptions")
    try:
        device_text = box.call(["cat", DEVICE_CONFIG], event=event)
        rate = gen3_latency.sample_rate(device_text)
    except (ip.StepError, ValueError, tomllib.TOMLDecodeError):
        return unread("device_config")
    try:
        site = box.call([*AS_SERVICE, "cat", SITE], event=event)
        inputs, in_ear = gen3_latency.engine_inputs(site), gen3_latency.in_ear_tx(site)
    except (ip.StepError, ValueError, tomllib.TOMLDecodeError):
        return unread("site")
    tx = gen3_latency.tx_flows(status, in_ear)
    rows = gen3_latency.paths(status, subscriptions, inputs, rate, tx, exempt, budgets, optional)
    verdict = gen3_latency.verdict(rows, rate, tx)
    # The guard file health judges with (installed by deploy.sh): the same as
    # one built from the live site and env, else health checks other budgets
    # than this gate (an exemption or budget changed since the last deploy).
    try:
        installed = json.loads(box.call(["cat", GUARD_FILE], event=event))
        guard = "same" if installed == gen3_latency.guard(site, device_text, exempt, budgets) else "stale"
    except ip.StepError:
        guard = "absent"
    except ValueError:
        guard = "stale"
    return {**verdict, "pass": int(verdict["pass"] and guard == "same"), "guard": guard,
            "own_budgets": dict(sorted(budgets.items()))}


def run_latency(ctx, ip) -> int:
    """`iempc gen3-gate latency`: read only, any time (an event too), no
    lock, no status post. One line `{"gen3_gate": {"latency": {pass,
    budget_samples, rate, paths: [{input, samples, ms, over_budget, state}],
    tx: [{receiver_latency_us, state}]}}}` (input ids and numbers only); exit
    1 when an input not exempt is over the budget, unknown or unsubscribed, a
    TX flow carrying an in-ear output is tx_unread or tx_unmapped, or a read
    failed."""
    host = g3.gen3_host(ip, ctx.env, WORDS)
    dante = dante_ip(ip, ctx.env)
    doc = latency(Box(ip, ctx, host, "latency"), dante, event="ignore")
    ip.emit({"gen3_gate": {"latency": doc}})
    return 0 if doc["pass"] == 1 else 1


# ---- the job ----

@dataclass
class Job:
    box: Box
    facts: Facts
    flags: tuple[str, ...] = TEST_FLAGS   # the engine's flags in the job (PANIC_FLAGS: the HIL gate's)
    installed: bool = False   # the drop-in's install was sent
    restarted: bool = False   # the begin's restart was sent
    burst_sent: bool = False
    loop_set: bool = False


def warn(text: str) -> None:
    print(f"iempc: WARNING: gen3-gate: {text}", file=sys.stderr, flush=True)


BY_HAND = (f"end it by hand: ssh <GEN3_HOST> sudo -n rm -f {DROPIN}, then sudo -n systemctl daemon-reload, "
           f"sudo -n systemctl reset-failed iem-engine, sudo -n systemctl restart iem-engine (or run iempc "
           "gen3-gate hil again: it ends a left job first)")


def restart_engine(job: Job, event: str) -> None:
    """`reset-failed`, then `restart` of the engine, counted in the budget first."""
    note_starts(job.box.ip)
    job.box.call([*SUDO, "systemctl", "reset-failed", "iem-engine"], event=event)
    job.box.call([*SUDO, "systemctl", "restart", "iem-engine"], event=event, timeout=RESTART_S)


def begin_job(job: Job, c: Checks) -> None:
    """The drop-in in place and the engine started with the HIL flags, then
    the waits. Changes run "finish": a flag ends the run after the call."""
    box, text = job.box, dropin_text(job.facts.line, job.flags)
    box.ip.pause(box.ctx, 0)
    box.call(["mkdir", "-p", STAGE, "&&", "cat", ">", STAGED], change=True, stdin=text)
    job.installed = True
    box.call([*SUDO, "install", "-D", "-m", "0644", STAGED, DROPIN], change=True)
    if box.call(["cat", DROPIN]) != text:
        raise box.ip.StepError("gen3-gate: the HIL job's drop-in did not read back as written")
    box.call([*SUDO, "systemctl", "daemon-reload"], change=True)
    job.restarted = True
    c.starts += 1
    restart_engine(job, box.ctx.watch(abandon=False))
    c.health = box.wait(box.healthy, HEALTH_WAIT_S)
    c.rx_back = box.wait_receiving(job.facts.receiving, RX_WAIT_S)
    peaks = hil_peaks(box.engine_status())
    c.hil_on = peaks is not None and sorted(peaks) == sorted(job.facts.hil_tx)


def end_job(job: Job, c: Checks | None, wait: bool) -> bool:
    """The drop-in removed and, once the begin restarted the engine, the
    engine started without it; with `wait`, healthy, the RX flows back and
    its spare outputs gone. Every change "ignore" (an end always completes);
    a flag cuts only the waits. Never raises a StepError: False and a
    warning instead."""
    box, restarted = job.box, job.restarted
    if not (job.installed or job.restarted):
        return True   # nothing of the job reached the box, or it ended already
    try:
        box.call([*SUDO, "rm", "-f", DROPIN], event="ignore")
        box.call([*SUDO, "systemctl", "daemon-reload"], event="ignore")
        if restarted:
            if c is not None:
                c.starts += 1
            restart_engine(job, "ignore")
    except box.ip.StepError as e:
        warn(f"the HIL job did not end ({e}): the engine may still run with its HIL test flag; {BY_HAND}")
        return False
    job.installed = job.restarted = False   # ended: another end (a flag in these waits) changes nothing
    if not wait:
        return True
    healthy = box.wait(box.healthy, HEALTH_WAIT_S)
    back = box.wait_receiving(job.facts.receiving, RX_WAIT_S)
    peaks = hil_peaks(box.engine_status()) if restarted else {}
    if c is not None:
        c.hil_off = peaks == {}
    if not healthy:
        warn("the engine is not healthy after the HIL job's end (iem-dante-dev health on the box says why)")
    return healthy and back


def end_left(box: Box, facts: Facts) -> None:
    """A job a dead run left: removed, and the engine started again only
    while it still runs with its spare outputs (the budget counts that). An
    engine status that cannot be read refuses with nothing changed: read as
    "not in HIL" the drop-in would go without a restart, the engine keeping
    its test flags and the evidence gone."""
    peaks = hil_peaks(box.engine_status())
    if peaks is None:
        raise box.ip.Refused(f"no {box.name} gate: a HIL job a dead run left is still there, and the engine's status "
                             "could not be read (supervise status), so whether it still runs with the HIL test flag "
                             f"is not known: check it by hand (ssh <GEN3_HOST> sudo -n -u iemmixer {ENGINE_BIN} "
                             "supervise status: its hil list names the spare outputs while the flag is on), then end "
                             f"the job by hand: sudo -n rm -f {DROPIN} and sudo -n systemctl daemon-reload there, and "
                             "while the flag is on sudo -n systemctl reset-failed iem-engine and sudo -n systemctl "
                             "restart iem-engine (nothing was changed)")
    in_hil = bool(peaks)
    if in_hil:
        refuse_over_budget(box.ip, facts, 1, "a HIL job a dead run left is still there: nothing was changed",
                           box.name)
    job = Job(box, facts, installed=True, restarted=in_hil)
    print("iempc: gen3-gate: a HIL job a dead run left is ended first", file=sys.stderr, flush=True)
    if not end_job(job, None, wait=True):
        raise box.ip.StepError(f"gen3-gate: the HIL job a dead run left did not end cleanly: no {box.name} gate "
                               "this time")


# ---- the D5(b) loop over ARC (our own device only) ----

def set_loop(job: Job, c: Checks) -> None:
    """Our first spare output's return subscribed to that output of our own
    device, unless it already is."""
    f = job.facts
    before = f.ret_before
    if before and (before.get("tx_device") or "").casefold() == f.own.casefold() \
            and (before.get("tx_channel") or "").casefold() == f.ret_tx_name.casefold():
        c.loop = "kept"
        return
    job.box.ip.pause(job.box.ctx, 0)
    job.loop_set = True
    try:
        word = gen3_arc.status(gen3_arc.send(f.dante, gen3_arc.subscription(f.hil_tx[0], f.ret_tx_name, f.own,
                                                                             0x4801)), 0x4801)
    except (OSError, ValueError, struct.error) as e:
        warn(f"the D5(b) loop's self-subscription was not answered ({type(e).__name__})")
        c.loop = "refused"
        return
    if word != gen3_arc.DONE:
        warn(f"our device answered the D5(b) loop's self-subscription with {word:#06x}")
        c.loop = "refused"
        return
    c.loop = "set"
    if not job.box.wait_receiving({f.hil_tx[0]}, LOOP_WAIT_S):
        warn("the D5(b) loop's own flow did not read Receiving in time")


def restore_loop(job: Job, c: Checks | None) -> None:
    """The return's subscription put back as it was (or none) and read back;
    never raises."""
    if not job.loop_set:
        return
    f = job.facts
    before = f.ret_before
    try:
        packet = gen3_arc.subscription(f.hil_tx[0], before.get("tx_channel") if before else None,
                                       before.get("tx_device") if before else None, 0x4802)
        word = gen3_arc.status(gen3_arc.send(f.dante, packet), 0x4802)
        now = gen3_arc.read_rx(f.dante)["rx"].get(str(f.hil_tx[0]))
    except (OSError, ValueError, struct.error) as e:
        word, now = None, {"unread": type(e).__name__}
    same = (now is None and before is None) or (
        now is not None and before is not None and now.get("tx_channel") == before.get("tx_channel")
        and (now.get("tx_device") or "").casefold() == (before.get("tx_device") or "").casefold())
    if word == gen3_arc.DONE and same:
        job.loop_set = False
        return
    if c is not None:
        c.loop_restored = False
    warn("the spare return's subscription did not read back as before the run: put our device's RX table back "
         "(by hand, over ARC)")


# ---- the burst ----

def burst(job: Job) -> Burst:
    """One test-signal burst: sent once the flag is checked, then `supervise
    status` until the spare outputs carried it and a later status shows them
    silent (BURST_LIMIT_S)."""
    box = job.box
    box.ip.pause(box.ctx, 0)
    job.burst_sent = True
    try:
        box.call([*SUPERVISE, "test-signal", BURST_INPUT, str(BURST_DBFS), str(BURST_SECONDS)], change=True)
    except box.ip.StepError as e:
        job.burst_sent = False
        warn(f"the engine took no test signal ({e})")
        return Burst(refused=True)
    b = Burst()
    deadline = time.monotonic() + BURST_LIMIT_S
    while True:
        status = box.engine_status()
        peaks = hil_peaks(status)
        if peaks:
            if any(p > 0 for p in peaks.values()):
                b.during.append(peaks)
            elif b.during:
                b.after = peaks
                value = status.get("loopback_samples")
                b.loopback = value if type(value) is int and value > 0 else 0
                job.burst_sent = False
                return b
        if time.monotonic() > deadline:
            return b
        box.ip.pause(box.ctx, box.ip.POLL_S)


def stop_burst(job: Job, seconds: int = BURST_SECONDS) -> None:
    """`supervise stop-test-signal` of a burst (one of `seconds`) that may
    still sound; never raises."""
    if not job.burst_sent:
        return
    try:
        job.box.call([*SUPERVISE, "stop-test-signal"], event="ignore")
        job.burst_sent = False
    except job.box.ip.StepError as e:
        warn(f"the burst's stop was not answered ({e}): it ends by itself within {seconds} s")


# ---- the other checks ----

def read_versions(box: Box, c: Checks) -> None:
    """The engine's, the device's and the server's builds on the box."""
    answers = []
    for words, stdin in (([ENGINE_BIN, "--version"], ""), ([g3.DANTE_BIN, "--version"], ""),
                         (["python3", "-I", "-"], VERSION_SCRIPT)):
        try:
            answers.append(box.call(words, stdin=stdin))
        except box.ip.StepError as e:
            warn(f"a build could not be read ({e})")
            answers.append("")
    c.sha, c.versions = versions_judged(*answers)


def alarm_count(box: Box) -> int | None:
    """How many devices an alarm would reach, the engineer's push
    subscriptions (`iem-server notify --count alarm` as the service user,
    never a notice); None (a warning) when it cannot be read."""
    try:
        out = box.call([*AS_SERVICE, "env", f"IEMMIXER_CONFIG={SITE}", SERVER_BIN, "notify", "--count", "alarm"])
    except box.ip.StepError as e:
        warn(f"the alarm path's count could not be read ({e})")
        return None
    return int(out.strip()) if COUNT.fullmatch(out.strip()) else None


def read_alarm(box: Box, c: Checks) -> None:
    c.alarm_devices = alarm_count(box)
    try:
        c.alarm_armed = box.call(["systemctl", "is-enabled", UNIT, "||", "true"]).strip() == "enabled"
    except box.ip.StepError:
        c.alarm_armed = False


def read_restarts(box: Box, c: Checks) -> None:
    """The engine's automatic restarts since the begin's reset-failed, kept in the budget."""
    try:
        out = box.call(["systemctl", "show", "--property=NRestarts", UNIT]).strip()
    except box.ip.StepError as e:
        warn(f"the engine's restarts could not be read ({e})")
        c.restarts_unread = True
        return
    value = out.removeprefix("NRestarts=")
    if not value.isdigit():
        warn("the engine's restarts could not be read (no NRestarts number)")
        c.restarts_unread = True
        return
    c.unit_restarts = int(value)
    if c.unit_restarts:
        note_starts(box.ip, c.unit_restarts)


# ---- the panic ----

def read_engine_unit(box: Box) -> EngineUnit | None:
    try:
        return engine_unit(box.call(["systemctl", "show", f"--property={ENGINE_PROPS}", UNIT]))
    except box.ip.StepError:
        return None


def alarm_started_at(box: Box) -> str | None:
    """When the alarm unit last left inactive (systemd's monotonic µs, 0 when
    never); None when it cannot be read."""
    try:
        value = show_keys(box.call(["systemctl", "show", f"--property={ALARM_PROP}", ALARM_UNIT])).get(ALARM_PROP)
    except box.ip.StepError:
        return None
    return value if value is not None and value.isdigit() else None


def panic(job: Job, c: Checks) -> None:
    """The panic check (HIL v1's: an RT panic, its exit, one
    respawn): the engine's own injected fault (`supervise inject-fault`, the
    engine under --fault-injection; the flag checked right before it), then
    systemd's own restart (Restart=on-failure; the fault's exit 70): within
    PANIC_WAIT_S the engine active again as a new process with NRestarts
    exactly one higher, healthy but for that restart (health degraded for
    the one reason `restarted`: health.rs counts it), the RX flows back, the alarm unit not
    started, and the faulted process's panic in the engine's journal. The
    restart is counted in the budget before the fault (a sent one counts,
    answered or not), any more it made after. Nothing is ever force-ended:
    the engine ends itself, systemd starts it."""
    box = job.box
    before, alarm_before = read_engine_unit(box), alarm_started_at(box)
    if before is None or not before.active or before.pid == 0 or alarm_before is None:
        warn("the panic check failed: the engine's unit or the alarm unit could not be read before the fault "
             "(no fault was injected)")
        return
    if before.restarts:
        # An automatic restart since the count was read: the begin, it and the
        # panic's would be three starts in the unit's window (see in_job).
        new = before.restarts - c.unit_restarts
        if new > 0:
            note_starts(box.ip, new)
        c.unit_restarts = before.restarts
        c.panic_skipped = True
        warn("the panic check was skipped: the engine restarted by itself right before the fault (no fault on top "
             "of that; the gate fails on 'restarted')")
        return
    box.ip.pause(box.ctx, 0)
    note_starts(box.ip)
    c.starts += 1
    try:
        box.call([*SUPERVISE, "inject-fault"], change=True)
    except box.ip.StepError as e:
        warn(f"the panic check failed: the engine took no fault ({e})")
        return
    problems = []
    running = box.wait(lambda: back(read_engine_unit(box), before), PANIC_WAIT_S)
    if not running:
        problems.append(f"the engine was not running again as a new process within {PANIC_WAIT_S:.0f} s")
    elif not box.wait(box.healthy_but_restarted, HEALTH_WAIT_S):
        problems.append("the engine is not healthy after its restart (degraded for more than its restart)")
    elif not box.wait_receiving(job.facts.receiving, RX_WAIT_S):
        problems.append("the RX flows are not back after its restart")
    after = read_engine_unit(box)
    c.panic_restarts = after.restarts - before.restarts if after is not None else None
    if c.panic_restarts is not None and c.panic_restarts > 1:
        note_starts(box.ip, c.panic_restarts - 1)
    if c.panic_restarts != 1:
        problems.append(f"NRestarts rose by {c.panic_restarts}, not by 1")
    if alarm_started_at(box) != alarm_before:
        problems.append("the alarm unit started (or could not be read)")
    try:
        logged = panic_logged(box.call(list(ENGINE_JOURNAL)), before.pid)
    except box.ip.StepError as e:
        warn(f"the engine's journal could not be read ({e})")
        logged = False
    if not logged:
        problems.append("the engine's journal holds no injected panic of the faulted process")
    c.panic = not problems
    if problems:
        warn("the panic check failed: " + "; ".join(problems))


def in_job(job: Job, c: Checks) -> None:
    begin_job(job, c)
    read_versions(job.box, c)
    if c.hil_on:
        set_loop(job, c)
        c.burst = burst(job)
        stop_burst(job)   # one the limit cut short
        if c.loop in ("kept", "set"):   # the computed round trip while our own loop's flow is still there
            c.loop_expected = loop_expected(job.box.device_status(), job.facts.hil_tx[0])
        restore_loop(job, c)
    read_alarm(job.box, c)
    read_restarts(job.box, c)   # before the panic: its one restart is the panic check's
    # The fault only into an engine the job left as it should be: its begin,
    # an automatic restart and the panic's would be three starts in the unit's
    # window (systemd's counter was reset at the begin), so one more crash
    # before the end's reset-failed would leave the engine down.
    if c.hil_on and c.health and c.rx_back and c.unit_restarts == 0 and not c.restarts_unread:
        panic(job, c)
    else:
        c.panic_skipped = True
        warn("the panic check was skipped: the job's engine was not healthy, its RX flows were not back, its spare "
             "outputs were not open, it restarted by itself or its restarts could not be read (no fault on top of "
             "that; the gate fails on that word)")


# ---- the status ----

def post(ip, sha: str, passed: bool, description: str, context: str) -> bool:
    """The commit status `context` on the box's build, success or failure,
    its description cut to 140 characters (a user token posts a status);
    False (a warning) when gh refused it."""
    state = "success" if passed else "failure"
    try:
        ip.gh(["api", "-X", "POST", f"repos/{ip.REPO}/statuses/{sha}", "-f", f"state={state}",
               "-f", f"context={context}", "-f", f"description={description[:140]}"])
    except ip.StepError as e:
        warn(f"the status {context} was not posted ({e})")
        return False
    return True


def post_status(ip, sha: str, doc: dict) -> bool:
    """`hil/gen3` on the box's build; False (a warning) when gh refused it."""
    passed = doc["pass"] == 1
    return post(ip, sha, passed, DESC_PASS if passed else DESC_FAIL + ", ".join(doc["failed"]), CONTEXT)


# ---- the command ----

def run(ctx, ip) -> int:
    """`iempc gen3-gate hil|live|soak|reboot|reset` (dev time, locked); `latency` (any time, no lock)."""
    if ctx.args.gate != "soak" and getattr(ctx.args, "minutes", None) is not None:
        raise ip.Refused("gen3-gate: --minutes is the soak gate's only (nothing was called)")
    if ctx.args.gate != "soak" and getattr(ctx.args, "restart_clock", False):
        raise ip.Refused("gen3-gate: --restart-clock is the soak gate's only (nothing was called)")
    if ctx.args.gate == "live":
        import iempc_gen3_live   # it imports this module: imported here, never at the top
        return iempc_gen3_live.run(ctx, ip)
    if ctx.args.gate == "soak":
        import iempc_gen3_soak   # it imports this module: imported here, never at the top
        return iempc_gen3_soak.run(ctx, ip)
    if ctx.args.gate == "latency":
        return run_latency(ctx, ip)
    if ctx.args.gate in ("reboot", "reset", "powercut"):
        import iempc_gen3_reboot   # it imports this module: imported here, never at the top
        return iempc_gen3_reboot.run(ctx, ip, ctx.args.gate)
    if ctx.args.gate != "hil":
        raise ip.Refused(f"gen3-gate: {ctx.args.gate!r} is not a gate of this build (hil, live, soak, reboot, reset, latency)")
    host = g3.gen3_host(ip, ctx.env, WORDS)
    dante = dante_ip(ip, ctx.env)
    name = own_name(ip, ctx.env)
    box = Box(ip, ctx, host)
    facts = preflight(box, dante)
    refuse_foreign(ip, facts, name)
    if facts.left:
        end_left(box, facts)
    refuse_over_budget(ip, facts, 3, "the job's begin, the panic's restart and the job's end: nothing was changed"
                       + ("; the HIL job a dead run left was ended" if facts.left else ""))
    job, c = Job(box, facts, flags=PANIC_FLAGS), Checks(rx_channels=len(facts.receiving))
    try:
        in_job(job, c)
    except ip.EventNow:
        stop_burst(job)
        restore_loop(job, None)
        end_job(job, None, wait=False)
        raise
    except BaseException:
        stop_burst(job)
        restore_loop(job, None)
        end_job(job, None, wait=True)
        raise
    c.end_ok = end_job(job, c, wait=True)
    doc = verdict(c, facts.hil_tx, facts.left)
    ip.emit({"gen3_gate": {"hil": doc}})
    if c.sha is None:
        warn(f"the box's engine names no CI build: no {CONTEXT} status was posted")
        return 1
    posted = post_status(ip, c.sha, doc)
    return 0 if doc["pass"] == 1 and posted else 1
