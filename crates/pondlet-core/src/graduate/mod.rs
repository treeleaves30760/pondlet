//! Graduating a team to KohakuTerrarium (design, section 8).
//!
//! [`to_kt`] is a pure function: a validated [`Team`], the texts it refers
//! to ([`Sources`]), and a few [`Options`] in; a [`Graduation`] out - every
//! file of the package in memory, and every [`Note`] about what was lost or
//! changed on the way. Nothing is written, so a screen can preview a
//! graduation; the command line writes the files and prints the notes.
//!
//! The notes are the one source of truth for "what was lost": the package's
//! `GRADUATION.md` lists them with [`Note`]'s `Display`, and the command
//! prints the same values.
//!
//! The mapping, and where KohakuTerrarium's loader reads each piece, is in
//! [`kt`]; the YAML writer is [`yaml`].

pub mod kt;
pub mod yaml;

use std::collections::BTreeMap;
use std::fmt;

use crate::team::{Role, Team};

pub use kt::to_kt;
pub use yaml::Yaml;

/// What the conversion reads besides the team model.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// The team file's text, shipped beside the package as it was.
    pub team_file: Option<String>,
    /// Each agent's role text, by agent name: the text, or why it could not
    /// be read. Agents with an inline `role_text` need no entry. See
    /// [`read_roles`].
    pub roles: BTreeMap<String, Result<String, String>>,
    /// Files with no KohakuTerrarium counterpart (board, run logs, layouts),
    /// shipped under the tool's own folder in the package. *(step 6, mods)*
    /// Mods are not shipped: see `mods`.
    pub shipped: Vec<Shipped>,
    /// *(step 6, mods)* The mods installed for the workspace: (id, what it
    /// is and where it came from). None has a KohakuTerrarium counterpart,
    /// so none is carried, and each is noted as lost.
    pub mods: Vec<(String, String)>,
}

/// A file shipped as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shipped {
    pub kind: ShippedKind,
    /// Relative to the shipped folder, `/`-separated (`runs/run-1.jsonl`).
    pub path: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShippedKind {
    Board,
    RunLog,
    Layout,
    Mod,
}

impl ShippedKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Board => "the board",
            Self::RunLog => "run logs",
            Self::Layout => "layouts",
            Self::Mod => "mods",
        }
    }
}

/// Choices the caller makes.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The package folder's own name, for the `kt install ./<folder>` line.
    /// Empty: the package name.
    pub folder: String,
}

/// One file of the package.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageFile {
    /// Relative to the package folder, `/`-separated, never `..` or
    /// absolute.
    pub path: String,
    pub contents: Contents,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Contents {
    Yaml(Yaml),
    Text(String),
    Bytes(Vec<u8>),
}

impl PackageFile {
    pub fn bytes(&self) -> Vec<u8> {
        match &self.contents {
            Contents::Yaml(document) => yaml::emit(document).into_bytes(),
            Contents::Text(text) => text.clone().into_bytes(),
            Contents::Bytes(bytes) => bytes.clone(),
        }
    }
}

/// What kind of difference a note records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    /// Not carried into the package at all.
    Lost,
    /// Carried, but it behaves differently.
    Changed,
    /// Carried under another name.
    Renamed,
}

impl NoteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lost => "lost",
            Self::Changed => "changed",
            Self::Renamed => "renamed",
        }
    }
}

/// One thing that did not graduate as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// A stable identifier (`privileged-dropped`), for programs.
    pub code: &'static str,
    pub kind: NoteKind,
    /// What it is about (`agent 'developer'`), or `None` for the team.
    pub subject: Option<String>,
    /// One line.
    pub text: String,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.kind.as_str())?;
        if let Some(subject) = &self.subject {
            write!(f, "{subject}: ")?;
        }
        f.write_str(&self.text)
    }
}

/// A finished conversion, not yet written anywhere.
#[derive(Debug, Clone, PartialEq)]
pub struct Graduation {
    /// The package's name (`kohaku.yaml`'s `name`).
    pub package: String,
    /// The terrarium's name and folder under `terrariums/`.
    pub terrarium: String,
    /// In a fixed order: the manifest, the terrarium, each creature, the
    /// shipped files, `GRADUATION.md` last.
    pub files: Vec<PackageFile>,
    pub notes: Vec<Note>,
    /// The commands to run next, in order.
    pub next: Vec<String>,
}

impl Graduation {
    pub fn file(&self, path: &str) -> Option<&PackageFile> {
        self.files.iter().find(|file| file.path == path)
    }
}

/// The name of the package's `GRADUATION.md`.
pub const GRADUATION_FILE: &str = "GRADUATION.md";

/// The heading in `GRADUATION.md` under which the notes are listed, one
/// `- <note>` line each.
pub const NOTES_HEADING: &str = "## What was lost or changed";

/// The note lines `GRADUATION.md` lists under [`NOTES_HEADING`], in order:
/// how a reader (or a test) gets the list back out of the file.
pub fn notes_in_markdown(markdown: &str) -> Vec<String> {
    let Some(start) = markdown.find(NOTES_HEADING) else {
        return Vec::new();
    };
    markdown[start + NOTES_HEADING.len()..]
        .lines()
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter_map(|line| line.strip_prefix("- "))
        .map(str::to_owned)
        .collect()
}

/// Reads every role file the team names, relative to the workspace. A file
/// that cannot be read is recorded with the reason, not an error: the
/// graduation goes on and notes it.
pub fn read_roles(team: &Team) -> BTreeMap<String, Result<String, String>> {
    let mut roles = BTreeMap::new();
    for agent in &team.agents {
        if let Some(Role::Path(path)) = &agent.role {
            let full = team.dir.join(path);
            let read = std::fs::read_to_string(&full).map_err(|error| {
                let shown = path.to_string_lossy().replace('\\', "/");
                format!("cannot read {shown}: {error}")
            });
            roles.insert(agent.name.clone(), read);
        }
    }
    roles
}
