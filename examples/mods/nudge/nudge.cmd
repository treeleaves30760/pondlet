@echo off
rem The standup action on Windows (cmd.exe). It needs the send permission:
rem one message into the inbox of the agent it is run for, which the delivery
rem rule types in once that agent is idle. `pondlet mod context --run` puts
rem the agent's name into send's arguments.
"%PONDLET_BIN%" mod context --run -- "%PONDLET_BIN%" send {agent.name} "Standup, please: what is done, what you are on now, and what is in your way. Answer with pondlet report, then carry on."
