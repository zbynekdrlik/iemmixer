#!/usr/bin/env bash
# The remote commands name this script's own constant paths, expanded here on purpose.
# shellcheck disable=SC2029
set -euo pipefail
# Puts dstack's mDNS hub (dmdns) on the Gen 3 box and reads it back (#179,
# dstack#612; .claude/rules/gen3-new-box.md). The box's Dante device announces
# itself through it instead of a daemon of its own.
#
#   install-dmdns.sh --host <user@host> --version <vX.Y.Z>
#                    --sha256 <the release asset's sha256> --machine <name>
#
# - The release is pinned, never "latest": the dev box downloads
#   <tag>/dmdns-<tag>-linux-x86_64 and its .sha256 from dstack's releases
#   ($DMDNS_RELEASE_BASE, a test seam); both the release's sum and the
#   downloaded binary's must equal --sha256 before anything reaches the box.
# - --machine is the name the rig's status pages show for this PC, the same
#   dantesync's config has (machine.name); site data, never printed (P6).
# - Refused (exit 1, nothing changed on the box) while the "ide event" flag
#   exists ($IEMMIXER_EVENT_NOW, else ~/.config/iemmixer/EVENT-NOW; again
#   right before the install), when the box's iem-root does not take the
#   binary, and when the staged binary's --version is not the tag's.
# - Installed from ~/.cache/dmdns-install (overwritten, never deleted), each
#   step `sudo -n` (sudo-lines.txt): the binary, dmdns.service of this
#   checkout, /etc/iemmixer/dmdns.env, daemon-reload, enable, restart.
# - Read back: the binary's and the unit's sha256, then the hub's status on
#   the box (127.0.0.1:8712, within GEN3_DMDNS_WAIT_S, 75; its health keeps a
#   passing problem for 60 s): this version, this machine, health ok.
# - Then, on a box with the read-only root (#155), its four files copied into
#   it (`iem-root persist`); without that copy the install fails.
#
# The engine is not restarted here: its device looks for the hub only at its
# start, so the last line says to restart it (verify_box.py's mdns_hub names a
# box whose engine is not linked). Any failure: exit 1, 2 for the command line.

RELEASE_BASE="${DMDNS_RELEASE_BASE:-https://github.com/zbynekdrlik/dstack/releases/download}"
STAGE=.cache/dmdns-install
BIN=/usr/local/bin/dmdns
UNIT_NAME=dmdns.service
UNIT=/etc/systemd/system/$UNIT_NAME
ENVFILE=/etc/iemmixer/dmdns.env
# Its own files, never a folder: a stack unit of a deploy that did not get
# healthy must not reach the read-only root with them.
PERSIST="/usr/local/sbin/iem-root persist $BIN $UNIT /etc/systemd/system/multi-user.target.wants/$UNIT_NAME $ENVFILE"
STATUS="curl -fsS --max-time 3 http://127.0.0.1:8712/api/status"
SSH_OPTS=(-o BatchMode=yes -o ConnectTimeout=10)

die() {
  echo "install-dmdns.sh: $*" >&2
  exit 1
}

usage() {
  echo "install-dmdns.sh: $*" >&2
  echo "usage: install-dmdns.sh --host <user@host> --version <vX.Y.Z> --sha256 <hex> --machine <name>" >&2
  exit 2
}

host="" version="" sha256="" machine=""
while [ $# -gt 0 ]; do
  case "$1" in
    --host | --version | --sha256 | --machine)
      [ $# -ge 2 ] || usage "$1 needs a value"
      case "$1" in
        --host) host="$2" ;;
        --version) version="$2" ;;
        --sha256) sha256="$2" ;;
        --machine) machine="$2" ;;
      esac
      shift 2
      ;;
    *) usage "unknown argument '$1'" ;;
  esac
done
for name in host version sha256 machine; do
  [ -n "${!name}" ] || usage "--$name is missing"
done
case "$host" in -*) usage "--host must be an ssh destination, not an option" ;; esac
[[ "$version" =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]] || usage "--version is not a release tag vX.Y.Z"
semver="${BASH_REMATCH[1]}"
[[ "$sha256" =~ ^[0-9a-f]{64}$ ]] || usage "--sha256 is not 64 lowercase hex digits"
[[ "$machine" =~ ^[a-z0-9][a-z0-9-]{0,62}$ ]] || usage "--machine is not a machine name (a-z, 0-9, -)"

flag="${IEMMIXER_EVENT_NOW:-$HOME/.config/iemmixer/EVENT-NOW}"
refuse_event() {
  [ ! -e "$flag" ] || die "$flag exists: an event is on; dmdns is installed only in dev time ($1)"
}
refuse_event "nothing was downloaded or changed"

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ -f "$here/$UNIT_NAME" ] || die "$here/$UNIT_NAME is missing"
wait_s="${GEN3_DMDNS_WAIT_S:-75}"
[[ "$wait_s" =~ ^[0-9]+$ ]] || die "GEN3_DMDNS_WAIT_S is not a whole number of seconds"

work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
asset="dmdns-$version-linux-x86_64"
curl -fsSL -o "$work/dmdns" "$RELEASE_BASE/$version/$asset" ||
  die "the download of $asset failed: nothing was copied"
