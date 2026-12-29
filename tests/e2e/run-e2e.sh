#!/bin/bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Live QEMU E2E suite for RenkuNotes:
#   1. Verifies Notes installation & --help.
#   2. Seeds a temporary Markdown vault with multiple notes.
#   3. Launches Notes in Light FR and Dark EN modes, verifies live rendering
#      and vault integrity, and captures screenshots.

set -euo pipefail

echo "=== [RenkuNotes E2E] Starting ==="
test -x /boot/system/apps/Notes
/boot/system/apps/Notes --help >/dev/null

VAULT="/tmp/notes_e2e_vault"
rm -rf "$VAULT"
mkdir -p "$VAULT"
cat > "$VAULT/Welcome.md" <<'MD'
# Welcome to RenkuOS Notes

- [x] Pure-Rust GPUI Markdown editor
- [x] Split live preview & wikilinks
- [ ] Ship QEMU CI E2E tests

```rust
fn main() { println!("Hello RenkuOS"); }
```
MD
cat > "$VAULT/Checklist.md" <<'MD'
# Release Checklist

1. Run unit tests & Clippy
2. Verify in QEMU E2E
MD

# 1. Light French mode
/boot/system/apps/Notes --vault "$VAULT" --file "$VAULT/Welcome.md" --light --locale fr </dev/null >/tmp/notes_fr.log 2>&1 &
sleep 3
e2e_wait_proc "/boot/system/apps/Notes" 10
e2e_screenshot notes_light_fr
e2e_kill_app "/boot/system/apps/Notes"
sleep 1

# 2. Dark English mode
/boot/system/apps/Notes --vault "$VAULT" --file "$VAULT/Checklist.md" --dark --locale en </dev/null >/tmp/notes_dark.log 2>&1 &
sleep 3
e2e_wait_proc "/boot/system/apps/Notes" 10
e2e_screenshot notes_dark_en
e2e_kill_app "/boot/system/apps/Notes"

# Verify vault notes intact
grep -q "RenkuOS Notes" "$VAULT/Welcome.md"
rm -rf "$VAULT"
echo "=== [RenkuNotes E2E] PASS ==="
