#!/usr/bin/env bash
# sudoers and dpkg-query formats are literal text here, never shell expansions.
# shellcheck disable=SC2016
set -euo pipefail
# The Gen 3 box's provisioning, run as root on the box (#72 phase D; rules in .claude/rules/gen3.md). provision.sh copies it with
# sudo-lines.txt, dstack's dante-box (dante-box.tar.gz, the release that
# dante-box.ref pins by tag and sha256) and the two values into the admin's
# ~/.cache/iem-gen3-provision and runs it there:
#
#   sudo -n bash .cache/iem-gen3-provision/provision-root.sh --admin <user>
#        --ntp-file <file: the ops dantesync config's ntp_server>
#        --roster-file <file: config/test-roster.toml's [[people]] ids>
#        --iface <the card that carries Dante>
#
# What any Linux computer with Dante sound needs is dante-box's (#210); here
# is what only this mixer needs. Idempotent: each step a line `<step> changed`
# or `<step> unchanged`; a second run changes nothing. It never starts, stops
# or restarts the stack and never reboots the box.
# Refused with nothing changed: not root, the read-only root, dantesync not
# installed (the box's one time owner comes from install-dantesync.sh, never
# from here) or its config not the ops follower config --ntp-file's NTP server
# names, a unit of the stack running, a card that is not there or not the one
# the deploy wrote, an archive that is not the pinned one, a sudoers rule
# sudo-lines.txt renders that visudo refuses. dante-box refuses on its own
# what it cannot work on (a second PTP program, fewer than 4 CPUs), before it
# changes anything.
#
# Steps, in order:
#   user      the system group and user iemmixer (no login, no home), the
#             admin in its group (the device's control socket, health, the
#             live guard).
#   folders   /etc/iemmixer 0755, /etc/credstore.encrypted 0700 root,
#             /var/lib/iemmixer/mint 0700 iemmixer (the gates' tokens).
#   state     the stack's state the service user's: /var/lib/iemmixer and
#             /var/lib/iem-dante 0750 iemmixer:iemmixer (made when missing;
#             one that is a link refused), and when anything under them is
#             another user's or group's (phase C ran the stack as the admin),
#             `chown -R -h` of both, never through a link, read back; modes
#             kept, nothing deleted. systemd's StateDirectory= takes a tree
#             over only at a unit's start (and not when its top folder is
#             right), while deploy.sh --pins writes site/secrets as the
#             service user before any start.
#   pepper    only when absent: 32 random bytes straight into `systemd-creds
#             encrypt --name=pepper --with-key=auto` (the TPM2 with the host
#             key when the box has one, else the host key) under umask 077 as
#             /etc/credstore.encrypted/iemmixer-pepper; never written in
#             clear, never overwritten, never printed.
#   phase-c   phase C's 10-user.conf drop-ins of the three units go (the
#             units name their user since phase D), and the synthetic band's
#             plain test pepper with the PIN hashes made with it
#             (deploy.sh --pins gives every PIN again).
#   dante-box /etc/dstack/box.toml (the card, the service user's group, the
#             stack's units), then `dante-box setup`: the journal, the
#             realtime kernel with the last three CPUs kept free, no upgrades
#             by themselves, no sleep, swap, the one clock, the display, the
#             mDNS cap, and dstack-box.service, which sets the card's packet
#             priority, its traffic limit, the NIC standard and the idle
#             states at every boot. Its own lines are printed indented, every
#             card's name as <card> (P6). After it succeeded the pin goes to
#             /etc/iemmixer/dante-box.ref: gen3-drift reads the version there.
#   old-setup what our own steps for the same values left before #210 goes
#             (OLD_UNITS, OLD_FILES), so that no value is set twice. Only
#             after dante-box succeeded: a run that fails leaves the old
#             set-up whole for the next boot, where it runs before dstack's.
#   stack     none of the stack's units enabled (nothing of it starts at
#             boot).
#   sudoers   /etc/sudoers.d/iemmixer-gen3 (0440): sudo-lines.txt for the
#             admin, NOPASSWD, each program by the absolute path sudo's
#             secure_path finds it at, placeholders expanded; written to a
#             temporary file visudo -cf must pass before it is moved into
#             place. The admin keeps its own passwordless rule until phase G.
#
# IEM_PROVISION_ROOT prefixes every path it reads or writes, and every
# command is called by name: the tests' seams. Exit 1 for a refusal or a
# failure, 2 for its command line. It prints no site value (P6): the admin,
# the NTP server and the interface are never in its output.

