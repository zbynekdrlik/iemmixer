"""Tests of scripts/gen3/nic-standard-apply (#148): the box's wired NICs set
to dstack's NIC standard, mismatches only. A stand-in ethtool first on PATH
plays each NIC (its state a JSON file a NIC, every call logged) and
IEM_NIC_SYS points at a sysfs tree of the test's own. The standard is a
synthetic one of dstack's schema 2 shape (the real one is pinned by tag and
fetched at provision; its checker is verify_box's verdict)."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
APPLY = HERE / "nic-standard-apply"

FAKE_ETHTOOL = r'''
import json, os, sys

STATE = os.environ["FAKE_NIC_STATE"]
args = sys.argv[1:]
with open(os.path.join(STATE, "calls.log"), "a", encoding="utf-8") as f:
    f.write(json.dumps(args) + "\n")
SHORT = {"rx": "rx-checksumming", "tx": "tx-checksumming", "sg": "scatter-gather",
         "tso": "tcp-segmentation-offload", "gso": "generic-segmentation-offload",
         "gro": "generic-receive-offload", "rxvlan": "rx-vlan-offload", "txvlan": "tx-vlan-offload"}


def load(iface):
    path = os.path.join(STATE, iface + ".json")
    if not os.path.exists(path):
        sys.stderr.write(f"netlink error: no device matches name ({iface})\n")
        sys.exit(1)
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def save(iface, nic):
    if nic.get("ignore"):
        return
    with open(os.path.join(STATE, iface + ".json"), "w", encoding="utf-8") as f:
        json.dump(nic, f)


def refuse(nic, option):
    if option in nic.get("refuse", []):
        sys.stderr.write("netlink error: Operation not supported\n")
        sys.exit(75)


option, iface = args[0], args[1]
nic = load(iface)
if option == "-k":
    print(f"Features for {iface}:")
    for name, value in nic["features"].items():
        print(f"{name}: {value}" + (" [fixed]" if name in nic.get("fixed", []) else ""))
elif option == "-K":
    refuse(nic, option)
    pairs = args[2:]
    assert pairs and len(pairs) % 2 == 0, args
    for name, value in zip(pairs[::2], pairs[1::2]):
        assert name in SHORT, f"ethtool -K takes the short name, not {name}"
        if SHORT[name] in nic.get("fixed", []):
            sys.stderr.write("Could not change any device features\n")
            sys.exit(1)
        nic["features"][SHORT[name]] = value
    save(iface, nic)
elif option == "-g":
    print(f"Ring parameters for {iface}:\nPre-set maximums:\nRX:\t\t256\nTX:\t\t256\n"
          f"Current hardware settings:\nRX:\t\t{nic['ring']['rx']}\nTX:\t\t{nic['ring']['tx']}")
elif option == "-G":
    refuse(nic, option)
    for name, value in zip(args[2::2], args[3::2]):
        nic["ring"][name] = value
    save(iface, nic)
elif option == "-c":
    print(f"Coalesce parameters for {iface}:\nAdaptive RX: n/a  TX: n/a\n"
          f"rx-usecs:\t{nic['coalesce']['rx-usecs']}\ntx-usecs:\t{nic['coalesce']['tx-usecs']}\nrx-frames:\t0")
elif option == "-C":
    refuse(nic, option)
    for name, value in zip(args[2::2], args[3::2]):
        nic["coalesce"][name] = value
    save(iface, nic)
elif option == "-a":
    if nic.get("pause") is None:
        sys.stderr.write("netlink error: Operation not supported\n")
        sys.exit(75)
    print(f"Pause parameters for {iface}:\nAutonegotiate:\ton\nRX:\t\t{nic['pause']['rx']}\nTX:\t\t{nic['pause']['tx']}")
elif option == "-A":
    refuse(nic, option)
    for name, value in zip(args[2::2], args[3::2]):
        nic["pause"][name] = value
    save(iface, nic)
elif option == "--show-eee":
    if nic.get("eee") is None:
        sys.stderr.write("netlink error: Operation not supported\n")
        sys.exit(75)
    print(f"EEE settings for {iface}:\n\tEEE status: {nic['eee']}\n\tTx LPI: disabled")
elif option == "--set-eee":
    refuse(nic, option)
    assert args[2] == "eee" and args[3] in ("on", "off"), args
    nic["eee"] = "disabled" if args[3] == "off" else "enabled - inactive"
    save(iface, nic)
else:
    sys.stderr.write(f"stand-in ethtool: no {option}\n")
    sys.exit(97)
'''

STANDARD = {
    "schema": "dstack-nic-standard/2",
    "version": 10,
    "eee": {"name": "EEE off", "linux": {"off": ["disabled", "not supported"]}},
    "every_nic": {"name": "pause off", "linux": {"keys": ["pause:rx", "pause:tx"], "off": ["off", "not supported"]}},
    "adapters": [
        {"id": "chip-windows", "os": "windows", "match": {"hardware_id": ["PCI\\VEN_10EC"]}, "values": []},
        {"id": "chip-linux", "os": "linux", "match": {"pci": ["10ec:8168"]},
         "driver": {"modules": ["r8169"]},
         "values": [
             {"key": "ring:rx", "expected": "256"},
             {"key": "ring:tx", "expected": "256"},
             {"key": "coalesce:rx-usecs", "expected": "0"},
             {"key": "coalesce:tx-usecs", "expected": "0"},
             {"key": "pause:rx", "expected": "off"},
             {"key": "pause:tx", "expected": "off"},
             {"key": "eee:status", "expected": ["disabled", "not supported"]},
             {"key": "feature:tcp-segmentation-offload", "expected": "off", "profile": "low_latency"},
             {"key": "feature:generic-segmentation-offload", "expected": "off", "profile": "low_latency"},
             {"key": "feature:rx-checksumming", "expected": "on"},
             {"key": "feature:scatter-gather", "expected": "on"},
             {"key": "feature:generic-receive-offload", "expected": None, "status": "report"},
             {"key": "feature:rx-vlan-offload", "expected": "on", "compare": "contains"},
             {"key": "link:autoneg", "expected": "on"},
             {"key": "link:speed", "expected": "1000Mb/s"},
             {"key": "pci:power/control", "expected": "on"},
         ]},
    ],
}

AT_STANDARD = {
    "features": {"rx-checksumming": "on", "tx-checksumming": "on", "scatter-gather": "on",
                 "tcp-segmentation-offload": "off", "generic-segmentation-offload": "off",
                 "generic-receive-offload": "on", "rx-vlan-offload": "on"},
    "ring": {"rx": "256", "tx": "256"},
    "coalesce": {"rx-usecs": "0", "tx-usecs": "0"},
    "pause": {"rx": "off", "tx": "off"},
    "eee": "disabled",
}
ALL_WRONG = {
    "features": {"rx-checksumming": "off", "tx-checksumming": "on", "scatter-gather": "off",
                 "tcp-segmentation-offload": "on", "generic-segmentation-offload": "on",
                 "generic-receive-offload": "off", "rx-vlan-offload": "off"},
    "ring": {"rx": "128", "tx": "64"},
    "coalesce": {"rx-usecs": "50", "tx-usecs": "0"},
    "pause": {"rx": "on", "tx": "on"},
    "eee": "enabled - inactive",
}
READS = {"-k", "-g", "-c", "-a", "--show-eee"}


class Box(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.sys = self.tmp / "sys"
        self.net = self.sys / "class/net"
        self.net.mkdir(parents=True)
        self.state = self.tmp / "state"
        self.state.mkdir()
        bin_dir = self.tmp / "bin"
        bin_dir.mkdir()
        fake = bin_dir / "ethtool"
        fake.write_text(f"#!{sys.executable}\n{FAKE_ETHTOOL}", encoding="utf-8")
        fake.chmod(0o755)
        self.standard = self.tmp / "nic-standard.json"
        self.write_standard(STANDARD)
        self.env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
                    "IEM_NIC_SYS": str(self.net), "FAKE_NIC_STATE": str(self.state)}

    def write_standard(self, std: dict) -> None:
        self.standard.write_text(json.dumps(std), encoding="utf-8")

    def nic(self, name: str, state: dict | None, ids: tuple[str, str] = ("0x10ec", "0x8168"),
            driver: str = "r8169", power: str = "on", **extra) -> None:
        """A PCI NIC: its sysfs node (ids, class, driver, runtime PM, type 1)
        and the stand-in's state (None: no state, a wired NIC ethtool cannot
        read)."""
        dev = self.sys / "devices/pci0000:00" / name
        (dev / "power").mkdir(parents=True)
        (dev / "vendor").write_text(ids[0] + "\n")
        (dev / "device").write_text(ids[1] + "\n")
        (dev / "class").write_text("0x020000\n")
        (dev / "power/control").write_text(power + "\n")
        drv = self.sys / "bus/pci/drivers" / driver
        drv.mkdir(parents=True, exist_ok=True)
        (dev / "driver").symlink_to(drv)
        node = self.net / name
        node.mkdir()
        (node / "device").symlink_to(dev)
        (node / "type").write_text("1\n")
        if state is not None:
            self.put(name, {**json.loads(json.dumps(state)), **extra})

    def put(self, name: str, nic: dict) -> None:
        (self.state / f"{name}.json").write_text(json.dumps(nic), encoding="utf-8")

    def get(self, name: str) -> dict:
        return json.loads((self.state / f"{name}.json").read_text(encoding="utf-8"))

    def power(self, name: str) -> str:
        return (self.sys / "devices/pci0000:00" / name / "power/control").read_text().strip()

    def run_apply(self, *args: str) -> subprocess.CompletedProcess:
        argv = list(args) or ["--profile", "low_latency"]
        return subprocess.run([str(APPLY), "--standard", str(self.standard), *argv], env=self.env,
                              stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)

    def calls(self) -> list[list[str]]:
        log = self.state / "calls.log"
        if not log.exists():
            return []
        return [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]

    def writes(self) -> list[list[str]]:
        return [c for c in self.calls() if c[0] not in READS]


class ApplyTests(Box):
    def test_a_box_at_the_standard_is_read_and_left_as_it_is(self) -> None:
        self.nic("nicz1", AT_STANDARD)
        self.nic("nicz2", AT_STANDARD)
        r = self.run_apply()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [])
        self.assertEqual(self.power("nicz1"), "on")
        self.assertIn("nic-standard v10, profile low_latency, 2 wired NIC(s)", r.stdout)
        self.assertEqual(r.stdout.strip().splitlines()[-1], "nic-standard-apply: set 0 value(s) on 2 wired NIC(s)")
        # Every NIC was read, each family once.
        for name in ("nicz1", "nicz2"):
            self.assertEqual(sorted(c[0] for c in self.calls() if c[1] == name), sorted(READS))

    def test_the_live_box_s_case_sets_only_the_down_nic_s_tso_and_gso(self) -> None:
        # 7.12: the Dante NIC at the standard, the down NIC with TSO and GSO on.
        self.nic("nicz1", {**AT_STANDARD, "features": {**AT_STANDARD["features"],
                                                       "tcp-segmentation-offload": "on",
                                                       "generic-segmentation-offload": "on"}})
        self.nic("nicz2", AT_STANDARD)
        r = self.run_apply()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [["-K", "nicz1", "tso", "off", "gso", "off"]])
        self.assertEqual(self.get("nicz1")["features"]["tcp-segmentation-offload"], "off")
        self.assertIn("wired NIC 1 (r8169, pci 10ec:8168, chip-linux): set feature:tcp-segmentation-offload on -> off",
                      r.stdout)
        self.assertEqual(r.stdout.strip().splitlines()[-1], "nic-standard-apply: set 2 value(s) on 2 wired NIC(s)")
        self.assertNotIn("nicz", r.stdout + r.stderr)
        # A second run sets nothing.
        (self.state / "calls.log").unlink()
        r = self.run_apply()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [])

    def test_every_settable_family_is_set_one_call_each_the_link_restarting_ones_last(self) -> None:
        self.nic("nicz1", ALL_WRONG, power="auto")
        r = self.run_apply()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [
            ["-K", "nicz1", "tso", "off", "gso", "off", "rx", "on", "sg", "on"],
            ["-A", "nicz1", "rx", "off", "tx", "off"],
            ["--set-eee", "nicz1", "eee", "off"],
            ["-C", "nicz1", "rx-usecs", "0"],
            ["-G", "nicz1", "rx", "256", "tx", "256"],
        ])
        self.assertEqual(self.power("nicz1"), "on")
        nic = self.get("nicz1")
        self.assertEqual(nic["ring"], {"rx": "256", "tx": "256"})
        self.assertEqual(nic["eee"], "disabled")
        # Never set: a report value (GRO), a non-equals compare (RX VLAN).
        self.assertEqual(nic["features"]["generic-receive-offload"], "off")
        self.assertEqual(nic["features"]["rx-vlan-offload"], "off")
        self.assertEqual(r.stdout.strip().splitlines()[-1], "nic-standard-apply: set 11 value(s) on 1 wired NIC(s)")

    def test_the_normal_profile_leaves_the_low_latency_values_alone(self) -> None:
        self.nic("nicz1", ALL_WRONG)
        r = self.run_apply("--profile", "normal")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(["-K", "nicz1", "rx", "on", "sg", "on"], self.writes())
        self.assertEqual(self.get("nicz1")["features"]["tcp-segmentation-offload"], "on")

    def test_a_nic_without_an_entry_gets_the_every_nic_rules_only(self) -> None:
        self.nic("nicz1", ALL_WRONG, ids=("0x8086", "0x15f3"), driver="igc")
        r = self.run_apply()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [["-A", "nicz1", "rx", "off", "tx", "off"],
                                         ["--set-eee", "nicz1", "eee", "off"]])
        self.assertIn("wired NIC 1 (igc, pci 8086:15f3, no entry)", r.stdout)

    def test_a_nic_without_eee_or_pause_needs_nothing(self) -> None:
        self.nic("nicz1", {**ALL_WRONG, "eee": None, "pause": None}, ids=("0x8086", "0x15f3"), driver="igc")
        r = self.run_apply()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [])

    def test_wireless_virtual_and_non_ethernet_interfaces_are_not_touched(self) -> None:
        self.nic("nicz1", AT_STANDARD)
        self.nic("wlz1", ALL_WRONG)
        (self.net / "wlz1/wireless").mkdir()
        self.nic("wlz2", ALL_WRONG)
        (self.sys / "devices/pci0000:00/wlz2/class").write_text("0x028000\n")
        self.nic("ibz1", ALL_WRONG)
        (self.net / "ibz1/type").write_text("32\n")
        (self.net / "lo").mkdir()
        self.put("lo", ALL_WRONG)
        r = self.run_apply()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [])
        self.assertEqual({c[1] for c in self.calls()}, {"nicz1"})
        self.assertIn("1 wired NIC(s)", r.stdout)

    def test_a_value_that_does_not_read_is_never_set(self) -> None:
        self.nic("nicz1", None)
        r = self.run_apply()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [])
        self.assertEqual(self.power("nicz1"), "on")

    def test_a_dry_run_sets_nothing_and_says_what_it_would(self) -> None:
        self.nic("nicz1", ALL_WRONG, power="auto")
        before = self.get("nicz1")
        r = self.run_apply("--profile", "low_latency", "--dry-run")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.writes(), [])
        self.assertEqual(self.get("nicz1"), before)
        self.assertEqual(self.power("nicz1"), "auto")
        self.assertIn("wired NIC 1 (r8169, pci 10ec:8168, chip-linux): would set ring:rx 128 -> 256", r.stdout)
        self.assertEqual(r.stdout.strip().splitlines()[-1],
                         "nic-standard-apply: would set 11 value(s) on 1 wired NIC(s)")

    def test_a_refused_set_fails_the_run_and_names_no_interface(self) -> None:
        self.nic("nicz1", ALL_WRONG, refuse=["-G"])
        r = self.run_apply()
        self.assertEqual(r.returncode, 1)
        self.assertIn("nic-standard-apply: ethtool -G failed (exit 75): netlink error: Operation not supported",
                      r.stderr)
        self.assertNotIn("nicz", r.stderr)
        self.assertNotIn("set 11 value(s)", r.stdout)

    def test_a_fixed_feature_that_cannot_change_fails_the_run(self) -> None:
        self.nic("nicz1", {**AT_STANDARD, "features": {**AT_STANDARD["features"], "tcp-segmentation-offload": "on"},
                           "fixed": ["tcp-segmentation-offload"]})
        r = self.run_apply()
        self.assertEqual(r.returncode, 1)
        self.assertIn("ethtool -K failed (exit 1): Could not change any device features", r.stderr)

    def test_a_value_that_does_not_hold_after_its_set_fails_the_run(self) -> None:
        self.nic("nicz1", {**AT_STANDARD, "eee": "enabled - active"}, ignore=True)
        r = self.run_apply()
        self.assertEqual(r.returncode, 1)
        self.assertIn("nic-standard-apply: wired NIC 1: eee:status reads enabled after it was set to disabled",
                      r.stderr)

    def test_a_standard_it_cannot_read_is_exit_2_with_nothing_read(self) -> None:
        self.nic("nicz1", ALL_WRONG)
        for std, why in (("not json", "could not be read"),
                         ({**STANDARD, "schema": "dstack-nic-standard/1"}, "is not dstack-nic-standard/2"),
                         ({**STANDARD, "version": 9}, "version is not 10 or later"),
                         ({k: v for k, v in STANDARD.items() if k != "every_nic"}, "has no eee, every_nic"),
                         ({**STANDARD, "eee": {"linux": {"off": []}}}, "not a list of words")):
            with self.subTest(why=why):
                if isinstance(std, str):
                    self.standard.write_text(std, encoding="utf-8")
                else:
                    self.write_standard(std)
                r = self.run_apply()
                self.assertEqual(r.returncode, 2, r.stdout)
                self.assertIn(why, r.stderr)
                self.assertEqual(self.calls(), [])
        r = subprocess.run([str(APPLY)], env=self.env, capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 2)


if __name__ == "__main__":
    unittest.main()
