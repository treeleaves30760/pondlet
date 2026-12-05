//! `graduate --to kt`: the team in this folder as a KohakuTerrarium package.
//!
//! The conversion is `pondlet_core::graduate`, a pure function; this module
//! only gathers what it reads (the team file, role files, and the board,
//! run logs, layouts and mods that are shipped as they are), confines and
//! writes the files, and prints the result. No daemon is contacted, no
//! process started, nothing fetched.

use std::path::{Component, Path, PathBuf};

use pondlet_core::graduate::{self, Graduation, Options, Shipped, ShippedKind, Sources};
use pondlet_core::paths::{canonical, is_within, normalize_relative};
use pondlet_core::{APP, Team, WorkspaceStore, team_file_name};
use serde_json::json;

use crate::app::{CliError, Ctx, Done};
use crate::output::Paint;
use crate::protocol::code;
use crate::util::escape_for_terminal;

/// The one target there is.
pub const TARGET: &str = "kt";

/// The default package folder, relative to the workspace.
pub fn default_out(package: &str) -> PathBuf {
    Path::new("graduate").join(TARGET).join(package)
}

pub fn graduate(ctx: &Ctx, to: &str, out: Option<&Path>, force: bool) -> Result<Done, CliError> {
    if to != TARGET {
        return Err(CliError::new(
            code::UNSUPPORTED,
            format!("cannot graduate to '{to}'; the supported target is '{TARGET}'"),
        )
        .hint(format!("'{TARGET}' is KohakuTerrarium"))
        .next(format!("{APP} graduate --to {TARGET}")));
    }
    let workspace = ctx.workspace_dir()?;
    let file = workspace.join(team_file_name());
    let text = std::fs::read_to_string(&file).map_err(|error| {
        CliError::new(code::NOT_FOUND, format!("{}: {error}", file.display()))
            .hint("a team file is pondlet.toml in the workspace folder")
            .next(format!("{APP} init"))
    })?;
    let team = match Team::parse(&text, &file, &workspace) {
        Ok(loaded) => loaded.team,
        Err(failed) => {
            let first = failed
                .errors
                .first()
                .map(ToString::to_string)
                .unwrap_or_default();
            return Err(CliError::new(
                code::TEAM_INVALID,
                format!(
                    "{} has {} error(s); a team graduates only when it passes check (first: {})",
                    file.display(),
                    failed.errors.len(),
                    escape_for_terminal(&first)
                ),
            )
            .hint("check lists every error with its entry and field")
            .next(format!("{APP} check")));
        }
    };

    let package = graduate::kt::package_name(&team.name);
    let target = match out {
        Some(out) if out.is_absolute() => out.to_owned(),
        Some(out) => std::env::current_dir()
            .map_err(|error| CliError::new(code::IO, error.to_string()))?
            .join(out),
        None => workspace.join(default_out(&package)),
    };
    let target = confine(&workspace, &target)?;
    refuse_unless_empty(&target, force)?;

    let sources = Sources {
        team_file: Some(text),
        roles: graduate::read_roles(&team),
        shipped: shipped(&ctx.config_dir, &workspace),
        mods: installed_mods(&ctx.config_dir, &workspace),
    };
    let folder = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| package.clone());
    let graduation = graduate::to_kt(&team, &sources, &Options { folder });
    write(&workspace, &target, &graduation)?;
    Ok(done(ctx, &target, &graduation))
}

