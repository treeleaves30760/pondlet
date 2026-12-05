//! The commands of the topology runtime (design 6.3's verb table): `agent
//! add/rm/stop/start`, `wait`, `reports`, `peek`, `run` and `run
//! status/stop/log`. Each is one request to the daemon and its printing.

use pondlet_core::RunRecord;
use pondlet_core::team::parse_duration;

use crate::app::{CliError, Ctx, Done};
use crate::localtime::local;
use crate::output::{Paint, Table, ago, truncate};
use crate::protocol::{
    AgentData, PeekData, ReportView, ReportsData, Request, RunLogData, RunView, WaitData, code,
};
use crate::util::escape_for_terminal;

/// `wait`'s exit code when the timeout passed with no report: not a
/// failure, and not success either, so a script can tell.
pub const WAIT_TIMED_OUT: u8 = 5;

fn agent_done(ctx: &Ctx, data: &AgentData) -> Done {
    let agent = &data.agent;
    let text = format!(
        "{} {}{}\n",
        data.done,
        ctx.paint(Paint::Bold, &agent.name),
        match (agent.running, agent.pid) {
            (true, Some(pid)) => format!(" (pid {pid})"),
            _ => String::new(),
        }
    );
    Done::new(serde_json::to_value(data).unwrap_or_default(), text)
}

pub fn agent_add(
    ctx: &Ctx,
    name: &str,
    like: Option<String>,
    parent: Option<String>,
    argv: Vec<String>,
) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: AgentData = client.call(&Request::AgentAdd {
        dir,
        name: name.to_owned(),
        like,
        parent,
        argv,
    })?;
    Ok(agent_done(ctx, &data))
}

pub fn agent_rm(ctx: &Ctx, name: &str) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: AgentData = client.call(&Request::AgentRm {
        dir,
        name: name.to_owned(),
    })?;
    Ok(agent_done(ctx, &data))
}

pub fn agent_stop(ctx: &Ctx, name: &str) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: AgentData = client.call(&Request::AgentStop {
        dir,
        name: name.to_owned(),
    })?;
    Ok(agent_done(ctx, &data))
}

pub fn agent_start(ctx: &Ctx, name: &str) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: AgentData = client.call(&Request::AgentStart {
        dir,
        name: name.to_owned(),
    })?;
    Ok(agent_done(ctx, &data))
}

fn report_lines(ctx: &Ctx, reports: &[ReportView]) -> String {
    let mut out = String::new();
    for report in reports {
        out.push_str(&format!(
            "{} {} → {} ({}, {} ago)\n",
            ctx.paint(
                if report.blocked {
                    Paint::BoldYellow
                } else {
                    Paint::Cyan
                },
                if report.blocked {
                    "[blocked report from"
                } else {
                    "[report from"
                }
            ),
            ctx.paint(Paint::Bold, &format!("{}]", report.from)),
            report.to,
            report.status,
            ago(Some(report.at_ms)),
        ));
        for line in escape_for_terminal(&report.text).lines() {
            out.push_str(&format!("  {line}\n"));
        }
    }
    out
}

pub fn wait(ctx: &Ctx, agents: Vec<String>, timeout: &str) -> Result<Done, CliError> {
    let timeout = parse_duration(timeout).ok_or_else(|| {
        CliError::new(
            code::INVALID,
            format!("'{timeout}' is not a duration; write 30s, 9m, 1h or 1h30m"),
        )
    })?;
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: WaitData = client.call(&Request::Wait {
        dir,
        agents,
        timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
    })?;
    let json = serde_json::to_value(&data).unwrap_or_default();
    if data.timed_out {
        return Ok(Done {
            json,
            text: format!(
                "no report in {}; nothing failed (exit {WAIT_TIMED_OUT})\n",
                humanize(timeout.as_millis())
            ),
            exit: WAIT_TIMED_OUT,
        });
    }
    Ok(Done::new(json, report_lines(ctx, &data.reports)))
}

fn humanize(ms: u128) -> String {
    match ms / 1000 {
        seconds @ 0..120 => format!("{seconds}s"),
        seconds @ 120..7200 => format!("{}m", seconds / 60),
        seconds => format!("{}h", seconds / 3600),
    }
}

pub fn reports(ctx: &Ctx, agent: Option<String>) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: ReportsData = client.call(&Request::Reports { dir, agent })?;
    let text = reports_text(ctx, &data.reports, pondlet_core::now_ms());
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        text,
    ))
}

