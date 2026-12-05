//! *(step 6, mods)* `pondlet mod install | list | update | remove | new |
//! run | panel | events`; *(step 10)* `mod context`, for a mod's own
//! commands.
//!
//! Install is the trust decision: it shows the mod's id, version, source and
//! resolved commit, every command line it can ever run and every permission,
//! then asks (`--yes` answers; with no terminal and no `--yes` it refuses).
//! Nothing of the mod runs at install. `git` - the system's, as a child of
//! this command, never of the daemon - fetches `owner/repo[@ref]`; a folder
//! is copied (never linked: a link could change after the user said yes).
//! A command run with a credential (an agent's or a mod's own) may not
//! install, update, remove or switch on anything.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use pondlet_core::mods::{self, Context, Manifest, Permission};
use pondlet_core::{APP, env_var, now_ms};
use serde_json::{Value, json};

use super::store::{self, Installed, LockEntry, Source};
use super::wire::{ModRunData, PanelView};
use crate::app::{CliError, Ctx, Done};
use crate::client::Client;
use crate::output::Paint;
use crate::protocol::{Request, ServerFrame, code};

/// Where `owner/repo` is fetched from. A debug build (what the tests run)
/// reads `PONDLET_MOD_GIT_BASE` instead, so a test fetches a local
/// repository through the very same code; a release build never does.
const GITHUB: &str = "https://github.com/";

/// How long `mod remove` keeps trying to delete a mod's folder that
/// something still holds (a virus scanner's look lasts milliseconds).
const REMOVE_RETRY: std::time::Duration = std::time::Duration::from_secs(3);

fn git_base() -> String {
    if cfg!(debug_assertions)
        && let Ok(base) = std::env::var(env_var("MOD_GIT_BASE"))
        && !base.is_empty()
    {
        return base;
    }
    GITHUB.to_owned()
}

fn refuse_with_credential(ctx: &Ctx, what: &str) -> Result<(), CliError> {
    if ctx.token.is_some() {
        return Err(CliError::new(
            code::REFUSED,
            format!(
                "refused: {what} is the user's alone, and this command runs with a credential ({}) - an agent's or a mod's",
                env_var("TOKEN")
            ),
        )
        .hint("installing a mod is a trust decision a person makes")
        .next(format!("{APP} report --blocked \"<what you need the user to install>\"")));
    }
    Ok(())
}

fn fail(message: impl Into<String>) -> CliError {
    CliError::new(code::INVALID, message)
}

/// A source as the user wrote it.
fn parse_source(ctx: &Ctx, text: &str) -> Result<(Source, Option<PathBuf>), CliError> {
    let as_path = {
        let path = Path::new(text);
        if path.is_absolute() {
            path.to_owned()
        } else {
            std::env::current_dir()
                .map_err(|error| CliError::new(code::IO, error.to_string()))?
                .join(path)
        }
    };
    if as_path.is_dir() {
        let canonical = pondlet_core::paths::canonical(&as_path)
            .map_err(|error| fail(format!("{text}: {error}")))?;
        return Ok((
            Source::Path {
                path: canonical.to_string_lossy().into_owned(),
            },
            Some(canonical),
        ));
    }
    let (repo, reference) = match text.split_once('@') {
        Some((repo, reference)) => (repo, Some(reference)),
        None => (text, None),
    };
    let word = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['-', '.'])
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    let repo_ok = repo
        .split_once('/')
        .is_some_and(|(owner, name)| word(owner) && word(name));
    let reference_ok = reference.is_none_or(|reference| {
        !reference.is_empty()
            && !reference.starts_with('-')
            && !reference.contains("..")
            && reference
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte))
    });
    if !repo_ok || !reference_ok {
        let _ = ctx;
        return Err(fail(format!(
            "'{text}' is neither a folder nor owner/repo[@ref]"
        ))
        .hint("a folder holding pondlet-mod.toml, or a GitHub repository such as owner/repo@v1.0.0")
        .next(format!("{APP} mod new my-mod")));
    }
    Ok((
        Source::Github {
            repo: repo.to_owned(),
            reference: reference.map(str::to_owned),
        },
        None,
    ))
}

/// Runs `git` (the system's) with no prompt and no stdin.
fn git(args: &[&str], dir: Option<&Path>) -> Result<String, CliError> {
    let mut command = Command::new("git");
    if let Some(dir) = dir {
        command.arg("-C").arg(dir);
    }
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command.output().map_err(|error| {
        CliError::new(code::FAILED, format!("cannot run git: {error}"))
            .hint("installing owner/repo needs git on PATH; a folder needs nothing")
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_owned();
        return Err(CliError::new(
            code::FAILED,
            format!("git {} failed: {last}", subcommand(args)),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The git subcommand in `args`, for an error (`-c key=value` skipped).
fn subcommand<'a>(args: &[&'a str]) -> &'a str {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if *word == "-c" {
            words.next();
        } else if !word.starts_with('-') {
            return word;
        }
    }
    ""
}

/// A mod fetched or copied into a staging folder, read and checked, not yet
/// installed.
struct Staged {
    /// Where its files are now.
    files: PathBuf,
    /// A folder to remove afterwards (the staging area).
    scratch: Option<PathBuf>,
    manifest: Manifest,
    commit: Option<String>,
    digest: String,
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(scratch) = &self.scratch {
            let _ = std::fs::remove_dir_all(scratch);
        }
    }
}

fn staging(config_dir: &Path) -> Result<PathBuf, CliError> {
    let token =
        crate::util::random_token().map_err(|error| CliError::new(code::IO, error.to_string()))?;
    let dir = store::user_mods(config_dir).join(format!(".staging-{}", &token[..12]));
    std::fs::create_dir_all(&dir)
        .map_err(|error| CliError::new(code::IO, format!("{}: {error}", dir.display())))?;
    Ok(dir)
}