/// `target` made absolute and canonical (as far as it exists), refused
/// unless it is a folder inside the workspace other than the workspace
/// itself.
fn confine(workspace: &Path, target: &Path) -> Result<PathBuf, CliError> {
    let outside = |shown: &Path| {
        CliError::new(
            code::INVALID,
            format!(
                "--out {} is not inside the workspace {}",
                shown.display(),
                workspace.display()
            ),
        )
        .hint("the package is written inside the workspace; copy it elsewhere afterwards")
        .next(format!("{APP} graduate --to {TARGET}"))
    };
    // The deepest part that exists is canonicalised (symlinks resolved);
    // the rest may only name folders below it.
    let mut existing = target.to_owned();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return Err(outside(target));
        };
        rest.push(name.to_owned());
        existing = match existing.parent() {
            Some(parent) => parent.to_owned(),
            None => return Err(outside(target)),
        };
    }
    let mut resolved = canonical(&existing)
        .map_err(|error| CliError::new(code::IO, format!("{}: {error}", existing.display())))?;
    for name in rest.iter().rev() {
        let part = Path::new(name);
        if part
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(outside(target));
        }
        resolved.push(part);
    }
    if !is_within(workspace, &resolved) {
        return Err(outside(target));
    }
    if pondlet_core::paths::cwd_key(&resolved.to_string_lossy())
        == pondlet_core::paths::cwd_key(&workspace.to_string_lossy())
    {
        return Err(CliError::new(
            code::INVALID,
            "--out is the workspace itself; the package needs a folder of its own",
        )
        .hint("name a folder inside the workspace, or leave --out out")
        .next(format!("{APP} graduate --to {TARGET}")));
    }
    if resolved.exists() && !resolved.is_dir() {
        return Err(CliError::new(
            code::INVALID,
            format!("--out {} is a file, not a folder", resolved.display()),
        )
        .next(format!("{APP} graduate --to {TARGET}")));
    }
    Ok(resolved)
}

fn refuse_unless_empty(target: &Path, force: bool) -> Result<(), CliError> {
    let has_entries = std::fs::read_dir(target)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    if has_entries && !force {
        return Err(
            CliError::new(code::EXISTS, format!("{} is not empty", target.display()))
                .hint("--force writes over files of the same name and deletes nothing")
                .next(format!(
                    "{APP} graduate --to {TARGET} --out \"{}\" --force",
                    target.display()
                )),
        );
    }
    Ok(())
}

/// Writes every file, each confined to `target`: its path must be plain and
/// relative, its folder must resolve inside `target`, and it must not be a
/// symbolic link already there.
fn write(workspace: &Path, target: &Path, graduation: &Graduation) -> Result<(), CliError> {
    let io = |path: &Path, error: std::io::Error| {
        CliError::new(code::IO, format!("{}: {error}", path.display()))
    };
    std::fs::create_dir_all(target).map_err(|error| io(target, error))?;
    let root = canonical(target).map_err(|error| io(target, error))?;
    if !is_within(workspace, &root) {
        return Err(CliError::new(
            code::INVALID,
            format!("{} resolved outside the workspace", target.display()),
        ));
    }
    for file in &graduation.files {
        let relative = Path::new(&file.path);
        let plain = normalize_relative(relative).is_some_and(|normal| normal == relative)
            && relative
                .components()
                .all(|component| matches!(component, Component::Normal(_)));
        if !plain {
            return Err(CliError::new(
                code::INVALID,
                format!(
                    "refusing to write '{}': not a plain relative path",
                    file.path
                ),
            ));
        }
        let path = root.join(relative);
        let parent = path.parent().unwrap_or(&root);
        std::fs::create_dir_all(parent).map_err(|error| io(parent, error))?;
        let parent_canonical = canonical(parent).map_err(|error| io(parent, error))?;
        if !is_within(&root, &parent_canonical) {
            return Err(CliError::new(
                code::INVALID,
                format!(
                    "refusing to write {}: it leaves {}",
                    path.display(),
                    root.display()
                ),
            ));
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(CliError::new(
                code::INVALID,
                format!(
                    "refusing to write {}: it is a symbolic link",
                    path.display()
                ),
            ));
        }
        std::fs::write(&path, file.bytes()).map_err(|error| io(&path, error))?;
    }
    Ok(())
}