R="${IEM_PROVISION_ROOT:-}"
SERVICE_USER=iemmixer
STACK_UNITS=(iem-engine.service iem-server.service iem-dante.service)
CREDENTIAL=/etc/credstore.encrypted/iemmixer-pepper
# The stack's state folders (the units' StateDirectory=), and their paths
# under this run's root.
STATE_DIRS=(/var/lib/iemmixer /var/lib/iem-dante)
STATE_PATHS=("$R${STATE_DIRS[0]}" "$R${STATE_DIRS[1]}")
SECRETS=/var/lib/iemmixer/site/secrets
BOX_SETTINGS=/etc/dstack/box.toml
BOX_PIN=/etc/iemmixer/dante-box.ref
OLD_UNITS=(iem-napi.service iem-mdns-cap.service)
OLD_ORDER=/etc/systemd/system/iem-napi.service.d/10-before-dante-box.conf
OLD_FILES=("$OLD_ORDER" /etc/udev/rules.d/60-iemmixer-display.rules /etc/tmpfiles.d/iemmixer-display.conf
  /etc/tmpfiles.d/iemmixer-idle.conf /etc/tmpfiles.d/iemmixer-workqueue.conf
  /etc/systemd/journald.conf.d/50-iemmixer.conf /etc/iemmixer/dante-mdns-cap.nft
  /usr/local/lib/iemmixer/napi-priority /usr/local/lib/iemmixer/nic-standard-apply
  /usr/local/lib/iemmixer/nic-standard.json /usr/local/lib/iemmixer/nic-standard-check.py)
ENVFILE=/etc/iemmixer/iem-dante.env
SUDOERS=/etc/sudoers.d/iemmixer-gen3
# sudo's secure_path on Ubuntu, in its order: where sudo finds a program the
# admin names without a path, so where the sudoers rule names it.
SECURE_PATH=(/usr/local/sbin /usr/local/bin /usr/sbin /usr/bin /sbin /bin)
SLOTS=(a b)
UNIT_SETS=("iem-dante" "iem-engine" "iem-server" "iem-dante iem-engine" "iem-dante iem-server"
  "iem-engine iem-server" "iem-dante iem-engine iem-server")

die() {
  echo "provision-root.sh: $*" >&2
  exit 1
}

usage() {
  echo "provision-root.sh: $*" >&2
  echo "usage: provision-root.sh --admin <user> --ntp-file <file> --roster-file <file> --iface <name>" >&2
  exit 2
}

# $1 without its leading and trailing white space.
trim() {
  local s="$1"
  s="${s#"${s%%[![:space:]]*}"}"
  s="${s%"${s##*[![:space:]]}"}"
  printf '%s' "$s"
}

admin="" ntp_file="" roster_file="" iface=""
while [ $# -gt 0 ]; do
  case "$1" in
    --admin | --ntp-file | --roster-file | --iface)
      [ $# -ge 2 ] || usage "$1 needs a value"
      case "$1" in
        --admin) admin="$2" ;;
        --ntp-file) ntp_file="$2" ;;
        --roster-file) roster_file="$2" ;;
        --iface) iface="$2" ;;
      esac
      shift 2
      ;;
    *) usage "unknown argument '$1'" ;;
  esac
done
for name in admin ntp_file roster_file iface; do
  [ -n "${!name}" ] || usage "--${name//_/-} is missing"
