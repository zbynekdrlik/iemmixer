"""`iempc gen3-gate reboot` and `iempc gen3-gate reset` (#72, owner 2026-11-01:
the end-to-end tests include a reboot of the box, and the box survives a
sudden power loss without data damage): the box restarted for real, and proven
from outside to serve again with no manual step.

`reboot` is `systemctl reboot`. `reset` is sudden loss as near as software
comes: the kernel's magic SysRq `b` (no sync, no unmount) while the engine
saves, its writes kept up by `Writes`: the engineer's level over the band's
WebSocket, 20 times a second, moved by LOAD_DB and back. `reset` puts the
exact level back afterwards. `powercut` (#155, owner 2026-12-16: the box on
a switched socket, its BIOS powering it on after AC loss) is the real thing:
the same writes, then the socket switched off for POWER_OFF_S and on again
through the two URLs of the private env (GEN3_POWER_OFF_URL,
GEN3_POWER_ON_URL: the site's switch, never in this repository, P6); the
ON press is retried, never left undone, and the box must boot by itself.

Dev time, locked, a box command, (iempc's Spec, as the
other gates). No owner question: the owner approved reboots and hard kills of
the box for robustness (#72, 2026-11-01).

**Before any change** (Refused): `GEN3_HOST`, for `reset` and `powercut` also `LIVE_MEMBER`
(and for `powercut` both power URLs, each an http(s) URL)
(the mint's member); no HIL job left; healthy; a CI build its server names;
every required RX channel Receiving; the TX judge's baseline (BASELINE_S of
reads, a ready clock, a flow reading above PHASE_US); the boot id; the
engine's rev; the sums of the files the band depends on (FILES).

**The verdict**, every check run, words in FAILURES' order:
- not_back: the box did not answer as a new boot within BACK_S;
- not_ready, not_healthy, rx_off: the clock, `health`, or a required RX
  channel not there within READY_S of the restart;
- units: a unit failed, or a unit of UNITS not active;
- no_shaping: no qdisc from the boot's shaping;
- phase: dantesync's phase error at its first lock missing or past PHASE_US.
  The stack goes ready on that lock, so a wide error is TX stamped wrong for
  minutes, late at a receiver at a low latency (#72, 2026-11-02: the FOH
  console's flow at 250 us, every packet late from about -150 us on);
- unlocked: dantesync lost its lock after it;
- tx_late: the packets' judge from the clock's ready on, for TX_WATCH_S
  (#72, 6567516059: late from ready for 3 to 5 minutes). Every RX flow row's
  `lateness_min_ns` is our now less the sender's PTP stamp, least of a
  second, a u64 saturated at 0 (dstack media/rx.rs; a negative counts as 0);
  the senders follow the grandmaster, so our clock behind the band's by d
  lowers every flow by d, clamped at 0: our TX stamped early, late at every
  receiver. The same channels can come back in another number of flows
  (#177), so each sender (the address in `source`) counts once, by its least
  flow; "flow" below is a sender's value. The judge compares the values
  sorted high to low, k-th
  against the baseline's k-th, wherever the baseline's is above 0: a clock
  behind by d moves the highest by -min(d, highest), and a k-th value drops
  at most as far as one flow drops (a low flow reaching 0 drops its own
  lateness; a low-latency sender reads 0 on a healthy box, #72
  2.0.0-dev.68). The baseline is each sorted value's least over BASELINE_S
  of reads with the usual count of flows, its highest above PHASE_US. A
  read with fewer flows (a flow not yet back) is not judged. Fails with no
  read judged, or a sorted value past PHASE_US below the baseline's. A flow
  missing before the restart and back after it only raises the sorted
  values (it can hide part of a shift, never a false fail); one flow gone
  and a new one in the same read can make a false fail, and so can one
  sender's own jitter dipping in the watch more than PHASE_US below its
  least over the baseline's BASELINE_S;
- fs_errors: the kernel's log since the boot names a filesystem or disk error;
- state: current.json unreadable, or a rev below the one before, or below the
  rev the engine says it loaded;
- files: a file of FILES changed;
- build: another build answers;
- level: `reset` only, the engineer's level did not come back.

Numbers only in the line `{"gen3_gate": {"reboot": {...}}}`, then the status
`reboot/gen3` or `reset/gen3` on the box's build. Exit 0 only when it passed
and the status was posted.

iempc.py passes itself in (`ip`), so this module never imports it (#36)."""
from __future__ import annotations

