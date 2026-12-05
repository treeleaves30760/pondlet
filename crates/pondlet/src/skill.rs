//! *(step 5)* The top agent, way 1 (design 6.3): a skill that teaches any
//! agentic tool to lead a team - or to work in one - with the CLI verbs.
//!
//! `skill print` writes it to stdout; `skill install` puts it where a tool
//! reads project skills, inside the workspace (the folder `-C` names, else
//! the nearest one upward with a team file, else this one). Only
//! `--global` writes under the user's home directory, and only because the
//! user asked. Writing is idempotent: the same text is not written again.
//!
//! Where each tool reads project skills is [`TOOLS`]; the design document
//! carries the same table with the source each entry was checked against.

use std::path::{Path, PathBuf};

use pondlet_core::APP;
use serde_json::json;

use crate::app::{CliError, Ctx, Done};
use crate::protocol::code;

/// The skill's folder name and front-matter `name` (they must match for
/// several tools).
pub const SKILL_NAME: &str = APP;

/// Where a tool reads project skills from, relative to the project root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolDir {
    /// The `--tool` name.
    pub tool: &'static str,
    /// The folder holding `<skill>/SKILL.md`.
    pub dir: &'static str,
    /// The tool's own documentation that says so.
    pub source: &'static str,
    /// Whether that was confirmed from the tool's own documentation.
    pub confirmed: bool,
}

/// The cross-tool folder: read by every tool here but Claude Code.
pub const AGENTS_DIR: &str = ".agents/skills";

/// Claude Code reads `.claude/skills` and not `.agents/skills`.
pub const CLAUDE_DIR: &str = ".claude/skills";

/// Per tool. The exceptions to `.agents/skills` are Claude Code (which does
/// not read it), and Cursor and Kiro, whose own folders are the documented
/// ones (Cursor's `.agents/skills` support is reported not to load for
/// some users; Kiro reads it only from CLI 3.7.1).
pub const TOOLS: &[ToolDir] = &[
    ToolDir {
        tool: "claude",
        dir: CLAUDE_DIR,
        source: "https://code.claude.com/docs/en/skills",
        confirmed: true,
    },
    ToolDir {
        tool: "codex",
        dir: AGENTS_DIR,
        source: "https://developers.openai.com/codex/skills",
        confirmed: true,
    },
    ToolDir {
        tool: "opencode",
        dir: AGENTS_DIR,
        source: "https://opencode.ai/docs/skills/",
        confirmed: true,
    },
    ToolDir {
        tool: "gemini",
        dir: AGENTS_DIR,
        source: "https://geminicli.com/docs/cli/skills/",
        confirmed: true,
    },
    ToolDir {
        tool: "goose",
        dir: AGENTS_DIR,
        source: "https://goose-docs.ai/docs/guides/context-engineering/using-skills",
        confirmed: true,
    },
    ToolDir {
        tool: "qwen",
        dir: AGENTS_DIR,
        source: "https://qwenlm.github.io/qwen-code-docs/en/users/features/skills/",
        confirmed: true,
    },
    ToolDir {
        tool: "copilot",
        dir: AGENTS_DIR,
        source: "https://docs.github.com/en/copilot/concepts/agents/about-agent-skills",
        confirmed: true,
    },
    ToolDir {
        tool: "cursor",
        dir: ".cursor/skills",
        source: "https://cursor.com/docs/context/skills",
        confirmed: false,
    },
    ToolDir {
        tool: "amp",
        dir: AGENTS_DIR,
        source: "https://ampcode.com/docs/customize/skills",
        confirmed: true,
    },
    ToolDir {
        tool: "antigravity",
        dir: AGENTS_DIR,
        source: "https://antigravity.google/docs/skills.md",
        confirmed: true,
    },
    ToolDir {
        tool: "kiro",
        dir: ".kiro/skills",
        source: "https://kiro.dev/docs/skills/",
        confirmed: true,
    },
    ToolDir {
        tool: "droid",
        dir: AGENTS_DIR,
        source: "https://docs.factory.com/cli/configuration/skills",
        confirmed: true,
    },
];

/// The skill, as `SKILL.md`. Written for an agent that has never seen
/// pondlet; every command in it parses with the real CLI (a test checks).
pub fn text() -> String {
    TEMPLATE
        .replace("@TOKEN@", &pondlet_core::env_var("TOKEN"))
        .replace("@APP@", APP)
}

const TEMPLATE: &str = r##"---
name: @APP@
description: Work in a @APP@ team of coding-agent CLIs. Use when @TOKEN@ is set, when a message starts with [report from ...] or [from ...], or when asked to lead, delegate to or report to other agents with @APP@.
---

# Working in a @APP@ team

You are one agent in a team of coding-agent CLIs, each in its own terminal,
run by the @APP@ daemon. `@TOKEN@` in your environment tells it who you
are; every `@APP@` command you run acts as you. **Control flows down, reports
flow up:** you may direct only the agents below you, and a report
(`@APP@ report "<what happened>"`) is the only way to hand anything to the agent
above you.

