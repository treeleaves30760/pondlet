#!/usr/bin/env node
// page-shots: screenshots of pondlet's page in every theme, window and view
// that matters, and a report of what is clipped, too small or mis-measured.
//
// Node 18+, no packages, no build step (like the page's own tests). It starts
// a headless Chrome (or Edge) of its own, with a fresh profile under --root,
// talks to it over the DevTools protocol, signs in once with the one-time
// address `pondlet page --no-open` prints, and drives the page with real key
// presses and clicks (trusted events: the page ignores any other). When done
// it closes that Chrome, checks that its process is gone, and removes the
// profile. It never touches another browser or profile, and stops only the
// process it started.
//
// Run with --help for the options. docs/page.md, "Screenshots", says how it
// is used.

import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HELP = `page-shots - screenshots of pondlet's page, with a report

usage:
  node scripts/page-shots.mjs --url "http://127.0.0.1:<port>/#k=<key>" --out <dir> [options]

  --url <address>     the one-time sign-in address from \`pondlet page --no-open\`
                      (good once, within 60 s: start this straight after)
  --out <dir>         where the PNGs and report.json go (made if missing)
  --root <dir>        where the throwaway Chrome profile is made (default: the
                      system's temp folder); it is removed at the end
  --chrome <path>     the Chrome / Chromium / Edge to run (default: found in the
                      usual places)
  --themes <list>     dark,light (default both)
  --windows <list>    CSS px, \`WxH\` or \`WxH@scale\` (default: ${'360x740,360x740@3,768x1024,1280x600,1568x778,1920x1080,2560x1440,3440x1440'})
  --views <list>      any of: signin, default, mods, scaled, typed, dashboard,
                      layouts, actions, keys, message, reconnecting (default
                      all); \`scaled\` is the \`mods\` layout's second tab (one
                      terminal in a large box), \`typed\` the same after
                      clicking it, typing \`work\` and Enter, and Ctrl-]
  --no-reduced        skip the reduced-motion shots (dark, 1568x778: keys and
                      reconnecting)
  --web <dir>         serve the page's style.css, scripts and images from <dir>
                      instead of the daemon's built-in copy, to look at a
                      change without rebuilding (the two HTML files are still
                      the daemon's); the daemon's headers are kept
  --agent <name>      the agent to select for the terminal, \`M\` and \`m\`
                      (default: developer, else the first running agent)
  --settle <ms>       extra wait before each shot (default 500)
  -h, --help          this text

Files: <out>/<theme>-<window>-<view>.png, and <out>/report.json, which lists
per shot: elements whose text is clipped or overflows its box sideways
(scrollWidth > clientWidth where the box does not scroll), elements past the
window's right edge, text under 11 CSS px, buttons under 40 px high in a
window 480 px wide or less, the root font size, each terminal's size and
scale, and whether a terminal scaled above the 60 % floor has a scroll bar
(it must not: only a terminal that does not fit even at the floor scrolls),
each mod panel's columns as the page told the daemon against the
columns that really fit (100 \`M\`s measured in the panel's own font, then
checked by laying out a line), and the animations running.

The page is driven, never changed: the message dialog is opened, typed into
and cancelled (nothing is sent); "reconnecting" is produced by closing this
browser's own WebSocket and taking the browser offline, never by stopping a
daemon.`;

const WINDOWS = ['360x740', '360x740@3', '768x1024', '1280x600', '1568x778', '1920x1080', '2560x1440', '3440x1440'];
const VIEWS = ['signin', 'default', 'mods', 'scaled', 'typed', 'dashboard', 'layouts', 'actions', 'keys', 'message', 'reconnecting'];
/** A terminal's least scale (term.js): below it the box scrolls. */
const FLOOR = 0.6;
const REDUCED = { window: '1568x778', theme: 'dark', views: ['keys', 'reconnecting'] };

// ------------------------------------------------------------------ args

function parseArgs(argv) {
  const out = { themes: ['dark', 'light'], windows: WINDOWS, views: VIEWS, reduced: true, settle: 500 };
  const take = (at) => {
    if (at + 1 >= argv.length) fail(`${argv[at]} needs a value`);
    return argv[at + 1];
  };
  for (let at = 0; at < argv.length; at += 1) {
    const arg = argv[at];
    switch (arg) {
      case '-h':
      case '--help':
        out.help = true;
        break;
      case '--url':
        out.url = take(at);
        at += 1;
        break;
      case '--out':
        out.out = path.resolve(take(at));
        at += 1;
        break;
      case '--root':
        out.root = path.resolve(take(at));
        at += 1;
        break;
      case '--chrome':
        out.chrome = take(at);
        at += 1;
        break;
      case '--themes':
        out.themes = list(take(at));
        at += 1;
        break;
      case '--windows':
        out.windows = list(take(at));
        at += 1;
        break;
      case '--views':
        out.views = list(take(at));
        at += 1;
        break;
      case '--no-reduced':
        out.reduced = false;
        break;
      case '--web':
        out.web = path.resolve(take(at));
        at += 1;
        break;
      case '--agent':
        out.agent = take(at);
        at += 1;
        break;
      case '--settle':
        out.settle = Number(take(at));
        at += 1;
        break;
      default:
        fail(`unknown option ${arg} (--help lists them)`);
    }
  }
  return out;
}

function list(text) {
  return String(text)
    .split(',')
    .map((part) => part.trim())
    .filter(Boolean);
}

function fail(message) {
  process.stderr.write(`page-shots: ${message}\n`);
  process.exit(2);
}

