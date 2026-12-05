#!/bin/sh
# The standup action on macOS and Linux (POSIX sh). It needs the send
# permission: one message into the inbox of the agent it is run for, which the
# delivery rule types in once that agent is idle. `pondlet mod context --run`
# puts the agent's name into send's arguments.
exec "$PONDLET_BIN" mod context --run -- "$PONDLET_BIN" send '{agent.name}' "Standup, please: what is done, what you are on now, and what is in your way. Answer with pondlet report, then carry on."