/// What `reports` prints, ages counted at `now_ms` (the golden frames draw
/// the example mod's panel with it).
pub fn reports_text(ctx: &Ctx, reports: &[ReportView], now_ms: u64) -> String {
    if reports.is_empty() {
        return crate::output::fit_lines(
            "no reports yet; agents hand them up with `pondlet report`\n",
            ctx.width,
        );
    }
    let mut table = Table::new(&["ID", "FROM", "TO", "STATUS", "AGE", "REPORT"]);
    for report in reports {
        table.row(vec![
            (report.id.to_string(), Paint::Dim),
            (report.from.clone(), Paint::Bold),
            (report.to.clone(), Paint::Plain),
            (
                if report.blocked {
                    format!("{} ◆", report.status)
                } else {
                    report.status.clone()
                },
                Paint::Dim,
            ),
            (
                crate::output::ago_at(Some(report.at_ms), now_ms),
                Paint::Dim,
            ),
            (
                escape_for_terminal(&report.text.replace('\n', " ")),
                Paint::Plain,
            ),
        ]);
    }
    table.render(ctx.style, ctx.width)
}

pub fn peek(ctx: &Ctx, agent: &str, lines: Option<usize>) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: PeekData = client.call(&Request::Peek {
        dir,
        agent: agent.to_owned(),
        lines,
    })?;
    let mut text = String::new();
    for line in &data.lines {
        text.push_str(&escape_for_terminal(line));
        text.push('\n');
    }
    if data.lines.is_empty() {
        text.push_str(&format!("({agent}'s screen is empty)\n"));
    }
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        text,
    ))
}

fn run_text(ctx: &Ctx, run: &RunView) -> String {
    let state = match run.state.as_str() {
        "running" if run.consulting => {
            ctx.paint(Paint::Green, "running (the conductor is thinking)")
        }
        "running" => ctx.paint(Paint::Green, "running"),
        "finished" => ctx.paint(Paint::Cyan, "finished"),
        other => ctx.paint(Paint::BoldYellow, other),
    };
    let mut lines = vec![format!(
        "{}  {}  {state}",
        ctx.paint(Paint::Bold, &run.id),
        run.workflow
    )];
    // Wrapped at words under the value's column when wider than the width.
    let field = |name: &str, value: String| {
        crate::output::field(ctx.style, name, &value, Paint::Plain, ctx.width)
    };
    lines.push(field(
        "task",
        // `  task      ` is 12 cells.
        crate::output::truncate_words(
            &escape_for_terminal(&run.task.replace('\n', " ")),
            ctx.width.saturating_sub(12),
        ),
    ));
    lines.push(field(
        "route",
        format!("enters at {}, finishes at {}", run.enter, run.finish),
    ));
    lines.push(field(
        "rounds",
        match run.max_rounds {
            Some(max) => format!("{} of {max}", run.rounds),
            None => format!("{} (no limit)", run.rounds),
        },
    ));
    if let Some(left) = run.time_left_ms {
        lines.push(field("time left", humanize(u128::from(left))));
    }
    let started = local(run.started_at_ms);
    lines.push(field(
        "started",
        format!(
            "{} {} ({} ago) by {}",
            started.date_time(),
            started.zone(),
            ago(Some(run.started_at_ms)),
            run.by
        ),
    ));
    if let Some(holder) = &run.holder {
        lines.push(field("holder", format!("{holder} (typed into last)")));
    }
    if !run.waiting.is_empty() {
        lines.push(field(
            "waiting",
            format!("mail for {}", run.waiting.join(", ")),
        ));
    }
    if run.waiting_on_you {
        let question = match &run.question {
            Some(question) => format!("waiting on you: {}", escape_for_terminal(question)),
            None => "waiting on you: a report went to you and no wire routes it.".to_owned(),
        };
        lines.push(crate::output::field(
            ctx.style,
            "you",
            &question,
            Paint::BoldYellow,
            ctx.width,
        ));
        lines.push(field(
            "",
            "Your next `pondlet send` (to an agent or a channel) resumes it.".to_owned(),
        ));
    }
    // *(wp23)* The loop guard held a message and the top agent decides.
    if let Some(top) = &run.waiting_on {
        let question = run
            .question
            .as_deref()
            .unwrap_or("the loop guard held a message");
        lines.push(crate::output::field(
            ctx.style,
            "held",
            &format!("waits on {top}: {}", escape_for_terminal(question)),
            Paint::BoldYellow,
            ctx.width,
        ));
        lines.push(field(
            "",
            "It goes to you if the top agent does not step in. You may step in too: `pondlet \
             run let-through`, a `pondlet send`, or `pondlet run stop`."
                .to_owned(),
        ));
    }
    if let Some(reason) = &run.reason {
        lines.push(field("ended", escape_for_terminal(reason)));
    }
    if let Some(ended) = run.ended_at_ms {
        let at = local(ended);
        lines.push(field("at", format!("{} {}", at.date_time(), at.zone())));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    // Every line within the width, as the tables keep to it.
    crate::output::fit_lines(&out, ctx.width)
}

pub fn run_start(ctx: &Ctx, workflow: &str, task: &str) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let run: RunView = client.call(&Request::RunStart {
        dir,
        workflow: workflow.to_owned(),
        task: task.to_owned(),
    })?;
    let text = crate::output::fit_lines(
        &format!(
            "started {}; the task is posted at {}\n{}",
            run.id,
            run.enter,
            run_text(ctx, &run)
        ),
        ctx.width,
    );
    Ok(Done::new(
        serde_json::to_value(&run).unwrap_or_default(),
        text,
    ))
}