/** `1280x600` or `360x740@3` as {name, width, height, scale}. */
export function parseWindow(text) {
  const match = /^(\d+)x(\d+)(?:@(\d+(?:\.\d+)?))?$/.exec(text);
  if (!match) return null;
  return { name: text.replace('@', '@x'), width: Number(match[1]), height: Number(match[2]), scale: match[3] ? Number(match[3]) : 1 };
}

// ------------------------------------------------------------------ chrome

function findChrome(given) {
  if (given) {
    if (!fs.existsSync(given)) fail(`no browser at ${given}`);
    return given;
  }
  const candidates = [];
  if (process.platform === 'win32') {
    const roots = [process.env.PROGRAMFILES, process.env['PROGRAMFILES(X86)'], process.env.LOCALAPPDATA].filter(Boolean);
    for (const root of roots) {
      candidates.push(path.join(root, 'Google', 'Chrome', 'Application', 'chrome.exe'));
      candidates.push(path.join(root, 'Chromium', 'Application', 'chrome.exe'));
      candidates.push(path.join(root, 'Microsoft', 'Edge', 'Application', 'msedge.exe'));
    }
  } else if (process.platform === 'darwin') {
    candidates.push(
      '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      '/Applications/Chromium.app/Contents/MacOS/Chromium',
      '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
    );
  }
  const names = ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser', 'chrome', 'microsoft-edge', 'msedge'];
  for (const dir of (process.env.PATH || '').split(path.delimiter)) {
    for (const name of names) {
      candidates.push(path.join(dir, name));
      if (process.platform === 'win32') candidates.push(path.join(dir, `${name}.exe`));
    }
  }
  const found = candidates.find((file) => {
    try {
      return fs.statSync(file).isFile();
    } catch {
      return false;
    }
  });
  if (!found) fail('no Chrome, Chromium or Edge found; give one with --chrome <path>');
  return found;
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function launch(chromePath, root) {
  fs.mkdirSync(root, { recursive: true });
  const profile = fs.mkdtempSync(path.join(root, 'page-shots-profile-'));
  const args = [
    '--headless=new',
    '--remote-debugging-port=0',
    `--user-data-dir=${profile}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-extensions',
    '--disable-sync',
    '--disable-background-networking',
    '--disable-component-update',
    '--disable-default-apps',
    '--mute-audio',
    '--force-color-profile=srgb',
    'about:blank',
  ];
  const child = spawn(chromePath, args, { stdio: 'ignore', windowsHide: true });
  const exited = new Promise((resolve) => child.once('exit', (code) => resolve(code)));
  child.once('error', (error) => fail(`could not start ${chromePath}: ${error.message}`));
  const portFile = path.join(profile, 'DevToolsActivePort');
  const deadline = Date.now() + 90000;
  let endpoint = null;
  while (Date.now() < deadline) {
    try {
      const [port, wsPath] = fs.readFileSync(portFile, 'utf8').split(/\r?\n/);
      if (port && wsPath) {
        endpoint = `ws://127.0.0.1:${port}${wsPath}`;
        break;
      }
    } catch {
      // not written yet
    }
    if (child.exitCode != null) break;
    await sleep(100);
  }
  if (!endpoint) {
    if (child.exitCode == null) child.kill();
    fail('the browser did not open its DevTools port within 90 s');
  }
  return { child, exited, profile, endpoint };
}

async function shutdown(browser, cdp) {
  const { child, exited, profile } = browser;
  if (child.exitCode == null) {
    try {
      await cdp.send('Browser.close', {}, undefined, 10000);
    } catch {
      // closed already, or not answering: see below
    }
    const code = await Promise.race([exited, sleep(30000).then(() => 'timeout')]);
    if (code === 'timeout' && child.exitCode == null) {
      // Only the process this script started, by its handle.
      child.kill();
      await Promise.race([exited, sleep(10000)]);
    }
  }
  const gone = child.exitCode != null || child.signalCode != null;
  for (let attempt = 0; attempt < 20; attempt += 1) {
    try {
      fs.rmSync(profile, { recursive: true, force: true });
      break;
    } catch {
      await sleep(500);
    }
  }
  return { pid: child.pid, gone, profileRemoved: !fs.existsSync(profile) };
}

// ------------------------------------------------------------------ websocket