import base64
import json
import math
import os
import re
import socket
import struct
import tempfile
import threading
import time
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import NamedTuple

import iempc_gen3 as g3
import iempc_gen3_gate as gate
import iempc_gen3_soak as soak

BACK_S = 180.0   # the restart to ssh on a new boot
BASELINE_S = 30.0   # the TX judge's baseline is read this long before any change
READY_S = 300.0   # the restart to the clock, health and every required RX channel
TX_WATCH_S = 300.0   # the TX judge reads this long after the clock went ready
SETTLE_S = 20.0   # the writes run this long before the reset, so saves are under way
PHASE_US = 150.0   # past this a receiver at 250 us counted every packet late
LOAD_DB = 0.1   # the writes' move: no one hears it
WRITE_EVERY_S = 0.05
TOKEN_S = 3600
POWER_OFF_S = 10.0   # the socket stays off this long: the box's supply drains, a real cut
PRESS_S = 5.0   # one press of the switch's URL
ON_TRIES = 5   # the ON press is retried this often, a second apart
MIX = "engineer"
STATE = "/var/lib/iemmixer/engine/current.json"
FILES = ("/var/lib/iemmixer/site/iemmixer.toml", "/var/lib/iemmixer/site/roster.toml",
         "/var/lib/iem-dante/state.toml")
UNITS = ("iem-engine", "iem-server", "iem-tunnel", "dstack-box", "dantesync")
BOOT_ID = ("cat", "/proc/sys/kernel/random/boot_id")
REBOOT = (*gate.SUDO, "systemctl", "reboot")
SYSRQ_ON = (*gate.SUDO, "sysctl", "kernel.sysrq=1")
SYSRQ = (*gate.SUDO, "tee", "/proc/sysrq-trigger")
READ_STATE = (*g3.AS_SERVICE, "cat", STATE)
SUMS = (*g3.AS_SERVICE, "sha256sum", *FILES)
DANTESYNC_LOG = (*gate.SUDO, "journalctl", "-u", "dantesync.service", "-b", "-o", "cat", "-n", "3000", "--no-pager",
                 "-q")
KERNEL_LOG = (*gate.SUDO, "journalctl", "-k", "-b", "-o", "cat", "-n", "5000", "--no-pager", "-q")
FAILURES = ("not_back", "not_ready", "not_healthy", "rx_off", "units", "no_shaping", "phase", "unlocked", "tx_late",
            "fs_errors", "state", "files", "build", "level")
ANSI = re.compile(r"\x1b\[[0-9;]*m")
LOCK = re.compile(r"\[PHASE-LOCK\] engaged:.*\be=([-+]?[0-9.]+)us")
FS_ERROR = re.compile(r"EXT4-fs error|EXT4-fs warning|I/O error|Remounting filesystem read-only|Buffer I/O")
LOADED = re.compile(r"state rev (\d+) loaded")


# ---- pure ----

def first_lock(log: str) -> tuple[float | None, int]:
    """(the phase error at dantesync's first lock of this boot, us; how many
    times it lost the lock after it)."""
    error, unlocks = None, 0
    for line in ANSI.sub("", log).splitlines():
        m = LOCK.search(line)
        if m and error is None:
            error = float(m.group(1))
        elif error is not None and "=== UNLOCKED" in line:
            unlocks += 1
    return error, unlocks


def lateness(status) -> list[int] | None:
    """One value for each sender of a status whose clock is ready (pure):
    the least `lateness_min_ns` over its RX flows, a negative as 0 (the
    device's own clamp: it never sends one). The sender is the address of
    the row's `source`; a row without one stands for itself. None when the
    clock is not ready or no flow has a value."""
    if not clock_ready(status if isinstance(status, dict) else None):
        return None
    rx = status.get("rx")
    if not isinstance(rx, list):
        return None
    least: dict[object, int] = {}
    for i, f in enumerate(rx):
        ns = f.get("lateness_min_ns") if isinstance(f, dict) else None
        if type(ns) is not int:
            continue
        source = f.get("source")
        sender = source.rsplit(":", 1)[0] if isinstance(source, str) else i
        least[sender] = min(least.get(sender, max(0, ns)), max(0, ns))
    return list(least.values()) or None


