//! Who may use the page, and what each request gets (design 6.6 *(step
//! 7)*).
//!
//! - **`Host`** must be exactly `127.0.0.1:<port>`, `localhost:<port>` or
//!   `[::1]:<port>`, else 403: a DNS name that resolves to loopback (DNS
//!   rebinding) never reaches anything.
//! - **Signing in.** `pondlet page` prints the address with a one-time key in
//!   its fragment (`#k=…`), which a browser never sends. The sign-in page
//!   (the only thing served without a session, with its script and
//!   stylesheet) reads it and posts it to `/session`; a key that matches,
//!   unused and within [`super::KEY_LIFETIME`], is spent and traded for a
//!   session cookie (`HttpOnly; SameSite=Strict; Path=/`) holding an opaque
//!   id, and *(review)* a second secret in the answer's body, which the page
//!   keeps in its origin's storage. Sessions live in the daemon's memory:
//!   `page stop` and the daemon's stop end them.
//! - *(review)* **The cookie is not enough.** A browser sends the cookie to
//!   every port of `127.0.0.1`, so another server there can hold it. With
//!   the cookie alone a client gets the page's files and the `/session`
//!   probe; the WebSocket's hello must also say the session's secret, or the
//!   socket is refused and closed. Several cookies of the name may arrive
//!   (one set from another port can stand in front): any live one counts.
//! - *(review)* **Budgets.** A connection is unproven until a request on it
//!   carries a live session cookie ([`super::MAX_UNPROVEN`] of them, apart
//!   from the signed-in [`super::MAX_CONNECTIONS`]); an answer to a request
//!   without one closes the connection (no keep-alive).
//! - **`Origin`** is required, and must be the page's own (`http://` and the
//!   `Host` it came to), on the WebSocket upgrade and on every request that
//!   is not GET or HEAD; a missing or foreign one is 403. There is no CORS:
//!   no response carries an `Access-Control-*` header.
//! - Without a session, every other path is 401 with an empty body.
//! - Every response carries the security headers ([`secure`]): a CSP with no
//!   inline script or style and nothing from another origin, `nosniff`, no
//!   referrer, no framing.

use std::net::TcpStream;
use std::sync::Arc;

use super::http::{self, ReadError, Request, Response};
use super::{Shared, assets, cookie_name, ws};

/// The security headers, on every response. `host` (already checked)
/// names the WebSocket the page may connect to.
pub fn secure(response: Response, host: Option<&str>) -> Response {
    let connect = match host {
        Some(host) => format!("'self' ws://{host}"),
        None => "'self'".to_owned(),
    };
    response
        .header(
            "Content-Security-Policy",
            format!(
                "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; \
                 connect-src {connect}; object-src 'none'; base-uri 'none'; form-action 'none'; \
                 frame-ancestors 'none'"
            ),
        )
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("X-Frame-Options", "DENY")
        .header("Cross-Origin-Opener-Policy", "same-origin")
        .header("Cross-Origin-Resource-Policy", "same-origin")
}