/// Fetches or copies `source` and reads its manifest. `in_place`: a folder
/// that already is where the mod would be installed (a workspace's mod a
/// teammate committed) is read where it is.
fn stage(
    ctx: &Ctx,
    source: &Source,
    folder: Option<&Path>,
    in_place: bool,
) -> Result<Staged, CliError> {
    let (files, scratch, commit, shown) = match (source, folder) {
        (Source::Path { path }, Some(folder)) if in_place => {
            (folder.to_owned(), None, None, PathBuf::from(path))
        }
        (Source::Path { path }, Some(folder)) => {
            let scratch = staging(&ctx.config_dir)?;
            let files = scratch.join("files");
            if let Err(problem) = store::copy_dir(folder, &files) {
                let _ = std::fs::remove_dir_all(&scratch);
                return Err(fail(problem));
            }
            (files, Some(scratch), None, PathBuf::from(path))
        }
        (Source::Github { repo, reference }, _) => {
            let scratch = staging(&ctx.config_dir)?;
            let clone = scratch.join("clone");
            let url = format!("{}{repo}.git", git_base());
            let result = (|| {
                git(
                    &[
                        "clone",
                        "--quiet",
                        "--no-checkout",
                        &url,
                        &clone.to_string_lossy(),
                    ],
                    None,
                )?;
                git(
                    &[
                        "-c",
                        "advice.detachedHead=false",
                        "checkout",
                        "--quiet",
                        reference.as_deref().unwrap_or("HEAD"),
                        "--",
                    ],
                    Some(&clone),
                )?;
                git(&["rev-parse", "HEAD"], Some(&clone))
            })();
            let commit = match result {
                Ok(commit) => commit,
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&scratch);
                    return Err(error);
                }
            };
            let files = scratch.join("files");
            if let Err(problem) = store::copy_dir(&clone, &files) {
                let _ = std::fs::remove_dir_all(&scratch);
                return Err(fail(problem));
            }
            let shown = PathBuf::from(source.describe().replace("github ", ""));
            (files, Some(scratch), Some(commit), shown)
        }
        (Source::Path { .. }, None) => unreachable!("a folder source has its folder"),
    };
    let staged_scratch = scratch.clone();
    let cleanup = |error: CliError| {
        if let Some(scratch) = &staged_scratch {
            let _ = std::fs::remove_dir_all(scratch);
        }
        error
    };
    let manifest_file = files.join(mods::manifest_name());
    let text = std::fs::read_to_string(&manifest_file).map_err(|error| {
        cleanup(fail(format!(
            "{}: no readable {} ({error})",
            shown.display(),
            mods::manifest_name()
        )))
    })?;
    if text.len() as u64 > mods::MAX_MANIFEST {
        return Err(cleanup(fail(format!(
            "{}: the manifest is larger than 64 KiB",
            shown.display()
        ))));
    }
    let manifest = mods::parse(&text, &shown.join(mods::manifest_name()))
        .map_err(|errors| cleanup(CliError::new(code::INVALID, errors.to_string())))?;
    manifest
        .compatible(env!("CARGO_PKG_VERSION"))
        .map_err(|why| {
            cleanup(fail(format!(
                "{} cannot be installed here: {why}",
                manifest.id
            )))
        })?;
    let digest = store::digest_dir(&files).map_err(|problem| cleanup(fail(problem)))?;
    Ok(Staged {
        files,
        scratch,
        manifest,
        commit,
        digest,
    })
}

/// Whether a mod's event hooks stay on across a reinstall: only when they
/// were on and nothing of the mod changed - the same files (digest), so the
/// same permissions and command lines. Anything else is a mod the user has
/// not seen run, and its hooks start off.
fn events_carry(previous: Option<&LockEntry>, staged: &Staged) -> bool {
    previous.is_some_and(|previous| {
        previous.events
            && previous.digest == staged.digest
            && previous.permissions == staged.manifest.permissions
            && previous.commands == staged.manifest.command_lines()
    })
}

/// What the user is asked to trust, line by line. `previous`: the mod of
/// the same id installed now, which it replaces. Everything the manifest
/// says is printed escaped: the manifest refuses control characters, and
/// what is shown before a yes is escaped anyway.
fn trust_text(
    ctx: &Ctx,
    staged: &Staged,
    source: &Source,
    scope: &str,
    workspace: bool,
    previous: Option<&LockEntry>,
) -> String {
    let manifest = &staged.manifest;
    let safe = crate::util::escape_for_terminal;
    let mut out = String::new();
    out.push_str(&format!(
        "{} {} - {} ({})\n",
        ctx.paint(Paint::Bold, &safe(&manifest.id)),
        safe(&manifest.version),
        safe(&manifest.name),
        safe(scope)
    ));
    if let Some(description) = &manifest.description {
        out.push_str(&format!("  {}\n", safe(description)));
    }
    out.push_str(&format!("  source: {}\n", safe(&source.describe())));
    out.push_str(&format!(
        "  commit: {}\n",
        safe(
            staged
                .commit
                .as_deref()
                .unwrap_or("none (a folder, copied as it is now)")
        )
    ));
    out.push_str("\nEvery command it can run (an argument vector, no shell; run in its folder):\n");
    let lines = manifest.command_lines();
    if lines.is_empty() {
        out.push_str("  (none)\n");
    }
    // One column for the commands, however long a label is.
    let width = lines
        .iter()
        .map(|line| safe(&line.what).chars().count())
        .max()
        .unwrap_or(0);
    for line in &lines {
        out.push_str(&format!(
            "  {:<width$}  {}\n",
            safe(&line.what),
            show_argv(&line.argv)
        ));
    }
    out.push_str(
        "\nWhat its commands' credential may do, in the team it is run for and no other:\n",
    );
    if manifest.permissions.is_empty() {
        out.push_str("  nothing (no permissions): it can only print\n");
    }
    for permission in &manifest.permissions {
        out.push_str(&format!(
            "  {:<12} {}\n",
            permission.as_str(),
            permission.describe()
        ));
    }
    // When things run: only of what the mod has.
    out.push_str("\nNothing runs now.");
    if !manifest.actions.is_empty() {
        out.push_str("\nActions run when you press them.");
    }
    if !manifest.panels.is_empty() {
        out.push_str("\nPanels run while one is on screen.");
    }
    let count = manifest.events.len();
    if count > 0 {
        let one = count == 1;
        let its = if one {
            "Its event hook".to_owned()
        } else {
            format!("Its {count} event hooks")
        };
        let on = format!(
            "`{APP} mod events {} on{}`",
            manifest.id,
            if workspace { " --workspace" } else { "" }
        );
        let was_on = previous.is_some_and(|previous| previous.events);
        // Said as it will be: on only when nothing of the mod changed.
        if events_carry(previous, staged) {
            out.push_str(&format!(
                "\n{its} {}: {} on, and nothing in the mod changed.",
                if one { "stays on" } else { "stay on" },
                if one { "it was" } else { "they were" }
            ));
        } else if was_on {
            out.push_str(&format!(
                "\n{its} {} on; {} off, because the mod changed, until {on}.",
                if one { "was" } else { "were" },
                if one { "it goes" } else { "they go" }
            ));
        } else {
            out.push_str(&format!(
                "\n{its} {} off until {on}.",
                if one { "stays" } else { "stay" }
            ));
        }
        // What an event hands its command (design 6.5).
        if manifest.permissions.contains(&Permission::Read) {
            out.push_str(
                "\nAn event hands its command what was written - a report's text, a run's task, an agent's last message - because it holds read.",
            );
        } else {
            out.push_str(
                "\nAn event hands its command only its kind, who and when - no report's, message's or task's text: it does not hold read.",
            );
        }
    }
    out.push('\n');
    out
}

