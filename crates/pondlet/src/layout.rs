//! Layouts: named arrangements of panels, one schema for the terminal UI
//! and (step 7) the page, and `layout list | show | export | apply | import
//! | rm` (design 6.5).
//!
//! # The schema
//!
//! ```text
//! {id, name, description?, tabs: [{id, title, root}]}
//! node:  {type: "split", dir: "row"|"column", sizes?: [percent…], children: [node…]}
//!      | {type: "pane", panels: [{panel, params?}], active?}
//! panel: tree | terminal (params.agent: "@selected", "@root", "@1".."@12"
//!                         or a name)
//!      | inbox | runs | board | log | <mod>/<panel>
//! ```
//!
//! Bounds: depth 6, 12 tabs, 64 nodes, 64 KiB. Every key outside the schema
//! is an error, and every error names the file and the JSON path
//! (`tabs[0].root.children[1].panels[0].panel`). `sizes` are whole percents
//! of the split, one per child; when they do not add up to 100 they are
//! taken as shares. Without `sizes` the children share equally.
//!
//! # Where layouts live, and which wins
//!
//! - **built-in**: compiled in (`src/layouts/*.json`): `overview`, `runs`,
//!   `wall`;
//! - **user**: `<config>/layouts/<id>.json` - a person's own;
//! - **workspace**: `<workspace>/.pondlet/layouts/<id>.json` - committed with
//!   the team file, shared by everyone who works there.
//!
//! The same id in more than one place: the workspace's wins, then the
//! user's, then the built-in - the more specific place wins, as a
//! repository's settings win over a user's in git and editors. `list` shows
//! what each one shadows. The active layout is the id in
//! `<config>/layouts/active`; `apply` writes it.
//!
//! # Templates
//!
//! *(step 10)* Official templates (`focus`, `pair`, `review`, `dashboard`)
//! are compiled in too (`src/layouts/templates/`, the same bytes as the
//! repository's top-level `layouts/` folder; a test holds it), but they are
//! a separate origin: not among the layouts above, so not in the TUI's or
//! the page's "next layout" cycle and never active by themselves. `list`
//! shows them apart, `show` and `export` read them, and `apply <template>`
//! copies one into the user's layouts (`<config>/layouts/<id>.json`) and
//! makes it active; from then on it is one of the user's, edited, cycled
//! and removed like any other.
//!
//! # Applying never touches a terminal
//!
//! `apply` only records which layout the screens draw. It does not contact
//! the daemon at all, so it cannot stop, restart, resize or signal an
//! agent's terminal (another tool's `apply` rebuilds them; this does not). A
//! test holds that across a running team.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use pondlet_core::APP;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::app::{CliError, Ctx, Done};
use crate::output::{Paint, Table};
use crate::protocol::code;

/// The largest layout file read, in bytes.
pub const MAX_BYTES: usize = 64 * 1024;
/// How deep splits nest: the root is depth 1.
pub const MAX_DEPTH: usize = 6;
pub const MAX_TABS: usize = 12;
/// Nodes (splits and panes) in the whole layout.
pub const MAX_NODES: usize = 64;
/// Panels in one pane.
pub const MAX_PANELS: usize = 12;

/// The layout drawn when none is chosen.
pub const DEFAULT: &str = "overview";

const BUILT_IN: [&str; 3] = [
    include_str!("layouts/overview.json"),
    include_str!("layouts/runs.json"),
    include_str!("layouts/wall.json"),
];

/// *(step 10)* The official templates: (file name, text). The same bytes
/// sit in the repository's top-level `layouts/` folder for people to read
/// and copy; a test compares them.
pub const TEMPLATE_FILES: [(&str, &str); 4] = [
    ("focus.json", include_str!("layouts/templates/focus.json")),
    ("pair.json", include_str!("layouts/templates/pair.json")),
    ("review.json", include_str!("layouts/templates/review.json")),
    (
        "dashboard.json",
        include_str!("layouts/templates/dashboard.json"),
    ),
];

