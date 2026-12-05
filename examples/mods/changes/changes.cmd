@echo off
rem The changes panel on Windows (cmd.exe). It needs no permission: it never
rem talks to the daemon. `pondlet mod context` reads what it was run for
rem (PONDLET_CONTEXT_JSON) and puts the team's folder into git's arguments.
where git >nul 2>nul || (
  echo git is not installed or not on PATH - this panel shows git status of the team's folder
  exit /b 0
)
"%PONDLET_BIN%" mod context --format "{workspace.name}: git status in {workspace.dir}"
"%PONDLET_BIN%" mod context --run -- git -C {workspace.dir} rev-parse --is-inside-work-tree >nul 2>nul || (
  echo not a git repository - nothing to show here
  exit /b 0
)
"%PONDLET_BIN%" mod context --run -- git -C {workspace.dir} -c color.status=false status --short --branch
"%PONDLET_BIN%" mod context --run -- git -C {workspace.dir} status --porcelain | findstr /r "." >nul || echo nothing changed since the last commit
exit /b 0