fn done(ctx: &Ctx, target: &Path, graduation: &Graduation) -> Done {
    let files: Vec<&str> = graduation
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    let notes: Vec<serde_json::Value> = graduation
        .notes
        .iter()
        .map(|note| {
            json!({
                "code": note.code,
                "kind": note.kind.as_str(),
                "subject": note.subject,
                "text": note.text,
                "line": note.to_string(),
            })
        })
        .collect();
    let json = json!({
        "to": TARGET,
        "out": target,
        "package": graduation.package,
        "terrarium": graduation.terrarium,
        "files": files,
        "notes": notes,
        "next": graduation.next,
    });
    let mut text = format!(
        "{} '{}' as a KohakuTerrarium package in {}\n\n{} ({}):\n",
        ctx.paint(Paint::Green, "graduated"),
        graduation.package,
        target.display(),
        ctx.paint(Paint::Bold, "wrote"),
        files.len()
    );
    for file in &files {
        text.push_str(&format!("  {file}\n"));
    }
    text.push_str(&format!(
        "\n{} ({}, also in {}):\n",
        ctx.paint(Paint::Bold, "lost or changed"),
        graduation.notes.len(),
        graduate::GRADUATION_FILE
    ));
    for note in &graduation.notes {
        let paint = match note.kind {
            graduate::NoteKind::Lost => Paint::Yellow,
            _ => Paint::Plain,
        };
        text.push_str(&format!(
            "  {}\n",
            ctx.paint(paint, &escape_for_terminal(&note.to_string()))
        ));
    }
    text.push_str(&format!(
        "\n{} (from {}):\n",
        ctx.paint(Paint::Bold, "next"),
        target.parent().unwrap_or(target).display()
    ));
    for command in &graduation.next {
        text.push_str(&format!("  {}\n", ctx.paint(Paint::Cyan, command)));
    }
    Done::new(json, text)
}

/// What has no KohakuTerrarium counterpart but is worth keeping: this
/// workspace's board and run logs, and the user's layouts and mods. Read
/// from the config directory directly; whatever is missing is skipped.
fn shipped(config_dir: &Path, workspace: &Path) -> Vec<Shipped> {
    let mut found = Vec::new();
    let id = WorkspaceStore::new(config_dir)
        .find_by_cwd(workspace)
        .ok()
        .flatten()
        .map(|workspace| workspace.id);
    if let Some(id) = id {
        if let Ok(path) = pondlet_core::board::board_path(config_dir, &id)
            && let Ok(bytes) = std::fs::read(&path)
            && !String::from_utf8_lossy(&bytes).trim().is_empty()
        {
            found.push(Shipped {
                kind: ShippedKind::Board,
                path: "board.md".to_owned(),
                bytes,
            });
        }
        let runs = config_dir.join("workspaces").join(&id).join("runs");
        for (path, bytes) in files_in(&runs, false) {
            if path.ends_with(".jsonl") {
                found.push(Shipped {
                    kind: ShippedKind::RunLog,
                    path: format!("runs/{path}"),
                    bytes,
                });
            }
        }
    }
    for (path, bytes) in files_in(&config_dir.join("layouts"), false) {
        if path.ends_with(".json") {
            found.push(Shipped {
                kind: ShippedKind::Layout,
                path: format!("layouts/{path}"),
                bytes,
            });
        }
    }
    found
}

/// *(step 6, mods)* The mods installed for this workspace (its own and the
/// user's), each to be noted in `GRADUATION.md` as not carried. Their files
/// are not shipped: they are the user's install, not the team's, and a
/// workspace's own stay in its `.pondlet/mods/` as they are.
fn installed_mods(config_dir: &Path, workspace: &Path) -> Vec<(String, String)> {
    crate::mods::store::installed(config_dir, Some(workspace))
        .unwrap_or_default()
        .into_iter()
        .map(|installed| {
            let entry = &installed.entry;
            (
                entry.id.clone(),
                format!(
                    "{} {} ({}'s, from {})",
                    entry.id,
                    entry.version,
                    if entry.workspace.is_some() {
                        "the workspace"
                    } else {
                        "the user"
                    },
                    entry.source.describe()
                ),
            )
        })
        .collect()
}

/// Regular files under `dir` as `/`-separated relative paths, sorted;
/// symbolic links, `.git` folders and names that are not UTF-8 are skipped.
fn files_in(dir: &Path, recursive: bool) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let mut stack = vec![(dir.to_owned(), String::new())];
    while let Some((folder, prefix)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let relative = format!("{prefix}{name}");
            if kind.is_dir() && recursive && name != ".git" {
                stack.push((entry.path(), format!("{relative}/")));
            } else if kind.is_file()
                && let Ok(bytes) = std::fs::read(entry.path())
            {
                found.push((relative, bytes));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}
