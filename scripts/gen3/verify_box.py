"""Read-only acceptance of the Gen 3 box (#72 phase D; rules in
.claude/rules/gen3.md): what provision-root.sh made, and the units deploy.sh
installed, checked on the box as its admin user. provision.sh runs it after the
root script; by hand: `ssh <host> python3 - < scripts/gen3/verify_box.py`
(nothing is left on the box). It changes nothing.

Prints one JSON line of numbers, `{"verify": {"pass": 0|1, "<check>": 0|1, ...,
"tpm2": 0|1, "realtime_running": 0|1, "root_protected": 0|1}}`, names each failing check on stderr
with a fixed reason
(`verify_box: <check>: <reason>`), and exits 0 only when every check passes,
1 otherwise. The checks:

- user: the system user iemmixer (no login, no home folder), its own group,
  the admin (the user running this) in that group.
- units: iem-engine, iem-server and iem-dante installed (loaded), each running
  as iemmixer, none with phase C's 10-user.conf drop-in; iem-alarm@.service
  and iem-restart-alarm@.service (#130) installed as iemmixer; iem.slice (#171)
  installed with the stack's units in it, an installed iem-tunnel.service too. A box no phase D deploy has reached fails here.
- boot: none of the three enabled.
- sudoers: `sudo -n visudo -c` passes and /etc/sudoers.d/iemmixer-gen3 is
  there.
- pepper: `sudo -n stat` of /etc/credstore.encrypted/iemmixer-pepper: 600,
  root, not empty.
- no_test_pepper: `sudo -n find /var/lib/iemmixer -name pepper.test` finds
  none (the server refuses a plain test pepper beside the credential).
- state: `sudo -n find -P /var/lib/iemmixer /var/lib/iem-dante -not -user
  iemmixer -print -quit -o -not -group iemmixer -print -quit` exits 0 and
  finds nothing: the stack's whole state is the service user's (phase C ran
  the stack as the admin; deploy.sh --pins writes site/secrets as iemmixer
  before any unit starts).
- dante_box: dstack's own read-only check (#210) of what every Linux computer
  with Dante sound needs, `sudo -n python3 -I -B
  /usr/local/lib/dstack/dante-box check`, the tool provision installed: the
  journal, the realtime kernel and the free CPUs, no upgrades by themselves,
  sleep, swap, the one clock, the display, the mDNS cap, and the values
  dstack-box.service sets at every boot (packet priority, interrupts, traffic
  limit, NIC standard, idle states, the service user's hold of
  /dev/cpu_dma_latency). Its lines name cards, so only the steps that FAIL
  are named here. The card it sets must be the one the deploy gave the engine.
- mdns_hub: dmdns (dstack's one Dante mDNS process, #179) enabled and active,
  its status on 127.0.0.1:8712 with health ok (or the warning that passes a minute after an
  engine start), no record renamed, and, while the engine runs, `iem-engine` among the apps
  linked to it.

`tpm2` is 1 when `systemd-creds has-tpm2` says the box has a usable TPM2: the
key `--with-key=auto` sealed the pepper with besides the host key.
`realtime_running` is 1 when dante-box's check says no RESTART is due: the box
runs the realtime kernel with the free CPUs provision set (it does after its
next reboot). `root_protected` is 1 when the root is
overlayroot's read-only overlay over /media/root-ro and /data is mounted with
the stack's state folders bound from it (#155, hardcut/harden-root.sh; after
the reboot that follows it). All three are information, never checks. Its output
names no host, user, address, interface or value of a file (P6).
IEM_VERIFY_ROOT prefixes every path it reads, and every command is called by
name: the tests' seams.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tomllib

ROOT = os.environ.get("IEM_VERIFY_ROOT", "")
SERVICE_USER = "iemmixer"
STACK = ("iem-engine.service", "iem-server.service", "iem-dante.service")
UNITS = (*STACK, "dmdns.service")
DANTE_BOX = ("python3", "-I", "-B", "/usr/local/lib/dstack/dante-box", "check")
ENVFILE = "/etc/iemmixer/iem-dante.env"
BOX_SETTINGS = "/etc/dstack/box.toml"
CREDENTIAL = "/etc/credstore.encrypted/iemmixer-pepper"
SUDOERS = "/etc/sudoers.d/iemmixer-gen3"
ALARM = "/etc/systemd/system/iem-alarm@.service"
RESTART_ALARM = "/etc/systemd/system/iem-restart-alarm@.service"
SLICE = "/etc/systemd/system/iem.slice"
TUNNEL_UNIT = "/etc/systemd/system/iem-tunnel.service"
ENGINE_UNIT = "/etc/systemd/system/iem-engine.service"
# The stack's state folders, and find's question about them (provision-root.sh
# asks the same): the first path not owned by the service user and its group.
STATE_DIRS = ("/var/lib/iemmixer", "/var/lib/iem-dante")
FOREIGN = ("-not", "-user", SERVICE_USER, "-print", "-quit", "-o", "-not", "-group", SERVICE_USER, "-print", "-quit")
ENABLED = {"enabled", "enabled-runtime", "linked", "linked-runtime", "alias", "indirect"}
MDNS_HUB = "http://127.0.0.1:8712/api/status"
CHECKS = ("user", "units", "boot", "sudoers", "pepper", "no_test_pepper", "state", "dante_box", "mdns_hub")


class Failed(Exception):
    """A check that does not pass, with its fixed reason."""


def at(path: str) -> str:
    return ROOT + path


def run(*argv: str, timeout: int = 30) -> subprocess.CompletedProcess:
    """A command, its stdin closed (this script itself may be stdin)."""
    try:
        return subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
    except FileNotFoundError:
        raise Failed(f"{argv[0]} is not on the box") from None
    except subprocess.TimeoutExpired:
        raise Failed(f"{argv[0]} did not answer within {timeout} s") from None


def read(path: str) -> str:
    with open(at(path), encoding="utf-8") as f:
        return f.read()


def parse_show(text: str) -> dict[str, dict[str, str]]:
    """`systemctl show` of several units: a block a unit, named by its Id."""
    units: dict[str, dict[str, str]] = {}
    for block in text.split("\n\n"):
        props = dict(line.split("=", 1) for line in block.splitlines() if "=" in line)
        if props.get("Id"):
            units[props["Id"]] = props
    return units


class Box:
    """What the checks read, each read once."""

    def __init__(self) -> None:
        self._units: dict[str, dict[str, str]] | None = None
        self.restart_due: bool | None = None   # dante-box's word, None without one

    def unit(self, name: str) -> dict[str, str]:
        if self._units is None:
            r = run("systemctl", "show", "--property=Id,LoadState,UnitFileState,ActiveState,User,DropInPaths", *UNITS)
            if r.returncode != 0:
                raise Failed("systemctl show failed")
            self._units = parse_show(r.stdout)
        props = self._units.get(name)
        if props is None:
            raise Failed(f"systemctl show named no {name}")
        return props


def check_user(box: Box) -> None:
    admin = run("id", "-un").stdout.strip()
    pw = run("getent", "passwd", SERVICE_USER)
    if pw.returncode != 0:
        raise Failed("no service user iemmixer")
    _, _, uid, gid, _, home, shell = pw.stdout.strip().split(":")
    if int(uid) >= 1000:
        raise Failed("the service user is no system user")
    if not (shell.endswith("/nologin") or shell in ("/bin/false", "/usr/bin/false")):
        raise Failed("the service user can log in")
    if os.path.lexists(at(home)):
        raise Failed("the service user has a home folder")
    gr = run("getent", "group", SERVICE_USER)
    if gr.returncode != 0:
        raise Failed("no group iemmixer")
    _, _, ggid, members = gr.stdout.strip().split(":")
    if ggid != gid:
        raise Failed("the service user's group is not iemmixer")
    if not admin or admin not in members.split(","):
        raise Failed("the admin is not in the group iemmixer")


def check_units(box: Box) -> None:
    for name in STACK:
        unit = box.unit(name)
        if unit.get("LoadState") != "loaded":
            raise Failed(f"{name} is not installed")
        if unit.get("User") != SERVICE_USER:
            raise Failed(f"{name} does not run as iemmixer")
        if "10-user.conf" in unit.get("DropInPaths", ""):
            raise Failed(f"{name} keeps phase C's 10-user.conf")
    for path in (ALARM, RESTART_ALARM):
        name = os.path.basename(path)
        if not os.path.isfile(at(path)):
            raise Failed(f"{name} is not installed")
        if f"User={SERVICE_USER}" not in (line.strip() for line in read(path).splitlines()):
            raise Failed(f"{name} does not run as iemmixer")
    # The media clock's in-process follower binds UDP 319 (dstack v0.6.23);
    # without the capability it stays silently on dantesync's clock.
    ambient = [line.strip() for line in read(ENGINE_UNIT).splitlines()
               if line.strip().startswith("AmbientCapabilities=")]
    if not any("CAP_NET_BIND_SERVICE" in line.partition("=")[2].split() for line in ambient):
        raise Failed("iem-engine.service cannot bind PTP's UDP 319 (no CAP_NET_BIND_SERVICE)")
    # The stack's share of the CPU it has in common with every login (#171).
    slice_name = os.path.basename(SLICE)
    if not os.path.isfile(at(SLICE)):
        raise Failed(f"{slice_name} is not installed")
    if "CPUWeight=1000" not in (line.strip() for line in read(SLICE).splitlines()):
        raise Failed(f"{slice_name} does not weigh 1000")
    # The tunnel comes from its own installer: judged where it is installed.
    tunnel = os.path.basename(TUNNEL_UNIT)
    for name in (*STACK, *([tunnel] if os.path.isfile(at(TUNNEL_UNIT)) else [])):
        if f"Slice={slice_name}" not in (line.strip() for line in read(f"/etc/systemd/system/{name}").splitlines()):
            raise Failed(f"{name} is not in {slice_name}")


def check_boot(box: Box) -> None:
    # The engine and the server are the deploy's to enable: a box serving the
    # band keeps them enabled, so only the retired standalone device is judged.
    name = "iem-dante.service"
    if box.unit(name).get("UnitFileState") in ENABLED:
        raise Failed(f"{name} is enabled at boot")


def check_sudoers(box: Box) -> None:
    if run("sudo", "-n", "visudo", "-c").returncode != 0:
        raise Failed("sudo -n visudo -c fails")
    if not os.path.isfile(at(SUDOERS)):
        raise Failed("no /etc/sudoers.d/iemmixer-gen3")


def check_pepper(box: Box) -> None:
    r = run("sudo", "-n", "stat", "-c", "%a.%U.%s", CREDENTIAL)
    if r.returncode != 0:
        raise Failed("the pepper's credential is not there (sudo -n stat)")
    mode, owner, size = r.stdout.strip().split(".")
    if (mode, owner) != ("600", "root"):
        raise Failed("the pepper's credential is not 600 root")
    if int(size) <= 0:
        raise Failed("the pepper's credential is empty")


def check_no_test_pepper(box: Box) -> None:
    r = run("sudo", "-n", "find", "/var/lib/iemmixer", "-name", "pepper.test")
    if r.returncode != 0:
        raise Failed("the service user's folder cannot be searched (sudo -n find)")
    if r.stdout.strip():
        raise Failed("a plain test pepper is on the box")


def check_state(box: Box) -> None:
    r = run("sudo", "-n", "find", "-P", *STATE_DIRS, *FOREIGN)
    if r.returncode != 0:
        raise Failed("the stack's state folders cannot be searched (sudo -n find)")
    if r.stdout.strip():
        raise Failed("a file of the stack's state is not the service user's")


def check_dante_box(box: Box) -> None:
    # It reads every wired card's values with ethtool: some seconds.
    r = run("sudo", "-n", *DANTE_BOX, timeout=120)
    steps = re.findall(r"^(ok|FAIL) +(\S+)$", r.stdout, re.M)
    fails = [name for word, name in steps if word == "FAIL"]
    due = re.search(r"^RESTART\b", r.stdout, re.M) is not None
    # 1 is its word for a FAIL or a RESTART; without either it broke off.
    if not steps or r.returncode != int(bool(fails) or due) or r.stderr.strip():
        raise Failed(f"dante-box check gave no whole answer (exit {r.returncode})")
    box.restart_due = due
    # It judges the card provision named; the engine uses the deploy's.
    if os.path.isfile(at(ENVFILE)):
        nic = tomllib.loads(read(BOX_SETTINGS)).get("dante_nic")
        if f"IEM_DANTE_IFACE={nic}" not in read(ENVFILE).split("\n"):
            raise Failed("dante-box sets another card than the engine's: provision and deploy got different --iface")
    if fails:
        raise Failed(f"dante-box check: FAIL {', '.join(fails)} (the lines: sudo {' '.join(DANTE_BOX)})")


def check_mdns_hub(box: Box) -> None:
    """The box's one Dante mDNS process (#179): up, well, and a running
    engine's device announced through it (a provision runs with the stack
    stopped). A device that started without the hub moves to it within 10 s
    (from 3.3.16, dstack 1.0.5; an older engine at its next start)."""
    unit = box.unit("dmdns.service")
    if unit.get("UnitFileState") != "enabled" or unit.get("ActiveState") != "active":
        raise Failed("dmdns is not enabled and active (install-dmdns.sh)")
    r = run("curl", "-fsS", "--max-time", "3", MDNS_HUB)
    if r.returncode != 0:
        raise Failed("dmdns does not answer its status")
    status = json.loads(r.stdout)
    if not isinstance(status, dict):
        raise Failed("dmdns's health is not ok")
    if status.get("renamed"):
        raise Failed("another device on the network holds a name of the box's device (dmdns's `renamed`)")
    # For a minute after each engine start the hub warns of the lookups the box's own mDNS cap
    # dropped (50 at once, then 10/s; the device asks again). One that sends none at all is not well.
    counts = status.get("counts")
    passing = status.get("health") == "warn" and isinstance(counts, dict) and counts.get("relayed", 0) > 0
    if status.get("health") != "ok" and not passing:
        raise Failed("dmdns's health is not ok")
    apps = status.get("apps")
    if box.unit("iem-engine.service").get("ActiveState") != "active":
        return
    if not isinstance(apps, list) or "iem-engine" not in apps:
        raise Failed("the engine's device does not use dmdns (it moves to it within 10 s: read again)")


def tpm2() -> int:
    try:
        return int(run("systemd-creds", "has-tpm2").returncode == 0)
    except Failed:
        return 0


# The state folders the hard-cut layout binds from /data (#155): the stack's
# two at least (harden-root.sh binds more where the box has them).
LOWER = "/media/root-ro"  # the overlay root's read-only lower (#155)
HARDCUT_BINDS = ("/var/lib/iemmixer", "/var/lib/iem-dante")


def mount_points() -> dict[str, str]:
    """Each mount point of /proc/self/mountinfo and its file system type;
    empty when it cannot be read."""
    points: dict[str, str] = {}
    try:
        for line in read("/proc/self/mountinfo").splitlines():
            left, _, right = line.partition(" - ")
            points[left.split()[4]] = right.split()[0]
    except (Failed, OSError, ValueError, IndexError):
        return {}
    return points


def root_protected() -> int:
    """1 when the root is the read-only overlay and the stack's state is on /data."""
    points = mount_points()
    return int(points.get("/") == "overlay" and LOWER in points and "/data" in points
               and all(p in points for p in HARDCUT_BINDS))


def main() -> int:
    box = Box()
    results: dict[str, int] = {}
    for name in CHECKS:
        try:
            globals()[f"check_{name}"](box)
            results[name] = 1
        except Failed as failed:
            results[name] = 0
            print(f"verify_box: {name}: {failed}", file=sys.stderr)
        except (OSError, ValueError, IndexError) as e:
            results[name] = 0
            print(f"verify_box: {name}: could not be read ({type(e).__name__})", file=sys.stderr)
    passed = int(all(results.values()))
    print(json.dumps({"verify": {"pass": passed, **results, "tpm2": tpm2(), "realtime_running": int(box.restart_due is False),
                                 "root_protected": root_protected()}},
                     separators=(",", ":")))
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
