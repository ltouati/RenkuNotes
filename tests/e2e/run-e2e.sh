#!/bin/bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Deep QEMU E2E test suite for RenkuNotes with per-case ✓/✗ reporting.

set -euo pipefail

SIG="application/x-vnd.RenkuOS-Notes"
FRESH="/tmp/e2e_notes_fresh"
VAULT="/tmp/e2e_notes_vault"
E2E_VAULT="/tmp/e2e_notes_interactive"
E2E_MARKERS="/tmp/e2e_notes_markers"
EXT_NOTE="/tmp/e2e_standalone_note.md"
RECENT="/boot/home/config/settings/RenkuNotes/recent_notes.txt"

wait_marker() {
  local m="$1" timeout="${2:-20}"
  for _ in $(seq 1 "$((timeout * 5))"); do
    [ -s "$m" ] && return 0
    sleep 0.2
  done
  echo "Timed out waiting for marker: $m" >&2
  return 1
}

case_cli_validation() {
  test -x /boot/system/apps/Notes
  /boot/system/apps/Notes --help
  ! /boot/system/apps/Notes --nonexistent-flag 2>/dev/null
}

case_fresh_vault_auto_init_and_bfs_attrs() {
  rm -rf "$FRESH"
  /boot/system/apps/Notes --vault "$FRESH" --light < /dev/null > /tmp/notes_fresh.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true
  test -d "$FRESH"
  WELCOME_NOTE="$(ls -1 "$FRESH"/*.md 2>/dev/null | head -n 1 || true)"
  test -n "$WELCOME_NOTE"
  listattr "$WELCOME_NOTE" | grep -q "NOTE:title"
  catattr BEOS:TYPE "$WELCOME_NOTE" | grep -q "text/markdown"
}

case_seed_rich_vault_and_export_html_md() {
  rm -rf "$VAULT" && mkdir -p "$VAULT/Work" "$VAULT/.Trash"
  cat > "$VAULT/Welcome.md" <<'EOF'
# Welcome to RenkuOS Notes

- [x] Pure-Rust GPUI Markdown editor
- [x] Split live preview & [[Sprint]] wikilink
- [ ] Ship deep QEMU CI E2E tests

```rust
fn main() { println!("Hello RenkuOS"); }
```
EOF
  cat > "$VAULT/Work/Sprint.md" <<'EOF'
# Sprint Plan #renku #e2e

1. Run unit tests & Clippy
2. Verify live BFS attributes and clipboard paste
EOF
  cat > "$VAULT/.Trash/Old.md" <<'EOF'
# Archived Note
Should live safely in .Trash
EOF
  cat > "$VAULT/.renku-notes-meta.json" <<'EOF'
{"pinned":["Welcome.md"],"trash_origin":{"Old.md":"Old.md"}}
EOF
  cat > "$VAULT/EditMe.md" <<'EOF'
# Initial E2E Title
Body line one.
EOF
  /boot/system/apps/Notes --file "$VAULT/Welcome.md" \
    --export-html "$VAULT/export.html" \
    --export-md "$VAULT/export.md"
  grep -qi "<!DOCTYPE html>" "$VAULT/export.html"
  grep -q "Welcome to RenkuOS Notes" "$VAULT/export.html"
  grep -q "Pure-Rust GPUI Markdown editor" "$VAULT/export.md"
  rm -f "$VAULT/export.html" "$VAULT/export.md"
}

case_external_file_and_recent_notes() {
  cat > "$EXT_NOTE" <<'EOF'
# Standalone External Note
Opened directly outside the vault.
EOF
  rm -f "$RECENT"
  /boot/system/apps/Notes --vault "$VAULT" --file "$EXT_NOTE" --view edit --light \
    < /dev/null > /tmp/notes_ext.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  e2e_screenshot notes_edit_standalone
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true
  test -f "$RECENT"
  grep -q "$EXT_NOTE" "$RECENT"
}

case_live_copy_paste_save_and_bfs_sync() {
  /boot/system/apps/Notes --vault "$VAULT" --file "$VAULT/EditMe.md" --view split --light \
    < /dev/null > /tmp/notes_edit.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  clipboard -c >/dev/null 2>&1 || true
  hey "$SIG" let View 0 of Window 0 do SALL >/dev/null 2>&1 || true
  sleep 0.3
  hey "$SIG" let View 0 of Window 0 do COPY >/dev/null 2>&1 || true
  sleep 0.5
  COPIED="$(clipboard -p 2>/dev/null || true)"
  echo "$COPIED" | grep -q "Initial E2E Title"

  clipboard -c "# Pasted E2E Title
E2E_PASTED_MARKER" >/dev/null 2>&1 || true
  hey "$SIG" let View 0 of Window 0 do PSTE >/dev/null 2>&1 || true
  sleep 1.5
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true
  grep -q "E2E_PASTED_MARKER" "$VAULT/EditMe.md"
  catattr NOTE:title "$VAULT/EditMe.md" | grep -q "Pasted E2E Title"
}