/** A WebSocket client, just enough for the DevTools protocol (text frames). */
function wsConnect(url) {
  return new Promise((resolve, reject) => {
    const target = new URL(url);
    const key = crypto.randomBytes(16).toString('base64');
    const request = http.request({
      host: target.hostname,
      port: target.port,
      path: target.pathname + target.search,
      headers: { Connection: 'Upgrade', Upgrade: 'websocket', 'Sec-WebSocket-Key': key, 'Sec-WebSocket-Version': '13' },
    });
    request.once('error', reject);
    request.once('response', (response) => reject(new Error(`no WebSocket upgrade: HTTP ${response.statusCode}`)));
    request.once('upgrade', (_response, socket, head) => {
      const ws = { onmessage: () => {}, onclose: () => {}, closed: false };
      let buffer = head && head.length ? Buffer.from(head) : Buffer.alloc(0);
      let pieces = [];
      const sendFrame = (opcode, payload) => {
        const length = payload.length;
        let header;
        if (length < 126) {
          header = Buffer.alloc(2);
          header[1] = 0x80 | length;
        } else if (length < 65536) {
          header = Buffer.alloc(4);
          header[1] = 0x80 | 126;
          header.writeUInt16BE(length, 2);
        } else {
          header = Buffer.alloc(10);
          header[1] = 0x80 | 127;
          header.writeBigUInt64BE(BigInt(length), 2);
        }
        header[0] = 0x80 | opcode;
        const mask = crypto.randomBytes(4);
        const masked = Buffer.alloc(length);
        for (let at = 0; at < length; at += 1) masked[at] = payload[at] ^ mask[at & 3];
        socket.write(Buffer.concat([header, mask, masked]));
      };
      ws.send = (text) => sendFrame(0x1, Buffer.from(text, 'utf8'));
      ws.close = () => {
        if (!ws.closed) sendFrame(0x8, Buffer.alloc(0));
        socket.end();
      };
      const parse = () => {
        for (;;) {
          if (buffer.length < 2) return;
          const fin = (buffer[0] & 0x80) !== 0;
          const opcode = buffer[0] & 0x0f;
          let length = buffer[1] & 0x7f;
          let offset = 2;
          if (length === 126) {
            if (buffer.length < 4) return;
            length = buffer.readUInt16BE(2);
            offset = 4;
          } else if (length === 127) {
            if (buffer.length < 10) return;
            length = Number(buffer.readBigUInt64BE(2));
            offset = 10;
          }
          const masked = (buffer[1] & 0x80) !== 0;
          const maskAt = offset;
          if (masked) offset += 4;
          if (buffer.length < offset + length) return;
          let payload = buffer.subarray(offset, offset + length);
          if (masked) {
            const mask = buffer.subarray(maskAt, maskAt + 4);
            payload = Buffer.from(payload.map((byte, at) => byte ^ mask[at & 3]));
          }
          buffer = buffer.subarray(offset + length);
          if (opcode === 0x8) {
            ws.closed = true;
            socket.end();
            return;
          }
          if (opcode === 0x9) {
            sendFrame(0xa, payload);
            continue;
          }
          if (opcode === 0x1 || opcode === 0x2 || opcode === 0x0) {
            pieces.push(Buffer.from(payload));
            if (fin) {
              const text = Buffer.concat(pieces).toString('utf8');
              pieces = [];
              ws.onmessage(text);
            }
          }
        }
      };
      socket.on('data', (chunk) => {
        buffer = buffer.length ? Buffer.concat([buffer, chunk]) : chunk;
        parse();
      });
      socket.on('close', () => {
        ws.closed = true;
        ws.onclose();
      });
      socket.on('error', () => {});
      parse();
      resolve(ws);
    });
    request.end();
  });
}

// ------------------------------------------------------------------ devtools

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.next = 1;
    this.pending = new Map();
    this.handlers = new Set();
    ws.onmessage = (text) => {
      const message = JSON.parse(text);
      if (message.id != null) {
        const waiter = this.pending.get(message.id);
        if (!waiter) return;
        this.pending.delete(message.id);
        if (message.error) waiter.reject(new Error(`${waiter.method}: ${message.error.message}`));
        else waiter.resolve(message.result);
        return;
      }
      for (const handler of this.handlers) handler(message);
    };
    ws.onclose = () => {
      for (const waiter of this.pending.values()) waiter.reject(new Error('the browser closed the connection'));
      this.pending.clear();
    };
  }

  send(method, params = {}, sessionId, timeout = 60000) {
    const id = this.next++;
    const message = { id, method, params };
    if (sessionId) message.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this.pending.delete(id)) reject(new Error(`${method}: no answer within ${timeout / 1000} s`));
      }, timeout);
      this.pending.set(id, {
        method,
        resolve: (value) => {
          clearTimeout(timer);
          resolve(value);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      });
      this.ws.send(JSON.stringify(message));
    });
  }

  on(handler) {
    this.handlers.add(handler);
    return () => this.handlers.delete(handler);
  }
}

/** One page target, driven through a flat session. */
class Tab {
  static async open(cdp, browserContextId, options) {
    const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank', ...(browserContextId ? { browserContextId } : {}) });
    const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
    const tab = new Tab(cdp, sessionId, targetId, options);
    await tab.init();
    return tab;
  }

  constructor(cdp, sessionId, targetId, options) {
    this.cdp = cdp;
    this.sessionId = sessionId;
    this.targetId = targetId;
    this.options = options;
    this.sockets = new Map();
    this.lastSocket = null;
    this.errors = [];
    cdp.on((message) => {
      if (message.sessionId !== sessionId) return;
      this.event(message.method, message.params || {});
    });
  }

  send(method, params) {
    return this.cdp.send(method, params, this.sessionId);
  }

  async init() {
    await this.send('Page.enable');
    await this.send('Runtime.enable');
    await this.send('Network.enable');
    await this.send('Log.enable');
    await this.send('Emulation.setFocusEmulationEnabled', { enabled: true });
    if (this.options.web) {
      // Not the documents: a page Chrome did not load from the daemon itself
      // may not open its loopback WebSocket (local network access checks).
      const stage = (resourceType) => ({ urlPattern: '*', resourceType, requestStage: 'Response' });
      await this.send('Fetch.enable', { patterns: [stage('Stylesheet'), stage('Script'), stage('Image')] });
    }
  }

  event(method, params) {
    switch (method) {
      case 'Network.webSocketCreated':
        this.sockets.set(params.requestId, new Map());
        this.lastSocket = params.requestId;
        break;
      case 'Network.webSocketFrameSent':
        this.frameSent(params.requestId, params.response && params.response.payloadData);
        break;
      case 'Runtime.exceptionThrown':
        this.errors.push(`exception: ${params.exceptionDetails && (params.exceptionDetails.exception?.description || params.exceptionDetails.text)}`);
        break;
      case 'Log.entryAdded':
        if (params.entry && (params.entry.level === 'error' || /Content Security Policy/i.test(params.entry.text || ''))) {
          // A refused WebSocket while "reconnecting" is produced on purpose.
          if (!this.offline && !/ERR_INTERNET_DISCONNECTED|ERR_BLOCKED_BY_CLIENT/.test(params.entry.text || '')) this.errors.push(`${params.entry.source}: ${params.entry.text}`);
        }
        break;
      case 'Runtime.consoleAPICalled':
        if (params.type === 'error') this.errors.push(`console: ${(params.args || []).map((arg) => arg.value ?? arg.description).join(' ')}`);
        break;
      case 'Fetch.requestPaused':
        this.serveLocal(params).catch((error) => this.errors.push(`--web: ${error.message}`));
        break;
      default:
        break;
    }
  }