class Baseline(NamedTuple):
    """The TX judge's baseline, read before any change: every flow's
    lateness sorted high to low, each value the least over the reads."""
    ns: tuple[int, ...]


def tx_baseline(statuses) -> Baseline | None:
    """The TX judge's baseline from the statuses read before any change
    (pure): of the reads with the usual count of flows (the most common, a
    tie the fewer: a flow there for a moment must not leave every later
    read unjudged), each sorted value's least. None when no read had a
    ready clock and a flow, or when the highest is not above PHASE_US (a
    clock PHASE_US behind would not show)."""
    reads = [sorted(v, reverse=True) for v in map(lateness, statuses) if v]
    counts = [len(r) for r in reads]
    usual = min(counts, key=lambda n: (-counts.count(n), n), default=0)
    ns = tuple(map(min, zip(*(r for r in reads if len(r) == usual))))
    return Baseline(ns) if ns and ns[0] > PHASE_US * 1000 else None


@dataclass
class Judge:
    """The TX judge: each read's flows sorted high to low, the k-th less
    the baseline's k-th wherever the baseline's is above 0."""
    base: Baseline
    worst_ns: int | None = None   # the most negative shift seen
    reads: int = 0   # reads judged
    partial: int = 0   # reads with fewer flows than the baseline: a flow not yet back, not judged

    def see(self, status) -> None:
        values = lateness(status)
        if values is None:
            return
        if len(values) < len(self.base.ns):
            self.partial += 1
            return
        values.sort(reverse=True)
        shift = min(now - then for now, then in zip(values, self.base.ns) if then)
        self.reads += 1
        self.worst_ns = shift if self.worst_ns is None else min(self.worst_ns, shift)


def fs_errors(log: str) -> int:
    return sum(1 for line in log.splitlines() if FS_ERROR.search(line))


def state_of(text: str) -> tuple[int, float] | None:
    """(rev, the engineer's level) of the engine's state file; None when it
    does not read as one."""
    try:
        payload = json.loads(text)["payload"]
        rev, level = payload["rev"], payload["state"]["mixes"][MIX]["out"]["volume_db"]
    except (ValueError, KeyError, TypeError):
        return None
    if type(rev) is not int or not isinstance(level, (int, float)) or not math.isfinite(level):
        return None
    return rev, float(level)


def loaded_rev(journal: str) -> int | None:
    """The last rev the engine says it loaded (`journalctl -o json` lines).
    journald gives a message with colour codes as a list of bytes."""
    rev = None
    for line in journal.splitlines():
        try:
            message = json.loads(line).get("MESSAGE")
        except (ValueError, AttributeError):
            continue
        if isinstance(message, list):
            message = bytes(b & 255 for b in message if isinstance(b, int)).decode("utf-8", "replace")
        m = LOADED.search(ANSI.sub("", message)) if isinstance(message, str) else None
        if m:
            rev = int(m.group(1))
    return rev


@dataclass
class Seen:
    """What the restart left, read from outside."""
    back_s: float | None = None
    ready_s: float | None = None
    healthy_s: float | None = None
    rx_s: float | None = None
    units_ok: bool = False
    shaped: bool = False
    phase_us: float | None = None
    unlocks: int = 0
    tx_late_us: float | None = None   # the TX judge's worst shift; None: no read judged
    tx_partial: int = 0   # reads with fewer flows than the baseline, not judged
    tx_reads: int = 0
    fs_errors: int | None = None
    rev: int | None = None
    loaded: int | None = None
    sums_same: bool = False
    build_same: bool = False
    level_ok: bool | None = None   # None: the gate wrote no level
    state_read: dict = field(default_factory=dict)


def failed(s: Seen, rev_before: int) -> list[str]:
    """Every check's word, FAILURES' order (pure)."""
    out = []
    if s.back_s is None:
        return ["not_back"]
    for word, bad in (("not_ready", s.ready_s is None), ("not_healthy", s.healthy_s is None),
                      ("rx_off", s.rx_s is None), ("units", not s.units_ok), ("no_shaping", not s.shaped),
                      ("phase", s.phase_us is None or abs(s.phase_us) > PHASE_US), ("unlocked", s.unlocks > 0),
                      ("tx_late", s.tx_late_us is None or s.tx_late_us < -PHASE_US),
                      ("fs_errors", s.fs_errors is None or s.fs_errors > 0),
                      ("state", s.rev is None or s.rev < rev_before or (s.loaded is not None and s.rev < s.loaded)),
                      ("files", not s.sums_same), ("build", not s.build_same), ("level", s.level_ok is False)):
        if bad:
            out.append(word)
    return out