/// Whether `host` is one of the names the page listens under, with its
/// port. Compared exactly: no other spelling, no trailing dot.
pub fn host_ok(host: &str, port: u16) -> bool {
    [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
    .iter()
    .any(|allowed| allowed.eq_ignore_ascii_case(host))
}

/// Whether the request's `Origin` is the page's own.
fn origin_ok(request: &Request, host: &str) -> bool {
    request
        .header("origin")
        .is_some_and(|origin| origin.eq_ignore_ascii_case(&format!("http://{host}")))
}

/// A response with nothing in it but its status and the security headers.
fn bare(status: u16, host: Option<&str>) -> Response {
    secure(Response::new(status), host).header("Cache-Control", "no-store")
}

/// What to do with the connection after a response.
enum Next {
    KeepAlive,
    Close,
    /// It is a WebSocket now, served to its end.
    Done,
}

/// Serves one connection: requests until it closes, is idle too long, or
/// becomes a page's WebSocket.
pub(super) fn serve_conn(shared: &Arc<Shared>, mut stream: TcpStream, id: u64) {
    let _ = stream.set_nodelay(true);
    let mut buffer = Vec::new();
    let mut first = true;
    loop {
        let idle = if first {
            http::FIRST_REQUEST
        } else {
            http::KEEP_ALIVE
        };
        let request = match http::read_request(&mut stream, &mut buffer, idle) {
            Ok(request) => request,
            Err(ReadError::Closed | ReadError::Timeout) => return,
            Err(error) => {
                let status = match error {
                    ReadError::HeadTooLarge => 431,
                    ReadError::BodyTooLarge => 413,
                    _ => 400,
                };
                let _ = http::write_response(&mut stream, &bare(status, None), false, false);
                return;
            }
        };
        first = false;
        shared.headed(id);
        if shared.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        match route(shared, &mut stream, &request, id) {
            Next::KeepAlive if request.keep_alive() => {}
            Next::KeepAlive | Next::Close | Next::Done => return,
        }
    }
}

fn respond(stream: &mut TcpStream, request: &Request, response: &Response, keep: bool) -> Next {
    let keep = keep && request.keep_alive();
    match http::write_response(stream, response, request.method == "HEAD", keep) {
        Ok(()) if keep => Next::KeepAlive,
        _ => Next::Close,
    }
}

fn route(shared: &Arc<Shared>, stream: &mut TcpStream, request: &Request, id: u64) -> Next {
    // `Host` first: a rebinding name gets nothing, not even the sign-in.
    let host = request.header("host").unwrap_or("").to_owned();
    if !host_ok(&host, shared.port) {
        shared.refused(&format!(
            "page: refused a request for host '{}' (only loopback names are served)",
            cut(&host)
        ));
        return respond(stream, request, &bare(403, None), false);
    }
    let host_name = host.as_str();
    let host = Some(host_name);
    let safe = matches!(request.method.as_str(), "GET" | "HEAD");
    if !safe && !origin_ok(request, host_name) {
        shared.refused(&format!(
            "page: refused a {} {} from origin '{}'",
            request.method,
            cut(&request.path),
            cut(request.header("origin").unwrap_or("(none)"))
        ));
        return respond(stream, request, &bare(403, host), false);
    }
    let sessions = shared.live_sessions(&request.cookies(&cookie_name()));
    let signed_in = !sessions.is_empty();
    if signed_in && !shared.prove(id) {
        // As many signed-in connections as the page takes are open.
        return respond(stream, request, &bare(503, host), false);
    }
    // Only a signed-in browser's connection is kept for its next request.
    let keep = signed_in;
    match request.path.as_str() {
        "/session" => match request.method.as_str() {
            // Whether this browser is signed in: the page asks when its
            // WebSocket fails, to tell "signed out" from "daemon gone".
            "GET" | "HEAD" => respond(
                stream,
                request,
                &bare(if signed_in { 204 } else { 401 }, host),
                keep,
            ),
            "POST" => sign_in(shared, stream, request, host),
            _ => respond(
                stream,
                request,
                &bare(405, host).header("Allow", "GET, HEAD, POST"),
                keep,
            ),
        },
        "/ws" => {
            if !signed_in {
                return respond(stream, request, &bare(401, host), false);
            }
            if !safe {
                return respond(
                    stream,
                    request,
                    &bare(405, host).header("Allow", "GET"),
                    keep,
                );
            }
            upgrade(shared, stream, request, host_name, id, sessions)
        }
        path => {
            if !safe {
                // A form posted at the page (with the page's own origin,
                // or it was refused above): nothing here takes one.
                let status = if signed_in { 405 } else { 401 };
                let response = bare(status, host).header("Allow", "GET, HEAD");
                return respond(stream, request, &response, keep);
            }
            let asset = if path == "/" {
                Some(if signed_in {
                    assets::index()
                } else {
                    assets::sign_in_page()
                })
            } else {
                assets::find(path).filter(|asset| signed_in || asset.public)
            };
            match asset {
                Some(asset) => serve_asset(stream, request, asset, host, keep),
                None => respond(
                    stream,
                    request,
                    &bare(if signed_in { 404 } else { 401 }, host),
                    keep,
                ),
            }
        }
    }
}

/// An asset, with its validator: a reload costs a conditional request and
/// a 304.
fn serve_asset(
    stream: &mut TcpStream,
    request: &Request,
    asset: &assets::Asset,
    host: Option<&str>,
    keep: bool,
) -> Next {
    let etag = asset.etag();
    let matches = request.header("if-none-match").is_some_and(|wanted| {
        wanted
            .split(',')
            .any(|tag| tag.trim() == etag || tag.trim() == "*")
    });
    let base = secure(Response::new(if matches { 304 } else { 200 }), host)
        .header("ETag", etag.to_owned())
        // Always revalidate, never refetch the unchanged.
        .header("Cache-Control", "no-cache")
        // `/` is the sign-in page or the page, by the cookie.
        .header("Vary", "Cookie");
    let response = if matches {
        base
    } else {
        base.header("Content-Type", asset.content_type)
            .body(asset.bytes.to_vec())
    };
    respond(stream, request, &response, keep)
}

fn sign_in(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    host: Option<&str>,
) -> Next {
    let offered = String::from_utf8_lossy(&request.body).trim().to_owned();
    let offered = offered.strip_prefix("k=").unwrap_or(&offered);
    match shared.redeem(offered) {
        Some((session, secret)) => {
            shared.host.log("page: a browser signed in");
            // The file that opened the browser holds the key: spent now
            // (unless a newer `pondlet page` wrote it for a newer key).
            super::open::remove_open_file(&shared.host.config_dir(), Some(offered));
            let cookie = format!(
                "{}={session}; HttpOnly; SameSite=Strict; Path=/",
                cookie_name()
            );
            // *(review)* The secret travels in the body, never in a cookie:
            // the page keeps it in its origin's storage, which another
            // port's server cannot read, and says it in its hello.
            let response = bare(200, host)
                .header("Set-Cookie", cookie)
                .header("Content-Type", "text/plain; charset=utf-8")
                .body(secret.into_bytes());
            respond(stream, request, &response, false)
        }
        None => {
            shared.refused("page: refused a sign-in (the key is unknown, used or expired)");
            respond(stream, request, &bare(401, host), false)
        }
    }
}

fn upgrade(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    host: &str,
    id: u64,
    sessions: Vec<String>,
) -> Next {
    if !origin_ok(request, host) {
        shared.refused(&format!(
            "page: refused a WebSocket from origin '{}'",
            cut(request.header("origin").unwrap_or("(none)"))
        ));
        return respond(stream, request, &bare(403, Some(host)), false);
    }
    if !request.has_token("upgrade", "websocket") || !request.has_token("connection", "upgrade") {
        return respond(
            stream,
            request,
            &bare(426, Some(host)).header("Upgrade", "websocket"),
            false,
        );
    }
    if request.header("sec-websocket-version") != Some("13") {
        return respond(
            stream,
            request,
            &bare(426, Some(host)).header("Sec-WebSocket-Version", "13"),
            false,
        );
    }
    let Some(key) = request
        .header("sec-websocket-key")
        .filter(|key| ws::key_ok(key))
    else {
        return respond(stream, request, &bare(400, Some(host)), false);
    };
    // Pages that said a good hello; one that has not yet is let go after
    // `client::HELLO_WAIT` and is checked again at its hello.
    let open = super::lock(&shared.clients)
        .values()
        .filter(|page| page.session.is_some())
        .count();
    if open >= super::MAX_CLIENTS {
        return respond(stream, request, &bare(503, Some(host)), false);
    }
    let response = secure(Response::new(101), Some(host))
        .header("Upgrade", "websocket")
        .header("Connection", "Upgrade")
        .header("Sec-WebSocket-Accept", ws::accept(key));
    if http::write_response(stream, &response, false, true).is_err() {
        return Next::Close;
    }
    let Ok(stream) = stream.try_clone() else {
        return Next::Close;
    };
    super::client::serve(shared, stream, id, sessions);
    Next::Done
}

/// A value from a request, cut short for the log.
fn cut(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|character| !character.is_control())
        .take(80)
        .collect();
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_loopback_names_with_the_port() {
        assert!(host_ok("127.0.0.1:4242", 4242));
        assert!(host_ok("localhost:4242", 4242));
        assert!(host_ok("LOCALHOST:4242", 4242));
        assert!(host_ok("[::1]:4242", 4242));
        for bad in [
            "127.0.0.1",
            "127.0.0.1:4243",
            "localhost.:4242",
            "evil.example:4242",
            "127.0.0.1.nip.io:4242",
            "0.0.0.0:4242",
            "[::ffff:127.0.0.1]:4242",
            "",
        ] {
            assert!(!host_ok(bad, 4242), "{bad}");
        }
    }
}