  /** What the page tells the daemon about its mod panels: `mod-panel` requests and their resizes. */
  frameSent(socketId, payload) {
    let frame;
    try {
      frame = JSON.parse(payload);
    } catch {
      return;
    }
    const streams = this.sockets.get(socketId) || new Map();
    this.sockets.set(socketId, streams);
    if (frame.t === 'req' && frame.request && frame.request.op === 'mod-panel') {
      const args = frame.request.args || {};
      streams.set(frame.id, { ref: `${args.mod}/${args.panel}`, cols: args.cols, rows: args.rows });
    } else if (frame.t === 'resize' && streams.has(frame.s)) {
      Object.assign(streams.get(frame.s), { cols: frame.cols, rows: frame.rows });
    } else if (frame.t === 'cancel') {
      streams.delete(frame.s);
    }
  }

  /** The columns and rows the page last told the daemon, per mod panel. */
  toldSizes() {
    const out = {};
    const streams = this.sockets.get(this.lastSocket);
    if (!streams) return out;
    for (const entry of streams.values()) out[entry.ref] = { cols: entry.cols, rows: entry.rows };
    return out;
  }

  /** --web: the page's style sheet, scripts and images from a folder, with the daemon's status and headers. */
  async serveLocal(params) {
    const { requestId, request, responseStatusCode, responseHeaders } = params;
    const url = new URL(request.url);
    const name = url.pathname === '/' ? null : url.pathname.slice(1);
    let file = null;
    if (responseStatusCode === 200 && name && /^[a-z0-9_.-]+$/i.test(name)) {
      file = path.join(this.options.web, name);
    }
    if (!file || !fs.existsSync(file)) {
      await this.send('Fetch.continueRequest', { requestId });
      return;
    }
    const headers = (responseHeaders || []).filter((header) => !/^(content-length|content-encoding|etag|last-modified)$/i.test(header.name));
    await this.send('Fetch.fulfillRequest', {
      requestId,
      responseCode: 200,
      responseHeaders: headers,
      body: fs.readFileSync(file).toString('base64'),
    });
  }

  async eval(expression, timeout) {
    const result = await this.cdp.send(
      'Runtime.evaluate',
      { expression, returnByValue: true, awaitPromise: true, userGesture: false },
      this.sessionId,
      timeout,
    );
    if (result.exceptionDetails) {
      throw new Error(`in the page: ${result.exceptionDetails.exception?.description || result.exceptionDetails.text}`);
    }
    return result.result.value;
  }

  async waitFor(expression, what, timeout = 30000) {
    const deadline = Date.now() + timeout;
    let last;
    while (Date.now() < deadline) {
      try {
        last = await this.eval(`!!(${expression})`);
        if (last) return true;
      } catch {
        // navigating
      }
      await sleep(150);
    }
    throw new Error(`waited ${timeout / 1000} s for ${what}`);
  }

  async goto(url) {
    const loaded = new Promise((resolve) => {
      const off = this.cdp.on((message) => {
        if (message.sessionId === this.sessionId && message.method === 'Page.loadEventFired') {
          off();
          resolve();
        }
      });
    });
    await this.send('Page.navigate', { url });
    await Promise.race([loaded, sleep(30000)]);
  }

  async frames() {
    await this.eval('new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))');
  }

  async viewport(win, media) {
    await this.send('Emulation.setDeviceMetricsOverride', {
      width: win.width,
      height: win.height,
      deviceScaleFactor: win.scale,
      mobile: win.scale > 1,
    });
    await this.send('Emulation.setTouchEmulationEnabled', { enabled: win.scale > 1, maxTouchPoints: win.scale > 1 ? 5 : 1 });
    this.touch = win.scale > 1;
    await this.send('Emulation.setEmulatedMedia', {
      media: '',
      features: [
        { name: 'prefers-color-scheme', value: media.theme },
        { name: 'prefers-reduced-motion', value: media.reduced ? 'reduce' : 'no-preference' },
      ],
    });
  }

  /** A key as a person presses it: keyDown (with its text) and keyUp, trusted. */
  async key(name) {
    const special = {
      Escape: { code: 'Escape', vk: 27 },
      Enter: { code: 'Enter', vk: 13, text: '\r' },
      Tab: { code: 'Tab', vk: 9 },
      ArrowDown: { code: 'ArrowDown', vk: 40 },
      ArrowUp: { code: 'ArrowUp', vk: 38 },
      // Leaves a terminal the page is typing into.
      'Ctrl+]': { key: ']', code: 'BracketRight', vk: 221, modifiers: 2 },
    };
    const shifted = { '?': ['Slash', 191], '!': ['Digit1', 49] };
    let params;
    if (special[name]) {
      const spec = special[name];
      params = { key: spec.key || name, code: spec.code, windowsVirtualKeyCode: spec.vk, nativeVirtualKeyCode: spec.vk, text: spec.text, modifiers: spec.modifiers || 0 };
    } else if (shifted[name]) {
      const [code, vk] = shifted[name];
      params = { key: name, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk, text: name, modifiers: 8 };
    } else {
      const upper = name.toUpperCase();
      const letter = /^[a-z]$/i.test(name);
      params = {
        key: name,
        code: letter ? `Key${upper}` : /^\d$/.test(name) ? `Digit${name}` : '',
        windowsVirtualKeyCode: upper.charCodeAt(0),
        nativeVirtualKeyCode: upper.charCodeAt(0),
        text: name,
        modifiers: letter && name === upper ? 8 : 0,
      };
    }
    await this.send('Input.dispatchKeyEvent', { type: params.text ? 'keyDown' : 'rawKeyDown', ...params });
    await this.send('Input.dispatchKeyEvent', { type: 'keyUp', ...params, text: undefined });
  }