done
[[ "$admin" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || usage "--admin is not a user name"
case "$admin" in root | "$SERVICE_USER") usage "--admin is the box's admin user, neither root nor $SERVICE_USER" ;; esac
[ -f "$ntp_file" ] || usage "--ntp-file is not a file"
[ -f "$roster_file" ] || usage "--roster-file is not a file"
[[ "$iface" =~ ^[A-Za-z0-9_.-]{1,15}$ ]] || usage "--iface is not an interface name"
members=()
while IFS= read -r line || [ -n "$line" ]; do
  line="$(trim "$line")"
  [ -n "$line" ] || continue
  [[ "$line" =~ ^[A-Za-z0-9_-]{1,64}$ ]] || usage "--roster-file holds a line that is not a plain member id"
  members+=("$line")
done < "$roster_file"
[ "${#members[@]}" -gt 0 ] || usage "--roster-file holds no member id"

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for name in sudo-lines.txt dante-box.tar.gz dante-box.ref; do
  [ -f "$here/$name" ] || die "$here/$name is missing: provision.sh copies it beside this script"
done

# --- What systemd says (read only). ---

# Sets file_state and active_state of the unit $1.
unit_states() {
  local out line
  out="$(systemctl show --property=UnitFileState,ActiveState "$1")"
  file_state="" active_state=""
  while IFS= read -r line; do
    case "$line" in
      UnitFileState=*) file_state="${line#*=}" ;;
      ActiveState=*) active_state="${line#*=}" ;;
    esac
  done <<< "$out"
}

# Whether the unit unit_states read is enabled (at boot, or pulled in by one
# that is) or running.
is_enabled() {
  case "$file_state" in enabled | enabled-runtime | linked | linked-runtime | alias | indirect) return 0 ;; esac
  return 1
}
is_running() {
  case "$active_state" in active | activating | deactivating | reloading | refreshing) return 0 ;; esac
  return 1
}

# --- Writing (each sets changed when it wrote). ---

# $1 mode, $2 owner, $3 group, $4 the box path, $5 the source: installed
# unless the box's file has those bytes, that mode and owner already.
put_file() {
  local dest="$R$4"
  if [ -f "$dest" ] && [ ! -L "$dest" ] && cmp -s -- "$5" "$dest" &&
    [ "$(stat -c '%a %U %G' -- "$dest")" = "${1#0} $2 $3" ]; then
    return 0
  fi
  install -D -m "$1" -o "$2" -g "$3" -- "$5" "$dest"
  changed=1
}

# $1 mode, $2 owner, $3 group, $4 the box path of a folder.
put_dir() {
  local dest="$R$4"
  if [ -d "$dest" ] && [ ! -L "$dest" ] && [ "$(stat -c '%a %U %G' -- "$dest")" = "${1#0} $2 $3" ]; then
    return 0
  fi
  install -d -m "$1" -o "$2" -g "$3" -- "$dest"
  changed=1
}

# --- The sudoers rule. ---

# Sets expanded to the template command $1 with its placeholders expanded:
# {slot} a and b, {member} each roster id, {units} each ordered non-empty
# subset of the stack (as test_deploy.py's expand).
expand_command() {
  local key text choice
  local -a choices next
  expanded=("$1")
  for key in '{slot}' '{member}' '{units}'; do
    [[ "$1" == *"$key"* ]] || continue
    case "$key" in
      '{slot}') choices=("${SLOTS[@]}") ;;
      '{member}') choices=("${members[@]}") ;;
      '{units}') choices=("${UNIT_SETS[@]}") ;;
    esac
    next=()
    for text in "${expanded[@]}"; do
      for choice in "${choices[@]}"; do
        next+=("${text//"$key"/"$choice"}")
      done
    done
    expanded=("${next[@]}")
  done
}

