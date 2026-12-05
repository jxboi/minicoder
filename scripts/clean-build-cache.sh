#!/bin/bash
# Keeps a shared Rust build folder from growing without limit.
#
# Cargo never deletes old builds, and every branch that builds with different
# dependencies or features adds a new copy, so a build folder shared by many
# worktrees grows by gigabytes a day. Cargo 1.100 keeps one folder per build:
#   <profile>/build/<package>/<hash>/      (fingerprint/ and out/ inside)
#   <profile>/incremental/<crate>-<hash>/
# Cargo rewrites a copy's fingerprint whenever a build uses it, so the newest
# file inside a copy says when it was last used. Removed copies are rebuilt
# cleanly if a branch needs them again.
#
# Two passes:
#   1. Remove copies unused for KEEP_DAYS days (default 3).
#   2. If the folder is still over MAX_GB (default 40), remove the least
#      recently used copies until it fits. Copies used in the last
#      PROTECT_HOURS hours (default 12) are never removed, so active branches
#      don't have to rebuild.
#
# Usage: clean-build-cache.sh [--dry-run] [build-folder]
#   build-folder defaults to $CARGO_TARGET_DIR.

set -euo pipefail

dry_run=0
if [ "${1:-}" = "--dry-run" ]; then dry_run=1; shift; fi

target="${1:-${CARGO_TARGET_DIR:-}}"
keep_days="${KEEP_DAYS:-3}"
max_gb="${MAX_GB:-40}"
protect_hours="${PROTECT_HOURS:-12}"

log() { echo "$(date '+%Y-%m-%d %H:%M:%S') $*"; }
gb() { awk -v kb="$1" 'BEGIN { printf "%.1f GB", kb / 1048576 }'; }

if [ -z "$target" ] || [ ! -d "$target" ]; then
  log "No build folder found (got '${target}'). Pass one or set CARGO_TARGET_DIR."
  exit 1
fi
target="${target%/}"

# Deleting files a compile is reading breaks it, so wait until nothing is
# compiling. Only rustc counts: `cargo run` (pnpm dev) stays alive while the
# app is open, and the copies it uses are recent, so they are never removed.
if [ "$dry_run" -eq 0 ] && pgrep -x rustc >/dev/null; then
  log "A compile (rustc) is running. Skipped; the next run will try again."
  exit 0
fi

before_kb=$(du -sk "$target" | cut -f1)
now=$(date +%s)
age_cutoff=$((now - keep_days * 86400))
protect_cutoff=$((now - protect_hours * 3600))
cap_kb=$((max_gb * 1048576))

# One line per copy, least recently used first: "<last used> <KB> <path>".
copies=$(mktemp)
trap 'rm -f "$copies"' EXIT
find "$target" -type f \( -path '*/build/*' -o -path '*/incremental/*' \) \
  -exec stat -f '%m %z %N' {} + |
  awk -v root="$target/" '
    {
      path = substr($0, length($1) + length($2) + 3)
      n = split(substr(path, length(root) + 1), part, "/")
      if (part[2] == "build" && n >= 5) key = part[1] "/build/" part[3] "/" part[4]
      else if (part[2] == "incremental" && n >= 4) key = part[1] "/incremental/" part[3]
      else next
      if ($1 > used[key]) used[key] = $1
      bytes[key] += $2
    }
    END { for (k in used) printf "%d %d %s\n", used[k], bytes[k] / 1024, k }
  ' | sort -n > "$copies"

aged=0 aged_kb=0 capped=0 capped_kb=0
size_kb=$before_kb

remove() {
  if [ "$dry_run" -eq 0 ]; then rm -rf "${target:?}/$1"; fi
}

while read -r used kb rel; do
  if [ "$used" -lt "$age_cutoff" ]; then
    remove "$rel"
    aged=$((aged + 1)); aged_kb=$((aged_kb + kb)); size_kb=$((size_kb - kb))
  elif [ "$size_kb" -gt "$cap_kb" ] && [ "$used" -lt "$protect_cutoff" ]; then
    remove "$rel"
    capped=$((capped + 1)); capped_kb=$((capped_kb + kb)); size_kb=$((size_kb - kb))
  fi
done < "$copies"

if [ "$dry_run" -eq 0 ]; then
  find "$target"/*/build -mindepth 1 -maxdepth 1 -type d -empty -delete 2>/dev/null || true
fi

verb="Removed"; [ "$dry_run" -eq 1 ] && verb="Dry run: would remove"
log "$verb $aged copies unused for ${keep_days}+ days ($(gb "$aged_kb")) and $capped more to get under ${max_gb} GB ($(gb "$capped_kb"))."

if [ "$dry_run" -eq 0 ]; then
  size_kb=$(du -sk "$target" | cut -f1)
  log "$target went from $(gb "$before_kb") to $(gb "$size_kb")."
else
  log "$target would go from $(gb "$before_kb") to about $(gb "$size_kb")."
fi
if [ "$size_kb" -gt "$cap_kb" ]; then
  log "Still over ${max_gb} GB: everything left was used in the last ${protect_hours} hours."
fi