  /** A click in the middle of the first element `selector` (and `filter`) finds, trusted. */
  async click(selector, textMatch) {
    const box = await this.eval(`(() => {
      const all = [...document.querySelectorAll(${JSON.stringify(selector)})];
      const wanted = ${JSON.stringify(textMatch || null)};
      const el = all.find((node) => !wanted || (node.querySelector('.choice-id') ? node.querySelector('.choice-id').textContent === wanted : node.textContent.includes(wanted)));
      if (!el) return null;
      el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      const r = el.getBoundingClientRect();
      // Input events are in the visual viewport (a phone may be zoomed).
      const v = window.visualViewport || { offsetLeft: 0, offsetTop: 0, scale: 1 };
      return { x: (r.left + r.width / 2 - v.offsetLeft) * v.scale, y: (r.top + r.height / 2 - v.offsetTop) * v.scale };
    })()`);
    if (!box) throw new Error(`nothing to click: ${selector}${textMatch ? ` with "${textMatch}"` : ''}`);
    if (this.touch) {
      // A finger: a tap, as a phone sends it.
      await this.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: box.x, y: box.y }] });
      await this.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
      return;
    }
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
      await this.send('Input.dispatchMouseEvent', { type, x: box.x, y: box.y, button: 'left', buttons: type === 'mousePressed' ? 1 : 0, clickCount: 1 });
    }
  }

  async type(text) {
    await this.send('Input.insertText', { text });
  }

  async shot(file) {
    const { data } = await this.send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false });
    fs.writeFileSync(file, Buffer.from(data, 'base64'));
  }
}

// ------------------------------------------------------------------ measuring

/**
 * Runs in the page: what is clipped, too small, past the edge; root size;
 * terminals; each mod panel's columns that really fit. Plain DOM reads; the
 * line it lays out to check a panel's columns is removed at once.
 */
const MEASURE = String.raw`(() => {
  const out = { root: getComputedStyle(document.documentElement).fontSize, overflow: [], offscreen: [], small: [], smallTargets: [], terminals: [], mods: [], animations: 0 };
  const vw = document.documentElement.clientWidth;
  const narrow = window.innerWidth <= 480;
  const name = (el) => {
    const cls = typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\s+/).join('.') : '';
    const id = el.id ? '#' + el.id : '';
    return el.tagName.toLowerCase() + id + cls;
  };
  const where = (el) => {
    const parts = [];
    for (let node = el; node && node !== document.body && parts.length < 4; node = node.parentElement) parts.unshift(name(node));
    return parts.join(' > ');
  };
  const shown = (el) => {
    if (!el.getClientRects().length) return false;
    const look = getComputedStyle(el);
    return look.visibility !== 'hidden' && look.display !== 'none' && Number(look.opacity) > 0;
  };
  const skip = (el) => el.closest('.sr, .mod-measure, .term-grid.measure, .term-input, .stack-spacer, [aria-hidden="true"]');
  const inDialogOrPage = (el) => {
    const open = document.querySelector('dialog[open]');
    return !open || open.contains(el);
  };
  const text = (el) => (el.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 80);
  for (const el of document.querySelectorAll('body *')) {
    if (skip(el) || !shown(el) || !inDialogOrPage(el)) continue;
    const look = getComputedStyle(el);
    if (el.closest('.term-screen')) continue;
    // Sideways overflow where the box does not scroll.
    if (el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0 && !/auto|scroll/.test(look.overflowX) && look.display !== 'inline') {
      // A box whose overflowing child is itself already listed adds nothing.
      out.overflow.push({ el: where(el), text: text(el), scrollWidth: el.scrollWidth, clientWidth: el.clientWidth, overflowX: look.overflowX, ellipsis: look.textOverflow === 'ellipsis' });
    }
    const rect = el.getBoundingClientRect();
    if (rect.right > vw + 1 && rect.width > 0 && !el.closest('.term-wrap, .tree, .list, .dlg-body, .history, .body.stacked')) {
      out.offscreen.push({ el: where(el), right: Math.round(rect.right), viewport: vw });
    }
    const own = [...el.childNodes].some((node) => node.nodeType === 3 && node.textContent.trim());
    if (own && parseFloat(look.fontSize) < 11) out.small.push({ el: where(el), fontSize: look.fontSize, text: text(el).slice(0, 40) });
    if (narrow && el.matches('button, a[href], select, input, textarea, [role="tab"]') && !el.closest('.term-shell') && rect.height < 40 && rect.height > 0) {
      out.smallTargets.push({ el: where(el), height: Math.round(rect.height * 10) / 10, text: text(el).slice(0, 30) });
    }
  }
  for (const screen of document.querySelectorAll('.term-screen')) {
    if (!shown(screen) || !inDialogOrPage(screen)) continue;
    const look = getComputedStyle(screen);
    const match = /matrix\(([^,]+)/.exec(look.transform);
    const scale = match ? Number(match[1]) : 1;
    // A terminal scaled above the floor fits its box: no scroll bar either way.
    const wrap = screen.closest('.term-wrap');
    const pane = screen.closest('.pane, .attach');
    const label = pane && pane.querySelector('.term-size') ? pane.querySelector('.term-size').textContent : '';
    const scrollX = !!wrap && wrap.scrollWidth > wrap.clientWidth;
    const scrollY = !!wrap && wrap.scrollHeight > wrap.clientHeight;
    const aboveFloor = scale > ${FLOOR} + 0.0005;
    out.terminals.push({
      size: screen.dataset.size || '',
      label,
      fontSize: look.fontSize,
      lineHeight: look.lineHeight,
      scale: Math.round(scale * 1000) / 1000,
      shownFontPx: Math.round(parseFloat(look.fontSize) * scale * 100) / 100,
      wrap: wrap ? { clientWidth: wrap.clientWidth, scrollWidth: wrap.scrollWidth, clientHeight: wrap.clientHeight, scrollHeight: wrap.scrollHeight } : null,
      scrollX,
      scrollY,
      aboveFloor,
      fits: !aboveFloor || (!scrollX && !scrollY),
    });
  }
  for (const list of document.querySelectorAll('.mod-output[data-scroll^="mod:"]')) {
    if (!shown(list)) continue;
    const ref = list.dataset.scroll.slice(4);
    const look = getComputedStyle(list);
    const room = list.clientWidth - parseFloat(look.paddingLeft) - parseFloat(look.paddingRight);
    const probe = document.createElement('div');
    probe.className = 'mod-line';
    probe.style.position = 'absolute';
    probe.style.visibility = 'hidden';
    probe.style.left = '0';
    probe.style.top = '0';
    probe.style.width = room + 'px';
    const span = document.createElement('span');
    span.textContent = 'M'.repeat(100);
    span.style.whiteSpace = 'pre';
    probe.append(span);
    list.append(probe);
    const cell = span.getBoundingClientRect().width / 100;
    span.style.whiteSpace = '';
    const oneLine = (n) => {
      span.textContent = 'M'.repeat(n);
      return span.getClientRects().length <= 1;
    };
    let fit = Math.floor(room / cell);
    while (fit > 1 && !oneLine(fit)) fit -= 1;
    while (oneLine(fit + 1) && fit < 2000) fit += 1;
    probe.remove();
    out.mods.push({ ref, font: look.fontSize + ' ' + look.fontFamily.split(',')[0], cellPx: Math.round(cell * 1000) / 1000, roomPx: Math.round(room * 10) / 10, fits: fit });
  }
  out.animations = document.getAnimations().filter((a) => a.playState === 'running').length;
  out.dialog = !!document.querySelector('dialog[open]');
  out.banner = (document.getElementById('banner') && !document.getElementById('banner').hidden) ? text(document.getElementById('banner')) : null;
  return out;
})()`;