/// A command line as the install screen shows it: a word that is empty,
/// holds a space or a quote, or holds anything a terminal would not print
/// as itself (a control character, a bidirectional override) is shown
/// quoted, with those characters escaped.
fn show_argv(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            // What `{:?}` would escape, a backslash and the quotes aside.
            let unprintable = arg
                .chars()
                .any(|c| !matches!(c, '\\' | '"' | '\'') && c.escape_debug().nth(1).is_some());
            if arg.is_empty() || arg.contains([' ', '"', '\'']) || unprintable {
                format!("{arg:?}")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Asks a yes/no question on the terminal. `Ok(true)` with `--yes`; an
/// error with no terminal and no `--yes`.
fn ask(yes: bool, question: &str, why: &str, again: &str) -> Result<bool, CliError> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        return Err(CliError::new(
            code::NEEDS_TERMINAL,
            format!("{why}, and there is no terminal to ask on"),
        )
        .hint("read what it would do above, then answer with --yes")
        .next(again.to_owned()));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|error| CliError::new(code::IO, error.to_string()))?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes" | "Yes"))
}

/// Tells a running daemon the mods changed. Never starts one.
fn reload(ctx: &Ctx) -> Option<super::wire::ReloadData> {
    let endpoint = ctx.endpoint().ok()?;
    let mut client = Client::connect(&endpoint, None).ok()?;
    client.call(&Request::ModReload).ok()
}

fn workspace_key(ctx: &Ctx) -> Result<(PathBuf, String), CliError> {
    let dir = ctx.workspace_dir()?;
    let key = dir.to_string_lossy().into_owned();
    Ok((dir, key))
}

pub fn install(ctx: &Ctx, source_text: &str, workspace: bool, yes: bool) -> Result<Done, CliError> {
    refuse_with_credential(ctx, "installing a mod")?;
    let (source, folder) = parse_source(ctx, source_text)?;
    let ws = if workspace {
        Some(workspace_key(ctx)?)
    } else {
        None
    };
    // A workspace's mod a teammate committed is installed where it is.
    let in_place = match (&ws, &folder) {
        (Some((dir, _)), Some(folder)) => {
            folder.parent() == Some(store::workspace_mods(dir).as_path())
        }
        _ => false,
    };
    let staged = stage(ctx, &source, folder.as_deref(), in_place)?;
    let id = staged.manifest.id.clone();
    if in_place
        && folder
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            != Some(id.clone())
    {
        return Err(fail(format!(
            "{} holds mod '{id}'; a workspace's mod lives in a folder named after its id",
            folder.unwrap_or_default().display()
        )));
    }
    let scope = match &ws {
        Some((dir, _)) => format!("for the workspace {}", dir.display()),
        None => "for you, in every workspace".to_owned(),
    };
    let lock = store::Lock::read(&ctx.config_dir).map_err(fail)?;
    let previous = lock
        .find(&id, ws.as_ref().map(|(_, key)| key.as_str()))
        .cloned();
    let mut text = trust_text(ctx, &staged, &source, &scope, workspace, previous.as_ref());
    if let Some(previous) = &previous {
        text.push_str(&format!(
            "It replaces the installed {} {}.\n",
            previous.id, previous.version
        ));
    }
    if !ctx.json {
        eprint!("{text}");
    }
    let again = format!(
        "{APP} mod install {source_text}{} --yes",
        if workspace { " --workspace" } else { "" }
    );
    if !ask(
        yes,
        "Install it?",
        &format!("installing {id} needs your yes"),
        &again,
    )? {
        return Err(
            CliError::new(code::INVALID, "not installed: you said no").hint("nothing was written")
        );
    }
    let destination = match &ws {
        Some((dir, _)) => store::workspace_mods(dir).join(&id),
        None => store::user_mods(&ctx.config_dir).join(&id),
    };
    if !in_place {
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                CliError::new(code::IO, format!("{}: {error}", parent.display()))
            })?;
        }
        if destination.exists() {
            std::fs::remove_dir_all(&destination).map_err(|error| {
                CliError::new(code::IO, format!("{}: {error}", destination.display()))
                    .hint("a command of the mod may still be running; try again")
            })?;
        }
        std::fs::rename(&staged.files, &destination)
            .or_else(|_| {
                store::copy_dir(&staged.files, &destination).map_err(std::io::Error::other)
            })
            .map_err(|error| {
                CliError::new(code::IO, format!("{}: {error}", destination.display()))
            })?;
    }
    let entry = LockEntry {
        id: id.clone(),
        workspace: ws.as_ref().map(|(_, key)| key.clone()),
        name: staged.manifest.name.clone(),
        version: staged.manifest.version.clone(),
        source: source.clone(),
        commit: staged.commit.clone(),
        digest: staged.digest.clone(),
        installed_at_ms: now_ms(),
        permissions: staged.manifest.permissions.clone(),
        commands: staged.manifest.command_lines(),
        // On only when they were and nothing of the mod changed, as the
        // screen above said.
        events: events_carry(previous.as_ref(), &staged),
    };
    store::edit_lock(&ctx.config_dir, |lock| {
        lock.put(entry.clone());
        Ok(())
    })
    .map_err(|problem| CliError::new(code::IO, problem))?;
    let reloaded = reload(ctx);
    let mut text = format!(
        "installed {id} {} ({}) in {}\n",
        entry.version,
        entry.scope(),
        destination.display()
    );
    if !staged.manifest.events.is_empty() && !entry.events {
        text.push_str(&format!(
            "its event hooks are off; `{APP} mod events {id} on{}` turns them on\n",
            if workspace { " --workspace" } else { "" }
        ));
    }
    Ok(Done::new(
        json!({ "installed": entry, "path": destination, "daemon_reloaded": reloaded.is_some() }),
        text,
    ))
}

