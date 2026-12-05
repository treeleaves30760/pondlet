//! The mapping from a team to a KohakuTerrarium package, row by row as in
//! design section 8. Where KohakuTerrarium reads each emitted key (checked
//! against its source at `80dccd37` and the installed 2.2.0):
//!
//! - `kohaku.yaml`: `packages/manifest.py` `_load_manifest`, and
//!   `packages/walk.py` `_package_record` (`name`, `version`,
//!   `description`, `creatures[]`, `terrariums[]` as `{name, path,
//!   description}`); `packages/install.py` `_install_from_local` names the
//!   installed package after `name`.
//! - `terrariums/<ws>/terrarium.yaml`: `terrarium/config.py`
//!   `load_terrarium_config` - `terrarium:` with `name`, `creatures`,
//!   `channels` (a mapping; a value's `description` is read), `root`
//!   (any non-empty mapping, an inline agent config whose name the recipe
//!   sets to `root`: `terrarium/recipe/apply.py` `_add_members`) and
//!   `max_creatures`. A creature entry is an agent config plus `channels:
//!   {listen, can_send}` (`_parse_creature`), built with
//!   `core/config/load.py` `build_agent_config(config_data, base_dir)`,
//!   where `base_dir` is the terrarium's folder.
//! - `base_config` (`core/config/load.py` `_resolve_base_config_path`): a
//!   path not starting with `@` or `creatures/` is resolved against the
//!   terrarium's folder, so a creature's is `../../creatures/<agent>`. A
//!   creature's own `base_config` that does not resolve raises
//!   `ConfigNotFoundError` (`_resolve_inheritance`); only a base's base is
//!   merely warned about (`_load_base_config_data`).
//! - `system_prompt_file`: read relative to the folder of the config that
//!   names it (`_load_base_config_data` for a base, `_load_prompt_chain`
//!   for the config itself); a missing file is skipped without a word. The
//!   prompt is then rendered as a Jinja template (`prompt/aggregator.py`).
//! - `output_wiring` (`core/output_wiring.py` `parse_wiring_entry`): `to`
//!   is required; `with_content`, `prompt`, `prompt_format`,
//!   `allow_self_trigger`. `to: root` is the root (`ROOT_TARGET`). A
//!   `prompt` replaces the default `[output-wire from {source}]
//!   {content}` template entirely, filled with `str.format_map`.
//! - `termination` (`bootstrap/agent_init.py` `_init_termination`):
//!   `max_turns`, `max_tokens`, `max_duration` (seconds), `idle_timeout`,
//!   `keywords`.
//! - `mcp_servers[]` (`mcp/client.py` `MCPServerConfig.from_entry`):
//!   `name`, `transport`, `command`, `args`, `env`, `url`, `headers`;
//!   `normalize_mcp_transport` reads `http` as SSE, so the team file's
//!   `http` is written `streamable_http`.
//! - `model` and `provider` (`_construct_agent_config`;
//!   `llm/profiles/resolve.py` `resolve_controller_llm` looks the model up
//!   among the user's profiles; no model means the default model).
//! - Channels: the recipe declares the team's channels, then one channel
//!   named after each creature unless a channel of that name exists, then
//!   `report_to_root` when there is a root (`terrarium/recipe/apply.py`
//!   `_declare_channels`). The root listens on every channel and every
//!   creature may send on `report_to_root` (`terrarium/root.py`
//!   `assign_root_to`).
//! - Config values are expanded for `${VAR}` / `${VAR:default}`
//!   (`utils/env_interp.py` `interpolate_env_vars`, from
//!   `build_agent_config`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use super::yaml::{Yaml, map};
use super::{
    Contents, GRADUATION_FILE, Graduation, NOTES_HEADING, Note, NoteKind, Options, PackageFile,
    Sources,
};
use crate::APP;
use crate::team::{AgentSpec, McpServer, McpTransport, Role, Start, Team, WireTarget, Workflow};

/// The word KohakuTerrarium uses for the root, as a wiring target and as
/// the root creature's name.
pub const KT_ROOT: &str = "root";

/// The channel KohakuTerrarium creates for reports when there is a root.
pub const REPORT_CHANNEL: &str = "report_to_root";

/// The version written into `kohaku.yaml`.
pub const PACKAGE_VERSION: &str = "0.1.0";

/// The folder in the package that holds what KohakuTerrarium does not read:
/// the team file, the board, run logs, layouts and mods.
pub fn shipped_folder() -> String {
    APP.to_owned()
}

/// Converts a validated team into a KohakuTerrarium package. Pure: reads
/// nothing, writes nothing.
pub fn to_kt(team: &Team, sources: &Sources, options: &Options) -> Graduation {
    Converter::new(team, sources, options).run()
}

/// A package or terrarium name made from a workspace name: lower-case ASCII
/// letters, digits, `_` and `-`; anything else becomes `-`.
pub fn package_name(workspace: &str) -> String {
    let mut out = String::new();
    for ch in workspace.trim().chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(64).collect();
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() {
        "team".to_owned()
    } else {
        out
    }
}

/// One line of user text, safe to put in a note or a Markdown list.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn seconds(duration: Duration) -> Yaml {
    if duration.subsec_nanos() == 0 {
        Yaml::Int(i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
    } else {
        Yaml::Float(duration.as_secs_f64())
    }
}

/// `45m`, `1h30m`, `90s`, `500ms`: the team file's spelling.
fn spell(duration: Duration) -> String {
    let mut out = String::new();
    let mut secs = duration.as_secs();
    for (unit, size) in [("h", 3600), ("m", 60), ("s", 1)] {
        if secs >= size {
            out.push_str(&format!("{}{unit}", secs / size));
            secs %= size;
        }
    }
    let millis = duration.subsec_millis();
    if millis > 0 || out.is_empty() {
        out.push_str(&format!("{millis}ms"));
    }
    out
}

