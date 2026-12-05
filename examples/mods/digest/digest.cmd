@echo off
rem The digest panel on Windows (cmd.exe). Both commands read the team, which
rem is what the read permission allows; they act on the team the panel is
rem shown for and no other (the workspace rule).
"%PONDLET_BIN%" ls || exit /b 1
echo.
echo reports, newest last:
"%PONDLET_BIN%" reports