fn entry_view(installed: &Installed) -> Value {
    json!({
        "id": installed.entry.id,
        "name": installed.entry.name,
        "version": installed.entry.version,
        "scope": installed.entry.scope(),
        "source": installed.entry.source,
        "commit": installed.entry.commit,
        "permissions": installed.entry.permissions,
        "events": installed.entry.events,
        "path": installed.root,
        "problem": installed.problem,
        "actions": installed.manifest.as_ref().map(|m| m.actions.iter().map(|a| json!({"id": a.id, "title": a.title, "contexts": a.contexts})).collect::<Vec<_>>()),
        "panels": installed.manifest.as_ref().map(|m| m.panels.iter().map(|p| json!({"id": p.id, "title": p.title, "render": p.render, "refresh": p.refresh.word()})).collect::<Vec<_>>()),
    })
}

pub fn list(ctx: &Ctx) -> Result<Done, CliError> {
    let (dir, _) = workspace_key(ctx)?;
    let installed = store::installed(&ctx.config_dir, Some(&dir)).map_err(fail)?;
    let untrusted = store::untrusted(&ctx.config_dir, &dir);
    let (keys, key_problems) = store::keys(&ctx.config_dir);
    let mut text = String::new();
    if installed.is_empty() && untrusted.is_empty() {
        text.push_str(&format!(
            "no mods installed\nnext:\n  {APP} mod new my-mod      write a small working example\n  {APP} mod install <owner/repo | folder>\n"
        ));
    }
    let mut table =
        crate::output::Table::new(&["MOD", "VERSION", "SCOPE", "PERMISSIONS", "EVENTS", "STATUS"]);
    for mod_ in &installed {
        let plain = |text: String| (text, Paint::Plain);
        table.row(vec![
            (mod_.entry.id.clone(), Paint::Bold),
            plain(mod_.entry.version.clone()),
            plain(mod_.entry.scope().to_owned()),
            plain(if mod_.entry.permissions.is_empty() {
                "-".to_owned()
            } else {
                mod_.entry
                    .permissions
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            }),
            plain(
                if mod_.manifest.as_ref().is_none_or(|m| m.events.is_empty()) {
                    "-".to_owned()
                } else if mod_.entry.events {
                    "on".to_owned()
                } else {
                    "off".to_owned()
                },
            ),
            match &mod_.problem {
                None => ("ok".to_owned(), Paint::Green),
                Some(_) => ("not run".to_owned(), Paint::BoldRed),
            },
        ]);
    }
    if !installed.is_empty() {
        text.push_str(&table.render(ctx.style, ctx.width));
    }
    for mod_ in &installed {
        if let Some(problem) = &mod_.problem {
            text.push_str(&format!("{}: not run: {problem}\n", mod_.entry.id));
        }
    }
    for id in &untrusted {
        text.push_str(&format!(
            "{id}: in this workspace's .pondlet/mods but not installed by you, so nothing of it runs\n  next: {APP} mod install {} --workspace\n",
            store::workspace_mods(&dir).join(id).display()
        ));
    }
    for (key, target) in &keys {
        text.push_str(&format!("key {key}: {target}\n"));
    }
    for problem in &key_problems {
        text.push_str(&format!("{problem}\n"));
    }
    Ok(Done::new(
        json!({
            "mods": installed.iter().map(entry_view).collect::<Vec<_>>(),
            "not_installed": untrusted,
            "keys": keys,
            "key_problems": key_problems,
        }),
        text,
    ))
}

/// What changed between what was trusted and what is offered now.
fn changes(entry: &LockEntry, manifest: &Manifest) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    let mut grew = false;
    let now = manifest.command_lines();
    for line in &now {
        if !entry.commands.contains(line) {
            grew = true;
            lines.push(format!("  + {:<28} {}", line.what, show_argv(&line.argv)));
        }
    }
    for line in &entry.commands {
        if !now.contains(line) {
            lines.push(format!("  - {:<28} {}", line.what, show_argv(&line.argv)));
        }
    }
    for permission in &manifest.permissions {
        if !entry.permissions.contains(permission) {
            grew = true;
            lines.push(format!(
                "  + permission {:<12} {}",
                permission.as_str(),
                permission.describe()
            ));
        }
    }
    for permission in &entry.permissions {
        if !manifest.permissions.contains(permission) {
            lines.push(format!("  - permission {}", permission.as_str()));
        }
    }
    (lines, grew)
}