fn list(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn agent_subject(name: &str) -> Option<String> {
    Some(format!("agent '{name}'"))
}

/// A wire's prompt as an `output_wiring` template. KohakuTerrarium replaces
/// its whole default template with a given prompt, so the tag and the
/// content are written back in; braces in the text are doubled so
/// `str.format_map` keeps them.
pub fn wire_template(prompt: &str, with_content: bool) -> String {
    let escaped = prompt.replace('{', "{{").replace('}', "}}");
    if with_content {
        format!("[output-wire from {{source}}] {escaped}\n\n{{content}}")
    } else {
        format!("[output-wire from {{source}}] {escaped}")
    }
}

/// Whether KohakuTerrarium's prompt renderer (Jinja) would read part of
/// `text` as template syntax.
fn has_jinja(text: &str) -> bool {
    text.contains("{{") || text.contains("{%") || text.contains("{#")
}

/// Whether KohakuTerrarium would expand part of `text` as `${VAR}`.
fn has_env_reference(text: &str) -> bool {
    text.match_indices("${")
        .any(|(at, _)| text[at + 2..].find('}').is_some_and(|end| end > 0))
}

struct Converter<'a> {
    team: &'a Team,
    sources: &'a Sources,
    options: &'a Options,
    package: String,
    root: Option<&'a AgentSpec>,
    /// Team-file channel name -> package channel name, for renamed ones.
    renamed: BTreeMap<String, String>,
    notes: Vec<Note>,
}

