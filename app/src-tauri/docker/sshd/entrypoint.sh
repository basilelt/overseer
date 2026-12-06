#!/bin/sh
set -e
ssh-keygen -A
exec "$SSHD" -D -e -p 22
