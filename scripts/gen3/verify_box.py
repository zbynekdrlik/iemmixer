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
- journal: journald persistent, 1 GiB, 30 days; /var/log/journal; no rsyslog.
- realtime: linux-image-realtime installed (the apt check holds it);
  /etc/default/grub's GRUB_DEFAULT lines exactly `GRUB_DEFAULT=saved` and its
  GRUB_CMDLINE_LINUX_DEFAULT lines exactly the box's `nproc --all` last three
  CPUs isolated (`isolcpus=domain,managed_irq,a-b nohz_full=a-b rcu_nocbs=a-b
  irqaffinity=0-h`, `0` alone on 4 CPUs); `grub-editenv list`'s saved_entry the newest
  /boot/vmlinuz-*-realtime's title; grub's menu (`sudo -n cat
  /boot/grub/grub.cfg`, root only) holding that command line and the entry
  `menuentry 'Ubuntu, with Linux <version>'` (update-grub made it from the
  settings); /etc/tmpfiles.d/iemmixer-workqueue.conf
  holding exactly the `w` line of the other CPUs' workqueue mask.
- apt: no unattended upgrades (20auto-upgrades, the apt timers and the
  service masked); every installed kernel meta package held (the realtime
  one too).
- sleep: sleep, suspend, hibernate and hybrid-sleep masked.
- swap: an active swap area (the owner's rule for every Linux box).
- clock: dantesync enabled and running; systemd-timesyncd, chrony, ntp,
  time-sync-coordinator, ptp4l, phc2sys and statime neither enabled nor
  running.
- napi: iem-napi enabled and active, irqbalance not running; on the Dante
  interface of /etc/iemmixer/iem-dante.env threaded NAPI 1, each of its NAPI
  threads SCHED_FIFO 60 on core 0, each of its interrupts on core 0.
- nic_standard: dstack's own read-only checker (#148; the pinned
  /usr/local/lib/iemmixer/nic-standard-check.py with the pinned
  nic-standard.json beside it, both provision's) run with `--profile
  low_latency --all` exits 0: every wired NIC, up or down, at dstack's NIC
  standard. Its output names interfaces, so only the keys of its FAIL rows
  are named.
- idle: /etc/tmpfiles.d/iemmixer-idle.conf keeps the CPUs out of C6, C8 and
  C10, and no CPU may enter them (a receiver read 490 us against 240 us, #72).
- display: /etc/udev/rules.d/60-iemmixer-display.rules holds exactly the rule
  keeping every PCI display device out of runtime suspend, the old
  /etc/tmpfiles.d/iemmixer-display.conf (the output poll off) is gone, and
  every PCI display device's power/control reads on (the i915 driver's poll
  wakes a suspended GPU, and the wake held the NIC's core 0.4-2 ms, #72).
- mdns_cap: iem-mdns-cap enabled and active, and `sudo -n /usr/sbin/nft list table inet
  dstack_mdns_cap` (dstack's mDNS cap, #127, dstack#288) succeeds and holds
  both its rules, `limit rate over 10/second` and `limit rate over 50/second`:
  the box's own mDNS to the group is capped, so it never floods the Dante
  network.
- mdns_hub: dmdns (dstack's one Dante mDNS process, #179) enabled and active,
  its status on 127.0.0.1:8712 with health ok (or the warning that passes a minute after an
  engine start), no record renamed, and, while the engine runs, `iem-engine` among the apps
  linked to it.

`tpm2` is 1 when `systemd-creds has-tpm2` says the box has a usable TPM2: the
key `--with-key=auto` sealed the pepper with besides the host key.
`realtime_running` is 1 when /sys/kernel/realtime reads 1 and /proc/cmdline
holds the realtime check's command line: the box booted what provision set
(it does after its next reboot). `root_protected` is 1 when the root is
overlayroot's read-only overlay over /media/root-ro and /data is mounted with
the stack's state folders bound from it (#155, hardcut/harden-root.sh; after
the reboot that follows it). All three are information, never checks. Its output
names no host, user, address, interface or value of a file (P6).
IEM_VERIFY_ROOT prefixes every path it reads, and every command is called by
name: the tests' seams.
"""
from __future__ import annotations

import json
import glob
import os
import re
import subprocess
import sys

ROOT = os.environ.get("IEM_VERIFY_ROOT", "")
SERVICE_USER = "iemmixer"
STACK = ("iem-engine.service", "iem-server.service", "iem-dante.service")
TIME_UNITS = ("systemd-timesyncd.service", "chrony.service", "ntp.service", "time-sync-coordinator.service",
              "ptp4l.service", "phc2sys.service", "statime.service")
APT_UNITS = ("unattended-upgrades.service", "apt-daily.timer", "apt-daily-upgrade.timer")
SLEEP_UNITS = ("sleep.target", "suspend.target", "hibernate.target", "hybrid-sleep.target")
OTHER_UNITS = ("dantesync.service", "iem-napi.service", "irqbalance.service", "iem-mdns-cap.service", "dmdns.service")
UNITS = (*STACK, *TIME_UNITS, *APT_UNITS, *SLEEP_UNITS, *OTHER_UNITS)
KERNEL_PACKAGES = ("linux-generic*", "linux-image-generic*", "linux-headers-generic*", "linux-image-realtime*")
REALTIME_PACKAGE = "linux-image-realtime"
GRUB_SETTINGS = "/etc/default/grub"
GRUB_MENU = "/boot/grub/grub.cfg"
WORKQUEUE_CONF = "/etc/tmpfiles.d/iemmixer-workqueue.conf"
WORKQUEUE_MASK = "/sys/devices/virtual/workqueue/cpumask"
CREDENTIAL = "/etc/credstore.encrypted/iemmixer-pepper"
SUDOERS = "/etc/sudoers.d/iemmixer-gen3"
ALARM = "/etc/systemd/system/iem-alarm@.service"
RESTART_ALARM = "/etc/systemd/system/iem-restart-alarm@.service"
SLICE = "/etc/systemd/system/iem.slice"
TUNNEL_UNIT = "/etc/systemd/system/iem-tunnel.service"
ENGINE_UNIT = "/etc/systemd/system/iem-engine.service"
JOURNAL_CONF = "/etc/systemd/journald.conf.d/50-iemmixer.conf"
JOURNAL = {"Storage": "persistent", "SystemMaxUse": "1G", "MaxRetentionSec": "30day"}
AUTO_UPGRADES = "/etc/apt/apt.conf.d/20auto-upgrades"
NO_UPGRADES = ('APT::Periodic::Update-Package-Lists "0";', 'APT::Periodic::Unattended-Upgrade "0";')
ENVFILE = "/etc/iemmixer/iem-dante.env"
# The stack's state folders, and find's question about them (provision-root.sh
# asks the same): the first path not owned by the service user and its group.
STATE_DIRS = ("/var/lib/iemmixer", "/var/lib/iem-dante")
FOREIGN = ("-not", "-user", SERVICE_USER, "-print", "-quit", "-o", "-not", "-group", SERVICE_USER, "-print", "-quit")
ENABLED = {"enabled", "enabled-runtime", "linked", "linked-runtime", "alias", "indirect"}
RUNNING = {"active", "activating", "deactivating", "reloading", "refreshing"}
PRIORITY = 60
CORE = "0"
FIFO = 1
IFACE = re.compile(r"[A-Za-z0-9_.-]{1,15}")
DISPLAY_RULE = "/etc/udev/rules.d/60-iemmixer-display.rules"
KEEP_AWAKE = 'ACTION=="add|bind", SUBSYSTEM=="pci", ATTR{class}=="0x03*", ATTR{power/control}="on"'
OLD_DISPLAY_CONF = "/etc/tmpfiles.d/iemmixer-display.conf"
PCI_DEVICES = "/sys/bus/pci/devices"
IDLE_CONF = "/etc/tmpfiles.d/iemmixer-idle.conf"
NIC_STANDARD = "/usr/local/lib/iemmixer/nic-standard.json"
NIC_CHECK = "/usr/local/lib/iemmixer/nic-standard-check.py"
IDLE_STATES = (2, 3, 4)   # C6, C8, C10 on the N100
WAKE_DEVICE = "/dev/cpu_dma_latency"
WAKE_GRANT = f"z {WAKE_DEVICE} 0660 root iemmixer - -"
MDNS_TABLE = ("inet", "dstack_mdns_cap")
MDNS_HUB = "http://127.0.0.1:8712/api/status"
MDNS_RATES = ("limit rate over 10/second", "limit rate over 50/second")
IDLE_OFF = (*(f"w /sys/devices/system/cpu/cpu*/cpuidle/state{n}/disable - - - - 1" for n in IDLE_STATES), WAKE_GRANT)
CHECKS = ("user", "units", "boot", "sudoers", "pepper", "no_test_pepper", "state", "journal", "realtime", "apt",
          "sleep", "swap", "clock", "napi", "nic_standard", "display", "idle", "mdns_cap", "mdns_hub")


class Failed(Exception):
    """A check that does not pass, with its fixed reason."""


def at(path: str) -> str:
    return ROOT + path


def run(*argv: str) -> subprocess.CompletedProcess:
    """A command, its stdin closed (this script itself may be stdin)."""
    try:
        return subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
    except FileNotFoundError:
        raise Failed(f"{argv[0]} is not on the box") from None
    except subprocess.TimeoutExpired:
        raise Failed(f"{argv[0]} did not answer within 30 s") from None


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


def package_status(name: str) -> str:
    """The status word dpkg has for a package, `absent` when it knows none."""
    r = run("dpkg-query", "-W", "-f", "${Status}", name)
    if r.returncode == 1:
        return "absent"
    if r.returncode != 0:
        raise Failed("dpkg-query failed")
    return r.stdout.split()[-1]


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


def check_journal(box: Box) -> None:
    section, keys = "", {}
    for raw in read(JOURNAL_CONF).splitlines():
        line = raw.strip()
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1]
        elif section == "Journal" and "=" in line and not line.startswith(("#", ";")):
            key, _, value = line.partition("=")
            keys[key.strip()] = value.strip()
    if any(keys.get(key) != value for key, value in JOURNAL.items()):
        raise Failed("journald is not persistent, 1G, 30day")
    if not os.path.isdir(at("/var/log/journal")):
        raise Failed("no /var/log/journal")
    if package_status("rsyslog") not in ("absent", "not-installed"):
        raise Failed("rsyslog is installed")


def cpus() -> int:
    """`nproc --all`, the count provision-root.sh's realtime step takes: 4 to 32."""
    r = run("nproc", "--all")
    text = r.stdout.strip()
    if r.returncode != 0 or not re.fullmatch(r"[1-9][0-9]*", text):
        raise Failed("the box's CPUs cannot be counted (nproc --all)")
    if not 4 <= int(text) <= 32:
        raise Failed("the box has fewer than 4 or more than 32 CPUs")
    return int(text)


def realtime_cmdline(n: int) -> str:
    """The kernel command line of provision's realtime step: the last three
    of n CPUs isolated (the engine's pump, the Dante RX and TX threads, one
    each: #167), every interrupt on the others."""
    isolated = f"{n - 3}-{n - 1}"
    others = "0" if n == 4 else f"0-{n - 4}"
    return f"isolcpus=domain,managed_irq,{isolated} nohz_full={isolated} rcu_nocbs={isolated} irqaffinity={others}"


def version_key(version: str) -> list[tuple[int, int, str]]:
    """sort -V's order of kernel versions: runs of digits as numbers."""
    return [(0, int(part), "") if part.isdigit() else (1, 0, part) for part in re.findall(r"[0-9]+|[^0-9]+", version)]


def newest_realtime() -> str | None:
    """The newest /boot/vmlinuz-<version>-realtime's version, None without one."""
    boot = at("/boot")
    versions = [entry[len("vmlinuz-"):] for entry in os.listdir(boot)
                if entry.startswith("vmlinuz-") and entry.endswith("-realtime")
                and os.path.isfile(os.path.join(boot, entry))]
    return max(versions, key=version_key) if versions else None


def check_realtime(box: Box) -> None:
    n = cpus()
    if package_status(REALTIME_PACKAGE) != "installed":
        raise Failed("linux-image-realtime is not installed")
    want = {"GRUB_DEFAULT": "GRUB_DEFAULT=saved",
            "GRUB_CMDLINE_LINUX_DEFAULT": f'GRUB_CMDLINE_LINUX_DEFAULT="{realtime_cmdline(n)}"'}
    found: dict[str, list[str]] = {key: [] for key in want}
    for line in read(GRUB_SETTINGS).splitlines():
        for key in want:
            if re.match(rf"\s*{key}=", line):
                found[key].append(line)
    if any(found[key] != [line] for key, line in want.items()):
        raise Failed("/etc/default/grub does not boot the saved entry with the engine's CPUs isolated")
    version = newest_realtime()
    if version is None:
        raise Failed("no realtime kernel in /boot")
    # Under the overlay root (#155) grub-editenv cannot find the root's device
    # and fails; grubenv is the lower root's file.
    lower = mount_points().get(LOWER) is not None
    r = run("grub-editenv", f"{LOWER}/boot/grub/grubenv", "list") if lower else run("grub-editenv", "list")
    if r.returncode != 0:
        raise Failed("grub-editenv list fails")
    saved = [line[len("saved_entry="):] for line in r.stdout.splitlines() if line.startswith("saved_entry=")]
    if saved != [f"Advanced options for Ubuntu>Ubuntu, with Linux {version}"]:
        raise Failed("grub's saved entry is not the newest realtime kernel")
    # What grub boots is its menu, which update-grub makes from the settings
    # (root only: grub-mkconfig writes it under umask 077).
    r = run("sudo", "-n", "cat", GRUB_MENU)
    if r.returncode != 0:
        raise Failed("grub's menu cannot be read (sudo -n cat)")
    if realtime_cmdline(n) not in r.stdout:
        raise Failed("grub's menu does not boot with the engine's CPUs isolated: run sudo update-grub")
    if f"menuentry 'Ubuntu, with Linux {version}'" not in r.stdout:
        raise Failed("grub's menu has no entry for the newest realtime kernel: run sudo update-grub")
    try:
        lines = [line.strip() for line in read(WORKQUEUE_CONF).splitlines()]
    except FileNotFoundError:
        lines = []
    if [line for line in lines if line and not line.startswith("#")] != [
            f"w {WORKQUEUE_MASK} - - - - {(1 << (n - 3)) - 1:x}"]:
        raise Failed(f"no {WORKQUEUE_CONF} keeping kernel work off the isolated CPUs")


def check_apt(box: Box) -> None:
    lines = {line.strip() for line in read(AUTO_UPGRADES).splitlines()}
    if any(want not in lines for want in NO_UPGRADES):
        raise Failed("20auto-upgrades does not turn unattended upgrades off")
    for pattern in KERNEL_PACKAGES:
        r = run("dpkg-query", "-W", "-f", "${Package} ${Status}\n", pattern)
        if r.returncode > 1:
            raise Failed("dpkg-query failed")
        for line in r.stdout.splitlines():
            words = line.split()
            if len(words) == 4 and words[3] == "installed" and words[1] != "hold":
                raise Failed("an installed kernel package is not held")
    for name in APT_UNITS:
        if box.unit(name).get("UnitFileState") != "masked":
            raise Failed(f"{name} is not masked")


def check_sleep(box: Box) -> None:
    for name in SLEEP_UNITS:
        if box.unit(name).get("UnitFileState") != "masked":
            raise Failed(f"{name} is not masked")


def check_swap(box: Box) -> None:
    if len(read("/proc/swaps").splitlines()) < 2:
        raise Failed("no active swap")


def check_clock(box: Box) -> None:
    owner = box.unit("dantesync.service")
    if owner.get("UnitFileState") != "enabled" or owner.get("ActiveState") != "active":
        raise Failed("dantesync is not enabled and running")
    for name in TIME_UNITS:
        unit = box.unit(name)
        if unit.get("UnitFileState") in ENABLED or unit.get("ActiveState") in RUNNING:
            raise Failed(f"{name} is enabled or running beside dantesync")


def interface() -> str:
    value = None
    for raw in read(ENVFILE).splitlines():
        line = raw.strip()
        if line.startswith("IEM_DANTE_IFACE="):
            value = line.partition("=")[2].strip().strip('"')
    if value is None or not IFACE.fullmatch(value):
        raise Failed("no Dante interface in /etc/iemmixer/iem-dante.env")
    return value


def napi_threads(iface: str) -> list[str]:
    """The pids of the interface's NAPI threads (napi/<interface>-<id>)."""
    pids = []
    proc = at("/proc")
    for entry in os.listdir(proc):
        if not entry.isdigit():
            continue
        try:
            with open(os.path.join(proc, entry, "comm"), encoding="utf-8") as f:
                comm = f.read().strip()
        except FileNotFoundError:
            continue
        prefix = f"napi/{iface}-"
        if comm.startswith(prefix) and comm[len(prefix):].isdigit():
            pids.append(entry)
    return sorted(pids, key=int)


def interface_irqs(iface: str) -> list[str]:
    """The interrupts a line of /proc/interrupts names the interface on."""
    irqs = []
    for line in read("/proc/interrupts").splitlines():
        words = line.split()
        if not words or not re.fullmatch(r"\d+:", words[0]):
            continue
        if any(w.rstrip(",") == iface or w.rstrip(",").startswith(iface + "-") for w in words[1:]):
            irqs.append(words[0][:-1])
    return irqs


def check_napi(box: Box) -> None:
    unit = box.unit("iem-napi.service")
    if unit.get("UnitFileState") != "enabled" or unit.get("ActiveState") != "active":
        raise Failed("iem-napi is not enabled and active")
    if box.unit("irqbalance.service").get("ActiveState") in RUNNING:
        raise Failed("irqbalance runs")
    iface = interface()
    if read(f"/sys/class/net/{iface}/threaded").strip() != "1":
        raise Failed("threaded NAPI is off on the Dante interface")
    pids = napi_threads(iface)
    if not pids:
        raise Failed("the Dante interface has no NAPI thread")
    for pid in pids:
        fields = read(f"/proc/{pid}/stat").rsplit(") ", 1)[1].split()
        if (int(fields[38]), int(fields[37])) != (FIFO, PRIORITY):
            raise Failed("a NAPI thread is not SCHED_FIFO 60")
        cpus = [line.split("\t", 1)[1].strip() for line in read(f"/proc/{pid}/status").splitlines()
                if line.startswith("Cpus_allowed_list:")]
        if cpus != [CORE]:
            raise Failed("a NAPI thread is not on core 0 alone")
    irqs = interface_irqs(iface)
    if not irqs:
        raise Failed("no interrupt names the Dante interface")
    for irq in irqs:
        if read(f"/proc/irq/{irq}/smp_affinity_list").strip() != CORE:
            raise Failed("an interrupt of the Dante interface is not on core 0 alone")


def check_nic_standard(box: Box) -> None:
    if not os.path.isfile(at(NIC_STANDARD)) or not os.path.isfile(at(NIC_CHECK)):
        raise Failed("dstack's NIC standard or its checker is not installed (provision installs them)")
    try:
        r = subprocess.run([sys.executable, "-I", at(NIC_CHECK), "--standard", at(NIC_STANDARD),
                            "--profile", "low_latency", "--all"],
                           stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
    except subprocess.TimeoutExpired:
        raise Failed("dstack's checker did not answer within 120 s") from None
    if r.returncode == 0:
        return
    if r.returncode != 1:
        raise Failed(f"dstack's checker could not read the standard (exit {r.returncode})")
    keys: list[str] = []
    for line in r.stdout.splitlines():
        words = line.split()
        if len(words) < 3 or words[0] != "FAIL":
            continue
        # `FAIL  <nic>  <key>  expected=…`; a chip the standard has no entry
        # for reads `FAIL  <nic>  <bus> <id>: no standard …`.
        key = "no entry" if "no standard for this" in line else words[2]
        if key not in keys:
            keys.append(key)
    fails = sum(1 for line in r.stdout.splitlines() if line.startswith("FAIL"))
    raise Failed(f"dstack's checker found {fails} FAIL: {', '.join(keys) or '(no key)'}")


def check_idle(box: Box) -> None:
    try:
        lines = {" ".join(line.split()) for line in read(IDLE_CONF).splitlines()}
    except FileNotFoundError:
        lines = set()
    if not set(IDLE_OFF) <= lines:
        raise Failed(f"no {IDLE_CONF} keeping the CPUs out of deep idle")
    for path in glob.glob(at("/sys/devices/system/cpu/cpu*/cpuidle/state[234]/disable")):
        with open(path, encoding="utf-8") as f:
            if f.read().strip() != "1":
                raise Failed("a CPU may enter deep idle")
    if os.path.exists(at(WAKE_DEVICE)) and os.stat(at(WAKE_DEVICE)).st_mode & 0o060 != 0o060:
        raise Failed("the service user cannot hold the CPU wake latency")


def check_display(box: Box) -> None:
    try:
        lines = [line.strip() for line in read(DISPLAY_RULE).splitlines()
                 if line.strip() and not line.lstrip().startswith("#")]
    except FileNotFoundError:
        lines = []
    if lines != [KEEP_AWAKE]:
        raise Failed(f"no {DISPLAY_RULE} keeping the display devices awake")
    if os.path.lexists(at(OLD_DISPLAY_CONF)):
        raise Failed(f"the old {OLD_DISPLAY_CONF} (the output poll off) is still there")
    for dev in sorted(glob.glob(at(PCI_DEVICES) + "/*")):
        try:
            with open(os.path.join(dev, "class"), encoding="utf-8") as f:
                if not f.read().strip().startswith("0x03"):
                    continue
        except FileNotFoundError:
            continue
        try:
            with open(os.path.join(dev, "power/control"), encoding="utf-8") as f:
                control = f.read().strip()
        except FileNotFoundError:
            control = ""
        if control != "on":
            raise Failed("a display device may runtime-suspend (power/control is not on)")


def check_mdns_cap(box: Box) -> None:
    unit = box.unit("iem-mdns-cap.service")
    if unit.get("UnitFileState") != "enabled" or unit.get("ActiveState") != "active":
        raise Failed("iem-mdns-cap is not enabled and active")
    r = run("sudo", "-n", "/usr/sbin/nft", "list", "table", *MDNS_TABLE)
    if r.returncode != 0:
        raise Failed("the mDNS cap's table is not loaded (sudo -n /usr/sbin/nft list table)")
    for rate in MDNS_RATES:
        if rate not in r.stdout:
            raise Failed(f"the mDNS cap's table has no '{rate}' rule")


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


def realtime_running() -> int:
    """1 when the box runs a PREEMPT_RT kernel booted with the realtime
    check's command line (the words in that order)."""
    try:
        if read("/sys/kernel/realtime").strip() != "1":
            return 0
        words, want = read("/proc/cmdline").split(), realtime_cmdline(cpus()).split()
        return int(any(words[i:i + len(want)] == want for i in range(len(words))))
    except (Failed, OSError, ValueError):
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
    print(json.dumps({"verify": {"pass": passed, **results, "tpm2": tpm2(), "realtime_running": realtime_running(),
                                 "root_protected": root_protected()}},
                     separators=(",", ":")))
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