/// Puts a staged mod's files where the installed copy is, replacing it.
fn replace_files(staged: &Staged, destination: &Path) -> Result<(), CliError> {
    if destination.exists()
        && let Err((file, error)) = store::remove_tree(destination, REMOVE_RETRY)
    {
        return Err(CliError::new(
            code::IO,
            format!(
                "cannot replace {}: {}: {error}",
                destination.display(),
                file.display()
            ),
        )
        .hint("something holds a file of the mod (a command of it still running, an editor, a terminal whose folder is in it); try again once it is free"));
    }
    std::fs::rename(&staged.files, destination)
        .or_else(|_| store::copy_dir(&staged.files, destination).map_err(std::io::Error::other))
        .map_err(|error| CliError::new(code::IO, format!("{}: {error}", destination.display())))
}

pub fn update(ctx: &Ctx, id: Option<&str>, yes: bool) -> Result<Done, CliError> {
    refuse_with_credential(ctx, "updating a mod")?;
    let (dir, key) = workspace_key(ctx)?;
    let lock = store::Lock::read(&ctx.config_dir).map_err(fail)?;
    let entries: Vec<LockEntry> = lock
        .mods
        .iter()
        .filter(|entry| {
            entry.workspace.is_none() || entry.workspace.as_deref() == Some(key.as_str())
        })
        .filter(|entry| id.is_none_or(|id| entry.id == id))
        .cloned()
        .collect();
    if entries.is_empty() {
        return Err(CliError::new(
            code::NOT_FOUND,
            match id {
                Some(id) => format!("no mod '{id}' is installed here"),
                None => "no mods are installed".to_owned(),
            },
        )
        .next(format!("{APP} mod list")));
    }
    let mut text = String::new();
    let mut updated = Vec::new();
    for entry in entries {
        let folder = match &entry.source {
            Source::Path { path } => Some(PathBuf::from(path)),
            Source::Github { .. } => None,
        };
        let in_place = folder.as_deref() == Some(store::root(&ctx.config_dir, &entry).as_path());
        if folder.as_ref().is_some_and(|folder| !folder.is_dir()) {
            let changed = store::check(&ctx.config_dir, &entry, true)
                .problem
                .is_some();
            text.push_str(&format!(
                "{}: the folder it was installed from ({}) is gone; {}\n",
                entry.id,
                folder.unwrap_or_default().display(),
                if changed {
                    format!(
                        "its installed copy is not run (see `{APP} mod list`): install it again from a folder that holds it"
                    )
                } else {
                    "the installed copy is kept as it is".to_owned()
                }
            ));
            continue;
        }
        let staged = stage(ctx, &entry.source, folder.as_deref(), in_place)?;
        if staged.manifest.id != entry.id {
            text.push_str(&format!(
                "{}: its source now holds mod '{}'; kept as it is\n",
                entry.id, staged.manifest.id
            ));
            continue;
        }
        let destination = store::root(&ctx.config_dir, &entry);
        if staged.digest == entry.digest && staged.commit == entry.commit {
            // The source is what was trusted. So is the installed copy,
            // unless something edited it (then the mod is refused, and the
            // refusal sends the user here): it is copied again, which needs
            // no new yes - it is exactly what was said yes to.
            let copy_intact = in_place
                || store::digest_dir(&destination).is_ok_and(|digest| digest == entry.digest);
            if copy_intact {
                text.push_str(&format!("{} {}: up to date\n", entry.id, entry.version));
                continue;
            }
            replace_files(&staged, &destination)?;
            let repaired = LockEntry {
                installed_at_ms: now_ms(),
                ..entry.clone()
            };
            store::edit_lock(&ctx.config_dir, |lock| {
                lock.put(repaired.clone());
                Ok(())
            })
            .map_err(|problem| CliError::new(code::IO, problem))?;
            text.push_str(&format!(
                "{} {}: its installed copy had been changed; installed again from {} (what you said yes to)\n",
                entry.id,
                entry.version,
                entry.source.describe()
            ));
            updated.push(repaired);
            continue;
        }
        let (lines, grew) = changes(&entry, &staged.manifest);
        // A lock entry an older pondlet wrote says nothing that can be
        // trusted of the files: updating it is a new yes, and its events
        // go off, as for a mod that grew.
        let legacy = store::is_legacy(&entry);
        let grew = grew || legacy;
        let mut shown = format!(
            "{} {} -> {} ({}){}\n",
            entry.id,
            entry.version,
            staged.manifest.version,
            entry.source.describe(),
            staged
                .commit
                .as_ref()
                .map(|commit| format!(", commit {commit}"))
                .unwrap_or_default()
        );
        if legacy {
            shown.push_str(&format!(
                "  installed by an older {APP}, whose record of its files could be fooled: what is installed now cannot be compared with what you said yes to\n"
            ));
        }
        if lines.is_empty() {
            shown.push_str("  the same commands and permissions; its files changed\n");
        } else {
            shown.push_str("  what changed in what it can run and do:\n");
            for line in &lines {
                shown.push_str(&format!("{line}\n"));
            }
        }
        if !ctx.json {
            eprint!("{shown}");
        }
        if grew {
            let again = format!("{APP} mod update {} --yes", entry.id);
            let (question, why) = if legacy {
                (
                    "Trust it as it is now?",
                    format!(
                        "{} was installed by an older {APP}, so trusting it as it is now needs your yes",
                        entry.id
                    ),
                )
            } else {
                (
                    "It can now run more or do more. Update it?",
                    format!("{} asks for more than you said yes to", entry.id),
                )
            };
            if !ask(yes, question, &why, &again)? {
                text.push_str(&format!("{}: not updated (you said no)\n", entry.id));
                continue;
            }
        }
        if !in_place {
            replace_files(&staged, &destination)?;
        }
        let new_entry = LockEntry {
            name: staged.manifest.name.clone(),
            version: staged.manifest.version.clone(),
            commit: staged.commit.clone(),
            digest: staged.digest.clone(),
            installed_at_ms: now_ms(),
            permissions: staged.manifest.permissions.clone(),
            commands: staged.manifest.command_lines(),
            // The reinstall's rule: events stay on only when they were on
            // and nothing of the mod changed - its files included, since an
            // event hook runs with nobody watching.
            events: events_carry(Some(&entry), &staged) && !legacy,
            ..entry.clone()
        };
        store::edit_lock(&ctx.config_dir, |lock| {
            lock.put(new_entry.clone());
            Ok(())
        })
        .map_err(|problem| CliError::new(code::IO, problem))?;
        text.push_str(&format!("{}: updated to {}\n", entry.id, new_entry.version));
        if entry.events && !new_entry.events {
            text.push_str(&format!(
                "{}: its event hooks are off, because the mod changed; `{APP} mod events {} on{}` turns them on again\n",
                entry.id,
                entry.id,
                if entry.workspace.is_some() {
                    " --workspace"
                } else {
                    ""
                }
            ));
        }
        updated.push(new_entry);
    }
    let _ = dir;
    let reloaded = reload(ctx);
    Ok(Done::new(
        json!({ "updated": updated, "daemon_reloaded": reloaded.is_some() }),
        text,
    ))
}

