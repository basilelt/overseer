#!/bin/sh
set -eu
cmd=${1:-start}
R=$(cd "${0%/*}/../.." && pwd)
D=${QA_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/sbqa-webssh}
QA_PORT=${QA_PORT:-47811}
SSH_PORT=${QA_SSH_PORT:-$((QA_PORT + 2))}
RELAY_PORT=${QA_RELAY_PORT:-$((QA_PORT + 3))}
WEB_PORT=${QA_WEB:-4930}
WEB_PATH=${QA_WEB_PATH:-/}
BIN=${CARGO_TARGET_DIR:-$R/target}/debug/overseer
SSHD=${SSHD:-/usr/sbin/sshd}

stop_pid() {
  if [ -f "$1" ]; then kill "$(cat "$1")" 2>/dev/null || true; fi
  rm -f "$1"
}

stop_all() {
  stop_pid "$D/web.pid"
  stop_pid "$D/relay.pid"
  stop_pid "$D/sshd.pid"
  stop_pid "$D/home/.local/state/overseer/daemon.pid"
}

case $cmd in
dir)
  echo "$D"
  ;;
build)
  cd "$R/app"
  pnpm exec vite build --mode web
  cd "$R"
  cargo build -j 2 --bin overseer
  ;;
start)
  stop_all
  rm -rf "$D"
  mkdir -p "$D/home" "$D/bin"
  : > "$D/authorized_keys"
  : > "$D/home/.zshrc"
  ssh-keygen -q -t ed25519 -N '' -f "$D/hostkey"
  cat > "$D/shell.sh" <<SH
#!/bin/sh
export HOME="$D/home"
export XDG_STATE_HOME="$D/home/.local/state"
export PATH="$R/tests/stubs:$(dirname "$BIN"):/usr/local/bin:/usr/bin:/bin"
exec /bin/sh -c "\${SSH_ORIGINAL_COMMAND:-/bin/sh}"
SH
  chmod +x "$D/shell.sh"
  cat > "$D/sshd_config" <<CFG
Port $SSH_PORT
ListenAddress 127.0.0.1
HostKey $D/hostkey
AuthorizedKeysFile $D/authorized_keys
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
StrictModes no
PidFile $D/sshd.pid
ForceCommand $D/shell.sh
AllowTcpForwarding no
LogLevel ERROR
CFG
  "$SSHD" -f "$D/sshd_config" -E "$D/sshd.log"
  "$0" relay
  site="$R/app/dist-web"
  if [ "$WEB_PATH" != / ]; then
    site="$D/site"
    mkdir -p "$site$(dirname "${WEB_PATH%/}")"
    ln -s "$R/app/dist-web" "$site${WEB_PATH%/}"
  fi
  nohup python3 -m http.server "$WEB_PORT" --bind 127.0.0.1 --directory "$site" > "$D/web.log" 2>&1 &
  echo $! > "$D/web.pid"
  sleep 1
  echo "app http://127.0.0.1:$WEB_PORT$WEB_PATH  relay ws://127.0.0.1:$RELAY_PORT/ssh  ssh 127.0.0.1:$SSH_PORT user $(id -un)"
  ;;
relay)
  nohup "$BIN" relay --listen "127.0.0.1:$RELAY_PORT" --allow "127.0.0.1:$SSH_PORT" --origin "http://127.0.0.1:$WEB_PORT" >> "$D/relay.log" 2>&1 &
  echo $! > "$D/relay.pid"
  ;;
rekey)
  stop_pid "$D/sshd.pid"
  rm -f "$D/hostkey" "$D/hostkey.pub"
  ssh-keygen -q -t ed25519 -N '' -f "$D/hostkey"
  "$SSHD" -f "$D/sshd_config" -E "$D/sshd.log"
  ;;
stop)
  stop_all
  ;;
*)
  echo "usage: web-ssh.sh build|start|relay|rekey|stop|dir" >&2
  exit 2
  ;;
esac