case_split_fr_and_preview_dark_en() {
  /boot/system/apps/Notes --vault "$VAULT" --file "$VAULT/Welcome.md" --view split --light --locale fr \
    < /dev/null > /tmp/notes_fr.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  e2e_screenshot notes_split_light_fr
  kill -0 "$PID"
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true

  /boot/system/apps/Notes --vault "$VAULT" --file "$VAULT/Work/Sprint.md" --view preview --dark --locale en \
    < /dev/null > /tmp/notes_en.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  e2e_screenshot notes_preview_dark_en
  kill -0 "$PID"
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true
}

case_headless_software_frames() {
  /boot/system/apps/Notes --vault "$VAULT" --light --headless-frames 5
}

case_interactive_gui_e2e_actions() {
  rm -rf "$E2E_VAULT" "$E2E_MARKERS"
  mkdir -p "$E2E_VAULT" "$E2E_MARKERS"
  local ACTIONS="$E2E_MARKERS/notes_flow.actions"
  cat > "$ACTIONS" <<EOF
sleep 1200
cmd new-folder
sleep 300
type E2EFolder
key enter
sleep 300
marker $E2E_MARKERS/m_folder.txt
cmd new-note
sleep 300
key enter
cmd format-checklist
type Ship QEMU E2E
cmd save
sleep 300
cmd view-preview
sleep 300
cmd toggle-checklist 1
sleep 300
cmd pin
sleep 300
marker $E2E_MARKERS/m_pinned.txt
cmd trash
sleep 400
cmd filter-trash
sleep 400
cmd empty-trash
sleep 400
marker $E2E_MARKERS/m_empty_modal.txt
sleep 900
cmd cancel-empty-trash
sleep 300
marker $E2E_MARKERS/m_empty_cancelled.txt
cmd restore
sleep 400
cmd pin
sleep 400
marker $E2E_MARKERS/m_restored.txt
sleep 300
quit
EOF

  /boot/system/apps/Notes --vault "$E2E_VAULT" --view split --light --locale en \
    --e2e-actions "$ACTIONS" < /dev/null > /tmp/notes_interactive.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15

  wait_marker "$E2E_MARKERS/m_folder.txt" 20
  grep -q "folders=E2EFolder" "$E2E_MARKERS/m_folder.txt"

  wait_marker "$E2E_MARKERS/m_pinned.txt" 20
  grep -q "active_pinned=true" "$E2E_MARKERS/m_pinned.txt"

  wait_marker "$E2E_MARKERS/m_empty_modal.txt" 20
  grep -q "modal=confirm_empty_trash" "$E2E_MARKERS/m_empty_modal.txt"
  e2e_screenshot notes_empty_trash_confirm

  wait_marker "$E2E_MARKERS/m_empty_cancelled.txt" 20
  grep -q "modal=none" "$E2E_MARKERS/m_empty_cancelled.txt"
  grep -q "trash=1" "$E2E_MARKERS/m_empty_cancelled.txt"

  wait_marker "$E2E_MARKERS/m_restored.txt" 20
  grep -q "trash=0" "$E2E_MARKERS/m_restored.txt"
  grep -q "active_pinned=true" "$E2E_MARKERS/m_restored.txt"

  wait "$PID" 2>/dev/null || true

  test -d "$E2E_VAULT/E2EFolder"
  local RESTORED_MD
  RESTORED_MD="$(ls -1 "$E2E_VAULT/E2EFolder"/*.md 2>/dev/null | head -n 1 || true)"
  test -n "$RESTORED_MD"
  grep -q -- "- \[x\] Ship QEMU E2E" "$RESTORED_MD"
  test -f "$E2E_VAULT/.renku-notes-meta.json"
  grep -q '"pinned"' "$E2E_VAULT/.renku-notes-meta.json"
  grep -q 'E2EFolder/' "$E2E_VAULT/.renku-notes-meta.json"
}

e2e_run "CLI --help and unknown-flag rejection" case_cli_validation
e2e_run "Fresh empty vault auto-init + BFS BEOS:TYPE & NOTE:title attrs" case_fresh_vault_auto_init_and_bfs_attrs
e2e_run "Rich vault topology + HTML5 & Markdown headless export" case_seed_rich_vault_and_export_html_md
e2e_run "Standalone external --file + Edit view + recent_notes.txt" case_external_file_and_recent_notes
e2e_run "Live SALL/COPY/PSTE clipboard + flush-on-quit + BFS NOTE:title update" case_live_copy_paste_save_and_bfs_sync
e2e_run "Split view (Light FR) and Preview view (Dark EN) GUI" case_split_fr_and_preview_dark_en
e2e_run "Headless GPUI software render (--headless-frames 5)" case_headless_software_frames
e2e_run "Interactive GUI E2E (--e2e-actions): Folder, Checklist, Pin, Trash, Cancel Empty, Restore & disk meta" case_interactive_gui_e2e_actions