pub fn remove(ctx: &Ctx, id: &str, workspace: bool, yes: bool) -> Result<Done, CliError> {
    refuse_with_credential(ctx, "removing a mod")?;
    let (dir, key) = workspace_key(ctx)?;
    let lock = store::Lock::read(&ctx.config_dir).map_err(fail)?;
    let scope_key = workspace.then_some(key.as_str());
    let Some(entry) = lock.find(id, scope_key).cloned() else {
        let other = lock.find(id, if workspace { None } else { Some(key.as_str()) });
        let mut error = CliError::new(
            code::NOT_FOUND,
            format!(
                "no mod '{id}' is installed {}",
                if workspace {
                    "for this workspace"
                } else {
                    "for you"
                }
            ),
        );
        if other.is_some() {
            error = error.next(format!(
                "{APP} mod remove {id}{}",
                if workspace { "" } else { " --workspace" }
            ));
        } else {
            error = error.next(format!("{APP} mod list"));
        }
        return Err(error);
    };
    let root = store::root(&ctx.config_dir, &entry);
    let state = store::state_dir_of(&ctx.config_dir, &entry);
    let config = store::config_dir_of(&ctx.config_dir, &entry);
    // The lock entry goes first: from here on nothing of it is run.
    store::edit_lock(&ctx.config_dir, |lock| {
        lock.mods
            .retain(|old| !(old.id == entry.id && old.workspace == entry.workspace));
        Ok(())
    })
    .map_err(|problem| CliError::new(code::IO, problem))?;
    // A running daemon ends every command of it and answers once they are
    // gone (within a bound): on Windows a running program's folder cannot
    // be deleted.
    let reloaded = reload(ctx);
    let mut text = String::new();
    if root.exists() {
        if let Err((file, error)) = store::remove_tree(&root, REMOVE_RETRY) {
            let holder = match &reloaded {
                Some(data) if !data.still_running.is_empty() => format!(
                    "still running {} s after the daemon ended it: {}",
                    super::wire::RELOAD_WAIT.as_secs(),
                    data.still_running.join("; ")
                ),
                Some(_) => format!(
                    "no command of {id} runs under {APP}: something else holds it (an editor, a terminal whose folder is in it, a virus scanner)"
                ),
                None => format!(
                    "no daemon is running, so no command of {id} runs under {APP}: something else holds it (an editor, a terminal whose folder is in it, a virus scanner)"
                ),
            };
            return Err(CliError::new(
                code::IO,
                format!(
                    "{id} is uninstalled (nothing of it runs any more), but its folder could not be deleted: {}: {error}",
                    file.display()
                ),
            )
            .hint(format!(
                "{holder}; delete {} yourself once it is free",
                root.display()
            )));
        }
        text.push_str(&format!("removed {id}: deleted {}\n", root.display()));
        if workspace {
            text.push_str("  (a workspace's mod: commit the deletion to remove it for the team)\n");
        }
    } else {
        text.push_str(&format!("removed {id}\n"));
    }
    let mut state_deleted = false;
    if state.exists() {
        let delete = if yes {
            true
        } else if std::io::stdin().is_terminal() {
            ask(
                false,
                &format!("Delete its state too ({})?", state.display()),
                "",
                "",
            )?
        } else {
            false
        };
        if delete {
            std::fs::remove_dir_all(&state).map_err(|error| {
                CliError::new(code::IO, format!("{}: {error}", state.display()))
            })?;
            state_deleted = true;
            text.push_str(&format!("  deleted its state {}\n", state.display()));
        } else {
            text.push_str(&format!(
                "  kept its state {} (delete it yourself, or remove with --yes)\n",
                state.display()
            ));
        }
    }
    if config.exists() {
        text.push_str(&format!(
            "  kept its settings {} (yours; a reinstall uses them)\n",
            config.display()
        ));
    }
    let _ = dir;
    Ok(Done::new(
        json!({
            "removed": entry,
            "deleted": root,
            "state": state,
            "state_deleted": state_deleted,
            "settings_kept": config,
            "daemon_reloaded": reloaded.is_some(),
            "ended": reloaded.map(|r| r.ended).unwrap_or(0),
        }),
        text,
    ))
}

pub fn events(ctx: &Ctx, id: &str, on: &str, workspace: bool) -> Result<Done, CliError> {
    refuse_with_credential(ctx, "turning a mod's events on or off")?;
    let on = match on {
        "on" => true,
        "off" => false,
        other => return Err(fail(format!("'{other}': say on or off"))),
    };
    let (_, key) = workspace_key(ctx)?;
    let scope = workspace.then_some(key);
    let entry = store::edit_lock(&ctx.config_dir, |lock| {
        let entry = lock
            .mods
            .iter_mut()
            .find(|entry| entry.id == id && entry.workspace == scope)
            .ok_or_else(|| {
                format!(
                    "no mod '{id}' is installed {}",
                    if workspace {
                        "for this workspace"
                    } else {
                        "for you"
                    }
                )
            })?;
        entry.events = on;
        Ok(entry.clone())
    })
    .map_err(|problem| CliError::new(code::NOT_FOUND, problem).next(format!("{APP} mod list")))?;
    let reloaded = reload(ctx);
    Ok(Done::new(
        json!({ "mod": entry.id, "events": on, "daemon_reloaded": reloaded.is_some() }),
        format!(
            "{}'s event hooks are {}\n",
            entry.id,
            if on {
                "on: each matching event runs its command, one at a time, queued"
            } else {
                "off"
            }
        ),
    ))
}

