//! `pondlet page [--port N] [--no-open]`, `pondlet page status`, `pondlet
//! page stop` (design 6.6).
//!
//! `page` asks the daemon - starting one if none runs, as any user command
//! does - to serve the page, and prints the address with a fresh one-time
//! key. It is idempotent like `serve start`: a page already served stays
//! where it is and only gets a new key. A daemon serving the page does not
//! idle out until `page stop` or `serve stop`.

use pondlet_core::APP;
use serde_json::json;

use crate::app::{CliError, Ctx, Done};
use crate::client::{Client, ClientError};
use crate::output::Paint;
use crate::protocol::{PageInfo, Request};

fn addresses(info: &PageInfo) -> String {
    match info.addresses.as_slice() {
        [] => "-".to_owned(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} and {}", rest.join(" and ")),
    }
}

pub fn page(ctx: &Ctx, port: Option<u16>, no_open: bool) -> Result<Done, CliError> {
    let dir = ctx.dir_string()?;
    let mut client = ctx.client()?;
    let info: PageInfo = client.call(&Request::PageStart {
        port,
        dir: Some(dir),
    })?;
    let sign_in = info.sign_in.clone().unwrap_or_default();
    let url = info.url.clone().unwrap_or_default();
    let opened = if no_open || ctx.json {
        None
    } else {
        Some(super::open::open(&ctx.config_dir, &sign_in))
    };
    let mut text = format!(
        "{} {url}\n",
        ctx.paint(
            Paint::Green,
            if info.started {
                "serving the page at"
            } else {
                "the page is at"
            }
        )
    );
    text.push_str(&format!("  sign in    {sign_in}\n"));
    text.push_str(&format!(
        "             once, within {} s; `{APP} page` prints a new address\n",
        super::KEY_LIFETIME.as_secs()
    ));
    match &opened {
        Some(Ok(())) => text.push_str("  browser    opened\n"),
        Some(Err(why)) => text.push_str(&format!(
            "  browser    could not open one ({why}); open the sign-in address yourself\n"
        )),
        None => {}
    }
    text.push_str(&format!(
        "  listening  {} (this machine only)\n",
        addresses(&info)
    ));
    text.push_str(&format!("next:\n  {APP} page stop\n"));
    Ok(Done::new(
        json!({
            "status": if info.started { "started" } else { "already-serving" },
            "page": info,
            "opened": matches!(opened, Some(Ok(()))),
        }),
        text,
    ))
}

fn connect(ctx: &Ctx) -> Result<Option<Client>, CliError> {
    match Client::connect(&ctx.endpoint()?, ctx.token.as_deref()) {
        Ok(client) => Ok(Some(client)),
        Err(ClientError::NotRunning) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Exit 0 when the page is served, 3 when it is not (as `serve status`).
pub fn status(ctx: &Ctx) -> Result<Done, CliError> {
    let Some(mut client) = connect(ctx)? else {
        return Ok(Done {
            json: json!({ "serving": false, "daemon": "not-running" }),
            text: format!("not served: the daemon is not running\nnext:\n  {APP} page\n"),
            exit: 3,
        });
    };
    let info: PageInfo = client.call(&Request::PageStatus)?;
    if !info.serving {
        return Ok(Done {
            json: serde_json::to_value(&info).unwrap_or_default(),
            text: format!("not served\nnext:\n  {APP} page\n"),
            exit: 3,
        });
    }
    let text = format!(
        "{} {}\n  listening  {}\n  signed in  {} browser(s); {} page(s) open\n  since      {} ago\nnext:\n  {APP} page          a new sign-in address\n  {APP} page stop\n",
        ctx.paint(Paint::Green, "served at"),
        info.url.clone().unwrap_or_default(),
        addresses(&info),
        info.sessions,
        info.clients,
        crate::output::ago(info.since_ms),
    );
    Ok(Done::new(
        serde_json::to_value(&info).unwrap_or_default(),
        text,
    ))
}

/// Never starts a daemon: with none, there is no page to stop.
pub fn stop(ctx: &Ctx) -> Result<Done, CliError> {
    let Some(mut client) = connect(ctx)? else {
        return Ok(Done::new(
            json!({ "stopped": false, "daemon": "not-running" }),
            "not served (the daemon is not running)\n",
        ));
    };
    let info: PageInfo = client.call(&Request::PageStop)?;
    let text = if info.stopped {
        format!(
            "stopped the page; {} page(s) closed, every sign-in ended, port {} free\n",
            info.clients,
            info.port.map_or("-".to_owned(), |port| port.to_string())
        )
    } else {
        "not served\n".to_owned()
    };
    Ok(Done::new(
        serde_json::to_value(&info).unwrap_or_default(),
        text,
    ))
}