impl<'a> Converter<'a> {
    fn new(team: &'a Team, sources: &'a Sources, options: &'a Options) -> Self {
        Self {
            team,
            sources,
            options,
            package: package_name(&team.name),
            root: team.root.as_deref().and_then(|name| team.agent(name)),
            renamed: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    fn note(&mut self, code: &'static str, kind: NoteKind, subject: Option<String>, text: String) {
        self.notes.push(Note {
            code,
            kind,
            subject,
            text,
        });
    }

    fn is_root(&self, name: &str) -> bool {
        self.root.is_some_and(|root| root.name == name)
    }

    /// The agents that become creatures: every one but the root.
    fn creatures(&self) -> Vec<&'a AgentSpec> {
        self.team
            .agents
            .iter()
            .filter(|agent| !self.is_root(&agent.name))
            .collect()
    }

    fn channel(&self, name: &str) -> String {
        self.renamed
            .get(name)
            .cloned()
            .unwrap_or_else(|| name.to_owned())
    }

    fn wire_target(&self, target: &WireTarget) -> String {
        match target {
            WireTarget::Root => KT_ROOT.to_owned(),
            WireTarget::Agent(name) if self.is_root(name) => KT_ROOT.to_owned(),
            WireTarget::Agent(name) => name.clone(),
        }
    }

    fn run(mut self) -> Graduation {
        let team = self.team;
        if self.package != team.name {
            let text = format!(
                "the workspace name '{}' is written '{}' as the package and terrarium name",
                one_line(&team.name),
                self.package
            );
            self.note("workspace-renamed", NoteKind::Renamed, None, text);
        }
        self.rename_channels();

        let mut files = Vec::new();
        let mut creature_entries = Vec::new();
        let mut creature_files = Vec::new();

        let root = self.root;
        let root_block = root.map(|root| self.root_block(root));
        for agent in self.creatures() {
            let (entry, config, prompt) = self.creature(agent);
            creature_entries.push(entry);
            creature_files.push(PackageFile {
                path: format!("creatures/{}/config.yaml", agent.name),
                contents: Contents::Yaml(config),
            });
            creature_files.push(PackageFile {
                path: format!("creatures/{}/system.md", agent.name),
                contents: Contents::Text(prompt),
            });
        }
        // The per-agent notes were written in file order above, the root's
        // first; the team-wide ones follow.
        self.channel_notes();
        self.wire_notes();
        self.report_notes();
        let termination = self.workflow_notes();

        let mut terrarium = vec![("name".to_owned(), Yaml::str(&self.package))];
        if team.max_agents > 0 {
            terrarium.push((
                "max_creatures".to_owned(),
                Yaml::Int(i64::from(team.max_agents)),
            ));
        }
        if let Some((mut block, prompt)) = root_block {
            if let Some(termination) = termination
                && let Yaml::Map(entries) = &mut block
            {
                entries.push(("termination".to_owned(), termination));
            }
            terrarium.push(("root".to_owned(), block));
            files.push(PackageFile {
                path: format!("terrariums/{}/prompts/root.md", self.package),
                contents: Contents::Text(prompt),
            });
        }
        terrarium.push(("creatures".to_owned(), Yaml::Seq(creature_entries)));
        terrarium.push(("channels".to_owned(), self.channels_block()));
        let terrarium = map([("terrarium", Yaml::Map(terrarium))]);

        let manifest = self.manifest();
        let mut ordered = vec![
            PackageFile {
                path: "kohaku.yaml".to_owned(),
                contents: Contents::Yaml(manifest),
            },
            PackageFile {
                path: format!("terrariums/{}/terrarium.yaml", self.package),
                contents: Contents::Yaml(terrarium),
            },
        ];
        ordered.append(&mut files);
        ordered.append(&mut creature_files);
        self.env_notes(&ordered);
        ordered.extend(self.shipped());
        // *(step 6, mods)* A mod runs commands with a credential of the
        // daemon's: nothing in KohakuTerrarium takes its place.
        for (id, what) in &self.sources.mods {
            self.note(
                "mod-not-carried",
                NoteKind::Lost,
                Some(format!("mod '{id}'")),
                format!(
                    "{what}: a {} mod has no KohakuTerrarium counterpart, so its actions, event hooks and panels are not carried; it stays installed for {}",
                    crate::APP,
                    crate::APP
                ),
            );
        }

        let folder = if self.options.folder.is_empty() {
            self.package.clone()
        } else {
            self.options.folder.clone()
        };
        let next = vec![
            format!("kt install ./{folder}"),
            format!("kt run @{}/terrariums/{}", self.package, self.package),
        ];
        let markdown = self.markdown(&ordered, &folder, &next);
        ordered.push(PackageFile {
            path: GRADUATION_FILE.to_owned(),
            contents: Contents::Text(markdown),
        });

        Graduation {
            package: self.package.clone(),
            terrarium: self.package,
            files: ordered,
            notes: self.notes,
            next,
        }
    }

    /// Channels that would collide with a name KohakuTerrarium gives a
    /// channel of its own: a creature's direct channel, `report_to_root`.
    fn rename_channels(&mut self) {
        let mut reserved: BTreeSet<String> = self
            .creatures()
            .iter()
            .map(|agent| agent.name.clone())
            .collect();
        if self.root.is_some() {
            reserved.insert(REPORT_CHANNEL.to_owned());
        }
        let mut taken: BTreeSet<String> = reserved.clone();
        taken.extend(
            self.team
                .channels
                .iter()
                .map(|channel| channel.name.clone()),
        );
        for channel in &self.team.channels {
            if !reserved.contains(&channel.name) {
                continue;
            }
            let base = format!("{}-channel", channel.name);
            let mut candidate = base.clone();
            let mut counter = 2;
            while taken.contains(&candidate) {
                candidate = format!("{base}-{counter}");
                counter += 1;
            }
            taken.insert(candidate.clone());
            self.renamed.insert(channel.name.clone(), candidate);
        }
    }

    fn model_entries(&mut self, agent: &AgentSpec, entries: &mut Vec<(String, Yaml)>) {
        let subject = agent_subject(&agent.name);
        match &agent.model {
            Some(hint) => {
                entries.push(("model".to_owned(), Yaml::str(&hint.model)));
                entries.push(("provider".to_owned(), Yaml::str(&hint.provider)));
                self.note(
                    "model-hint",
                    NoteKind::Changed,
                    subject,
                    format!(
                        "the model hint '{}/{}' is written as model '{}' and provider '{}'; \
                         KohakuTerrarium looks it up among your LLM profiles (kt model list) \
                         and uses it for real",
                        hint.provider, hint.model, hint.model, hint.provider
                    ),
                );
            }
            None => self.note(
                "model-default",
                NoteKind::Changed,
                subject,
                "the team file names no model, so none is written: KohakuTerrarium uses its \
                 default model (kt model default)"
                    .to_owned(),
            ),
        }
    }

    fn mcp_entries(&mut self, agent: &AgentSpec, entries: &mut Vec<(String, Yaml)>) {
        if agent.mcp.is_empty() {
            return;
        }
        let mut servers = Vec::new();
        for server in &agent.mcp {
            servers.push(self.mcp_server(agent, server));
        }
        entries.push(("mcp_servers".to_owned(), Yaml::Seq(servers)));
    }

    fn mcp_server(&mut self, agent: &AgentSpec, server: &McpServer) -> Yaml {
        let transport = match server.transport {
            McpTransport::Stdio => "stdio",
            McpTransport::Sse => "sse",
            McpTransport::Http => {
                self.note(
                    "mcp-transport-renamed",
                    NoteKind::Renamed,
                    agent_subject(&agent.name),
                    format!(
                        "MCP server '{}': transport 'http' is written 'streamable_http' \
                         (KohakuTerrarium reads 'http' as SSE)",
                        server.name
                    ),
                );
                "streamable_http"
            }
        };
        let mut entries = vec![
            ("name".to_owned(), Yaml::str(&server.name)),
            ("transport".to_owned(), Yaml::str(transport)),
        ];
        if let Some(command) = &server.command {
            entries.push(("command".to_owned(), Yaml::str(command)));
        }
        if !server.args.is_empty() {
            entries.push(("args".to_owned(), Yaml::strs(&server.args)));
        }
        if !server.env.is_empty() {
            entries.push((
                "env".to_owned(),
                Yaml::Map(
                    server
                        .env
                        .iter()
                        .map(|(key, value)| (key.clone(), Yaml::str(value)))
                        .collect(),
                ),
            ));
        }
        if let Some(url) = &server.url {
            entries.push(("url".to_owned(), Yaml::str(url)));
        }
        Yaml::Map(entries)
    }

    fn wiring_of(&self, agent: &str) -> Vec<Yaml> {
        self.team
            .wires
            .iter()
            .filter(|wire| wire.from == agent)
            .map(|wire| {
                let mut entry = vec![
                    ("to".to_owned(), Yaml::str(self.wire_target(&wire.to))),
                    ("with_content".to_owned(), Yaml::Bool(wire.with_content)),
                ];
                if let Some(prompt) = &wire.prompt {
                    entry.push((
                        "prompt".to_owned(),
                        Yaml::str(wire_template(prompt, wire.with_content)),
                    ));
                }
                Yaml::Map(entry)
            })
            .collect()
    }

    /// The role's text, or `None`; a role that cannot be read is noted.
    fn role_text(&mut self, agent: &AgentSpec) -> Option<String> {
        let text = match &agent.role {
            None => return None,
            Some(Role::Text(text)) => text.clone(),
            Some(Role::Path(path)) => match self.sources.roles.get(&agent.name) {
                Some(Ok(text)) => text.clone(),
                Some(Err(reason)) => {
                    self.note(
                        "role-unreadable",
                        NoteKind::Lost,
                        agent_subject(&agent.name),
                        format!("its role file was not carried: {}", one_line(reason)),
                    );
                    return None;
                }
                None => {
                    self.note(
                        "role-unreadable",
                        NoteKind::Lost,
                        agent_subject(&agent.name),
                        format!(
                            "its role file '{}' was not read, so it was not carried",
                            one_line(&path.to_string_lossy().replace('\\', "/"))
                        ),
                    );
                    return None;
                }
            },
        };
        let text = text.trim().to_owned();
        if has_jinja(&text) {
            self.note(
                "role-jinja",
                NoteKind::Changed,
                agent_subject(&agent.name),
                "its role holds '{{', '{%' or '{#', which KohakuTerrarium renders as a Jinja \
                 template; it is wrapped in {% raw %} so it reads as written"
                    .to_owned(),
            );
            Some(format!("{{% raw %}}\n{text}\n{{% endraw %}}"))
        } else {
            Some(text)
        }
    }

    /// What every agent loses or changes whatever its place.
    fn agent_notes(&mut self, agent: &AgentSpec) {
        let subject = agent_subject(&agent.name);
        match &agent.start {
            Start::Run(argv) => self.note(
                "cli-not-carried",
                NoteKind::Lost,
                subject.clone(),
                format!(
                    "runs '{}'; that CLI, its own tools, skills and login do not carry over, \
                     only its role does - the creature has KohakuTerrarium's channel tools and \
                     nothing else until its config gets a base_config such as \
                     @kt-biome/creatures/swe",
                    one_line(argv.first().map_or("", String::as_str))
                ),
            ),
            Start::Launcher { launcher, .. } => self.note(
                "cli-not-carried",
                NoteKind::Lost,
                subject.clone(),
                format!(
                    "is started by the '{}' launcher; the agent CLI, its own tools, skills and \
                     login do not carry over, only its role does - the creature has \
                     KohakuTerrarium's channel tools and nothing else until its config gets a \
                     base_config such as @kt-biome/creatures/swe",
                    one_line(launcher)
                ),
            ),
            Start::Conductor { .. } => {}
        }
        if agent.hooks != crate::team::Hooks::Auto {
            self.note(
                "hooks-not-carried",
                NoteKind::Lost,
                subject.clone(),
                format!(
                    "hooks = '{}' is not carried: there is no agent CLI to install hooks into - a \
                     creature's turns are KohakuTerrarium's own, and its output wiring fires at \
                     the end of each of them",
                    one_line(agent.hooks.as_str())
                ),
            );
        }
        if !agent.cwd.as_os_str().is_empty() {
            self.note(
                "cwd-dropped",
                NoteKind::Lost,
                subject.clone(),
                format!(
                    "cwd '{}' is not carried: every creature works in the folder kt run is \
                     started from",
                    one_line(&agent.cwd.to_string_lossy().replace('\\', "/"))
                ),
            );
        }
        if agent.privileged && !self.is_root(&agent.name) {
            self.note(
                "privileged-dropped",
                NoteKind::Lost,
                subject.clone(),
                "privileged = true is dropped: in KohakuTerrarium only the root is privileged \
                 (a recipe member's privileged key is not read)"
                    .to_owned(),
            );
        }
        if let Some(parent) = &agent.parent
            && self.team.root.as_deref() != Some(parent.as_str())
        {
            let text = if self.root.is_some() {
                format!(
                    "parent '{parent}' is not carried: KohakuTerrarium has one root and no \
                     deeper hierarchy, so it sits directly under the root"
                )
            } else {
                format!(
                    "parent '{parent}' is not carried: KohakuTerrarium has no hierarchy below a \
                     root, and this team has no root"
                )
            };
            self.note("parent-flattened", NoteKind::Lost, subject, text);
        }
    }

    fn root_block(&mut self, root: &'a AgentSpec) -> (Yaml, String) {
        self.note(
            "root-renamed",
            NoteKind::Renamed,
            agent_subject(&root.name),
            format!(
                "the top agent is the terrarium's inline root, named '{KT_ROOT}' in \
                 KohakuTerrarium; wires to it are written 'to: {KT_ROOT}'"
            ),
        );
        if let Start::Conductor { brain, timeout } = &root.start {
            // *(polish)* What it did before graduating depends on the brain: fixed
            // rules without one, a stateless one-shot call per decision with.
            let how = match brain {
                None => format!(
                    "in {APP} it followed fixed rules (wires route, a report no wire routes \
                     goes to the user, a post on the workflow's finish ends the run); here it \
                     decides with a model"
                ),
                Some(brain) => format!(
                    "in {APP} its brain '{}' was asked one stateless question per decision, \
                     only while a run went (a report no wire routed, a stall, a message from \
                     the user); here it is an agent of its own that keeps the conversation \
                     and decides in its own turns",
                    one_line(brain.first().map_or("", String::as_str))
                ),
            };
            self.note(
                "conductor",
                NoteKind::Changed,
                agent_subject(&root.name),
                format!(
                    "the built-in conductor becomes a real KohakuTerrarium root agent whose \
                     system prompt states the same loop; {how} (that is the upgrade)"
                ),
            );
            if let Some(brain) = brain {
                self.note(
                    "conductor-brain",
                    NoteKind::Lost,
                    agent_subject(&root.name),
                    format!(
                        "the conductor's brain '{}' is not carried: the root is its own brain",
                        one_line(brain.first().map_or("", String::as_str))
                    ),
                );
            }
            // *(step 5)*: `timeout` bounds one brain call; the team file
            // allows it only with a brain, and the root has no brain to call.
            if let Some(timeout) = timeout {
                self.note(
                    "conductor-timeout",
                    NoteKind::Lost,
                    agent_subject(&root.name),
                    format!(
                        "the conductor's timeout {} is not carried: it bounds one call to the \
                         brain, and the root has no brain to call",
                        spell(*timeout)
                    ),
                );
            }
        }
        self.agent_notes(root);
        if !root.listen.is_empty() || !root.can_send.is_empty() {
            self.note(
                "root-channels",
                NoteKind::Changed,
                agent_subject(&root.name),
                "its listen and can_send are not written: KohakuTerrarium's root listens on \
                 every channel and sends with its privileged group tools"
                    .to_owned(),
            );
        }
        let role = self.role_text(root);
        let mut entries = vec![(
            "system_prompt_file".to_owned(),
            Yaml::str("prompts/root.md"),
        )];
        self.model_entries(root, &mut entries);
        self.mcp_entries(root, &mut entries);
        let wiring = self.wiring_of(&root.name);
        if !wiring.is_empty() {
            entries.push(("output_wiring".to_owned(), Yaml::Seq(wiring)));
        }
        let prompt = self.root_prompt(root, role.as_deref());
        (Yaml::Map(entries), prompt)
    }

    fn root_prompt(&self, root: &AgentSpec, role: Option<&str>) -> String {
        let creatures: Vec<String> = self
            .creatures()
            .iter()
            .map(|agent| format!("`{}`", agent.name))
            .collect();
        let creatures = if creatures.is_empty() {
            "none yet".to_owned()
        } else {
            creatures.join(", ")
        };
        let mut out = format!("# {KT_ROOT}\n\n");
        let conductor = matches!(root.start, Start::Conductor { .. });
        if let Start::Conductor { brain, .. } = &root.start {
            // *(polish)* True of a conductor with a brain as well as without.
            let was = if brain.is_some() {
                "which asked a one-shot model what to do next at each report, stall or \
                 message from the user, remembering nothing between questions; here you \
                 follow the same loop as an agent of your own, with the whole conversation \
                 before you"
            } else {
                "which followed fixed rules; here you follow the same loop with judgement"
            };
            out.push_str(&format!(
                "You are the top agent of the team '{}'. In {APP} this was the built-in \
                 conductor, {was}. You do no task work yourself.\n",
                one_line(&self.team.name)
            ));
        } else {
            out.push_str(&format!(
                "You are the top agent of the team '{}' (in {APP}, the agent '{}').\n",
                one_line(&self.team.name),
                root.name
            ));
        }
        if let Some(role) = role {
            out.push_str(&format!("\n{role}\n"));
        }
        out.push_str(&format!(
            "\n## Managing the team\n\nThe creatures below you: {creatures}. Reach one with \
             `group_send`, a channel with `send_channel`, and see them all with \
             `group_status`; `group_add_node` and `group_remove_node` add and remove \
             creatures. Reports arrive on `{REPORT_CHANNEL}`, and turn outputs wired to you \
             arrive as `[output-wire from <creature>]`. Give each creature one precise task \
             and say how it ends; after delegating, end your turn.\n"
        ));
        if conductor {
            out.push_str("\n## The loop\n\n");
            let entries: Vec<String> = self
                .team
                .workflows
                .iter()
                .map(|workflow| {
                    format!(
                        "`{}` (workflow `{}`)",
                        self.channel(&workflow.enter),
                        workflow.name
                    )
                })
                .collect();
            let finishes: Vec<String> = self
                .team
                .workflows
                .iter()
                .map(|workflow| format!("`{}`", self.channel(&workflow.finish)))
                .collect();
            if entries.is_empty() {
                out.push_str("1. A task comes from the user.\n");
            } else {
                out.push_str(&format!("1. A task arrives on {}.\n", entries.join(", ")));
            }
            out.push_str(
                "2. Output wiring carries each creature's turn on by itself; do not relay it.\n\
                 3. When a report reaches you that no wiring routes, decide where it goes next: \
                 `group_send` to a creature, `send_channel` to a channel, or ask the human.\n",
            );
            if finishes.is_empty() {
                out.push_str("4. When the task is done, summarise the outcome and stop.\n");
            } else {
                out.push_str(&format!(
                    "4. When anything arrives on {}, the task is finished: summarise the \
                     outcome for the user and stop.\n",
                    finishes.join(", ")
                ));
            }
            let limits: Vec<String> = self
                .team
                .workflows
                .iter()
                .filter_map(|workflow| {
                    let mut parts = Vec::new();
                    if let Some(rounds) = workflow.max_rounds {
                        parts.push(format!("at most {rounds} rounds"));
                    }
                    if let Some(timeout) = workflow.timeout {
                        parts.push(format!("at most {}", spell(timeout)));
                    }
                    (!parts.is_empty())
                        .then(|| format!("`{}`: {}", workflow.name, parts.join(", ")))
                })
                .collect();
            if limits.is_empty() {
                out.push_str("5. No limits were set; keep the run short.\n");
            } else {
                out.push_str(&format!(
                    "5. Limits: {}. Stop when one is reached.\n",
                    limits.join("; ")
                ));
            }
            out.push_str(
                "6. Never deliver the same text to the same creature twice: that is a loop; \
                 stop and say so.\n",
            );
        }
        out
    }

    fn creature(&mut self, agent: &'a AgentSpec) -> (Yaml, Yaml, String) {
        self.agent_notes(agent);
        let role = self.role_text(agent);

        let mut config = vec![("name".to_owned(), Yaml::str(&agent.name))];
        self.model_entries(agent, &mut config);
        config.push(("system_prompt_file".to_owned(), Yaml::str("system.md")));
        self.mcp_entries(agent, &mut config);

        let mut entry = vec![
            ("name".to_owned(), Yaml::str(&agent.name)),
            (
                "base_config".to_owned(),
                Yaml::str(format!("../../creatures/{}", agent.name)),
            ),
        ];
        let mut wiring = self.wiring_of(&agent.name);
        let wired_to_root = self.root.is_some() && wiring.is_empty();
        if wired_to_root {
            wiring.push(map([
                ("to", Yaml::str(KT_ROOT)),
                ("with_content", Yaml::Bool(true)),
            ]));
        }
        if !wiring.is_empty() {
            entry.push(("output_wiring".to_owned(), Yaml::Seq(wiring)));
        }
        if !agent.listen.is_empty() || !agent.can_send.is_empty() {
            let names = |list: &[String]| -> Vec<String> {
                list.iter().map(|name| self.channel(name)).collect()
            };
            entry.push((
                "channels".to_owned(),
                map([
                    ("listen", Yaml::strs(&names(&agent.listen))),
                    ("can_send", Yaml::strs(&names(&agent.can_send))),
                ]),
            ));
        }

        let mut prompt = format!("# {}\n\n", agent.name);
        match &role {
            Some(role) if !role.is_empty() => prompt.push_str(&format!("{role}\n")),
            _ => prompt.push_str("The team file gave this agent no standing role.\n"),
        }
        if self.root.is_some() {
            prompt.push_str(&format!(
                "\n## Reporting\n\nYou work for the root of this team. When you finish a task \
                 or need a decision, report: the outcome, the evidence, and what comes next. \
                 Send it on the `{REPORT_CHANNEL}` channel."
            ));
            if wired_to_root {
                prompt.push_str(
                    " The final message of each of your turns also reaches the root by itself \
                     (output wiring).",
                );
            }
            prompt.push('\n');
        }
        (Yaml::Map(entry), Yaml::Map(config), prompt)
    }

    fn channels_block(&self) -> Yaml {
        Yaml::Map(
            self.team
                .channels
                .iter()
                .map(|channel| {
                    let value = match &channel.description {
                        Some(description) => map([("description", Yaml::str(description))]),
                        None => Yaml::Map(Vec::new()),
                    };
                    (self.channel(&channel.name), value)
                })
                .collect(),
        )
    }

    fn channel_notes(&mut self) {
        let renamed: Vec<(String, String)> = self
            .renamed
            .iter()
            .map(|(old, new)| (old.clone(), new.clone()))
            .collect();
        // In file order, like everything else.
        for channel in &self.team.channels {
            let Some((old, new)) = renamed.iter().find(|(old, _)| *old == channel.name) else {
                continue;
            };
            let why = if old == REPORT_CHANNEL {
                format!("KohakuTerrarium makes its own '{REPORT_CHANNEL}' channel for the root")
            } else {
                format!("KohakuTerrarium gives the creature '{old}' a direct channel of that name")
            };
            self.note(
                "channel-renamed",
                NoteKind::Renamed,
                Some(format!("channel '{old}'")),
                format!("written as '{new}' everywhere: {why}"),
            );
        }
    }

    fn wire_notes(&mut self) {
        let wires = &self.team.wires;
        if wires.is_empty() {
            return;
        }
        self.note(
            "wire-every-turn",
            NoteKind::Changed,
            None,
            format!(
                "{} wire(s) become output_wiring, which fires at the end of every turn, empty \
                 or not; {APP} fires a wire only when there is something to carry",
                wires.len()
            ),
        );
        if wires.iter().any(|wire| wire.prompt.is_some()) {
            self.note(
                "wire-prompt",
                NoteKind::Changed,
                None,
                "a wire's prompt becomes the whole output_wiring template, written as \
                 '[output-wire from {source}] <prompt>' with the turn's text ({content}) \
                 after it when the wire carries content"
                    .to_owned(),
            );
        }
    }

    fn report_notes(&mut self) {
        let creatures = self.creatures();
        if creatures.is_empty() {
            return;
        }
        if self.root.is_some() {
            let unwired: Vec<String> = creatures
                .iter()
                .filter(|agent| !self.team.wires.iter().any(|wire| wire.from == agent.name))
                .map(|agent| agent.name.clone())
                .collect();
            let wired: Vec<String> = creatures
                .iter()
                .filter(|agent| self.team.wires.iter().any(|wire| wire.from == agent.name))
                .map(|agent| agent.name.clone())
                .collect();
            let mut text = format!("'{APP} report' becomes, ");
            if unwired.is_empty() {
                text.push_str("for every creature (each has wires of its own), ");
            } else {
                text.push_str(&format!(
                    "on {} (no wire of their own), output wiring to the root, so the root gets \
                     the final message of every turn and not only deliberate reports; and, ",
                    list(&unwired)
                ));
                if !wired.is_empty() {
                    text.push_str(&format!("for {}, ", list(&wired)));
                } else {
                    text.push_str("for all of them, ");
                }
            }
            text.push_str(&format!(
                "a line in system.md asking for reports on '{REPORT_CHANNEL}'"
            ));
            self.note("report-wiring", NoteKind::Changed, None, text);
        } else {
            self.note(
                "report-no-root",
                NoteKind::Lost,
                None,
                format!(
                    "the team has no root: '{APP} report' went to an agent's parent or to the \
                     user, and KohakuTerrarium has neither; creatures can only talk on channels \
                     and wires"
                ),
            );
        }
    }

    /// Notes every workflow; returns the root's `termination`, if any.
    fn workflow_notes(&mut self) -> Option<Yaml> {
        let mut termination = None;
        for workflow in &self.team.workflows {
            self.note(
                "workflow-finish",
                NoteKind::Lost,
                Some(format!("workflow '{}'", workflow.name)),
                format!(
                    "'{}' and '{}' stay as channels, but nothing ends a KohakuTerrarium run when \
                     a message reaches '{}', and there is no '{APP} run': send the task on '{}' \
                     yourself; the run goes on until the root stops or a termination limit is \
                     reached",
                    self.channel(&workflow.enter),
                    self.channel(&workflow.finish),
                    self.channel(&workflow.finish),
                    self.channel(&workflow.enter)
                ),
            );
            let has_limits = workflow.max_rounds.is_some() || workflow.timeout.is_some();
            if !has_limits {
                continue;
            }
            if self.root.is_none() {
                self.note(
                    "workflow-limits-dropped",
                    NoteKind::Lost,
                    Some(format!("workflow '{}'", workflow.name)),
                    format!(
                        "its limits ({}) are not carried: termination goes on the root, and \
                         this team has none",
                        limits_text(workflow)
                    ),
                );
            } else if termination.is_some() {
                self.note(
                    "workflow-limits-dropped",
                    NoteKind::Lost,
                    Some(format!("workflow '{}'", workflow.name)),
                    format!(
                        "its limits ({}) are not carried: the root has one termination block, \
                         taken from the first workflow with limits",
                        limits_text(workflow)
                    ),
                );
            } else {
                let mut entries = Vec::new();
                let mut parts = Vec::new();
                if let Some(rounds) = workflow.max_rounds {
                    entries.push(("max_turns".to_owned(), Yaml::Int(i64::from(rounds))));
                    parts.push(format!(
                        "max_rounds {rounds} becomes max_turns {rounds} (the root's own turns, \
                         not deliveries)"
                    ));
                }
                if let Some(timeout) = workflow.timeout {
                    let secs = seconds(timeout);
                    let shown = match &secs {
                        Yaml::Int(value) => value.to_string(),
                        Yaml::Float(value) => value.to_string(),
                        _ => String::new(),
                    };
                    entries.push(("max_duration".to_owned(), secs));
                    parts.push(format!(
                        "timeout {} becomes max_duration {shown} (seconds)",
                        spell(timeout)
                    ));
                }
                termination = Some(Yaml::Map(entries));
                self.note(
                    "workflow-limits",
                    NoteKind::Changed,
                    Some(format!("workflow '{}'", workflow.name)),
                    format!("termination on the root: {}", parts.join("; ")),
                );
            }
        }
        termination
    }

    fn env_notes(&mut self, files: &[PackageFile]) {
        for file in files {
            let Contents::Yaml(document) = &file.contents else {
                continue;
            };
            // Only agent configs are expanded: the creatures' own, and the
            // root and creature entries of the terrarium.
            let expanded: Vec<&Yaml> = match document.get("terrarium") {
                Some(terrarium) => ["root", "creatures"]
                    .iter()
                    .filter_map(|key| terrarium.get(key))
                    .collect(),
                None if file.path.starts_with("creatures/") => vec![document],
                None => Vec::new(),
            };
            if expanded
                .iter()
                .any(|value| value.strings().iter().any(|text| has_env_reference(text)))
            {
                self.note(
                    "env-expanded",
                    NoteKind::Changed,
                    Some(file.path.clone()),
                    "holds '${...}', which KohakuTerrarium replaces with an environment \
                     variable when it loads the config"
                        .to_owned(),
                );
            }
        }
    }

    fn shipped(&mut self) -> Vec<PackageFile> {
        let folder = shipped_folder();
        let mut files = Vec::new();
        let mut what = Vec::new();
        if let Some(text) = &self.sources.team_file {
            files.push(PackageFile {
                path: format!("{folder}/{}", crate::team_file_name()),
                contents: Contents::Text(text.clone()),
            });
            what.push("the team file".to_owned());
        }
        let mut kinds: BTreeMap<super::ShippedKind, usize> = BTreeMap::new();
        for shipped in &self.sources.shipped {
            *kinds.entry(shipped.kind).or_default() += 1;
            files.push(PackageFile {
                path: format!("{folder}/{}", shipped.path),
                contents: Contents::Bytes(shipped.bytes.clone()),
            });
        }
        what.extend(kinds.keys().map(|kind| kind.as_str().to_owned()));
        if !what.is_empty() {
            self.note(
                "shipped-as-files",
                NoteKind::Changed,
                None,
                format!(
                    "{} {} kept under {folder}/ for reference; KohakuTerrarium does not read \
                     {}",
                    join_and(&what),
                    if what.len() == 1 { "is" } else { "are" },
                    if what.len() == 1 { "it" } else { "them" }
                ),
            );
        }
        files
    }

    fn manifest(&self) -> Yaml {
        let creatures: Vec<Yaml> = self
            .creatures()
            .iter()
            .map(|agent| {
                map([
                    ("name", Yaml::str(&agent.name)),
                    ("path", Yaml::str(format!("creatures/{}", agent.name))),
                    (
                        "description",
                        Yaml::str(format!("{APP} agent '{}'", agent.name)),
                    ),
                ])
            })
            .collect();
        map([
            ("name", Yaml::str(&self.package)),
            ("version", Yaml::str(PACKAGE_VERSION)),
            (
                "description",
                Yaml::str(format!(
                    "Graduated from the {APP} team '{}'",
                    one_line(&self.team.name)
                )),
            ),
            ("creatures", Yaml::Seq(creatures)),
            (
                "terrariums",
                Yaml::Seq(vec![map([
                    ("name", Yaml::str(&self.package)),
                    ("path", Yaml::str(format!("terrariums/{}", self.package))),
                    (
                        "description",
                        Yaml::str(format!("The {APP} team '{}'", one_line(&self.team.name))),
                    ),
                ])]),
            ),
        ])
    }

    fn markdown(&self, files: &[PackageFile], folder: &str, next: &[String]) -> String {
        let mut out = format!(
            "# Graduating '{}' to KohakuTerrarium\n\n\
             Written by `{APP} graduate --to kt` from the team file `{}`. Nothing was installed \
             or run.\n\n{NOTES_HEADING}\n\n",
            one_line(&self.team.name),
            crate::team_file_name()
        );
        if self.notes.is_empty() {
            out.push_str("Nothing.\n");
        }
        for note in &self.notes {
            out.push_str(&format!("- {note}\n"));
        }
        out.push_str("\n## Files\n\n");
        for file in files {
            out.push_str(&format!("- `{}`\n", file.path));
        }
        out.push_str(&format!(
            "\n## Next\n\nFrom the folder that holds `{folder}/`:\n\n```sh\n"
        ));
        for command in next {
            out.push_str(command);
            out.push('\n');
        }
        out.push_str("```\n");
        out
    }
}

fn limits_text(workflow: &Workflow) -> String {
    let mut parts = Vec::new();
    if let Some(rounds) = workflow.max_rounds {
        parts.push(format!("max_rounds {rounds}"));
    }
    if let Some(timeout) = workflow.timeout {
        parts.push(format!("timeout {}", spell(timeout)));
    }
    parts.join(", ")
}

fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn team(text: &str) -> Team {
        let dir = std::env::temp_dir();
        Team::parse(text, &dir.join("team.toml"), Path::new(&dir))
            .unwrap_or_else(|errors| panic!("{errors}"))
            .team
    }