/// The built-in panels a layout may name; `<mod>/<panel>` names a mod's.
pub const PANELS: [&str; 6] = ["tree", "terminal", "inbox", "runs", "board", "log"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layout {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub tabs: Vec<Tab>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Tab {
    pub id: String,
    pub title: String,
    pub root: Node,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Node {
    Split {
        dir: Dir,
        sizes: Vec<u32>,
        children: Vec<Node>,
    },
    Pane {
        panels: Vec<PanelRef>,
        #[serde(skip_serializing_if = "Option::is_none")]
        active: Option<usize>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    Row,
    Column,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PanelRef {
    pub panel: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
}

impl PanelRef {
    /// A mod's panel: `(mod, panel)`.
    pub fn mod_panel(&self) -> Option<(&str, &str)> {
        self.panel.split_once('/')
    }
}

impl Node {
    /// Every pane under this node, in reading order (left to right, top to
    /// bottom).
    pub fn panes(&self) -> Vec<&Node> {
        let mut out = Vec::new();
        self.collect_panes(&mut out);
        out
    }

    fn collect_panes<'a>(&'a self, out: &mut Vec<&'a Node>) {
        match self {
            Node::Split { children, .. } => {
                for child in children {
                    child.collect_panes(out);
                }
            }
            pane @ Node::Pane { .. } => out.push(pane),
        }
    }
}

/// A validation error: the file, the JSON path, what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutError {
    pub file: Option<PathBuf>,
    pub path: String,
    pub message: String,
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{}: ", file.display())?;
        }
        if self.path.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

fn error(path: &str, message: impl Into<String>) -> LayoutError {
    LayoutError {
        file: None,
        path: path.to_owned(),
        message: message.into(),
    }
}

/// `^[a-z0-9][a-z0-9-]{0,39}$`: a layout or tab id (it names a file).
pub fn is_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 40
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// `<mod>/<panel>`: a name some mod's panel can have. The rule is the
/// manifest's own ([`pondlet_core::mods::is_mod_id`], `is_entry_id`), so a
/// layout accepts exactly the panel names a mod can declare.
pub fn is_mod_panel(panel: &str) -> bool {
    panel.split_once('/').is_some_and(|(owner, name)| {
        pondlet_core::mods::is_mod_id(owner) && pondlet_core::mods::is_entry_id(name)
    })
}

/// What a `terminal` panel's `agent` may be: `@selected`, `@root` (the
/// selected team's top agent, *(step 10)*), `@1`..`@12` (the n-th agent of
/// the selected team, in tree order), or an agent's name.
pub fn agent_param_ok(value: &str) -> bool {
    if value == "@selected" || value == "@root" {
        return true;
    }
    if let Some(number) = value.strip_prefix('@') {
        return number
            .parse::<usize>()
            .is_ok_and(|n| (1..=12).contains(&n) && !number.starts_with('0'));
    }
    pondlet_core::team::is_name(value)
}

/// Parses and validates a layout from JSON text.
pub fn parse(text: &str) -> Result<Layout, LayoutError> {
    if text.len() > MAX_BYTES {
        return Err(error(
            "",
            format!(
                "a layout is at most {} KiB; this is {} bytes",
                MAX_BYTES / 1024,
                text.len()
            ),
        ));
    }
    let value: Value = serde_json::from_str(text).map_err(|problem| {
        error(
            "",
            format!(
                "not JSON: {problem} (at line {}, column {})",
                problem.line(),
                problem.column()
            ),
        )
    })?;
    from_value(&value)
}

/// Validates a parsed JSON value as a layout.
pub fn from_value(value: &Value) -> Result<Layout, LayoutError> {
    let object = value
        .as_object()
        .ok_or_else(|| error("", "a layout is a JSON object"))?;
    only_keys(object, "", &["id", "name", "description", "tabs"])?;
    let id = string(object, "", "id", true)?;
    if !is_id(&id) {
        return Err(error(
            "id",
            format!("'{id}' is not a layout id: 1-40 of a-z, 0-9 and '-', not starting with '-'"),
        ));
    }
    let name = string(object, "", "name", true)?;
    if name.chars().count() > 60 {
        return Err(error("name", "at most 60 characters"));
    }
    let description = string(object, "", "description", false)?;
    if description.chars().count() > 400 {
        return Err(error("description", "at most 400 characters"));
    }
    let tabs = object
        .get("tabs")
        .ok_or_else(|| error("tabs", "missing: a layout needs at least one tab"))?
        .as_array()
        .ok_or_else(|| error("tabs", "must be an array of tabs"))?;
    if tabs.is_empty() || tabs.len() > MAX_TABS {
        return Err(error(
            "tabs",
            format!("a layout has 1 to {MAX_TABS} tabs; this has {}", tabs.len()),
        ));
    }
    let mut nodes = 0;
    let mut out = Vec::new();
    for (index, tab) in tabs.iter().enumerate() {
        let at = format!("tabs[{index}]");
        let tab = tab
            .as_object()
            .ok_or_else(|| error(&at, "a tab is an object {id, title, root}"))?;
        only_keys(tab, &at, &["id", "title", "root"])?;
        let id = string(tab, &at, "id", true)?;
        if !is_id(&id) {
            return Err(error(
                &format!("{at}.id"),
                format!("'{id}' is not a tab id: 1-40 of a-z, 0-9 and '-'"),
            ));
        }
        if out.iter().any(|seen: &Tab| seen.id == id) {
            return Err(error(
                &format!("{at}.id"),
                format!("two tabs are called '{id}'"),
            ));
        }
        let title = string(tab, &at, "title", true)?;
        if title.chars().count() > 32 {
            return Err(error(&format!("{at}.title"), "at most 32 characters"));
        }
        let root = tab
            .get("root")
            .ok_or_else(|| error(&format!("{at}.root"), "missing: a tab needs a root node"))?;
        let root = node(root, &format!("{at}.root"), 1, &mut nodes)?;
        out.push(Tab { id, title, root });
    }
    Ok(Layout {
        id,
        name,
        description,
        tabs: out,
    })
}

fn only_keys(object: &Map<String, Value>, at: &str, allowed: &[&str]) -> Result<(), LayoutError> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            let path = if at.is_empty() {
                key.clone()
            } else {
                format!("{at}.{key}")
            };
            return Err(error(
                &path,
                format!("unknown key; the keys here are {}", allowed.join(", ")),
            ));
        }
    }
    Ok(())
}

fn string(
    object: &Map<String, Value>,
    at: &str,
    key: &str,
    required: bool,
) -> Result<String, LayoutError> {
    let path = if at.is_empty() {
        key.to_owned()
    } else {
        format!("{at}.{key}")
    };
    match object.get(key) {
        None if !required => Ok(String::new()),
        None => Err(error(&path, "missing")),
        Some(Value::String(text)) => {
            let text = text.trim();
            if required && text.is_empty() {
                return Err(error(&path, "cannot be empty"));
            }
            if text.chars().any(char::is_control) {
                return Err(error(&path, "cannot contain control characters"));
            }
            Ok(text.to_owned())
        }
        Some(_) => Err(error(&path, "must be a string")),
    }
}