/// *(step 5)* The run's line for `ls`: there is one when it waits on you,
/// *(wp23)* or on its top agent (the loop guard held a message).
pub fn run_brief(ctx: &Ctx, run: &RunView) -> String {
    let who = match (&run.waiting_on, run.waiting_on_you) {
        (_, true) => "you",
        (Some(top), false) => top.as_str(),
        (None, false) => return String::new(),
    };
    let question = run
        .question
        .as_deref()
        .unwrap_or("a report went to you and no wire routes it");
    // The question gets the room the prefix leaves, counted in cells (the
    // prefix's width depends on the run's id and state); it is cut after a
    // whole word, as the LAST column is.
    let prefix = format!("{} ({}) waits on {who}:", run.id, run.state);
    let question = escape_for_terminal(&question.replace('\n', " "));
    let room = ctx.width.saturating_sub(crate::output::width(&prefix) + 1);
    let first_word = question.split(' ').next().unwrap_or("");
    let painted = ctx.paint(Paint::BoldYellow, &prefix);
    if crate::output::width(first_word) < room {
        let line = format!(
            "{painted} {}",
            crate::output::truncate_words(&question, room)
        );
        return format!("{}\n", crate::output::fit_line(&line, ctx.width));
    }
    // Too narrow for even its first word beside the prefix: the question
    // goes on its own line below, indented, rather than cut to a fragment.
    format!(
        "{}\n  {}\n",
        crate::output::fit_line(&painted, ctx.width),
        crate::output::truncate_words(&question, ctx.width.saturating_sub(2))
    )
}

pub fn run_status(ctx: &Ctx, run: Option<String>) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let view: RunView = client.call(&Request::RunStatus { dir, run })?;
    Ok(Done::new(
        serde_json::to_value(&view).unwrap_or_default(),
        run_text(ctx, &view),
    ))
}

pub fn run_stop(ctx: &Ctx, run: Option<String>, reason: Option<String>) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let view: RunView = client.call(&Request::RunStop { dir, run, reason })?;
    Ok(Done::new(
        serde_json::to_value(&view).unwrap_or_default(),
        format!("stopped {}; the agents stay, idle\n", view.id),
    ))
}

/// *(wp23)* `run let-through`: the held run goes on.
pub fn run_let_through(ctx: &Ctx, run: Option<String>) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let view: RunView = client.call(&Request::RunLetThrough { dir, run })?;
    Ok(Done::new(
        serde_json::to_value(&view).unwrap_or_default(),
        format!(
            "{} goes on; the held message is typed once more (a round)\n",
            view.id
        ),
    ))
}