def verdict(kind: str, s: Seen, rev_before: int) -> dict:
    words = failed(s, rev_before)
    return {"pass": int(not words), "kind": kind, "back_s": s.back_s, "ready_s": s.ready_s, "healthy_s": s.healthy_s,
            "rx_s": s.rx_s, "phase_us": s.phase_us, "unlocks": s.unlocks, "tx_late_us": s.tx_late_us, "tx_partial": s.tx_partial,
            "tx_reads": s.tx_reads, "fs_errors": s.fs_errors,
            "rev_before": rev_before, "rev": s.rev, "rev_loaded": s.loaded, "failed": words}


# ---- the writes ----

def ws_frame(text: str) -> bytes:
    data, mask = text.encode(), os.urandom(4)
    size = bytes([0x80 | len(data)]) if len(data) < 126 else bytes([0xFE]) + struct.pack(">H", len(data))
    return bytes([0x81]) + size + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data))


def level_command(level: float) -> str:
    return json.dumps({"cmd": "SetGlobalLevel", "level_db": level})


def open_mix(host: str, token: str) -> socket.socket:
    """The engineer's mixer socket; OSError when the server does not take it.
    Its answers are drained, so the server's frames never pile up."""
    s = socket.create_connection((host, 80), timeout=5)
    key = base64.b64encode(os.urandom(16)).decode()
    s.sendall((f"GET /ws/{MIX}?proto=3 HTTP/1.1\r\nHost: {host}\r\nCookie: {g3.COOKIE}={token}\r\nUpgrade: websocket\r\n"
               f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
    if b" 101 " not in s.recv(4096).split(b"\r\n", 1)[0]:
        s.close()
        raise OSError("the mixer socket was refused")

    def drain() -> None:
        try:
            while s.recv(65536):
                pass
        except OSError:
            pass
    threading.Thread(target=drain, daemon=True).start()
    return s


class Writes(threading.Thread):
    """The engineer's level moved and back until the box goes away or `stop`."""

    def __init__(self, host: str, token: str, level: float) -> None:
        super().__init__(daemon=True)
        self.host, self.token, self.level = host, token, level
        self.done = threading.Event()
        self.sent = 0

    def run(self) -> None:
        try:
            s = open_mix(self.host, self.token)
            while not self.done.wait(WRITE_EVERY_S):
                s.sendall(ws_frame(level_command(self.level - LOAD_DB * (self.sent % 2))))
                self.sent += 1
        except OSError:
            pass


def put_back(host: str, token: str, level: float) -> bool:
    try:
        s = open_mix(host, token)
        s.sendall(ws_frame(level_command(level)))
        time.sleep(1.0)
        s.close()
    except OSError:
        return False
    return True


# ---- the box ----

def boot_id(box: gate.Box) -> str | None:
    try:
        return box.call(list(BOOT_ID), event="ignore", timeout=15).strip() or None
    except box.ip.StepError:
        return None


def read_state(box: gate.Box) -> tuple[int, float] | None:
    try:
        return state_of(box.call(list(READ_STATE), event="ignore", timeout=15))
    except box.ip.StepError:
        return None


class ClockNotReady(Exception):
    """No baseline read had a ready clock."""


def sample_baseline(box: gate.Box, first: dict | None) -> Baseline | None:
    """The TX judge's baseline (`tx_baseline`) from `first` and BASELINE_S
    of reads after it: None when its highest flow is not above PHASE_US;
    ClockNotReady when no read had a ready clock."""
    statuses = [first]
    end = time.monotonic() + BASELINE_S

    def sampled() -> bool:
        statuses.append(box.device_status())
        return time.monotonic() >= end
    box.wait(sampled, BASELINE_S)
    if not any(map(clock_ready, statuses)):
        raise ClockNotReady
    return tx_baseline(statuses)


def receives(status: dict | None, optional: frozenset[int]) -> bool:
    return status is not None and bool(status.get("channels")) and not gate.not_receiving(status, optional)


def clock_ready(status: dict | None) -> bool:
    clock = status.get("clock") if status else None
    return isinstance(clock, dict) and clock.get("ready") == 1


def timed(box: gate.Box, t0: float, test, limit: float) -> float | None:
    """Seconds since `t0` until `test()`; None past `limit` since `t0`."""
    if box.wait(test, max(0.0, limit - (time.monotonic() - t0))):
        return round(time.monotonic() - t0, 1)
    return None


def read(box: gate.Box, words) -> str | None:
    try:
        return box.call(list(words), event="ignore", timeout=30)
    except box.ip.StepError:
        return None


def prove(box: gate.Box, s: Seen, t0: float, sums: str, sha: str, base: Baseline) -> None:
    """Everything read back once the box answers on its new boot. Every
    status read, the waits' included, feeds the TX judge."""
    judge = Judge(base)

    def look() -> dict | None:
        status = box.device_status()
        judge.see(status)
        return status

    s.ready_s = timed(box, t0, lambda: clock_ready(look()), READY_S)
    s.healthy_s = timed(box, t0, box.healthy, READY_S)
    s.rx_s = timed(box, t0, lambda: receives(look(), box.optional), READY_S)
    active = read(box, ["systemctl", "is-active", *UNITS, "||", "true"])
    bad = read(box, ["systemctl", "--failed", "--no-legend"])
    s.units_ok = bad == "" and active is not None and active.split() == ["active"] * len(UNITS)
    s.shaped = "tbf" in (read(box, ["tc", "qdisc", "show"]) or "")
    log = read(box, DANTESYNC_LOG)
    if log is not None:
        s.phase_us, s.unlocks = first_lock(log)
    kernel = read(box, KERNEL_LOG)
    s.fs_errors = None if kernel is None else fs_errors(kernel)
    state = read_state(box)
    s.rev = state[0] if state else None
    journal = read(box, gate.ENGINE_JOURNAL)
    s.loaded = None if journal is None else loaded_rev(journal)
    s.sums_same = read(box, SUMS) == sums
    try:
        s.build_same = soak.box_build(box) == sha
    except box.ip.Refused:
        s.build_same = False
    if s.ready_s is not None:
        end = t0 + s.ready_s + TX_WATCH_S

        def watched() -> bool:
            look()
            return time.monotonic() >= end
        box.wait(watched, max(0.0, end - time.monotonic()))
    s.tx_reads, s.tx_partial = judge.reads, judge.partial
    s.tx_late_us = None if judge.worst_ns is None else round(judge.worst_ns / 1000, 1)


class Cut(NamedTuple):
    off: str
    on: str


def press(url: str) -> None:
    """One POST to the switch (a socket key); any failure raises."""
    with urllib.request.urlopen(urllib.request.Request(url, data=b"", method="POST"), timeout=PRESS_S):
        pass


def power_cut(ip, cut: Cut, sleep=time.sleep) -> float:
    """The socket off, POWER_OFF_S, on again; the time of the OFF press. The
    wait never looks at the event flag: once off, the box is switched on
    again whatever comes. URLs are never printed (P6)."""
    t0 = time.monotonic()
    try:
        press(cut.off)
    except (OSError, ValueError) as e:
        raise ip.Refused(f"no powercut gate: the switch did not take the OFF press ({type(e).__name__}); "
                         "nothing was changed") from None
    sleep(POWER_OFF_S)
    for attempt in range(ON_TRIES):
        try:
            press(cut.on)
            return t0
        except (OSError, ValueError):
            if attempt + 1 < ON_TRIES:
                sleep(1.0)
    raise ip.StepError(f"powercut: the switch did not take the ON press {ON_TRIES} times: the box's socket may "
                       "still be off, press its ON key by hand (GEN3_POWER_ON_URL)")


def cut_of(ip, env: dict[str, str]) -> Cut:
    urls = {key: env.get(key, "") for key in ("GEN3_POWER_OFF_URL", "GEN3_POWER_ON_URL")}
    for key, url in urls.items():
        if not re.fullmatch(r"https?://\S+", url):
            raise ip.Refused(f"gen3-gate: {key} of the private env is not an http(s) URL (the powercut gate's "
                             "switch; nothing was changed)")
    return Cut(urls["GEN3_POWER_OFF_URL"], urls["GEN3_POWER_ON_URL"])


def restart(box: gate.Box, kind: str, cut: Cut | None = None) -> float:
    """The restart sent; its time. A reset's call never answers."""
    if kind == "reboot":
        try:
            box.call(list(REBOOT), change=True, timeout=30)
        except box.ip.StepError:
            pass   # ssh may lose the box before it answers: the new boot id judges it
        return time.monotonic()
    if kind == "powercut":
        return power_cut(box.ip, cut)
    box.call(list(SYSRQ_ON), change=True, timeout=30)
    t0 = time.monotonic()
    try:
        box.call(list(SYSRQ), change=True, event="ignore", stdin="b", timeout=8)
    except box.ip.StepError:
        pass
    return t0


# ---- the command ----

def run(ctx, ip, kind: str) -> int:
    """`iempc gen3-gate reboot|reset|powercut` (dev time, locked)."""
    host = g3.gen3_host(ip, ctx.env, gate.WORDS)
    member = ctx.env.get("LIVE_MEMBER", "")
    writes_too = kind in ("reset", "powercut")
    if writes_too and not soak.ID.fullmatch(member):
        raise ip.Refused(f"gen3-gate: LIVE_MEMBER of the private env is not an id (the {kind} gate's token mint)")
    cut = cut_of(ip, ctx.env) if kind == "powercut" else None
    box = gate.Box(ip, ctx, host, kind)
    if soak.end_left_job(box) or not box.healthy():
        raise ip.Refused(f"no {kind} gate: the box is not healthy or a HIL job was just ended (nothing was changed)")
    sha = soak.box_build(box)
    status = box.device_status()
    if not receives(status, box.optional):
        raise ip.Refused(f"no {kind} gate: a required RX channel does not receive (nothing was changed)")
    try:
        base = sample_baseline(box, status)
    except ClockNotReady:
        raise ip.Refused(f"no {kind} gate: the clock is not ready, the TX judge has no baseline "
                         "(nothing was changed)") from None
    if base is None:
        raise ip.Refused(f"no {kind} gate: no RX flow reads a lateness above {PHASE_US:g} us, the TX judge could not "
                         f"see a clock {PHASE_US:g} us behind (nothing was changed)")
    before, state, sums = boot_id(box), read_state(box), read(box, SUMS)
    if before is None or state is None or sums is None:
        raise ip.Refused(f"no {kind} gate: the boot id, the engine's state or the files could not be read "
                         "(nothing was changed)")
    rev0, level0 = state
    folder = Path(tempfile.mkdtemp(prefix="gen3-reset-", dir=ip.state_dir()))
    try:
        s, sent = Seen(), 0
        lan = host.rsplit("@", 1)[-1]
        token = ""
        if writes_too:
            path = g3.mint_tokens(ip, ctx, host, member, folder, TOKEN_S, "gen3-gate")
            token = json.loads(path.read_text(encoding="utf-8"))["engineer"]
            writes = Writes(lan, token, level0)
            writes.start()
            try:
                ip.pause(ctx, SETTLE_S)
            except ip.EventNow:   # no restart after a flag: the exact level back, then the event path
                writes.done.set()
                put_back(lan, token, level0)
                raise
            sent = writes.sent
            if not sent:
                writes.done.set()
                raise ip.Refused(f"no {kind} gate: the writes did not reach the box (nothing was changed)")
        try:
            t0 = restart(box, kind, cut)
        except BaseException as e:
            if writes_too:
                writes.done.set()
                if isinstance(e, ip.Refused):   # the switch refused the OFF press: no cut, the level back
                    put_back(lan, token, level0)
            raise
        if writes_too:
            writes.done.set()
        s.back_s = timed(box, t0, lambda: boot_id(box) not in (None, before), BACK_S)
        if s.back_s is not None:
            prove(box, s, t0, sums, sha, base)
        if writes_too and s.back_s is not None:
            put_back(lan, token, level0)
            box.wait(lambda: abs((read_state(box) or (0, math.inf))[1] - level0) < 0.01, 15.0)
            now = read_state(box)
            s.level_ok = now is not None and abs(now[1] - level0) < 0.01
    finally:
        g3.drop_folder(folder)
    doc = verdict(kind, s, rev0)
    doc["writes"] = sent
    ip.emit({"gen3_gate": {kind: doc}})
    passed = doc["pass"] == 1
    description = (f"the Gen 3 box's {kind} passed (iempc gen3-gate {kind})" if passed
                   else f"the Gen 3 box's {kind} failed: " + ", ".join(doc["failed"]))
    posted = gate.post(ip, sha, passed, description, f"{kind}/gen3")
    return 0 if passed and posted else 1