pub fn new(ctx: &Ctx, dir: &Path) -> Result<Done, CliError> {
    let dir = if dir.is_absolute() {
        dir.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|error| CliError::new(code::IO, error.to_string()))?
            .join(dir)
    };
    let id = super::template::write(&dir).map_err(fail)?;
    let _ = ctx;
    // One column for the descriptions, however long a name is.
    let files = [
        (
            mods::manifest_name().to_owned(),
            "the manifest: one action, one event, one panel",
        ),
        (
            "hello.cmd / hello.sh".to_owned(),
            "what they run (Windows / Unix), no other tool needed",
        ),
    ];
    let width = files
        .iter()
        .map(|(name, _)| name.chars().count())
        .max()
        .unwrap_or(0);
    let mut text = format!("wrote a working example mod '{id}' in {}:\n", dir.display());
    for (name, what) in &files {
        text.push_str(&format!("  {name:<width$}  {what}\n"));
    }
    text.push_str(&format!("next: {APP} mod install {}\n", dir.display()));
    Ok(Done::new(json!({ "id": id, "dir": dir }), text))
}

fn split_target(target: &str, what: &str) -> Result<(String, String), CliError> {
    target
        .split_once('/')
        .filter(|(m, e)| !m.is_empty() && !e.is_empty())
        .map(|(m, e)| (m.to_owned(), e.to_owned()))
        .ok_or_else(|| {
            fail(format!("'{target}': name it as <mod>/<{what}>")).next(format!("{APP} mod list"))
        })
}

/// Text from a mod, safe to print: control characters other than newline
/// and tab shown as `\xNN`.
pub fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\t' => out.push(c),
            '\r' => {}
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

pub fn run(
    ctx: &Ctx,
    target: &str,
    agent: Option<String>,
    run: Option<String>,
    global: bool,
) -> Result<Done, CliError> {
    let (mod_id, action) = split_target(target, "action")?;
    let dir = if global {
        None
    } else {
        Some(ctx.dir_string()?)
    };
    let mut client = ctx.client()?;
    let data: ModRunData = client.call(&Request::ModRun {
        dir,
        mod_id,
        action,
        agent,
        run,
    })?;
    let outcome = &data.outcome;
    let mut text = printable(&outcome.output);
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let json = serde_json::to_value(&data).unwrap_or(Value::Null);
    if outcome.result != "ok" {
        // The error carries the last line of the command's stderr: the
        // mod's own text, escaped before it reaches a terminal (with
        // `--json` it is a JSON string, as it was written).
        let why = outcome.error.clone().unwrap_or_default();
        let mut error = CliError::new(
            code::FAILED,
            format!(
                "{}/{} {}: {}",
                data.mod_id,
                data.action,
                outcome.result,
                if ctx.json {
                    why
                } else {
                    crate::util::escape_for_terminal(&why)
                }
            ),
        );
        if !ctx.json && !text.is_empty() {
            print!("{text}");
        }
        error = error.hint(format!("it ran in the {} context", data.context.as_str()));
        return Err(error);
    }
    Ok(Done::new(json, text))
}