    #[test]
    fn package_names_are_plain() {
        assert_eq!(package_name("review-team"), "review-team");
        assert_eq!(package_name("My Project"), "my-project");
        assert_eq!(package_name("  審查 team "), "team");
        assert_eq!(package_name("審查"), "team");
        assert_eq!(package_name("a//b__c"), "a-b__c");
        assert_eq!(package_name(&"x".repeat(80)).len(), 64);
    }

    #[test]
    fn durations_are_spelled_as_in_the_team_file() {
        assert_eq!(spell(Duration::from_secs(2700)), "45m");
        assert_eq!(spell(Duration::from_secs(5400)), "1h30m");
        assert_eq!(spell(Duration::from_millis(1500)), "1s500ms");
        assert_eq!(seconds(Duration::from_secs(2700)), Yaml::Int(2700));
        assert_eq!(seconds(Duration::from_millis(1500)), Yaml::Float(1.5));
    }

    #[test]
    fn a_wire_prompt_keeps_its_braces_and_its_content() {
        assert_eq!(
            wire_template("Review {this}:", true),
            "[output-wire from {source}] Review {{this}}:\n\n{content}"
        );
        assert_eq!(
            wire_template("ping", false),
            "[output-wire from {source}] ping"
        );
    }

    #[test]
    fn env_references_are_found_only_when_complete() {
        assert!(has_env_reference("${HOME}"));
        assert!(has_env_reference("a ${X:default} b"));
        assert!(!has_env_reference("${}"));
        assert!(!has_env_reference("$HOME {x}"));
        assert!(!has_env_reference("${unterminated"));
    }

