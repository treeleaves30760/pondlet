#!/bin/sh
# The digest panel on macOS and Linux (POSIX sh). Both commands read the team,
# which is what the read permission allows; they act on the team the panel is
# shown for and no other (the workspace rule).
"$PONDLET_BIN" ls || exit 1
echo
echo "reports, newest last:"
exec "$PONDLET_BIN" reports