/// One run-log record as a line of the trail.
pub fn trail_line(record: &RunRecord) -> (u64, String, String) {
    let one = |text: &str| escape_for_terminal(&text.replace('\n', " "));
    match record {
        RunRecord::Started {
            at_ms,
            workflow,
            task,
            by,
            ..
        } => (
            *at_ms,
            "started".into(),
            format!("{workflow} by {by}: {}", one(task)),
        ),
        RunRecord::Posted {
            at_ms,
            to,
            from,
            text,
        } => (
            *at_ms,
            "posted".into(),
            format!("{} → {to}: {}", from.as_deref().unwrap_or("?"), one(text)),
        ),
        RunRecord::Delivered { at_ms, agent, from } => (
            *at_ms,
            "typed".into(),
            format!("into {agent} (from {})", from.as_deref().unwrap_or("?")),
        ),
        RunRecord::Reported { at_ms, agent, text } => {
            (*at_ms, "reported".into(), format!("{agent}: {}", one(text)))
        }
        RunRecord::WireFired { at_ms, from, to } => {
            (*at_ms, "wire".into(), format!("{from} → {to} fired"))
        }
        RunRecord::WireSkipped {
            at_ms,
            from,
            to,
            reason,
        } => (
            *at_ms,
            "wire".into(),
            format!("{from} → {to} did not fire: {reason}"),
        ),
        RunRecord::Round { at_ms, round } => (*at_ms, "round".into(), format!("{round}")),
        RunRecord::ToUser { at_ms, agent, text } => (
            *at_ms,
            "to you".into(),
            format!("{agent}'s report, no wire routes it: {}", one(text)),
        ),
        RunRecord::BrainAsked {
            at_ms,
            call,
            attempt,
            trigger,
            prompt,
        } => (
            *at_ms,
            "brain".into(),
            format!(
                "asked (call {call}{}, {trigger}; {} bytes on stdin)",
                if *attempt > 1 { ", again" } else { "" },
                prompt.len()
            ),
        ),
        RunRecord::BrainReplied {
            at_ms,
            call,
            reply,
            ok,
            error,
            took_ms,
            ..
        } => (
            *at_ms,
            "brain".into(),
            if *ok {
                format!(
                    "answered call {call} in {:.1} s: {}",
                    *took_ms as f64 / 1000.0,
                    truncate(&one(reply), 160)
                )
            } else {
                format!(
                    "call {call} unusable after {:.1} s: {}; it said: {}",
                    *took_ms as f64 / 1000.0,
                    one(error.as_deref().unwrap_or("?")),
                    truncate(&one(reply), 120)
                )
            },
        ),
        RunRecord::Conducted {
            at_ms,
            action,
            outcome,
            ..
        } => (
            *at_ms,
            "conductor".into(),
            format!("{} → {}", truncate(&one(action), 160), one(outcome)),
        ),
        RunRecord::Asked {
            at_ms,
            question,
            blocked,
        } => (
            *at_ms,
            if *blocked { "blocked" } else { "asks you" }.into(),
            one(question),
        ),
        RunRecord::Held {
            at_ms,
            from,
            to,
            on,
            why,
            ..
        } => (
            *at_ms,
            "held".into(),
            format!("{from} → {to} looped; waits on {on}: {}", one(why)),
        ),
        RunRecord::Resumed { at_ms, by, how } => (
            *at_ms,
            "resumed".into(),
            format!(
                "{by} {}; the run goes on",
                how.as_deref().unwrap_or("answered")
            ),
        ),
        RunRecord::Ended {
            at_ms,
            outcome,
            reason,
        } => (
            *at_ms,
            "ended".into(),
            format!(
                "{outcome}{}",
                reason
                    .as_deref()
                    .map(|reason| format!(": {}", one(reason)))
                    .unwrap_or_default()
            ),
        ),
    }
}

pub fn run_log(ctx: &Ctx, run: Option<String>) -> Result<Done, CliError> {
    let dir = Some(ctx.dir_string()?);
    let mut client = ctx.client()?;
    let data: RunLogData = client.call(&Request::RunLog { dir, run })?;
    // *(step 5)* Times are the local wall clock; the zone is said once.
    let zone = local(data.run.started_at_ms).zone();
    let mut text = format!(
        "{}  {}  {}  {}\n",
        ctx.paint(Paint::Bold, &data.run.id),
        data.run.workflow,
        data.run.state,
        ctx.paint(Paint::Dim, &format!("(times are local, {zone})"))
    );
    for record in &data.records {
        let (at, kind, what) = trail_line(record);
        let clock = local(at).clock();
        let line = format!("{} {:<9} {what}", ctx.paint(Paint::Dim, &clock), kind);
        text.push_str(&line);
        text.push('\n');
    }
    Ok(Done::new(
        serde_json::to_value(&data).unwrap_or_default(),
        text,
    ))
}