# The absolute path of the program $1: as given, or the first of sudo's
# secure_path folders on the box that holds it.
absolute() {
  local dir
  case "$1" in /*)
    echo "$1"
    return 0
    ;;
  esac
  for dir in "${SECURE_PATH[@]}"; do
    if [ -f "$R$dir/$1" ] && [ -x "$R$dir/$1" ]; then
      echo "$dir/$1"
      return 0
    fi
  done
  die "sudo-lines.txt names $1, which is in none of sudo's secure_path folders on the box: nothing changed"
}

# One argument as sudoers reads it literally: its special characters (and
# fnmatch's) behind a backslash.
escape() {
  local word="$1" out="" c i
  for ((i = 0; i < ${#word}; i++)); do
    c="${word:i:1}"
    case "$c" in
      \\ | ',' | ':' | '=' | '#' | '*' | '?' | '[' | ']' | '!' | '^' | ' ') out+="\\$c" ;;
      *) out+="$c" ;;
    esac
  done
  printf '%s' "$out"
}

# The sudoers file, from sudo-lines.txt: one rule per expanded command, in the
# template's order, none twice.
render_sudoers() {
  local raw line runas command text path word args rule
  local -a words
  local -A seen=()
  cat << 'HEAD'
# The Gen 3 box's sudo rule for its admin user (#72 phase D): written by
# scripts/gen3/provision-root.sh from scripts/gen3/sudo-lines.txt at every
# provision run (never edit it here): each command exactly as a Gen 3 tool
# sends it through `sudo -n`, its program by the absolute path sudo's
# secure_path finds, NOPASSWD. Until phase G the admin also keeps its own
# passwordless rule.
HEAD
  while IFS= read -r raw || [ -n "$raw" ]; do
    line="$(trim "$raw")"
    case "$line" in '' | '#'*) continue ;; esac
    runas="${line%% | *}"
    command="${line#* | }"
    if [ "$runas" = "$line" ] || [ -z "$command" ]; then
      die "sudo-lines.txt has a line that is not '<runas> | <command>': nothing changed"
    fi
    case "$runas" in root | "$SERVICE_USER") ;; *) die "sudo-lines.txt runs a command as neither root nor $SERVICE_USER: nothing changed" ;; esac
    case "$command" in *\'* | *\"* | *\\*) die "sudo-lines.txt has a command with a quote or a backslash: nothing changed" ;; esac
    expand_command "$command"
    for text in "${expanded[@]}"; do
      case "$text" in *'{'* | *'}'*) die "sudo-lines.txt has a placeholder that is none of {slot}, {member}, {units}: nothing changed" ;; esac
      read -r -a words <<< "$text"
      path="$(absolute "${words[0]}")"
      args=""
      for word in "${words[@]:1}"; do
        args+=" $(escape "$word")"
      done
      # A rule without arguments would allow any: "" allows none.
      [ -n "$args" ] || args=' ""'
      rule="$admin ALL=($runas) NOPASSWD: $path$args"
      [ -z "${seen[$rule]:-}" ] || continue
      seen[$rule]=1
      echo "$rule"
    done
  done < "$here/sudo-lines.txt"
}

# The interface deploy.sh wrote (IEM_DANTE_IFACE= of the env file, the last
# line of the key winning); never printed.
env_iface() {
  local line value="" found=0
  while IFS= read -r line || [ -n "$line" ]; do
    line="$(trim "$line")"
    case "$line" in IEM_DANTE_IFACE=*) ;; *) continue ;; esac
    value="$(trim "${line#*=}")"
    value="${value#\"}"
    value="${value%\"}"
    found=1
  done < "$R$ENVFILE"
  if [ "$found" != 1 ] || [[ ! "$value" =~ ^[A-Za-z0-9_.-]{1,15}$ ]]; then
    die "$ENVFILE has no IEM_DANTE_IFACE that is an interface name (deploy.sh --iface writes it)"
  fi
  printf '%s' "$value"
}

# --- Before any step: refusals with nothing changed. ---

[ "$(id -u)" = 0 ] || die "not root: it runs through sudo (provision.sh: sudo -n bash ...): nothing changed"
getent passwd "$admin" > /dev/null || die "--admin names no user of the box: nothing changed"
# The read-only root (#155, hardcut/harden-root.sh): a write here would be
# gone at the next boot. The writable boot is iem-root maint's.
if [ -f "$R/proc/self/mountinfo" ] &&
  awk '{ split($0, s, " - "); n = split(s[1], f, " "); split(s[2], t, " ") } f[5] == "/" { fs = t[1] } END { exit fs != "overlay" }' "$R/proc/self/mountinfo"; then
  die "the root is the read-only overlay: a change here is gone at the next boot; run 'sudo iem-root maint', reboot, then provision: nothing changed"
fi

# dantesync, the box's one time owner, installed from the ops follower config
# (install-dantesync.sh): its config's ntp_server is --ntp-file's.
if [ ! -f "$R/usr/local/bin/dantesync" ] || [ ! -x "$R/usr/local/bin/dantesync" ] ||
  [ ! -f "$R/etc/systemd/system/dantesync.service" ] || [ ! -f "$R/etc/dantesync/config.json" ]; then
  die "dantesync is not installed: the box's one time owner comes from scripts/gen3/install-dantesync.sh (the fleet's pin, the ops follower config); run it first: nothing changed"
fi
why="$(python3 -I - "$R/etc/dantesync/config.json" "$ntp_file" << 'PY'
import json, sys
try:
    with open(sys.argv[1], encoding="utf-8") as f:
        config = json.load(f)
except (OSError, ValueError) as e:
    print(f"cannot be read ({type(e).__name__})")
    sys.exit(0)
with open(sys.argv[2], encoding="utf-8") as f:
    want = f.read().strip()
if not want or "\n" in want:
    print("compared with no NTP server: --ntp-file holds none on one line")
    sys.exit(0)
server = config.get("ntp_server") if isinstance(config, dict) else None
print("" if isinstance(server, str) and server.strip() == want else "a follower of another NTP server")
PY
)" || die "dantesync's config could not be compared (python3 above): nothing changed"
[ -z "$why" ] ||
  die "dantesync's config (/etc/dantesync/config.json) $why: install it from the ops follower config --ntp-from names (install-dantesync.sh --config <it>): nothing changed"
for unit in "${STACK_UNITS[@]}"; do
  unit_states "$unit"
  if is_running; then
    die "$unit is $active_state: provision never touches a running stack; stop it first (sudo systemctl stop iem-server iem-engine iem-dante): nothing changed"
  fi
done
[ -e "$R/sys/class/net/$iface" ] || die "--iface names no network card of the box: nothing changed"
if [ -f "$R$ENVFILE" ] && [ "$(env_iface)" != "$iface" ]; then
  die "--iface is not the Dante card the deploy wrote ($ENVFILE, deploy.sh --iface): nothing changed"
fi
pin="$(cat -- "$here/dante-box.ref")"
[[ "$pin" =~ ^v[0-9]+\.[0-9]+\.[0-9]+\ [0-9a-f]{64}$ ]] ||
  die "dante-box.ref is not one line '<tag> <sha256>': nothing changed"
[ "$(sha256sum < "$here/dante-box.tar.gz")" = "${pin#* }  -" ] ||
  die "dante-box.tar.gz is not the release dante-box.ref pins: nothing changed"

work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
render_sudoers > "$work/sudoers"
visudo -cf "$work/sudoers" > /dev/null ||
  die "the sudoers rule sudo-lines.txt renders does not pass visudo -cf: nothing changed"
tar -xzf "$here/dante-box.tar.gz" -C "$work" --no-same-owner
[ -f "$work/dante-box/__main__.py" ] || die "dante-box.tar.gz holds no dante-box: nothing changed"
cat > "$work/box.toml" << EOF
# The Gen 3 box (#210): what dstack's dante-box sets this computer up for.
# Written by scripts/gen3/provision-root.sh.
dante_nic = "$iface"
program_group = "$SERVICE_USER"
programs = [$(printf '"%s", ' "${STACK_UNITS[@]}" | sed 's/, $//')]
EOF

# --- The steps. ---

step_user() {
  local entry uid gid home shell ggid members
  if ! getent group "$SERVICE_USER" > /dev/null; then
    groupadd --system "$SERVICE_USER"
    changed=1
  fi
  if ! getent passwd "$SERVICE_USER" > /dev/null; then
    useradd --system --gid "$SERVICE_USER" --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin "$SERVICE_USER"
    changed=1
  fi
  entry="$(getent passwd "$SERVICE_USER")"
  IFS=: read -r _ _ uid gid _ home shell <<< "$entry"
  entry="$(getent group "$SERVICE_USER")"
  IFS=: read -r _ _ ggid members <<< "$entry"
  if [[ ! "$uid" =~ ^[0-9]+$ ]] || [ "$uid" -ge 1000 ]; then
    die "the user $SERVICE_USER is no system user: provision makes the service user and changes no other; look at it"
  fi
  [ "$gid" = "$ggid" ] || die "the user $SERVICE_USER's group is not the group $SERVICE_USER: look at it"
  case "$shell" in */nologin | /bin/false | /usr/bin/false) ;; *) die "the user $SERVICE_USER can log in: look at it" ;; esac
  [ ! -e "$R$home" ] || die "the user $SERVICE_USER has a home folder: look at it"
  case ",$members," in
    *",$admin,"*) ;;
    *)
      usermod --append --groups "$SERVICE_USER" "$admin"
      changed=1
      entry="$(getent group "$SERVICE_USER")"
      IFS=: read -r _ _ _ members <<< "$entry"
      case ",$members," in *",$admin,"*) ;; *) die "the admin is not in the group $SERVICE_USER after usermod" ;; esac
      ;;
  esac
}

