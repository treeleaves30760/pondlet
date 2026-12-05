#!/bin/sh
# The changes panel on macOS and Linux (POSIX sh). It needs no permission: it
# never talks to the daemon. `pondlet mod context` reads what it was run for
# (PONDLET_CONTEXT_JSON) and puts the team's folder into git's arguments.
if ! command -v git >/dev/null 2>&1; then
  echo "git is not installed or not on PATH - this panel shows git status of the team's folder"
  exit 0
fi
"$PONDLET_BIN" mod context --format "{workspace.name}: git status in {workspace.dir}"
if ! "$PONDLET_BIN" mod context --run -- git -C '{workspace.dir}' rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "not a git repository - nothing to show here"
  exit 0
fi
"$PONDLET_BIN" mod context --run -- git -C '{workspace.dir}' -c color.status=false status --short --branch
if [ -z "$("$PONDLET_BIN" mod context --run -- git -C '{workspace.dir}' status --porcelain)" ]; then
  echo "nothing changed since the last commit"
fi
exit 0