fn node(value: &Value, at: &str, depth: usize, nodes: &mut usize) -> Result<Node, LayoutError> {
    if depth > MAX_DEPTH {
        return Err(error(
            at,
            format!("nodes nest at most {MAX_DEPTH} deep (the root is depth 1)"),
        ));
    }
    *nodes += 1;
    if *nodes > MAX_NODES {
        return Err(error(at, format!("a layout has at most {MAX_NODES} nodes")));
    }
    let object = value.as_object().ok_or_else(|| {
        error(
            at,
            "a node is an object: {type: \"split\", …} or {type: \"pane\", …}",
        )
    })?;
    match object.get("type").and_then(Value::as_str) {
        Some("split") => {
            only_keys(object, at, &["type", "dir", "sizes", "children"])?;
            let dir = match object.get("dir").and_then(Value::as_str) {
                Some("row") => Dir::Row,
                Some("column") => Dir::Column,
                _ => {
                    return Err(error(
                        &format!("{at}.dir"),
                        "a split's dir is \"row\" (side by side) or \"column\" (stacked)",
                    ));
                }
            };
            let children = object
                .get("children")
                .and_then(Value::as_array)
                .filter(|children| !children.is_empty())
                .ok_or_else(|| {
                    error(
                        &format!("{at}.children"),
                        "a split needs an array of at least one child",
                    )
                })?;
            let sizes = match object.get("sizes") {
                None => vec![100 / children.len() as u32; children.len()],
                Some(Value::Array(sizes)) => {
                    let mut out = Vec::new();
                    for (index, size) in sizes.iter().enumerate() {
                        match size.as_u64() {
                            Some(size @ 1..=100) => out.push(size as u32),
                            _ => {
                                return Err(error(
                                    &format!("{at}.sizes[{index}]"),
                                    "a size is a whole percent, 1 to 100",
                                ));
                            }
                        }
                    }
                    out
                }
                Some(_) => {
                    return Err(error(
                        &format!("{at}.sizes"),
                        "must be an array of percents, one per child",
                    ));
                }
            };
            if sizes.len() != children.len() {
                return Err(error(
                    &format!("{at}.sizes"),
                    format!(
                        "{} size(s) for {} child(ren): one per child",
                        sizes.len(),
                        children.len()
                    ),
                ));
            }
            let children = children
                .iter()
                .enumerate()
                .map(|(index, child)| {
                    node(child, &format!("{at}.children[{index}]"), depth + 1, nodes)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Node::Split {
                dir,
                sizes,
                children,
            })
        }
        Some("pane") => {
            only_keys(object, at, &["type", "panels", "active"])?;
            let panels = object
                .get("panels")
                .and_then(Value::as_array)
                .filter(|panels| !panels.is_empty())
                .ok_or_else(|| {
                    error(
                        &format!("{at}.panels"),
                        "a pane needs an array of at least one panel",
                    )
                })?;
            if panels.len() > MAX_PANELS {
                return Err(error(
                    &format!("{at}.panels"),
                    format!("a pane holds at most {MAX_PANELS} panels"),
                ));
            }
            let panels = panels
                .iter()
                .enumerate()
                .map(|(index, panel)| panel_ref(panel, &format!("{at}.panels[{index}]")))
                .collect::<Result<Vec<_>, _>>()?;
            let active = match object.get("active") {
                None => None,
                Some(value) => match value.as_u64() {
                    Some(active) if (active as usize) < panels.len() => Some(active as usize),
                    _ => {
                        return Err(error(
                            &format!("{at}.active"),
                            format!(
                                "the index of one of the pane's panels, 0 to {}",
                                panels.len() - 1
                            ),
                        ));
                    }
                },
            };
            Ok(Node::Pane { panels, active })
        }
        _ => Err(error(
            &format!("{at}.type"),
            "a node's type is \"split\" or \"pane\"",
        )),
    }
}

fn panel_ref(value: &Value, at: &str) -> Result<PanelRef, LayoutError> {
    let object = value
        .as_object()
        .ok_or_else(|| error(at, "a panel is an object {panel, params?}"))?;
    only_keys(object, at, &["panel", "params"])?;
    let panel = string(object, at, "panel", true)?;
    let builtin = PANELS.contains(&panel.as_str());
    let is_mod = is_mod_panel(&panel);
    if !builtin && !is_mod {
        return Err(error(
            &format!("{at}.panel"),
            format!(
                "'{panel}' is not a panel: {} or <mod>/<panel>",
                PANELS.join(", ")
            ),
        ));
    }
    let mut params = BTreeMap::new();
    match object.get("params") {
        None => {}
        Some(Value::Object(given)) => {
            for (key, value) in given {
                let path = format!("{at}.params.{key}");
                let Value::String(text) = value else {
                    return Err(error(&path, "a parameter is a string"));
                };
                if text.len() > 4096 || text.chars().any(char::is_control) {
                    return Err(error(&path, "at most 4096 bytes, no control characters"));
                }
                if builtin {
                    match (panel.as_str(), key.as_str()) {
                        ("terminal", "agent") => {
                            if !agent_param_ok(text) {
                                return Err(error(
                                    &path,
                                    format!(
                                        "'{text}' is not an agent: @selected, @root, @1 to @12, or an agent's name"
                                    ),
                                ));
                            }
                        }
                        ("terminal", _) => {
                            return Err(error(
                                &path,
                                "unknown parameter; a terminal takes `agent`",
                            ));
                        }
                        _ => {
                            return Err(error(
                                &path,
                                format!("unknown parameter; the {panel} panel takes none"),
                            ));
                        }
                    }
                }
                params.insert(key.clone(), text.clone());
            }
        }
        Some(_) => return Err(error(&format!("{at}.params"), "must be an object")),
    }
    Ok(PanelRef { panel, params })
}

// ------------------------------------------------------------- sources

/// Where a layout was read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    BuiltIn,
    User(PathBuf),
    Workspace(PathBuf),
    /// *(step 10)* An official template: read by `show`, `export` and
    /// `apply`, never one of the layouts [`all`] returns.
    Template,
}

impl Source {
    pub fn word(&self) -> &'static str {
        match self {
            Source::BuiltIn => "built-in",
            Source::User(_) => "user",
            Source::Workspace(_) => "workspace",
            Source::Template => "template",
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Source::BuiltIn | Source::Template => None,
            Source::User(path) | Source::Workspace(path) => Some(path),
        }
    }
}

/// A layout and where it came from; `shadows` are the places with the same
/// id that it wins over.
#[derive(Debug, Clone)]
pub struct Found {
    pub layout: Layout,
    pub source: Source,
    pub shadows: Vec<Source>,
}

/// The built-in layouts. They are part of the build; a test checks they all
/// validate.
pub fn built_in() -> Vec<Layout> {
    BUILT_IN
        .iter()
        .filter_map(|text| parse(text).ok())
        .collect()
}

/// *(step 10)* The official templates, in their order. A test checks they
/// all validate and that no id is a built-in's.
pub fn templates() -> Vec<Layout> {
    TEMPLATE_FILES
        .iter()
        .filter_map(|(_, text)| parse(text).ok())
        .collect()
}

/// The template `id`, if there is one.
pub fn template(id: &str) -> Option<Layout> {
    templates().into_iter().find(|layout| layout.id == id)
}

/// The layout `id` as [`find`] has it, else the template of that id: what
/// `show`, `export`, `apply` and `tui --layout` read.
pub fn find_or_template(config_dir: &Path, workspace: Option<&Path>, id: &str) -> Option<Found> {
    find(config_dir, workspace, id).or_else(|| {
        template(id).map(|layout| Found {
            layout,
            source: Source::Template,
            shadows: Vec::new(),
        })
    })
}

/// `<config>/layouts`.
pub fn user_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("layouts")
}

/// `<workspace>/.pondlet/layouts`.
pub fn workspace_dir(workspace: &Path) -> PathBuf {
    workspace.join(format!(".{APP}")).join("layouts")
}

fn active_file(config_dir: &Path) -> PathBuf {
    user_dir(config_dir).join("active")
}