pub fn panel(ctx: &Ctx, target: &str, global: bool) -> Result<Done, CliError> {
    let (mod_id, panel) = split_target(target, "panel")?;
    let dir = if global {
        None
    } else {
        Some(ctx.dir_string()?)
    };
    let client = ctx.client()?;
    // *(step 12)* Printed here: as wide as this terminal (or `COLUMNS`).
    let rows = std::env::var("LINES")
        .ok()
        .and_then(|lines| lines.trim().parse::<u16>().ok())
        .or_else(|| {
            std::io::stdout()
                .is_terminal()
                .then(crate::term::size)
                .flatten()
                .map(|(_, rows)| rows)
        })
        .unwrap_or(24);
    let cols = u16::try_from(ctx.width).unwrap_or(u16::MAX);
    let (mut stream, first) = client
        .mod_panel_at(dir.clone(), &mod_id, &panel, true, Some((cols, rows)))
        .map_err(CliError::from)?;
    let mut view: PanelView =
        serde_json::from_value(first.data).map_err(|error| fail(error.to_string()))?;
    if view.problem.is_none() {
        // Looking at it runs it, if it never ran; else ask for a fresh run.
        if view.last.is_some() && !view.running {
            let mut asker = ctx.client()?;
            let _ = asker.request(&Request::ModRefresh {
                dir,
                mod_id: mod_id.clone(),
                panel: panel.clone(),
            });
        }
        loop {
            match stream.next_frame() {
                Ok(Some(ServerFrame::Panel { panel: next })) => {
                    let started = next.running;
                    view = next;
                    if !started && view.last.is_some() {
                        break;
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
    }
    if let Some(problem) = &view.problem {
        return Err(CliError::new(
            code::UNSUPPORTED,
            format!(
                "{target}: {}",
                if ctx.json {
                    problem.clone()
                } else {
                    crate::util::escape_for_terminal(problem)
                }
            ),
        )
        .next(format!("{APP} mod list")));
    }
    let last = view.last.clone().unwrap_or_default();
    let mut text = printable(&last.output);
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if last.result != "ok" {
        // The last line of the panel's stderr is the mod's own text.
        text.push_str(&format!(
            "({}: {})\n",
            last.result,
            crate::util::escape_for_terminal(&last.error.clone().unwrap_or_default())
        ));
    }
    Ok(Done::new(
        serde_json::to_value(&view).unwrap_or(Value::Null),
        text,
    ))
}

/// Which of an action's contexts a request with these things in hand runs
/// it in: the most specific it declares and the request has.
pub fn pick_context(
    contexts: &[Context],
    workspace: bool,
    agent: bool,
    run: bool,
) -> Option<Context> {
    let have = |context: Context| match context {
        Context::Agent => agent,
        Context::Run => run,
        Context::Workspace => workspace,
        Context::Global => true,
    };
    [
        Context::Agent,
        Context::Run,
        Context::Workspace,
        Context::Global,
    ]
    .into_iter()
    .find(|context| contexts.contains(context) && have(*context))
}

/// Permissions as the list and errors say them.
pub fn permission_words(permissions: &[Permission]) -> String {
    if permissions.is_empty() {
        "none".to_owned()
    } else {
        permissions
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// `pondlet mod ...`.
pub fn dispatch(ctx: &Ctx, command: crate::cli::ModCommand) -> Result<Done, CliError> {
    use crate::cli::ModCommand;
    match command {
        ModCommand::Install {
            source,
            workspace,
            yes,
        } => install(ctx, &source, workspace, yes),
        ModCommand::List => list(ctx),
        ModCommand::Update { id, yes } => update(ctx, id.as_deref(), yes),
        ModCommand::Remove { id, workspace, yes } => remove(ctx, &id, workspace, yes),
        ModCommand::New { dir } => new(ctx, &dir),
        ModCommand::Run {
            target,
            agent,
            run: which,
            global,
        } => run(ctx, &target, agent, which, global),
        ModCommand::Panel { target, global } => panel(ctx, &target, global),
        ModCommand::Events {
            id,
            state,
            workspace,
        } => events(ctx, &id, &state, workspace),
        ModCommand::Context {
            key,
            format,
            run: _,
            program,
        } => context(key.as_deref(), format.as_deref(), &program),
    }
}

// ---------------------------------------------------------------- context

/// *(step 10)* What a mod's command was run for: `PONDLET_CONTEXT_JSON`,
/// with `PONDLET_EVENT_JSON` under `event` when an event runs it.
fn context_value() -> Result<Value, CliError> {
    let name = env_var("CONTEXT_JSON");
    let text = std::env::var(&name).map_err(|_| {
        CliError::new(
            code::NOT_FOUND,
            format!("{name} is not set: `mod context` is for a mod's own commands"),
        )
        .hint("the daemon sets it when it runs a mod's action, event or panel")
        .next(format!("{APP} mod run <mod>/<action>"))
    })?;
    let mut value: Value = serde_json::from_str(&text)
        .map_err(|error| CliError::new(code::INVALID, format!("{name}: {error}")))?;
    if let Ok(text) = std::env::var(env_var("EVENT_JSON"))
        && let (Ok(parsed), Some(object)) =
            (serde_json::from_str::<Value>(&text), value.as_object_mut())
    {
        object.insert("event".to_owned(), parsed);
    }
    Ok(value)
}

/// The value at a dotted path, if it is there and not null.
fn context_at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(value, |at, part| match at {
            Value::Object(map) => map.get(part),
            Value::Array(items) => part.parse::<usize>().ok().and_then(|n| items.get(n)),
            _ => None,
        })
        .filter(|found| !found.is_null())
}

/// A value as one piece of text: a string as it is, anything else as JSON.
fn context_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// `{key}` filled in from the context (missing: empty); `{{` and `}}` are
/// braces.
pub fn fill(template: &str, value: &Value) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("{{") {
            out.push('{');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("}}") {
            out.push('}');
            rest = after;
        } else if let Some(after) = tail.strip_prefix('{')
            && let Some(end) = after.find('}')
        {
            let key = after[..end].trim();
            if let Some(found) = context_at(value, key) {
                out.push_str(&context_text(found));
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn context(key: Option<&str>, format: Option<&str>, program: &[String]) -> Result<Done, CliError> {
    let value = context_value()?;
    if let Some((first, args)) = program.split_first() {
        // The program word is taken as it is: a path may hold braces (a
        // Windows folder such as `{6D809377-...}`). Only its arguments are
        // filled in.
        let program = first.clone();
        let args: Vec<String> = args.iter().map(|arg| fill(arg, &value)).collect();
        // The mod's own child, in its process tree (which a timeout ends
        // whole); never the daemon's.
        let status = std::process::Command::new(&program)
            .args(&args)
            .status()
            .map_err(|error| {
                CliError::new(code::FAILED, format!("{program}: {error}"))
                    .hint("--run starts the program directly, found on PATH or by its path")
            })?;
        let exit = status.code().unwrap_or(1);
        let mut done = Done::new(json!({ "program": program, "exit": exit }), String::new());
        done.exit = u8::try_from(exit).unwrap_or(1);
        return Ok(done);
    }
    if let Some(format) = format {
        let line = fill(format, &value);
        return Ok(Done::new(json!(line), line));
    }
    match key {
        None => Ok(Done::new(
            value.clone(),
            serde_json::to_string_pretty(&value).unwrap_or_default(),
        )),
        Some(key) => {
            let found = context_at(&value, key).ok_or_else(|| {
                CliError::new(code::NOT_FOUND, format!("the context has no '{key}'"))
                    .hint("`mod context` alone prints all of it")
                    .next(format!("{APP} mod context"))
            })?;
            Ok(Done::new(found.clone(), context_text(found)))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn fill_puts_context_values_in_place() {
        let value = json!({
            "workspace": { "name": "team", "dir": "C:\\a b\\c" },
            "agent": { "name": "dev", "message": null, "running": true },
            "event": { "state": "blocked" },
        });
        assert_eq!(
            super::fill("{agent.name} is {event.state}: {agent.message}", &value),
            "dev is blocked: "
        );
        assert_eq!(super::fill("{workspace.dir}", &value), "C:\\a b\\c");
        assert_eq!(super::fill("{{x}} {agent.running} {", &value), "{x} true {");
        assert_eq!(super::fill("}{nope}{ agent.name }", &value), "}dev");
    }
}