Messages typed into your prompt start with a header that says where they come
from: `[from lead]`, `[from #review · dev]` (a channel), `[wire from dev]`,
`[report from dev]`.

## As a worker (you have a parent)

1. Do the one task you were given; nothing else.
2. When it is done: `@APP@ report "<outcome, evidence, next>"`
   (`@APP@ report -` reads a long report from stdin). Then end your turn.
3. When only a human can unblock you (a decision, access, a credential):
   `@APP@ report --blocked "<the question>"`, then stop.
4. Do not message your parent or siblings with `send` (it is refused), do not
   sleep or poll, and never put a secret (key, token, password) in a report.

## As the lead (the top agent, or a privileged agent)

| To | Run |
|---|---|
| see the team, states, inboxes | `@APP@ status` |
| add a worker below you | `@APP@ agent add tester --like worker` |
| add one with its own command | `@APP@ agent add helper -- my-agent --flag` |
| remove / stop / restart one | `@APP@ agent rm tester`, `@APP@ agent stop tester`, `@APP@ agent start tester` |
| give a worker a task | `@APP@ send worker "<task>; when done run @APP@ report"` |
| post on a channel | `@APP@ send "#review" "<message>"` |
| read reports handed up | `@APP@ reports`, `@APP@ reports worker` |
| block until a report comes | `@APP@ wait worker --timeout 10m` |
| look at a silent worker's screen | `@APP@ peek worker --lines 40` |
| start a workflow, see it | `@APP@ run review "<task>"`, `@APP@ run status` |
| keep the human informed | `@APP@ board set "# Goal"`, `@APP@ board append "- parser: done"` |

Posting on a channel, or starting a workflow, needs that channel (the
workflow's `enter`) in your `can_send` in the team file.

The discipline:

1. Give each worker **one precise task** and say how it ends: with
   `@APP@ report "<outcome, evidence, next>"`.
2. After delegating, **end your turn.** Reports are typed into your prompt as
   `[report from <agent>]` when they arrive; you are woken for them.
3. Use `@APP@ wait` only if you must stay in your turn. It exits 5 when the
   timeout passes with no report; that is not a failure.
4. **Never sleep and poll** (`sleep`, loops over `@APP@ status`).
5. A worker that is silent: `@APP@ peek <agent>` shows its screen. Reports are
   still the way up; do not type into its terminal.
6. When a human is needed: `@APP@ report --blocked "<the question>"`.
7. Never put a secret in a report, a message or the board.
8. If you are the top agent and a run's loop guard holds a message (the same
   text from the same sender to the same agent twice), you are told, and the
   run waits on you. Do one: `@APP@ run let-through` (typed once more),
   `@APP@ send <agent> "<another instruction>"` (the held message is dropped),
   or `@APP@ run stop --reason "<why>"`. Otherwise it goes to the person.

Every command takes `--json` and `--help`. An error says what to run next.
"##;

/// The folders to write for `tool` (all of them for none).
fn targets(tool: Option<&str>) -> Result<Vec<(&'static str, Vec<&'static str>)>, CliError> {
    match tool {
        None => Ok(vec![
            (
                AGENTS_DIR,
                TOOLS
                    .iter()
                    .filter(|entry| entry.dir == AGENTS_DIR)
                    .map(|entry| entry.tool)
                    .collect(),
            ),
            (CLAUDE_DIR, vec!["claude"]),
        ]),
        Some(name) => {
            let entry = TOOLS
                .iter()
                .find(|entry| entry.tool == name)
                .ok_or_else(|| unknown_tool(name))?;
            Ok(vec![(entry.dir, vec![entry.tool])])
        }
    }
}

fn unknown_tool(name: &str) -> CliError {
    let names: Vec<&str> = TOOLS.iter().map(|entry| entry.tool).collect();
    CliError::new(code::INVALID, format!("'{name}' is not a tool this knows"))
        .hint(unknown_tool_hint(&names))
        .next(format!("{APP} skill install"))
}

/// *(polish)* What the default install covers, said from the table itself:
/// the tools that read each of the two default folders, and the ones that
/// need `--tool` because they read a folder of their own.
fn unknown_tool_hint(names: &[&str]) -> String {
    let reading = |dir: &str| -> Vec<&str> {
        TOOLS
            .iter()
            .filter(|entry| entry.dir == dir)
            .map(|entry| entry.tool)
            .collect()
    };
    let own: Vec<String> = TOOLS
        .iter()
        .filter(|entry| entry.dir != AGENTS_DIR && entry.dir != CLAUDE_DIR)
        .map(|entry| {
            format!(
                "{} ({}{})",
                entry.tool,
                entry.dir,
                if entry.confirmed { "" } else { ", unconfirmed" }
            )
        })
        .collect();
    let mut hint = format!(
        "the tools are: {}; without --tool the skill goes to {AGENTS_DIR}, which {} read, \
         and {CLAUDE_DIR}, which {} reads",
        names.join(", "),
        reading(AGENTS_DIR).join(", "),
        reading(CLAUDE_DIR).join(", "),
    );
    if !own.is_empty() {
        hint.push_str(&format!(
            "; {} read their own folder: install for them with --tool",
            own.join(", ")
        ));
    }
    hint
}