/// Reads one layout file, the error naming the file.
pub fn read_file(path: &Path) -> Result<Layout, LayoutError> {
    let with_file = |mut problem: LayoutError| {
        problem.file = Some(path.to_owned());
        problem
    };
    let meta =
        std::fs::metadata(path).map_err(|problem| with_file(error("", problem.to_string())))?;
    if meta.len() > MAX_BYTES as u64 {
        return Err(with_file(error(
            "",
            format!("a layout is at most {} KiB", MAX_BYTES / 1024),
        )));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|problem| with_file(error("", problem.to_string())))?;
    parse(&text).map_err(with_file)
}

/// Every `<id>.json` in a folder, read and checked. A file whose `id` is
/// not its name is an error: the file name is how `rm` and `show` find it.
fn read_dir(dir: &Path) -> (Vec<(Layout, PathBuf)>, Vec<LayoutError>) {
    let mut found = Vec::new();
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (found, errors);
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .take(400)
        .collect();
    paths.sort();
    for path in paths {
        match read_file(&path) {
            Ok(layout) => {
                let stem = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if stem == layout.id {
                    found.push((layout, path));
                } else {
                    errors.push(LayoutError {
                        file: Some(path.clone()),
                        path: "id".to_owned(),
                        message: format!(
                            "the id is '{}' but the file is named {stem}.json; they must match",
                            layout.id
                        ),
                    });
                }
            }
            Err(problem) => errors.push(problem),
        }
    }
    (found, errors)
}

/// Every layout, the winner per id (workspace, then user, then built-in),
/// sorted by id; and the files that did not validate.
pub fn all(config_dir: &Path, workspace: Option<&Path>) -> (Vec<Found>, Vec<LayoutError>) {
    let mut by_id: BTreeMap<String, Found> = BTreeMap::new();
    let mut errors = Vec::new();
    let mut add = |layout: Layout, source: Source| match by_id.get_mut(&layout.id) {
        // Read in rising precedence: a later source wins.
        Some(found) => {
            let lost = std::mem::replace(&mut found.source, source);
            found.shadows.insert(0, lost);
            found.layout = layout;
        }
        None => {
            by_id.insert(
                layout.id.clone(),
                Found {
                    layout,
                    source,
                    shadows: Vec::new(),
                },
            );
        }
    };
    for layout in built_in() {
        add(layout, Source::BuiltIn);
    }
    let (user, mut problems) = read_dir(&user_dir(config_dir));
    errors.append(&mut problems);
    for (layout, path) in user {
        add(layout, Source::User(path));
    }
    if let Some(workspace) = workspace {
        let (shared, mut problems) = read_dir(&workspace_dir(workspace));
        errors.append(&mut problems);
        for (layout, path) in shared {
            add(layout, Source::Workspace(path));
        }
    }
    (by_id.into_values().collect(), errors)
}

/// The layout `id`, as it wins.
pub fn find(config_dir: &Path, workspace: Option<&Path>, id: &str) -> Option<Found> {
    all(config_dir, workspace)
        .0
        .into_iter()
        .find(|found| found.layout.id == id)
}

/// The id `apply` recorded, if any.
pub fn active_id(config_dir: &Path) -> Option<String> {
    std::fs::read_to_string(active_file(config_dir))
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|id| is_id(id))
}

/// The layout to draw: the applied one if it still exists, else the
/// default.
pub fn active(config_dir: &Path, workspace: Option<&Path>) -> Found {
    let (all, _) = all(config_dir, workspace);
    let wanted = active_id(config_dir).unwrap_or_else(|| DEFAULT.to_owned());
    let pick = |id: &str| all.iter().find(|found| found.layout.id == id).cloned();
    pick(&wanted)
        .or_else(|| pick(DEFAULT))
        .unwrap_or_else(|| Found {
            layout: built_in().remove(0),
            source: Source::BuiltIn,
            shadows: Vec::new(),
        })
}

// ------------------------------------------------------------ commands

fn not_found(id: &str) -> CliError {
    CliError::new(code::NOT_FOUND, format!("there is no layout '{id}'"))
        .hint(format!(
            "built-in layouts are overview, runs and wall; templates are {}",
            template_ids().join(", ")
        ))
        .next(format!("{APP} layout list"))
}

fn template_ids() -> Vec<String> {
    templates().into_iter().map(|layout| layout.id).collect()
}

fn invalid_layout(problem: &LayoutError) -> CliError {
    CliError::new(code::INVALID, problem.to_string())
        .hint("the schema is in `pondlet layout --help`; export a built-in one to start from")
        .next(format!("{APP} layout export overview"))
}

/// The workspace folder, if the current one (or `-C`) has a team file up
/// the tree; layouts shared there count.
fn workspace_of(ctx: &Ctx) -> Option<PathBuf> {
    let dir = ctx.workspace_dir().ok()?;
    dir.join(pondlet_core::team_file_name())
        .is_file()
        .then_some(dir)
}

fn found_json(found: &Found, active: bool) -> Value {
    json!({
        "id": found.layout.id,
        "name": found.layout.name,
        "description": found.layout.description,
        "from": found.source.word(),
        "file": found.source.path(),
        "shadows": found.shadows.iter().map(Source::word).collect::<Vec<_>>(),
        "tabs": found.layout.tabs.iter().map(|tab| tab.id.clone()).collect::<Vec<_>>(),
        "active": active,
    })
}