// ------------------------------------------------------------------ the views

async function waitLive(tab) {
  await tab.waitFor("document.querySelector('.conn-live') && document.querySelector('#body .pane')", 'the page to be live', 60000);
}

async function chooseLayout(tab, id) {
  await tab.click('.kb-layout');
  await tab.waitFor("document.querySelector('dialog[open] .choice')", 'the layout chooser');
  await tab.click('dialog[open] .choice', id);
  await tab.waitFor(`document.querySelector('.kb-layout .kb-label') && document.querySelector('.kb-layout .kb-label').textContent === ${JSON.stringify(id)} || document.querySelector('.kb-layout') && document.querySelector('.kb-layout').title.includes(${JSON.stringify(id)})`, `layout ${id}`);
  await closeDialogs(tab);
}

async function closeDialogs(tab) {
  for (let at = 0; at < 3; at += 1) {
    if (!(await tab.eval("!!document.querySelector('dialog[open]')"))) return;
    await tab.key('Escape');
    await sleep(150);
  }
}

/** Moves the tree's selection to `agent` with j/k, as a person would. */
async function selectAgent(tab, agent) {
  const selected = () => tab.eval("(document.querySelector('.tree-row.sel .agent-name') || {}).textContent || ''");
  for (let at = 0; at < 40; at += 1) {
    const now = (await selected()).trim();
    if (now === agent) return true;
    await tab.key('j');
    await sleep(60);
  }
  return false;
}

async function settleMods(tab) {
  // A panel reruns 0.8 s after its width settles; wait for its output.
  await sleep(1200);
  await tab
    .waitFor(
      "[...document.querySelectorAll('.mod-output')].every((el) => el.querySelector('.mod-line, .mod-name') || el.querySelector('.err'))",
      'mod panels to show output',
      20000,
    )
    .catch(() => {});
  await sleep(600);
}

async function closeSockets(tab) {
  const proto = await tab.send('Runtime.evaluate', { expression: 'WebSocket.prototype' });
  const found = await tab.send('Runtime.queryObjects', { prototypeObjectId: proto.result.objectId });
  await tab.send('Runtime.callFunctionOn', {
    objectId: found.objects.objectId,
    functionDeclaration: 'function () { for (const socket of this) if (socket.readyState < 2) socket.close(); }',
  });
  await tab.send('Runtime.releaseObject', { objectId: found.objects.objectId }).catch(() => {});
}

