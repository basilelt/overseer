#!/bin/sh
set -e
ssh-keygen -A
printf 'alice:%s\nfisher:%s\n' "$PW" "$PW" | chpasswd
exec "$SSHD" -D -e -p 22