pub fn list(ctx: &Ctx) -> Result<Done, CliError> {
    let workspace = workspace_of(ctx);
    let (all, errors) = all(&ctx.config_dir, workspace.as_deref());
    let active = active(&ctx.config_dir, workspace.as_deref()).layout.id;
    let mut table = Table::new(&["", "ID", "FROM", "TABS", "NAME"]);
    for found in &all {
        let from = if found.shadows.is_empty() {
            found.source.word().to_owned()
        } else {
            format!(
                "{} (over {})",
                found.source.word(),
                found
                    .shadows
                    .iter()
                    .map(Source::word)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let is_active = found.layout.id == active;
        table.row(vec![
            (if is_active { "*" } else { " " }.to_owned(), Paint::Green),
            (found.layout.id.clone(), Paint::Bold),
            (from, Paint::Dim),
            (found.layout.tabs.len().to_string(), Paint::Dim),
            (
                if found.layout.description.is_empty() {
                    found.layout.name.clone()
                } else {
                    format!("{} - {}", found.layout.name, found.layout.description)
                },
                Paint::Plain,
            ),
        ]);
    }
    let mut text = table.render(ctx.style, ctx.width);
    text.push_str(&format!(
        "* the active layout; change it with `{APP} layout apply <id>`\n"
    ));
    for problem in &errors {
        text.push_str(&ctx.paint(Paint::Yellow, &format!("skipped: {problem}")));
        text.push('\n');
    }
    // *(step 10)* The templates, apart: not in the cycle until applied.
    let templates = templates();
    let mut table = Table::new(&["", "TEMPLATE", "TABS", "NAME"]);
    for layout in &templates {
        let copied = all.iter().any(|found| found.layout.id == layout.id);
        table.row(vec![
            (if copied { "+" } else { " " }.to_owned(), Paint::Dim),
            (layout.id.clone(), Paint::Bold),
            (layout.tabs.len().to_string(), Paint::Dim),
            (
                format!("{} - {}", layout.name, layout.description),
                Paint::Plain,
            ),
        ]);
    }
    text.push('\n');
    text.push_str(&table.render(ctx.style, ctx.width));
    text.push_str(&format!(
        "templates are not in the L cycle until applied: `{APP} layout apply <id>`\ncopies one into yours and makes it active (+ already copied);\n`{APP} tui --layout <id>` tries one without copying it\n"
    ));
    Ok(Done::new(
        json!({
            "active": active,
            "layouts": all.iter().map(|found| found_json(found, found.layout.id == active)).collect::<Vec<_>>(),
            "templates": templates.iter().map(|layout| json!({
                "id": layout.id,
                "name": layout.name,
                "description": layout.description,
                "from": Source::Template.word(),
                "tabs": layout.tabs.iter().map(|tab| tab.id.clone()).collect::<Vec<_>>(),
                "copied": all.iter().any(|found| found.layout.id == layout.id),
            })).collect::<Vec<_>>(),
            "skipped": errors.iter().map(ToString::to_string).collect::<Vec<_>>(),
        }),
        text,
    ))
}

/// A node as an indented outline, for `show`.
fn outline(node: &Node, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    match node {
        Node::Split {
            dir,
            sizes,
            children,
        } => {
            out.push_str(&format!(
                "{indent}{} {}\n",
                match dir {
                    Dir::Row => "row (side by side)",
                    Dir::Column => "column (stacked)",
                },
                sizes
                    .iter()
                    .map(|size| format!("{size}%"))
                    .collect::<Vec<_>>()
                    .join(" / ")
            ));
            for child in children {
                outline(child, depth + 1, out);
            }
        }
        Node::Pane { panels, active } => {
            let names: Vec<String> = panels
                .iter()
                .enumerate()
                .map(|(index, panel)| {
                    let params: Vec<String> = panel
                        .params
                        .iter()
                        .map(|(key, value)| format!("{key}={value}"))
                        .collect();
                    let mark = if panels.len() > 1 && index == active.unwrap_or(0) {
                        "*"
                    } else {
                        ""
                    };
                    if params.is_empty() {
                        format!("{}{mark}", panel.panel)
                    } else {
                        format!("{}({}){mark}", panel.panel, params.join(", "))
                    }
                })
                .collect();
            out.push_str(&format!("{indent}pane: {}\n", names.join(" | ")));
        }
    }
}

pub fn show(ctx: &Ctx, id: &str) -> Result<Done, CliError> {
    let workspace = workspace_of(ctx);
    let found =
        find_or_template(&ctx.config_dir, workspace.as_deref(), id).ok_or_else(|| not_found(id))?;
    let active = active(&ctx.config_dir, workspace.as_deref()).layout.id == found.layout.id;
    let mut text = format!(
        "{}  {}  ({}{}){}\n",
        ctx.paint(Paint::Bold, &found.layout.id),
        found.layout.name,
        found.source.word(),
        found
            .source
            .path()
            .map(|path| format!(": {}", path.display()))
            .unwrap_or_default(),
        if active { "  active" } else { "" }
    );
    if !found.layout.description.is_empty() {
        text.push_str(&format!("{}\n", found.layout.description));
    }
    for (index, tab) in found.layout.tabs.iter().enumerate() {
        text.push_str(&format!(
            "\ntab {}: {} ({})\n",
            index + 1,
            tab.title,
            tab.id
        ));
        outline(&tab.root, 1, &mut text);
    }
    if found.source == Source::Template {
        text.push_str(&format!(
            "\na template: `{APP} layout apply {id}` copies it into yours and makes it active\n"
        ));
    }
    let mut value = found_json(&found, active);
    value["layout"] = serde_json::to_value(&found.layout).unwrap_or_default();
    Ok(Done::new(value, text))
}

/// The layout as its file: pretty JSON, keys in schema order.
pub fn to_json(layout: &Layout) -> String {
    let mut text = serde_json::to_string_pretty(layout).unwrap_or_default();
    text.push('\n');
    text
}

pub fn export(ctx: &Ctx, id: &str, out: Option<&Path>) -> Result<Done, CliError> {
    let workspace = workspace_of(ctx);
    let found =
        find_or_template(&ctx.config_dir, workspace.as_deref(), id).ok_or_else(|| not_found(id))?;
    let text = to_json(&found.layout);
    let value = json!({
        "id": found.layout.id,
        "from": found.source.word(),
        "file": out,
        "layout": serde_json::to_value(&found.layout).unwrap_or_default(),
    });
    match out {
        Some(path) => {
            if path.exists() {
                return Err(CliError::new(
                    code::EXISTS,
                    format!("{} already exists", path.display()),
                )
                .hint("export never overwrites a file; name another one")
                .next(format!("{APP} layout export {id} --out <file>")));
            }
            std::fs::write(path, &text).map_err(|problem| {
                CliError::new(code::IO, format!("{}: {problem}", path.display()))
            })?;
            Ok(Done::new(
                value,
                format!(
                    "wrote {} ({} bytes)\nnext: edit it, then `{APP} layout import {}`\n",
                    path.display(),
                    text.len(),
                    path.display()
                ),
            ))
        }
        None => Ok(Done::new(value, text)),
    }
}

/// What [`apply_layout`] did: the layout now active, and the file a
/// template was copied to, if one was.
pub struct Applied {
    pub found: Found,
    pub copied: Option<PathBuf>,
}

impl Applied {
    /// What `layout apply --json` and the `layout-apply` request answer.
    pub fn json(&self) -> Value {
        json!({
            "active": self.found.layout.id,
            "from": self.found.source.word(),
            "copied_template": self.copied,
            "terminals_touched": 0,
        })
    }
}

/// `layout apply <id>`, for the CLI and *(step 12)* the page's "add to my
/// layouts" (the `layout-apply` request): files only, no terminal touched.
pub fn apply_layout(
    config_dir: &Path,
    workspace: Option<&Path>,
    id: &str,
) -> Result<Applied, CliError> {
    // *(step 10)* A template is copied into the user's layouts first; from
    // then on it is theirs (and a layout of theirs with that id, if there
    // is one, is what `find` has: nothing is overwritten).
    let mut copied = None;
    let found = match find(config_dir, workspace, id) {
        Some(found) => found,
        None => {
            let layout = template(id).ok_or_else(|| not_found(id))?;
            let dir = user_dir(config_dir);
            std::fs::create_dir_all(&dir).map_err(|problem| {
                CliError::new(code::IO, format!("{}: {problem}", dir.display()))
            })?;
            let target = dir.join(format!("{id}.json"));
            pondlet_core::fs_util::atomic_write(&target, to_json(&layout).as_bytes()).map_err(
                |problem| CliError::new(code::IO, format!("{}: {problem}", target.display())),
            )?;
            copied = Some(target.clone());
            Found {
                layout,
                source: Source::User(target),
                shadows: Vec::new(),
            }
        }
    };
    let file = active_file(config_dir);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|problem| {
            CliError::new(code::IO, format!("{}: {problem}", parent.display()))
        })?;
    }
    pondlet_core::fs_util::atomic_write(&file, format!("{id}\n").as_bytes())
        .map_err(|problem| CliError::new(code::IO, format!("{}: {problem}", file.display())))?;
    Ok(Applied { found, copied })
}