step_folders() {
  put_dir 0755 root root /etc/iemmixer
  put_dir 0700 root root /etc/credstore.encrypted
  put_dir 0700 "$SERVICE_USER" "$SERVICE_USER" /var/lib/iemmixer/mint
}

# The first path under the stack's state folders (the folders included) that
# is not owned by the service user and its group, empty when none: the
# question verify_box.py's `state` check asks. -P: never through a link.
foreign_state() {
  find -P "${STATE_PATHS[@]}" -not -user "$SERVICE_USER" -print -quit \
    -o -not -group "$SERVICE_USER" -print -quit
}

step_state() {
  local dir found
  for dir in "${STATE_DIRS[@]}"; do
    if [ -L "$R$dir" ] || { [ -e "$R$dir" ] && [ ! -d "$R$dir" ]; }; then
      die "$dir is no folder: the stack's state is never taken over through it; look at it"
    fi
  done
  for dir in "${STATE_DIRS[@]}"; do
    put_dir 0750 "$SERVICE_USER" "$SERVICE_USER" "$dir"
  done
  found="$(foreign_state)" || die "the stack's state folders could not be searched (find)"
  [ -n "$found" ] || return 0
  chown -R -h "$SERVICE_USER:$SERVICE_USER" -- "${STATE_PATHS[@]}"
  changed=1
  found="$(foreign_state)" || die "the stack's state folders could not be searched (find) after chown"
  [ -z "$found" ] || die "the stack's state is not all the service user's after chown -R -h"
}

