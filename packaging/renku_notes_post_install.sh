#!/bin/sh
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT

set -eu
case "$0" in
  /boot/system/*)
    HELPER="/boot/system/lib/renku-notes/register-mime"
    ;;
  /boot/home/config/*)
    HELPER="/boot/home/config/lib/renku-notes/register-mime"
    ;;
  *)
    exit 0
    ;;
esac

if [ -f "$HELPER" ] && [ -x "$HELPER" ] && [ ! -L "$HELPER" ]; then
  "$HELPER" >/dev/null 2>&1 || true
fi
exit 0
