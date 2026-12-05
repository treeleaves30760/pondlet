@echo off
rem The agent.blocked hook on Windows (cmd.exe). It needs the board:write
rem permission: one line appended to the board of the team the event came
rem from; and read, without which an event hands it no agent's text. The
rem agent's name comes from the event (PONDLET_EVENT_JSON), its
rem question from the context (PONDLET_CONTEXT_JSON); `pondlet mod context
rem --run` puts both into one argument, whatever the question holds.
"%PONDLET_BIN%" mod context --run -- "%PONDLET_BIN%" board append "- [ ] {event.agent} is blocked: {agent.message}"