step_pepper() {
  local credential="$R$CREDENTIAL" mode
  if [ -e "$credential" ] || [ -L "$credential" ]; then
    if [ ! -f "$credential" ] || [ -L "$credential" ] || [ ! -s "$credential" ]; then
      die "$CREDENTIAL is there but no file or empty: it is never overwritten here; look at it"
    fi
  else
    (
      umask 077
      head -c 32 /dev/urandom | systemd-creds encrypt --name=pepper --with-key=auto - "$credential"
    )
    changed=1
    if [ ! -f "$credential" ] || [ ! -s "$credential" ]; then
      die "systemd-creds made no credential at $CREDENTIAL"
    fi
    echo "pepper: sealed by systemd-creds --with-key=auto (with the TPM2 when the box has one)"
  fi
  mode="$(stat -c '%a %U' -- "$credential")"
  [ "$mode" = "600 root" ] || die "$CREDENTIAL is $mode, not 600 root: look at it (never rewritten here)"
}

step_phase_c() {
  local unit dir reload=0
  for unit in "${STACK_UNITS[@]}"; do
    dir="$R/etc/systemd/system/$unit.d"
    if [ -e "$dir/10-user.conf" ] || [ -L "$dir/10-user.conf" ]; then
      rm -f -- "$dir/10-user.conf"
      rmdir --ignore-fail-on-non-empty -- "$dir"
      reload=1
      changed=1
    fi
  done
  if [ "$reload" = 1 ]; then
    systemctl daemon-reload
  fi
  if [ -e "$R$SECRETS/pepper.test" ] || [ -L "$R$SECRETS/pepper.test" ]; then
    # The files of a server before 3.5.0 too: alone they stop every PIN command
    # (#189). The pepper last, so a run that was cut short does it again.
    rm -f -- "$R$SECRETS/pins.json" "$R$SECRETS/pin_hashes.json" "$R$SECRETS/pin_hashes_carried.json"
    rm -f -- "$R$SECRETS/pepper.test"
    changed=1
    echo "phase-c: the plain test pepper and the PIN hashes made with it are gone: deploy.sh --pins gives every PIN again"
  fi
}