pub fn apply(ctx: &Ctx, id: &str) -> Result<Done, CliError> {
    let workspace = workspace_of(ctx);
    let applied = apply_layout(&ctx.config_dir, workspace.as_deref(), id)?;
    // *(step 12)* Every apply is announced, a template copied or not: an
    // open TUI switches to the active layout on it, and open pages list a
    // copied template (one push, `workspaces`; no daemon is started).
    let told = tell_open_pages(ctx);
    let mut text = String::new();
    if let Some(target) = &applied.copied {
        text.push_str(&format!(
            "copied the template {id} to {}: it is one of your layouts now\n(edit it there; `{APP} layout rm {id}` removes it)\n",
            target.display()
        ));
    }
    let found = &applied.found;
    text.push_str(&format!(
        "{} is the active layout ({}). {} no agent's terminal was touched.\n",
        found.layout.id,
        found.layout.name,
        if told {
            "An open TUI switches to it at once;"
        } else {
            "An open TUI switches to it when it next wakes (the daemon is not running to tell it at once);"
        }
    ));
    Ok(Done::new(applied.json(), text))
}

pub fn import(ctx: &Ctx, file: &Path, to_workspace: bool, force: bool) -> Result<Done, CliError> {
    let layout = read_file(file).map_err(|problem| invalid_layout(&problem))?;
    let dir = if to_workspace {
        let workspace = workspace_of(ctx).ok_or_else(|| {
            CliError::new(
                code::NOT_FOUND,
                "--workspace needs a workspace: no pondlet.toml here or above",
            )
            .next(format!("{APP} layout import {} ", file.display()))
        })?;
        workspace_dir(&workspace)
    } else {
        user_dir(&ctx.config_dir)
    };
    let target = dir.join(format!("{}.json", layout.id));
    if target.exists() && !force {
        return Err(CliError::new(
            code::EXISTS,
            format!(
                "a layout '{}' is already at {}",
                layout.id,
                target.display()
            ),
        )
        .hint("--force replaces it")
        .next(format!("{APP} layout import {} --force", file.display())));
    }
    std::fs::create_dir_all(&dir)
        .map_err(|problem| CliError::new(code::IO, format!("{}: {problem}", dir.display())))?;
    let text = to_json(&layout);
    pondlet_core::fs_util::atomic_write(&target, text.as_bytes())
        .map_err(|problem| CliError::new(code::IO, format!("{}: {problem}", target.display())))?;
    tell_open_pages(ctx);
    let shadows: Vec<&str> = all(&ctx.config_dir, workspace_of(ctx).as_deref())
        .0
        .iter()
        .find(|found| found.layout.id == layout.id)
        .map(|found| found.shadows.iter().map(Source::word).collect())
        .unwrap_or_default();
    Ok(Done::new(
        json!({ "id": layout.id, "file": target, "shadows": shadows }),
        format!(
            "imported {} to {}{}\nnext: {APP} layout apply {}\n",
            layout.id,
            target.display(),
            if shadows.is_empty() {
                String::new()
            } else {
                format!(" (it wins over the {} one)", shadows.join(" and "))
            },
            layout.id
        ),
    ))
}

/// Tells a running daemon the layouts on disk changed, so an open page lists
/// them again and *(step 12)* an open TUI follows the active one. Never
/// starts one, and nothing waits on it: with no daemon there is no page to
/// tell (a TUI follows on its next wake). Not under an agent's credential
/// (the request is the user's). Whether a daemon was told.
fn tell_open_pages(ctx: &Ctx) -> bool {
    if ctx.token.is_some() {
        return false;
    }
    let Ok(endpoint) = crate::endpoint::endpoint_for(&ctx.config_dir) else {
        return false;
    };
    crate::client::Client::connect(&endpoint, None).is_ok_and(|mut client| {
        client
            .request(&crate::protocol::Request::LayoutsChanged)
            .is_ok()
    })
}

