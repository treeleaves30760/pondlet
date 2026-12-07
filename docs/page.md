---
title: "The page: pondlet in a browser tab"
---

# The page

`pondlet page` shows the team in a browser tab on this machine: the TUI's twin, with the same
[layouts](layouts.md), panels, words and keys. It is for the person at this computer who would
rather look at a browser than a terminal. It is not remote access: it listens on this machine
only.

## Starting it

```console
$ pondlet page --no-open
serving the page at http://127.0.0.1:55666/
  sign in    http://127.0.0.1:55666/#k=bf7579509d9b841b876a6b201520e93fc9674384d5fbba578c8b1883da9b4533
             once, within 60 s; `pondlet page` prints a new address
  listening  127.0.0.1:55666 and [::1]:55666 (this machine only)
next:
  pondlet page stop
```

Without `--no-open` it also opens the address in your browser. The daemon serves the page
itself (starting if needed) and does not stop by itself while it does. The port is chosen by the
system and kept for the daemon's life; `--port N` fixes one. Running `pondlet page` again, while
it is served, prints a fresh sign-in address for the same page.

```console
$ pondlet page status
$ pondlet page stop
```

`page status` exits 0 when the page is served and 3 when not. `page stop` closes every open
page, ends every sign-in and frees the port; so does `pondlet serve stop`.

`listening` names only the addresses the page really accepts on. Where `[::1]` cannot be bound
on that port (no IPv6, or another program has it), the page is served on `127.0.0.1` alone, the
daemon's log says why, and `listening` shows one address.

## Signing in

The page has your scope - it can do everything you can - so it is guarded like a credential:

1. The address carries a **one-time key** after `#k=`. A fragment is never sent in a request
   line or a `Referer`. The key is 32 random bytes from the operating system, good once and for
   60 seconds; at most 8 are outstanding. If the system's random source fails, `pondlet page`
   fails and says so; no key is made up from anything else.