curl -fsSL -o "$work/dmdns.sha256" "$RELEASE_BASE/$version/$asset.sha256" ||
  die "the download of $asset.sha256 failed: nothing was copied"
released="$(awk 'NR == 1 { print tolower($1) }' "$work/dmdns.sha256")"
[ "$released" = "$sha256" ] ||
  die "the release's $asset.sha256 names '$released', not --sha256 $sha256: nothing was copied"
actual="$(sha256sum "$work/dmdns" | cut -d' ' -f1)"
[ "$actual" = "$sha256" ] || die "the downloaded $asset's sha256 is $actual, not $sha256: nothing was copied"
chmod 0755 "$work/dmdns"
cp -- "$here/$UNIT_NAME" "$work/$UNIT_NAME"
unit_sha="$(sha256sum "$work/$UNIT_NAME" | cut -d' ' -f1)"
printf 'IEM_MACHINE=%s\n' "$machine" > "$work/dmdns.env"

# The read-only root (#155): whether the install must be copied into it.
survey="$(ssh "${SSH_OPTS[@]}" "$host" ": install-dmdns survey
if [ -x /usr/local/sbin/iem-root ]; then
  echo \"root \$(/usr/local/sbin/iem-root status)\"
  grep -qF $BIN /usr/local/sbin/iem-root || echo iem-root-old
fi")" || die "the survey of the box failed: nothing was copied"
root="$(awk '$1 == "root" { print $2 }' <<< "$survey")"
copy=""
case "$root" in
  protected | lower-writable)
    copy=1
    ! grep -qx iem-root-old <<< "$survey" ||
      die "the box's iem-root does not take $BIN, so the next boot would run without it: 'sudo iem-root maint' there, reboot, provision.sh, reboot, then install again: nothing was copied"
    ;;
  writable) ;;
  "") ! grep -q '^root' <<< "$survey" || die "iem-root status on the box said nothing: nothing was copied" ;;
  *) die "iem-root status on the box said '$root': nothing was copied" ;;
esac

ssh "${SSH_OPTS[@]}" "$host" mkdir -p "$STAGE" || die "the box's ~/$STAGE could not be made: nothing was copied"
scp -q "${SSH_OPTS[@]}" "$work/dmdns" "$work/$UNIT_NAME" "$work/dmdns.env" "$host:$STAGE/" ||
  die "the copy to the box's ~/$STAGE failed: nothing installed"
echo "install-dmdns.sh: copied to the box's ~/$STAGE"
staged="$(ssh "${SSH_OPTS[@]}" "$host" "$STAGE/dmdns" --version)" ||
  die "the staged dmdns did not run (--version): nothing installed"
[ "$staged" = "dmdns $semver" ] || die "the staged dmdns says '$staged', not dmdns $semver: nothing installed"

refuse_event "copied to ~/$STAGE, nothing installed"
ssh "${SSH_OPTS[@]}" "$host" "set -e
sudo -n install -D -m 0755 $STAGE/dmdns $BIN
sudo -n install -D -m 0644 $STAGE/$UNIT_NAME $UNIT
sudo -n install -D -m 0644 $STAGE/dmdns.env $ENVFILE
sudo -n systemctl daemon-reload
sudo -n systemctl enable dmdns
sudo -n systemctl restart dmdns" ||
  die "the install on the box stopped (its error above); the steps before it stay done: run again once fixed"

installed="$(ssh "${SSH_OPTS[@]}" "$host" sha256sum "$BIN" "$UNIT")" || die "the installed files could not be read"
[ "$installed" = "$sha256  $BIN
$unit_sha  $UNIT" ] || die "$BIN or $UNIT on the box is not the one sent (sha256)"
why="no answer"
for ((left = wait_s; ; left--)); do
  if status="$(ssh "${SSH_OPTS[@]}" "$host" "$STATUS")"; then
    why="$(python3 -c '
import json, sys
try:
    s = json.load(sys.stdin)
    name = (s.get("machine") or {}).get("name")
except (ValueError, AttributeError):
    print("its answer is no status")
    sys.exit(0)
if s.get("version") != sys.argv[1]:
    print("another version answers")
elif name != sys.argv[2]:
    print("it has another machine name")
elif s.get("health") != "ok":
    print("health", s.get("health"))
' "$semver" "$machine" <<< "$status")"
    [ -n "$why" ] || break
  fi
  [ "$left" -gt 0 ] || die "dmdns is installed but not well within $wait_s s: $why (journalctl -u dmdns on the box)${copy:+; once it is well, copy it into the read-only root, or the next boot runs what was there before: sudo $PERSIST}"
  sleep 1
done
if [ -n "$copy" ]; then
  persisted="$(ssh "${SSH_OPTS[@]}" "$host" "sudo -n $PERSIST")" ||
    die "dmdns runs, but its copy into the read-only root failed (sudo $PERSIST on the box): the next boot runs without it"
  echo "install-dmdns.sh: ${persisted##*$'\n'}"
fi
echo "install-dmdns.sh: dmdns $semver runs, health ok; the device takes it at the engine's next start: sudo systemctl restart iem-engine"