/// `skill print`. The skill goes to stdout, alone, so `> SKILL.md` keeps
/// it whole; with `--tool`, where that tool reads it is said on stderr.
pub fn print(ctx: &Ctx, tool: Option<&str>) -> Result<Done, CliError> {
    let targets = targets(tool)?;
    let text = text();
    let paths: Vec<String> = targets
        .iter()
        .map(|(dir, _)| format!("{dir}/{SKILL_NAME}/SKILL.md"))
        .collect();
    if let (Some(tool), false) = (tool, ctx.json) {
        eprintln!("{}", reads_it_from(tool, &paths));
    }
    Ok(Done::new(
        json!({ "name": SKILL_NAME, "bytes": text.len(), "installs_to": paths, "text": text }),
        text,
    ))
}

/// `skill print --tool`'s line: where the tool reads the skill, and what
/// puts it there.
pub fn reads_it_from(tool: &str, paths: &[String]) -> String {
    format!(
        "{tool} reads it from {} in the project (`{APP} skill install --tool {tool}` puts it there)",
        paths.join(" and ")
    )
}

/// The user's home directory, for `--global` only.
fn home() -> Option<PathBuf> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// What installing did to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrote {
    Created,
    Updated,
    Unchanged,
}

impl Wrote {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Unchanged => "unchanged",
        }
    }
}

/// Writes `text` to `path` unless it already holds exactly that.
pub fn write_if_changed(path: &Path, text: &str) -> std::io::Result<Wrote> {
    let wrote = match std::fs::read(path) {
        Ok(existing) if existing == text.as_bytes() => return Ok(Wrote::Unchanged),
        Ok(_) => Wrote::Updated,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Wrote::Created,
        Err(error) => return Err(error),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    pondlet_core::fs_util::atomic_write(path, text.as_bytes())?;
    Ok(wrote)
}

/// `skill install`.
pub fn install(ctx: &Ctx, tool: Option<&str>, global: bool) -> Result<Done, CliError> {
    let targets = targets(tool)?;
    let base = if global {
        home().ok_or_else(|| {
            CliError::new(code::INVALID, "the home directory is not known")
                .hint("install into the project instead; --global is only for a user-wide skill")
                .next(format!("{APP} skill install"))
        })?
    } else {
        ctx.workspace_dir()?
    };
    let text = text();
    let mut files = Vec::new();
    let mut lines = String::new();
    for (dir, tools) in targets {
        let mut path = base.clone();
        for part in dir.split('/') {
            path.push(part);
        }
        path.push(SKILL_NAME);
        path.push("SKILL.md");
        let wrote = write_if_changed(&path, &text).map_err(|error| {
            CliError::new(
                code::IO,
                format!("cannot write {}: {error}", path.display()),
            )
            .hint("check the folder exists and is writable")
            .next(format!("{APP} skill print"))
        })?;
        lines.push_str(&match wrote {
            Wrote::Unchanged => format!("already up to date: {}\n", path.display()),
            other => format!("{} {}\n", other.as_str(), path.display()),
        });
        lines.push_str(&format!("  read by {}\n", tools.join(", ")));
        files.push(json!({
            "path": path,
            "dir": dir,
            "tools": tools,
            "status": wrote.as_str(),
        }));
    }
    Ok(Done::new(
        json!({
            "name": SKILL_NAME,
            "global": global,
            "base": base,
            "bytes": text.len(),
            "files": files,
        }),
        lines,
    ))
}

/// Every `pondlet …` command the skill shows, as written: the fenced and
/// inline code spans that start with the program's name. Used by the test
/// that keeps the skill and the CLI from drifting apart.
pub fn commands_in(text: &str) -> Vec<String> {
    let prefix = format!("{APP} ");
    let mut found = Vec::new();
    for span in text.split('`').skip(1).step_by(2) {
        let span = span.trim();
        if span.starts_with(&prefix) {
            found.push(span.to_owned());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_skill_is_small_and_names_itself() {
        let text = text();
        assert!(text.starts_with(&format!("---\nname: {SKILL_NAME}\ndescription: ")));
        assert!(text.len() < 6 * 1024, "{} bytes", text.len());
        assert!(!text.contains("@APP@") && !text.contains("@TOKEN@"));
        for needle in [
            "report --blocked",
            "end your turn",
            "[report from <agent>]",
            "Never sleep and poll",
            "secret",
            "As a worker",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        assert!(commands_in(&text).len() >= 15);
    }

    #[test]
    fn every_tool_has_one_folder_and_claude_is_the_exception() {
        let claude = TOOLS.iter().find(|entry| entry.tool == "claude").unwrap();
        assert_eq!(claude.dir, CLAUDE_DIR);
        for entry in TOOLS {
            assert!(entry.dir.ends_with("/skills"), "{entry:?}");
            assert!(entry.source.starts_with("https://"), "{entry:?}");
        }
        let all = targets(None).unwrap();
        assert_eq!(all.len(), 2);
        assert!(targets(Some("nope")).is_err());
    }
}
