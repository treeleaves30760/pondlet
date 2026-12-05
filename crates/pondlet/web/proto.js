// The page's one WebSocket, speaking docs/ipc.md (hello, req/reply, stream
// frames tagged `s`); it reconnects by itself (`step`). While it is not live
// the app greys what it has; live again, it fetches everything afresh.

export const PROTOCOL = 1;
export const CLIENT = 'pondlet-page/0.0.1';
// Said in the hello: the cookie reaches every port of this host; storage does not.
export const SECRET = 'pondlet-secret';

function storage() {
  try {
    return globalThis.localStorage || null;
  } catch {
    return null;
  }
}

/** A sign-in address's key (`#k=`): null if none, '' if malformed. */
export function keyOf(hash) {
  const found = /(?:^#|&)k=(?:([0-9a-f]{64})(?=&|$))?/.exec(hash);
  return found ? found[1] || '' : null;
}

/** Trades a key by a same-origin POST; 200 keeps the secret. 0: no answer. */
export async function signIn(key, store = storage(), post = fetch) {
  try {
    const answer = await post('/session', { method: 'POST', body: key, cache: 'no-store' });
    if (answer.status === 200) store.setItem(SECRET, await answer.text());
    return answer.status;
  } catch {
    return 0;
  }
}

/** The waits between attempts: 0.5 s doubling to 15 s, with ±20% jitter. */
export function backoff(attempt, random = Math.random) {
  const steps = [500, 1000, 2000, 4000, 8000, 15000];
  const base = steps[Math.min(attempt, steps.length - 1)];
  return Math.round(base * (0.8 + 0.4 * random()));
}

/**
 * The reconnect machine: connecting -hello-> live -closed-> checking (asks
 * /session) -> reconnecting after a backoff, or signed-out for good (401,
 * or its secret refused); `behind` (fell behind, a new sign-in) reconnects
 * at once. Returns {state, retryIn?, attempt}.
 */
export function step(machine, event, random = Math.random) {
  const attempt = machine.attempt || 0;
  switch (event) {
    case 'hello':
      return { state: 'live', attempt: 0 };
    case 'behind':
      return { state: 'connecting', attempt: 0 };
    case 'closed':
      return { state: 'checking', attempt };
    case 'session-ok':
    case 'unreachable':
      return { state: 'reconnecting', attempt: attempt + 1, retryIn: backoff(attempt, random) };
    case 'session-gone':
      return { state: 'signed-out', attempt };
    case 'refused':
      return { state: 'refused', attempt };
    case 'retry':
      return machine.state === 'reconnecting' ? { state: 'connecting', attempt } : machine;
    default:
      return machine;
  }
}

/** A failed request's error: the daemon's {code, message, hint, next}. */
export class RequestError extends Error {
  constructor(body) {
    super(body.message);
    this.body = body;
  }
}

export class Connection {
  /** `onState(machine)`: each state; `onLive()`: each time it becomes live. */
  constructor({ url, onState, onLive, fetchSession, store = storage(), post }) {
    this.url = url;
    this.store = store;
    this.post = post;
    this.onState = onState || (() => {});
    this.onLive = onLive || (() => {});
    this.fetchSession = fetchSession;
    this.machine = { state: 'connecting', attempt: 0 };
    this.nextId = 1;
    this.pending = new Map();
    this.streams = new Map();
    this.socket = null;
    this.timer = null;
    this.server = null;
  }

  get live() {
    return this.machine.state === 'live';
  }

  move(event) {
    this.machine = step(this.machine, event);
    this.onState(this.machine);
    if (this.machine.state === 'connecting') this.open();
    if (this.machine.state === 'reconnecting') {
      clearTimeout(this.timer);
      this.timer = setTimeout(() => this.move('retry'), this.machine.retryIn);
    }
  }

  /** A sign-in address, loaded (`first`) or pasted: the key leaves the address, is traded once; a good one reconnects. False: refused. */
  async takeKey(where, first) {
    const key = keyOf(where.hash);
    if (where.hash) history.replaceState(null, '', where.pathname);
    const answer = key ? await signIn(key, this.store, this.post) : 0;
    if (answer === 200 || first) this.restart();
    return key == null || answer === 200;
  }

  /** A new socket (at start, after a new sign-in). */
  restart() {
    const old = this.socket;
    this.socket = null;
    if (old) old.close();
    clearTimeout(this.timer);
    this.drop();
    this.move('behind');
  }

  /** Tries again now (the "reconnect now" button). */
  retryNow() {
    if (this.machine.state === 'reconnecting') {
      clearTimeout(this.timer);
      this.move('retry');
    }
  }

  open() {
    let socket;
    try {
      socket = new WebSocket(this.url);
    } catch {
      this.closed(null);
      return;
    }
    this.socket = socket;
    let helloed = false;
    socket.addEventListener('open', () => {
      const secret = this.store && this.store.getItem(SECRET);
      socket.send(JSON.stringify({ t: 'hello', protocol: PROTOCOL, client: CLIENT, secret }));
    });
    socket.addEventListener('message', (event) => {
      if (this.socket !== socket) return;
      let frame;
      try {
        frame = JSON.parse(event.data);
      } catch {
        return;
      }
      if (!helloed) {
        if (frame.t === 'hello') {
          helloed = true;
          this.server = frame;
          this.move('hello');
          this.onLive();
        } else if (frame.t === 'refused') {
          this.refusal = frame.error;
          // No secret, or not this session's: signed out.
          if ((frame.error || {}).code === 'unknown-credential') this.forget();
          else this.move('refused');
        }
        return;
      }
      this.frame(frame);
    });
    socket.addEventListener('close', (event) => {
      if (this.socket !== socket) return;
      this.socket = null;
      this.closed(event);
    });
  }

  drop() {
    for (const { reject } of this.pending.values()) {
      reject(new RequestError({ code: 'io', message: 'the connection to the daemon closed' }));
    }
    this.pending.clear();
    for (const stream of this.streams.values()) stream.onEnd && stream.onEnd('the connection closed');
    this.streams.clear();
  }

  async closed(event) {
    this.drop();
    if (this.machine.state === 'refused' || this.machine.state === 'signed-out') return;
    if (event && event.code === 1008 && /fell behind/.test(event.reason || '')) {
      this.move('behind');
      return;
    }
    this.move('closed');
    // Signed out, or the daemon gone? The WebSocket cannot say; /session can.
    let verdict = 'unreachable';
    try {
      const status = this.fetchSession ? await this.fetchSession() : 0;
      if (status === 401) return this.forget();
      if (status === 204) verdict = 'session-ok';
    } catch {
      verdict = 'unreachable';
    }
    this.move(verdict);
  }

  /** Signed out: the stored secret goes too. */
  forget() {
    try {
      this.store && this.store.removeItem(SECRET);
    } catch {}
    this.move('session-gone');
  }

  frame(frame) {
    if (frame.t === 'reply') {
      const waiter = this.pending.get(frame.id);
      if (!waiter) return;
      this.pending.delete(frame.id);
      if (frame.ok) waiter.resolve(frame.data);
      else waiter.reject(new RequestError(frame.error || { code: 'failed', message: 'failed' }));
      return;
    }
    if (frame.s != null) {
      const stream = this.streams.get(frame.s);
      if (!stream) return;
      stream.onFrame(frame);
      if (frame.t === 'exit' || frame.t === 'end') this.streams.delete(frame.s);
    }
  }

  send(op, args, id) {
    const request = args === undefined ? { op } : { op, args };
    this.socket.send(JSON.stringify({ t: 'req', id, request }));
  }

  /** One request; resolves with its data, rejects with a RequestError. */
  request(op, args) {
    if (!this.live || !this.socket) {
      return Promise.reject(new RequestError({ code: 'io', message: 'not connected to the daemon' }));
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.send(op, args, id);
    });
  }

  /** Opens a stream: {id, data, cancel, resize}; `onFrame` hears its frames, `onEnd` its end. */
  async stream(op, args, onFrame, onEnd) {
    if (!this.live || !this.socket) {
      throw new RequestError({ code: 'io', message: 'not connected to the daemon' });
    }
    const id = this.nextId++;
    // Registered before the request goes, so no frame is missed.
    this.streams.set(id, { onFrame, onEnd });
    const data = await new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.send(op, args, id);
    }).catch((error) => {
      this.streams.delete(id);
      throw error;
    });
    return {
      id,
      data,
      cancel: () => {
        if (!this.streams.delete(id)) return;
        if (this.socket && this.live) this.socket.send(JSON.stringify({ t: 'cancel', s: id }));
      },
      // *(step 12)* A watched mod panel is shown at a new size.
      resize: (cols, rows) => {
        if (!this.streams.has(id)) return;
        if (this.socket && this.live) this.socket.send(JSON.stringify({ t: 'resize', s: id, cols, rows }));
      },
    };
  }
}