2. The page trades the key for a **session**: a cookie (`HttpOnly`, `SameSite=Strict`, path
   `/`) and a **second secret** in the answer's body (`POST /session` answers `200` with it as
   text). The page keeps the secret in the browser's storage for its own origin
   (`localStorage`, so a reload and a second tab keep working) and says it in its WebSocket's
   first message; it is never in a cookie. Sessions live in the daemon's memory, at most 32 (a
   33rd pushes out the oldest and closes its open pages), and end with `page stop` or the
   daemon. When the page learns it is signed out, it forgets the secret.

   A sign-in address works whenever it is opened, in any tab: a new tab, the tab that says
   "Signed out" (pasting it there changes only the address's fragment, and the page notices),
   or a tab that is signed in. The page takes the key out of the address and the history at
   once and trades it once, by the same `POST /session`, even while the browser holds a live
   cookie (say, one whose secret the browser lost). A good key makes the tab live with the new
   session; a used, expired or malformed one is said in the flash line, and a working tab goes on
   working.
3. When `pondlet page` opens your browser, it does so through a small redirect file in
   `<config>/run/`, so the key is never on a command line another user could list. The file is
   readable only by you: mode 0600 on Unix; on Windows it is created with a protected access
   list that grants your account alone, whatever the folder would give it (a config directory
   on `D:\`, say). It never outlives its key: it is deleted at sign-in, when the key expires
   (60 s, also when the browser was already signed in and never used the key), and at
   `page stop`.

Why two secrets: a browser sends a cookie for `127.0.0.1` to **every** port of `127.0.0.1`
(cookies are not kept apart by port), so any server on another loopback port that your browser
visits - a dev server, a server an agent started, another person's - receives the session
cookie. Browser storage is kept apart by port, so the secret reaches only the page's own
scripts. With the cookie alone a client gets the page's static files and the `/session` probe,
and its WebSocket is refused at the first message.

Without a session, `/` is the sign-in page and only its own files are served (`signin.js`, the
`proto.js` it trades the key with, `style.css`, the icon); everything else answers 401, and the
connection is closed after each answer.

## What it refuses

| What | Answer |
|---|---|
| any address but loopback | it listens on `127.0.0.1` (and `[::1]`) only; there is no flag to listen elsewhere |
| a `Host` header other than `127.0.0.1:<port>`, `localhost:<port>` or `[::1]:<port>` (a DNS name that points at loopback: rebinding) | 403, logged, nothing served |
| a request without the session cookie | 401 (the sign-in page aside), and the connection closed |
| a WebSocket upgrade, or any method but GET and HEAD, whose `Origin` is not `http://<Host>` (missing and `null` included) | 403, logged |
| a WebSocket whose first message does not carry the session's secret (the cookie alone), or carries another session's | refused (`unknown-credential`), closed 1008, logged |
| a WebSocket that says nothing for 10 s | closed |
| a sign-in with a wrong or used key | 401, logged |
| many connections without a session (held open, half-written or reopened) | they share 16 places; a new one lets the oldest that has not sent a whole request go. Connections that showed a live session have 64 places of their own, so a signed-in browser is never kept out by them |
| a 17th open page, or a 65th connection that showed a live session | the page's WebSocket upgrade or request is answered 503, or a page that got its socket is refused with `exists` ("16 pages are open; close one"); close a tab |
| a flood of refused requests | the first 20 refusals a minute are logged, then one line saying the rest are counted; the count is logged at the next refusal after the minute, or at `page stop` |
| being put in a frame | `X-Frame-Options: DENY` and `frame-ancestors 'none'` |
| scripts, styles or anything from another origin | `Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self' ws://<Host>; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'` |
| an agent's or a mod's credential on its socket | refused (`unknown-credential`) and the socket closed: the page is only ever the signed-in user |
| cross-origin reads | no CORS headers at all; `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer` |

Checked against a running page with `curl` (port from the example above):

```console
$ curl -s -o /dev/null -w "%{http_code}\n" http://127.0.0.1:55666/app.js
401
$ curl -s -o /dev/null -w "%{http_code}\n" -H "Host: evil.example:55666" http://127.0.0.1:55666/
403
$ curl -s -o /dev/null -w "%{http_code}\n" -X POST -H "Origin: http://evil.example" --data 00 http://127.0.0.1:55666/session
403
$ curl -s -o /dev/null -w "%{http_code}\n" -X POST -H "Origin: http://127.0.0.1:55666" --data 00 http://127.0.0.1:55666/session
401
```

A good key answers `200`, with the cookie in `Set-Cookie` and the secret as the body.

Everything an agent or a mod wrote is inserted into the page as text, never as markup.

What another person or program on this machine can do:

- **Without your session cookie** (another user who finds the port): the sign-in page and its
  files, and nothing else.
- **With your session cookie** - which your browser hands to any server on any port of
  `127.0.0.1` it visits: another user's, a dev server, a server an agent started. Such a server
  can fetch the page's static files (`app.js` and the rest: code, no data), ask `/session`
  whether the cookie is signed in, and open WebSockets that are refused at their first message.
  It can also **sign your browser out**: a server on another port can set a cookie of the same
  name, which replaces yours; the page then says "Signed out" and `pondlet page` signs you in
  again. A cookie it sets *beside* yours (a narrower path) does not sign you out: any live
  session cookie counts. And it can hold the 64 places kept for signed-in connections, so the
  page does not load while it does. It cannot read anything from the daemon or do anything as
  you.
- Someone who can act as your OS account can do what you can anyway
  ([security.md](security.md)).

## What is on it

The page draws the active layout (or, for that tab, the one you pick with `L` or the layout
button) with the same panels as the TUI: the tree, terminals, inbox and reports, runs, the
board, the daemon's log, and mods' panels. It learns of every change by push over one WebSocket
that speaks the [daemon's protocol](ipc.md#the-pages-websocket-step-7); an open page that nothing
happens to costs the daemon nothing. The page draws a terminal's `@root` as the TUI does, and a
panel whose mod is not installed says so, with the command that installs it.

- **Layouts and templates:** `L` (or the layout button) opens the chooser: your layouts and the
  built-in ones, then the [layout templates](layouts.md#templates) in a group of their own,
  marked `template`. Choosing a template draws it in this browser tab without copying anything,
  as `pondlet tui --layout <template>` does; it is not in the cycle. **add to my layouts** does
  what `pondlet layout apply <template>` does: it copies the template into your layouts and makes
  it the active layout, so the TUI (at once, if it is open) and every page have it too.

- **Keys:** the TUI's keys where a browser leaves them free (`?` lists them), and every action is
  also a button. Destructive actions ask first. Every control is reachable with the keyboard. The
  page takes a key only when you pressed it outside a terminal: while you type into a terminal
  (or are attached to one) every key is its program's, and nothing on the page - a mod's output
  is text - can press one.
- **Terminals** are drawn in colour from the daemon's own screen model. Click one to type into it
  (as `send --raw`); Ctrl-] gives the keys back to the page. A terminal is shown at its own size,
  scaled to its box: down to fit (not below 60 %, scrolled past that) and up to fill it, to at
  most 19.5 px text ([Sizes](#sizes)); the page never resizes it by itself. "fit" resizes the
  agent's terminal to the box, and the page shows it at the new size at once, its text kept,
  whether or not the program draws itself again.
- **Splits** can be dragged (or moved with the arrow keys on the gutter). That changes the
  arrangement in this browser tab only; "Save this arrangement as…" writes it to your layouts
  folder.
- **Mod panels** show the mod's output as text: `markdown` modestly and without links, `json`
  pretty-printed, `ansi` in its colours (the daemon reads the escape sequences with the same
  screen model as a terminal's and sends styled rows; the page draws them with the terminal
  palette, never as markup). The panel's command is run as wide as the widest box showing it -
  on any page or TUI - so a table it prints fits (`COLUMNS`, [mods.md](mods.md#panels)).
- **Mod actions:** `M` lists the actions of your mods that apply to the selection (an agent, its
  team, the team's run), as the TUI's `M` does; a digit, Enter or a click runs one. It says
  `running <mod>/<action>…`, then the first line of what it printed, or why it failed. The keys
  you bound in `<config>/mods/keys.toml` ([tui.md](tui.md#keys-for-mod-actions)) run their
  actions here too. Like the TUI, the page does not ask first: an action is what its mod's
  manifest says, which you agreed to at install.
- **A lost connection** greys everything and says "Reconnecting. Nothing below is live", then
  retries with backoff from 0.5 s to 15 s and fetches everything again. If the session has ended
  (or the daemon refuses its secret), it says you are signed out, forgets the secret and stops;
  a sign-in address opened in that tab signs it in again.
- Light and dark follow the system's setting; it is usable from 360 px wide and honours reduced
  motion.

## Sizes

The page's sizes follow the window. Its root font size is the body text: 13.5 px in any window
up to 1600 px wide (a laptop, a phone, a tablet see the sizes they always did), then growing
with the width to 17 px from about 2470 px wide, so a 2560 or 3440 px monitor gets type it can
read from a normal distance. Everything else - spacing, rows, boxes, the terminals' text - is
counted from it; borders and focus rings stay 1-2 px. The root follows the browser's own text
size setting (the numbers above are for its default of 16 px).

| Window width (CSS px) | Root (body text) | Terminal text | Gap between boxes |
|---|---|---|---|
| up to 1600 | 13.5 px | 13 px on 17 px lines | 8 px |
| 1920 | 14.8 px | 14.2 px | 9 px |
| 2470 and wider | 17 px | 16.4 px on 21.4 px lines | 10 px |

- **Terminals** are drawn at that size, then scaled to their box (its size less the padding
  the style sheet gives it, measured, scroll bars or not, so the scale does not change when
  one appears): down to fit (not below 60 %,
  past that the box scrolls) and up to fill it, until the text is 19.5 px (1.5 times 13 px).
  The scale is shown beside the size (`120×32 · 125%`). "fit" still resizes the agent's
  terminal to the box instead, and the page never resizes one by itself.
- **Prose** - a message, a report, the board, a dialog's text - keeps a readable line of about
  75 characters however wide its box.
- **A narrow box in a wide window** stays compact: the tree drops AGE, then LAST, by its own
  width, as it does on a phone.
- **A mod's panel** is measured in its own font, over 100 characters, at every size: the
  columns the page tells the daemon (`mod-panel`'s `cols`) are the columns that fit.
- **Narrower than 110 terminal columns** the boxes stack, full width, in reading order. When
  they all fit the window's height they share it; when they do not (a phone), each takes most
  of the window and scrolling stops at the next one: every panel of the layout is there, one at
  a time.
- **At most 480 px wide** every button, tab and tree row is at least 40 px high, for a finger.

## Screenshots

`scripts/page-shots.mjs` takes the page's screenshots in every theme, window and view that
matters, and checks them. It needs Node 18 or later and a Chrome, Chromium or Edge; nothing to
install. It runs its own headless browser with a throwaway profile (never yours), signs in
with a one-time address, drives the page with real key presses and clicks, then closes that
browser and deletes the profile.

```console
$ pondlet page --no-open                 # copy the "sign in" address; it is good for 60 s
$ node scripts/page-shots.mjs --url "http://127.0.0.1:55666/#k=…" --out shots
```

It writes `<theme>-<window>-<view>.png` for the themes dark and light; the windows 360×740
(also at device scale 3, as a phone with touch), 768×1024, 1280×600, 1568×778, 1920×1080,
2560×1440 and 3440×1440; and the views: the sign-in page, the `overview` layout with an agent's
terminal, the `mods` layout, its second tab with one terminal in a large box (`scaled`, where
a terminal is drawn above 100 % from 1568 px wide), the same after clicking it, typing `work`,
Enter and Ctrl-] (`typed`; it types into the agent, so use it with stand-in agents), the
`dashboard` template, the layout chooser, `M`, `?`, the
message dialog with text typed (cancelled, never sent), and "Reconnecting" (produced by taking
that browser offline - no daemon is stopped; about one try in twenty misses that state, says
so in `report.json`'s `errors`, and is taken again with `--views reconnecting`); two more with
reduced motion. Its
`report.json` lists per shot what is clipped or runs past its box, anything past the window's
edge, text under 11 px, buttons under 40 px high at phone width, the root size, each terminal's
scale and whether a terminal drawn above the 60 % floor has a scroll bar (it must not), each
mod panel's columns as told against as measured, and the animations running.
`--themes`, `--windows`, `--views` pick a part; `--web crates/pondlet/web` takes the style sheet and scripts from a
folder instead of the binary's own, to look at a change before rebuilding (the two HTML files
stay the binary's); `--help` says the
rest. It shows whatever team the daemon has: for the shots in this repository's reviews, a
team of stand-in agents with example mods.

## What has been seen

The page was operated end to end in Chrome on Windows, dark theme, a wide window. *(step 13)*
Every view above was then looked at in screenshots from headless Chrome 158 on Windows, in both
themes, at every window size listed (the phone size with touch emulation at device scale 3).
Not yet seen: a real phone or tablet, touch on a real screen, Firefox and Safari, macOS and
Linux font rendering, a screen reader, an IME composing into a terminal, and a browser text
size other than the default.
