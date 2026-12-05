#!/bin/sh
# The agent.blocked hook on macOS and Linux (POSIX sh). It needs the
# board:write permission: one line appended to the board of the team the event
# came from; and read, without which an event hands it no agent's text. The
# agent's name comes from the event (PONDLET_EVENT_JSON), its
# question from the context (PONDLET_CONTEXT_JSON); `pondlet mod context --run`
# puts both into one argument, whatever the question holds.
exec "$PONDLET_BIN" mod context --run -- "$PONDLET_BIN" board append '- [ ] {event.agent} is blocked: {agent.message}'