async function reconnecting(tab) {
  tab.offline = true;
  // This browser only: offline, its requests for the page's socket and
  // sign-in check refused, and - since a browser may still let a loopback
  // WebSocket through - any socket the page opens again closed at once,
  // until backOnline. The page's own retries fail; no daemon is touched.
  await tab.send('Network.emulateNetworkConditions', { offline: true, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
  await tab.send('Network.setBlockedURLs', { urls: ['*/ws', '*/session'] });
  await closeSockets(tab);
  tab.closer = setInterval(() => {
    closeSockets(tab).catch(() => {});
  }, 100);
  const shown = "document.querySelector('#banner:not([hidden])') && document.querySelector('.conn-warn')";
  await tab.waitFor(shown, 'the reconnecting banner', 30000).catch(async (error) => {
    const state = await tab.eval("[(document.querySelector('.conn') || {}).textContent, document.getElementById('banner').hidden, document.visibilityState, document.hasFocus()].join(' / ')").catch(() => '?');
    throw new Error(`${error.message} (the page says: ${state})`);
  });
  // Long enough into the backoff for a steady shot.
  await sleep(2500);
  await tab.waitFor("document.querySelector('#banner:not([hidden])') && document.querySelector('.conn-warn')", 'the reconnecting banner', 30000);
}

async function backOnline(tab, origin) {
  clearInterval(tab.closer);
  await tab.send('Network.emulateNetworkConditions', { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
  await tab.send('Network.setBlockedURLs', { urls: [] });
  tab.offline = false;
  await tab.goto(`${origin}/`);
  await waitLive(tab);
}

// ------------------------------------------------------------------ main

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    process.stdout.write(`${HELP}\n`);
    return;
  }
  if (!options.url) fail('--url is required (the address `pondlet page --no-open` prints)');
  if (!options.out) fail('--out is required');
  const signIn = new URL(options.url);
  if (!/^#k=[0-9a-f]{64}$/.test(signIn.hash)) fail('--url must carry the one-time key: http://127.0.0.1:<port>/#k=<64 hex>');
  const origin = signIn.origin;
  const windows = options.windows.map((text) => parseWindow(text) || fail(`not a window: ${text}`));
  for (const view of options.views) if (!VIEWS.includes(view)) fail(`not a view: ${view}`);
  if (options.web && !fs.existsSync(path.join(options.web, 'style.css'))) fail(`--web ${options.web}: no style.css there`);
  fs.mkdirSync(options.out, { recursive: true });

  const chromePath = findChrome(options.chrome);
  const browser = await launch(chromePath, options.root || os.tmpdir());
  process.stdout.write(`browser ${chromePath} (pid ${browser.child.pid}), profile ${browser.profile}\n`);
  const ws = await wsConnect(browser.endpoint);
  const cdp = new Cdp(ws);
  const report = { url: origin, chrome: chromePath, web: options.web || null, startedAt: new Date().toISOString(), shots: [], errors: [] };
  let failed = null;
  let tab = null;
  let signinTab = null;
  try {
    tab = await Tab.open(cdp, null, options);
    // Sign in once: the session cookie stays in this profile for every shot.
    await tab.viewport(windows[0], { theme: options.themes[0] });
    await tab.goto(options.url);
    await waitLive(tab);
    const { version } = await cdp.send('Browser.getVersion').then((v) => ({ version: v.product }));
    report.browser = version;

    // The sign-in page: a context with no cookie, so `/` is the sign-in page.
    if (options.views.includes('signin')) {
      const { browserContextId } = await cdp.send('Target.createBrowserContext', { disposeOnDetach: true });
      signinTab = await Tab.open(cdp, browserContextId, options);
    }

    const take = async (target, theme, win, view, extra = {}) => {
      await target.frames();
      await sleep(options.settle);
      const file = `${theme}-${win.name}-${extra.reduced ? 'reduced-' : ''}${view}.png`;
      await target.shot(path.join(options.out, file));
      const measured = await target.eval(MEASURE);
      const told = target.toldSizes();
      for (const mod of measured.mods) {
        const page = told[mod.ref];
        mod.pageCols = page ? page.cols : null;
        mod.pageRows = page ? page.rows : null;
        mod.match = page ? page.cols === mod.fits : null;
      }
      report.shots.push({ file, theme, window: win.name, view, reducedMotion: !!extra.reduced, ...measured });
      process.stdout.write(`  ${file}\n`);
    };

    const runViews = async (theme, win, views, reduced = false) => {
      await tab.viewport(win, { theme, reduced });
      if (views.includes('signin') && signinTab && !reduced) {
        await signinTab.viewport(win, { theme, reduced });
        await signinTab.goto(`${origin}/`);
        await signinTab.waitFor("document.body.classList.contains('signin-failed')", 'the sign-in page');
        await take(signinTab, theme, win, 'signin');
      }
      await tab.goto(`${origin}/`);
      await waitLive(tab);
      const want = (view) => views.includes(view);
      if (want('mods')) {
        await chooseLayout(tab, 'mods');
        await tab.key('1');
        await settleMods(tab);
        await take(tab, theme, win, 'mods', { reduced });
      }
      if (want('scaled') || want('typed')) {
        // One terminal in a large box: the `mods` layout's second tab.
        await chooseLayout(tab, 'mods');
        await tab.key('2');
        const agent = options.agent || 'developer';
        if (!(await selectAgent(tab, agent))) report.errors.push(`${theme} ${win.name}: could not select ${agent}`);
        await tab.waitFor("[...document.querySelectorAll('.term-row')].some((row) => row.textContent.trim())", 'a terminal with text', 20000).catch(() => {});
        if (want('scaled')) await take(tab, theme, win, 'scaled', { reduced });
        if (want('typed')) {
          // Click it, type a line its stand-in program knows, and leave.
          await tab.click('.term-wrap');
          await tab.waitFor("document.activeElement && document.activeElement.classList.contains('term-input')", 'the terminal to take the keys');
          for (const key of ['w', 'o', 'r', 'k', 'Enter']) await tab.key(key);
          await sleep(1500);
          await tab.key('Ctrl+]');
          await tab.waitFor("!document.activeElement || !document.activeElement.classList.contains('term-input')", 'Ctrl-] to give the keys back');
          await sleep(1000);
          await take(tab, theme, win, 'typed', { reduced });
        }
      }
      const needsAgent = ['default', 'actions', 'message', 'layouts', 'keys', 'reconnecting', 'dashboard'].some(want);
      if (needsAgent) {
        await chooseLayout(tab, 'overview');
        await tab.key('1');
        const agent = options.agent || 'developer';
        if (!(await selectAgent(tab, agent))) report.errors.push(`${theme} ${win.name}: could not select ${agent}`);
        await tab.waitFor("document.querySelector('.term-row') && [...document.querySelectorAll('.term-row')].some((row) => row.textContent.trim())", 'a terminal with text', 20000).catch(() => {});
      }
      if (want('default')) await take(tab, theme, win, 'default', { reduced });
      if (want('layouts')) {
        await tab.click('.kb-layout');
        await tab.waitFor("document.querySelector('dialog[open] .choice')", 'the layout chooser');
        await take(tab, theme, win, 'layouts', { reduced });
        await closeDialogs(tab);
      }
      if (want('actions')) {
        await tab.key('M');
        await tab.waitFor("document.querySelector('dialog[open] .choice-action')", 'the mod actions');
        await take(tab, theme, win, 'actions', { reduced });
        await closeDialogs(tab);
      }
      if (want('keys')) {
        await tab.key('?');
        await tab.waitFor("document.querySelector('dialog[open] .keys')", 'the keys dialog');
        await take(tab, theme, win, 'keys', { reduced });
        await closeDialogs(tab);
      }
      if (want('message')) {
        await tab.key('m');
        await tab.waitFor("document.activeElement && document.activeElement.id === 'dlg-text'", 'the message dialog');
        await tab.type('When the build is green, bump the version to 0.2 and add a changelog line - and say which tests ran.');
        await take(tab, theme, win, 'message', { reduced });
        // Cancelled, never sent.
        await closeDialogs(tab);
      }
      if (want('dashboard')) {
        await chooseLayout(tab, 'dashboard');
        await tab.key('1');
        await settleMods(tab);
        await take(tab, theme, win, 'dashboard', { reduced });
        await chooseLayout(tab, 'overview');
      }
      if (want('reconnecting')) {
        await reconnecting(tab);
        await take(tab, theme, win, 'reconnecting', { reduced });
        await backOnline(tab, origin);
      }
    };

    for (const theme of options.themes) {
      for (const win of windows) {
        try {
          await runViews(theme, win, options.views);
        } catch (error) {
          report.errors.push(`${theme} ${win.name}: ${error.message}`);
          process.stdout.write(`  ! ${theme} ${win.name}: ${error.message}\n`);
          if (tab.offline) await backOnline(tab, origin).catch(() => {});
        }
      }
    }
    if (options.reduced) {
      const win = parseWindow(REDUCED.window);
      if (options.themes.includes(REDUCED.theme)) {
        try {
          await runViews(REDUCED.theme, win, REDUCED.views.filter((view) => options.views.includes(view)), true);
        } catch (error) {
          report.errors.push(`reduced motion: ${error.message}`);
        }
      }
    }
  } catch (error) {
    failed = error;
  } finally {
    report.pageErrors = [...(tab ? tab.errors : []), ...(signinTab ? signinTab.errors : [])];
    if (failed && report.pageErrors.length) process.stderr.write(`errors in the page:\n  ${report.pageErrors.join('\n  ')}\n`);
    const closed = await shutdown(browser, cdp);
    report.browserProcess = closed;
    report.finishedAt = new Date().toISOString();
    report.summary = summarize(report);
    fs.writeFileSync(path.join(options.out, 'report.json'), `${JSON.stringify(report, null, 2)}\n`);
    process.stdout.write(
      `browser pid ${closed.pid} ${closed.gone ? 'exited' : 'STILL RUNNING'}; profile ${closed.profileRemoved ? 'removed' : 'NOT removed'}\n` +
        `${report.shots.length} shots, report: ${path.join(options.out, 'report.json')}\n` +
        `summary: ${JSON.stringify(report.summary)}\n`,
    );
  }
  if (failed) {
    process.stderr.write(`page-shots: ${failed.stack || failed.message}\n`);
    process.exit(1);
  }
  if (report.errors.length) process.exit(1);
}

/** Counts over every shot: what a reviewer looks at first. */
export function summarize(report) {
  const shots = report.shots || [];
  const sum = (key) => shots.reduce((total, shot) => total + (shot[key] ? shot[key].length : 0), 0);
  const mods = shots.flatMap((shot) => shot.mods || []);
  return {
    shots: shots.length,
    overflow: sum('overflow'),
    overflowNotEllipsis: shots.reduce((total, shot) => total + (shot.overflow || []).filter((item) => !item.ellipsis).length, 0),
    offscreen: sum('offscreen'),
    smallText: sum('small'),
    smallTargets: sum('smallTargets'),
    modPanels: mods.length,
    modMismatch: mods.filter((mod) => mod.match === false).length,
    terminals: shots.reduce((total, shot) => total + (shot.terminals || []).length, 0),
    terminalsAboveFloor: shots.reduce((total, shot) => total + (shot.terminals || []).filter((term) => term.aboveFloor).length, 0),
    terminalScrollBars: shots.reduce((total, shot) => total + (shot.terminals || []).filter((term) => !term.fits).length, 0),
    modUnknown: mods.filter((mod) => mod.match == null).length,
    errors: (report.errors || []).length,
    pageErrors: (report.pageErrors || []).length,
  };
}

const invoked = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invoked) {
  main().catch((error) => {
    process.stderr.write(`page-shots: ${error.stack || error.message}\n`);
    process.exit(1);
  });
}
