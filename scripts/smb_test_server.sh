#!/bin/bash
# S10: 試験用の SMB サーバー（Homebrew の Samba）を、利用者の権限でループバックの 4455 番に立てる。
# macOS のファイル共有の設定（システムの smbd）には触れない。設定・パスワード・共有の中身はすべて <dir> の中。
#
#   scripts/smb_test_server.sh start <dir>   # 立てる（<dir>/share が共有の中身。パスワードは <dir>/testpass.txt）
#   scripts/smb_test_server.sh stop  <dir>   # 止める
#
# 共有: guestshare（ゲスト可）・authshare（ユーザー＝今のユーザー、パスワードは乱数）・encshare（暗号化必須）。
# 試験: crates/tv-smb/tests/live.rs の冒頭の手順。
set -euo pipefail
cmd=${1:?start|stop}
dir=${2:?dir}
mkdir -p "$dir"
dir=$(cd "$dir" && pwd)
smbd=/opt/homebrew/sbin/samba-dot-org-smbd
pdbedit=/opt/homebrew/bin/pdbedit
case "$cmd" in
start)
  [ -x "$smbd" ] || { echo "Homebrew の samba が要る（brew install samba）" >&2; exit 1; }
  mkdir -p "$dir"/{share,private,lock,state,cache,pid,log,ncalrpc}
  me=$(whoami)
  cat > "$dir/smb.conf" <<EOF
[global]
  workgroup = WORKGROUP
  server role = standalone server
  smb ports = 4455
  bind interfaces only = yes
  interfaces = lo0 127.0.0.1
  private dir = $dir/private
  lock directory = $dir/lock
  state directory = $dir/state
  cache directory = $dir/cache
  pid directory = $dir/pid
  ncalrpc dir = $dir/ncalrpc
  log file = $dir/log/%m.log
  passdb backend = tdbsam:$dir/private/passdb.tdb
  map to guest = Bad User
  guest account = $me
  load printers = no
  disable spoolss = yes
  server min protocol = SMB2_10
  unix extensions = no
  # 注意: 利用者の権限で動かすこの Samba は、SMB で作ったフォルダを権限 000 で作り ACCESS_DENIED を返す
  # （smbclient の mkdir でも同じ。設定では直らなかった）。試験は同期のフォルダを先にローカルで作っておく
  nt acl support = no
  create mask = 0644
  directory mask = 0755
[guestshare]
  path = $dir/share
  guest ok = yes
  read only = no
[authshare]
  path = $dir/share
  guest ok = no
  read only = no
  valid users = $me
[encshare]
  path = $dir/share
  guest ok = no
  read only = no
  valid users = $me
  smb encrypt = required
EOF
  if [ ! -s "$dir/testpass.txt" ]; then
    (umask 077; echo "tvs10-$(openssl rand -hex 6)" > "$dir/testpass.txt")
  fi
  p=$(cat "$dir/testpass.txt")
  printf '%s\n%s\n' "$p" "$p" | "$pdbedit" -s "$dir/smb.conf" -a -u "$me" -t >/dev/null
  if [ -s "$dir/pid/smbd.pid" ] && kill -0 "$(cat "$dir/pid/smbd.pid")" 2>/dev/null; then
    kill -HUP "$(cat "$dir/pid/smbd.pid")"
  else
    nohup "$smbd" --foreground --no-process-group -s "$dir/smb.conf" --debug-stdout -d 1 \
      > "$dir/log/smbd.out" 2>&1 &
  fi
  for _ in $(seq 1 50); do nc -z 127.0.0.1 4455 2>/dev/null && break; sleep 0.1; done
  nc -z 127.0.0.1 4455 && echo "listening on 127.0.0.1:4455 (user $me, password file $dir/testpass.txt)"
  ;;
stop)
  if [ -s "$dir/pid/smbd.pid" ]; then kill "$(cat "$dir/pid/smbd.pid")" 2>/dev/null || true; fi
  ;;
*) echo "start|stop" >&2; exit 2 ;;
esac