    /// *(polish)* The note and the root's prompt say what the conductor
    /// really did: fixed rules without a brain, a one-shot model with one.
    #[test]
    fn the_conductor_note_is_true_with_and_without_a_brain() {
        let base = "[workspace]\nroot = \"lead\"\n[[agent]]\nname = \"lead\"\n";
        let worker = "[[agent]]\nname = \"dev\"\nrun = [\"x\"]\n";
        for (conductor, brain) in [
            ("conductor = {}\n", false),
            ("conductor = { brain = [\"claude\", \"-p\"] }\n", true),
        ] {
            let team = team(&format!("{base}{conductor}{worker}"));
            let graduation = to_kt(&team, &Sources::default(), &Options::default());
            let note = graduation
                .notes
                .iter()
                .find(|note| note.code == "conductor")
                .expect("a conductor note");
            let prompt = graduation
                .file(&format!(
                    "terrariums/{}/prompts/root.md",
                    graduation.terrarium
                ))
                .map(|file| match &file.contents {
                    Contents::Text(text) => text.clone(),
                    _ => String::new(),
                })
                .unwrap();
            if brain {
                assert!(!note.text.contains("fixed rules"), "{}", note.text);
                assert!(note.text.contains("'claude'"), "{}", note.text);
                assert!(
                    note.text.contains("one stateless question"),
                    "{}",
                    note.text
                );
                assert!(!prompt.contains("fixed rules"), "{prompt}");
                assert!(prompt.contains("one-shot model"), "{prompt}");
            } else {
                assert!(note.text.contains("fixed rules"), "{}", note.text);
                assert!(!note.text.contains("brain"), "{}", note.text);
                assert!(prompt.contains("followed fixed rules"), "{prompt}");
            }
        }
    }

    #[test]
    fn a_channel_named_like_a_creature_is_renamed_everywhere() {
        let team = team(
            "[[agent]]\nname = \"dev\"\nrun = [\"x\"]\nlisten = [\"dev\"]\n\
             [[agent]]\nname = \"rev\"\nrun = [\"x\"]\ncan_send = [\"dev\"]\n\
             [[channel]]\nname = \"dev\"\n[[channel]]\nname = \"dev-channel\"\n",
        );
        let graduation = to_kt(&team, &Sources::default(), &Options::default());
        let terrarium = graduation
            .file(&format!(
                "terrariums/{}/terrarium.yaml",
                graduation.terrarium
            ))
            .unwrap();
        let Contents::Yaml(document) = &terrarium.contents else {
            panic!()
        };
        let text = super::super::yaml::emit(document);
        assert!(text.contains("dev-channel-2: {}"), "{text}");
        assert!(text.contains("- dev-channel-2"), "{text}");
        assert!(
            graduation
                .notes
                .iter()
                .any(|note| note.code == "channel-renamed")
        );
    }
}