step_dante_box() {
  local out rc=0 card
  put_file 0644 root root "$BOX_SETTINGS" "$work/box.toml"
  # dante-box enables its boot unit before its last values hold: should this
  # run end there, the next boot runs both units, and side by side they would
  # build the card's queues over each other.
  if [ -e "$R/etc/systemd/system/iem-napi.service" ]; then
    printf '[Unit]\nBefore=dstack-box.service\n' > "$work/order.conf"
    put_file 0644 root root "$OLD_ORDER" "$work/order.conf"
    systemctl daemon-reload
  fi
  out="$(python3 -I -B "$work/dante-box" setup 2>&1)" || rc=$?
  # The longest name first: one may begin with another.
  for card in $(cd "$R/sys/class/net" && printf '%s\n' * | awk '{ print length, $0 }' | sort -rn | cut -d' ' -f2-); do
    [ "$card" = lo ] || out="${out//"$card"/<card>}"
  done
  sed 's/^/  /' <<< "$out"
  [ "$rc" = 0 ] || die "dante-box setup failed (exit $rc, above): the steps before it stay; run provision again once the cause is fixed"
  if grep -q ' changed$' <<< "$out"; then changed=1; fi
  put_file 0644 root root "$BOX_PIN" "$here/dante-box.ref"
}

step_old_setup() {
  local unit path reload=0
  for unit in "${OLD_UNITS[@]}"; do
    path="$R/etc/systemd/system/$unit"
    [ -e "$path" ] || [ -L "$path" ] || continue
    # Neither has an ExecStop: what it set stays as dante-box set it.
    systemctl disable --now "$unit"
    rm -f -- "$path"
    reload=1
    changed=1
  done
  if [ "$reload" = 1 ]; then
    systemctl daemon-reload
  fi
  for path in "${OLD_FILES[@]}"; do
    [ -e "$R$path" ] || [ -L "$R$path" ] || continue
    rm -f -- "$R$path"
    changed=1
  done
  for path in "${OLD_ORDER%/*}" /usr/local/lib/iemmixer; do
    [ ! -d "$R$path" ] || rmdir --ignore-fail-on-non-empty -- "$R$path"
  done
}

step_stack() {
  # Only the retired standalone device. The engine and the server are the
  # deploy's: enabled while the box serves the band, and a reboot must serve.
  local unit=iem-dante.service
  unit_states "$unit"
  is_enabled || return 0
  systemctl disable "$unit"
  changed=1
  unit_states "$unit"
  if is_enabled; then die "$unit is still '$file_state' after its disable"; fi
}

step_sudoers() {
  local final="$R$SUDOERS" staged="$R/etc/sudoers.d/.iemmixer-gen3.new"
  if [ -f "$final" ] && [ ! -L "$final" ] && cmp -s -- "$work/sudoers" "$final" &&
    [ "$(stat -c '%a %U %G' -- "$final")" = "440 root root" ]; then
    return 0
  fi
  # A name with a dot: sudo's includedir passes it over until the move.
  install -D -m 0440 -o root -g root -- "$work/sudoers" "$staged"
  if ! visudo -cf "$staged" > /dev/null; then
    rm -f -- "$staged"
    die "the sudoers rule does not pass visudo -cf: not moved into place"
  fi
  mv -f -T -- "$staged" "$final"
  changed=1
}

for step in user folders state pepper phase-c dante-box old-setup stack sudoers; do
  changed=0
  "step_${step//-/_}"
  if [ "$changed" = 1 ]; then
    echo "$step changed"
  else
    echo "$step unchanged"
  fi
done