pub fn rm(ctx: &Ctx, id: &str, from_workspace: bool) -> Result<Done, CliError> {
    if !is_id(id) {
        return Err(not_found(id));
    }
    let dir = if from_workspace {
        match workspace_of(ctx) {
            Some(workspace) => workspace_dir(&workspace),
            None => {
                return Err(CliError::new(
                    code::NOT_FOUND,
                    "--workspace needs a workspace: no pondlet.toml here or above",
                ));
            }
        }
    } else {
        user_dir(&ctx.config_dir)
    };
    let target = dir.join(format!("{id}.json"));
    if !target.is_file() {
        let is_built_in = built_in().iter().any(|layout| layout.id == id);
        let mut problem = CliError::new(
            code::NOT_FOUND,
            format!(
                "there is no {} layout '{id}' to remove",
                if from_workspace { "workspace" } else { "user" }
            ),
        );
        problem = if is_built_in {
            // Another layout to switch to - never the one just named.
            let other = if id == DEFAULT {
                built_in()
                    .into_iter()
                    .map(|layout| layout.id)
                    .find(|other| other != id)
                    .unwrap_or_default()
            } else {
                DEFAULT.to_owned()
            };
            problem
                .hint(format!(
                    "built-in layouts are part of {APP} and cannot be removed; to stop seeing it, apply another one"
                ))
                .next(format!("{APP} layout apply {other}"))
                .next(format!("{APP} layout list"))
        } else if template(id).is_some() {
            problem
                .hint("templates are part of pondlet; only a copy `layout apply` made can be removed, and there is none")
                .next(format!("{APP} layout list"))
        } else {
            problem.next(format!("{APP} layout list"))
        };
        return Err(problem);
    }
    std::fs::remove_file(&target)
        .map_err(|problem| CliError::new(code::IO, format!("{}: {problem}", target.display())))?;
    tell_open_pages(ctx);
    let now = find(&ctx.config_dir, workspace_of(ctx).as_deref(), id);
    Ok(Done::new(
        json!({ "removed": id, "file": target, "now_from": now.as_ref().map(|found| found.source.word()) }),
        format!(
            "removed {}{}\n",
            target.display(),
            match &now {
                Some(found) => format!("; '{id}' is now the {} one", found.source.word()),
                None => String::new(),
            }
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(tabs: Value) -> Value {
        json!({ "id": "mine", "name": "Mine", "tabs": tabs })
    }

    fn pane(panel: &str) -> Value {
        json!({ "type": "pane", "panels": [{ "panel": panel }] })
    }

    fn problem(value: Value) -> String {
        from_value(&value).unwrap_err().to_string()
    }

    #[test]
    fn a_mod_panel_name_follows_the_manifests_rule() {
        let with = |panel: &str| layout(json!([{ "id": "t", "title": "T", "root": pane(panel) }]));
        for good in ["my-mod/team", "ab/p", "m0d/p-1"] {
            assert!(from_value(&with(good)).is_ok(), "{good}");
            assert!(is_mod_panel(good), "{good}");
        }
        // `_` is in no mod's id or panel's id, and a mod id has 2 or more
        // characters: a layout naming one could never show a panel.
        for bad in [
            "my_mod/team",
            "my-mod/p_1",
            "x/p",
            "-m/p",
            "my-mod/",
            "my-mod/P",
        ] {
            assert!(!is_mod_panel(bad), "{bad}");
            assert!(problem(with(bad)).contains("is not a panel"), "{bad}");
        }
        for id in ["my_mod", "x"] {
            assert!(!pondlet_core::mods::is_mod_id(id), "{id}");
        }
    }

    #[test]
    fn the_built_in_layouts_validate_and_round_trip() {
        assert_eq!(built_in().len(), BUILT_IN.len());
        for layout in built_in() {
            let again = parse(&to_json(&layout)).unwrap();
            assert_eq!(again, layout);
        }
        let ids: Vec<String> = built_in().into_iter().map(|layout| layout.id).collect();
        assert_eq!(ids, ["overview", "runs", "wall"]);
    }

    /// *(step 10)* Every template validates and round-trips, has an id no
    /// built-in has, names only panels the TUI and the page draw, and is
    /// byte for byte the file of the same name in the repository's
    /// top-level `layouts/` folder (nothing else is in that folder but its
    /// README).
    #[test]
    fn the_templates_validate_and_match_the_layouts_folder() {
        assert_eq!(
            templates().len(),
            TEMPLATE_FILES.len(),
            "one failed to parse"
        );
        let built_in: Vec<String> = built_in().into_iter().map(|layout| layout.id).collect();
        for (file, text) in TEMPLATE_FILES {
            let layout = parse(text).unwrap_or_else(|problem| panic!("{file}: {problem}"));
            assert_eq!(
                format!("{}.json", layout.id),
                file,
                "a template's id is its file name"
            );
            assert!(!built_in.contains(&layout.id), "{file} shadows a built-in");
            assert!(!layout.description.is_empty(), "{file}: say what it is for");
            assert_eq!(parse(&to_json(&layout)).unwrap(), layout);
            for tab in &layout.tabs {
                for pane in tab.root.panes() {
                    let Node::Pane { panels, .. } = pane else {
                        unreachable!()
                    };
                    for panel in panels {
                        assert!(
                            PANELS.contains(&panel.panel.as_str()) || panel.mod_panel().is_some(),
                            "{file}: {}",
                            panel.panel
                        );
                    }
                }
            }
        }
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../layouts");
        let mut names: Vec<String> = std::fs::read_dir(&folder)
            .unwrap_or_else(|problem| panic!("{}: {problem}", folder.display()))
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != "README.md")
            .collect();
        names.sort();
        let mut expected: Vec<String> = TEMPLATE_FILES
            .iter()
            .map(|(file, _)| (*file).to_owned())
            .collect();
        expected.sort();
        assert_eq!(names, expected, "layouts/ holds exactly the templates");
        for (file, text) in TEMPLATE_FILES {
            let on_disk = std::fs::read(folder.join(file)).unwrap();
            assert!(
                on_disk == text.as_bytes(),
                "layouts/{file} differs from src/layouts/templates/{file}: copy one over the other"
            );
        }
    }

    /// *(step 10)* A template is not a layout until applied: not in `all`
    /// (so not in the cycle, never active), found by `find_or_template`.
    #[test]
    fn templates_are_apart_until_copied() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        let ids: Vec<String> = all(&config, None)
            .0
            .into_iter()
            .map(|found| found.layout.id)
            .collect();
        assert_eq!(ids, ["overview", "runs", "wall"]);
        let found = find_or_template(&config, None, "focus").unwrap();
        assert_eq!(found.source, Source::Template);
        std::fs::create_dir_all(user_dir(&config)).unwrap();
        std::fs::write(active_file(&config), "focus\n").unwrap();
        assert_eq!(
            active(&config, None).layout.id,
            "overview",
            "not active by itself"
        );
        std::fs::write(
            user_dir(&config).join("focus.json"),
            to_json(&template("focus").unwrap()),
        )
        .unwrap();
        assert_eq!(active(&config, None).layout.id, "focus");
        assert_eq!(
            find_or_template(&config, None, "focus")
                .unwrap()
                .source
                .word(),
            "user"
        );
    }

    #[test]
    fn errors_name_the_json_path() {
        let text = problem(layout(json!([{ "id": "a", "title": "A", "root": {
            "type": "split", "dir": "row", "sizes": [50, 50],
            "children": [pane("tree"), { "type": "pane", "panels": [{ "panel": "nope" }] }]
        }}])));
        assert!(
            text.starts_with("tabs[0].root.children[1].panels[0].panel: 'nope' is not a panel"),
            "{text}"
        );
        let text = problem(layout(json!([{ "id": "a", "title": "A", "root": {
            "type": "pane", "panels": [{ "panel": "tree" }], "colour": "red"
        }}])));
        assert!(
            text.starts_with("tabs[0].root.colour: unknown key"),
            "{text}"
        );
        let text = problem(json!({ "id": "x", "name": "X", "tabs": [], "extra": 1 }));
        assert!(text.starts_with("extra: unknown key"), "{text}");
        let text = problem(layout(json!([{ "id": "a", "title": "A", "root": {
            "type": "split", "dir": "row", "sizes": [50], "children": [pane("tree"), pane("log")]
        }}])));
        assert!(
            text.starts_with("tabs[0].root.sizes: 1 size(s) for 2"),
            "{text}"
        );
        let text = problem(layout(json!([{ "id": "a", "title": "A", "root": {
            "type": "pane", "panels": [{ "panel": "terminal", "params": { "agent": "Bad Name" } }]
        }}])));
        assert!(
            text.starts_with("tabs[0].root.panels[0].params.agent:"),
            "{text}"
        );
        let text = problem(layout(json!([{ "id": "a", "title": "A", "root": {
            "type": "pane", "panels": [{ "panel": "board", "params": { "x": "1" } }]
        }}])));
        assert!(
            text.starts_with("tabs[0].root.panels[0].params.x: unknown parameter"),
            "{text}"
        );
        let text = problem(layout(json!([{ "id": "a", "title": "A", "root": {
            "type": "pane", "panels": [{ "panel": "tree" }], "active": 3
        }}])));
        assert!(text.starts_with("tabs[0].root.active:"), "{text}");
    }

    #[test]
    fn the_bounds_hold() {
        // Depth: a chain of 7 nested splits.
        let mut node = pane("tree");
        for _ in 0..6 {
            node = json!({ "type": "split", "dir": "row", "children": [node] });
        }
        let text = problem(layout(json!([{ "id": "a", "title": "A", "root": node }])));
        assert!(text.contains("nest at most 6 deep"), "{text}");
        // Tabs.
        let tabs: Vec<Value> = (0..13)
            .map(|index| json!({ "id": format!("t{index}"), "title": "T", "root": pane("log") }))
            .collect();
        assert!(problem(layout(Value::Array(tabs))).contains("1 to 12 tabs"));
        // Nodes: 65 panes over two tabs.
        let wide = |count: usize| {
            json!({ "type": "split", "dir": "row",
                "children": (0..count).map(|_| pane("log")).collect::<Vec<_>>() })
        };
        let text = problem(layout(json!([
            { "id": "a", "title": "A", "root": wide(40) },
            { "id": "b", "title": "B", "root": wide(30) }
        ])));
        assert!(text.contains("at most 64 nodes"), "{text}");
        // Size.
        let big = format!(
            "{{\"id\":\"a\",\"name\":\"{}\",\"tabs\":[]}}",
            "x".repeat(MAX_BYTES)
        );
        assert!(parse(&big).unwrap_err().message.contains("at most 64 KiB"));
    }

    #[test]
    fn mod_panels_and_agent_params() {
        let ok = from_value(&layout(json!([{ "id": "a", "title": "A", "root": {
            "type": "pane", "panels": [
                { "panel": "git-mod/diff", "params": { "anything": "goes" } },
                { "panel": "terminal", "params": { "agent": "@3" } },
                { "panel": "terminal", "params": { "agent": "reviewer" } }
            ]
        }}])))
        .unwrap();
        let Node::Pane { panels, .. } = &ok.tabs[0].root else {
            panic!()
        };
        assert_eq!(panels[0].mod_panel(), Some(("git-mod", "diff")));
        for bad in ["@0", "@13", "@01", "@", "Bad"] {
            assert!(!agent_param_ok(bad), "{bad}");
        }
        for good in ["@selected", "@root", "@1", "@12", "worker"] {
            assert!(agent_param_ok(good), "{good}");
        }
    }

    #[test]
    fn precedence_is_workspace_then_user_then_built_in() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        let ws = temp.path().join("ws");
        let custom = |name: &str| {
            to_json(
                &from_value(&json!({ "id": "overview", "name": name, "tabs": [
                    { "id": "a", "title": "A", "root": pane("log") }
                ]}))
                .unwrap(),
            )
        };
        std::fs::create_dir_all(user_dir(&config)).unwrap();
        std::fs::create_dir_all(workspace_dir(&ws)).unwrap();
        assert_eq!(
            find(&config, Some(&ws), "overview").unwrap().source,
            Source::BuiltIn
        );
        std::fs::write(user_dir(&config).join("overview.json"), custom("Mine")).unwrap();
        let found = find(&config, Some(&ws), "overview").unwrap();
        assert_eq!(found.layout.name, "Mine");
        assert_eq!(found.shadows, [Source::BuiltIn]);
        std::fs::write(workspace_dir(&ws).join("overview.json"), custom("Team's")).unwrap();
        let found = find(&config, Some(&ws), "overview").unwrap();
        assert_eq!(found.layout.name, "Team's");
        assert_eq!(found.source.word(), "workspace");
        assert_eq!(found.shadows.len(), 2);
        // A file whose id is not its name is reported, not used.
        std::fs::write(user_dir(&config).join("other.json"), custom("Wrong")).unwrap();
        let (_, errors) = all(&config, Some(&ws));
        assert!(errors[0].to_string().contains("other.json"), "{errors:?}");
        // The active layout falls back to the default.
        assert_eq!(active(&config, None).layout.id, "overview");
        std::fs::write(active_file(&config), "wall\n").unwrap();
        assert_eq!(active(&config, None).layout.id, "wall");
        std::fs::write(active_file(&config), "gone\n").unwrap();
        assert_eq!(active(&config, None).layout.id, "overview");
    }
}
