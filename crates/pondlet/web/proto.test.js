import test from 'node:test';
import assert from 'node:assert/strict';
import { backoff, step, Connection, SECRET, keyOf, signIn } from './proto.js';

const fixed = () => 0.5;

test('backoff doubles from 0.5 s to 15 s, with jitter', () => {
  assert.deepEqual([0, 1, 2, 3, 4, 5, 6, 40].map((attempt) => backoff(attempt, fixed)), [500, 1000, 2000, 4000, 8000, 15000, 15000, 15000]);
  assert.equal(backoff(0, () => 0), 400);
  assert.equal(backoff(0, () => 1), 600);
});

test('live, lost, checked, reconnecting, live again', () => {
  let machine = { state: 'connecting', attempt: 0 };
  machine = step(machine, 'hello', fixed);
  assert.equal(machine.state, 'live');
  machine = step(machine, 'closed', fixed);
  assert.equal(machine.state, 'checking', 'not shown as live while it checks');
  machine = step(machine, 'unreachable', fixed);
  assert.deepEqual(machine, { state: 'reconnecting', attempt: 1, retryIn: 500 });
  machine = step(machine, 'retry', fixed);
  assert.equal(machine.state, 'connecting');
  machine = step(machine, 'closed', fixed);
  machine = step(machine, 'unreachable', fixed);
  assert.deepEqual(machine, { state: 'reconnecting', attempt: 2, retryIn: 1000 }, 'the wait grows');
  machine = step(step(machine, 'retry', fixed), 'hello', fixed);
  assert.deepEqual(machine, { state: 'live', attempt: 0 }, 'and resets once live');
});

test('signed out is for good; falling behind reconnects at once; a refused hello stops', () => {
  let machine = step({ state: 'live', attempt: 0 }, 'closed', fixed);
  machine = step(machine, 'session-gone', fixed);
  assert.equal(machine.state, 'signed-out');
  assert.equal(step(machine, 'retry', fixed).state, 'signed-out');
  assert.deepEqual(step({ state: 'live', attempt: 3 }, 'behind', fixed), { state: 'connecting', attempt: 0 });
  assert.equal(step({ state: 'connecting', attempt: 0 }, 'refused', fixed).state, 'refused');
  // Signed in but the socket failed (a full house, say): back off and retry.
  assert.equal(step({ state: 'checking', attempt: 0 }, 'session-ok', fixed).state, 'reconnecting');
});

// A WebSocket that records what is sent and lets the test answer.
class FakeSocket {
  constructor(url) {
    this.url = url;
    this.sent = [];
    this.handlers = {};
    FakeSocket.last = this;
  }
  addEventListener(name, handler) {
    this.handlers[name] = handler;
  }
  send(text) {
    this.sent.push(JSON.parse(text));
  }
  emit(name, event = {}) {
    this.handlers[name](event);
  }
  close() {
    this.closed = true;
  }
}

function storeWith(value) {
  const items = new Map(value ? [[SECRET, value]] : []);
  return { items, getItem: (key) => items.get(key) ?? null, setItem: (key, v) => items.set(key, v), removeItem: (key) => items.delete(key) };
}

test('the hello says the stored secret; a refused secret or a 401 signs out and forgets it', async () => {
  globalThis.WebSocket = FakeSocket;
  const store = storeWith('s3cret');
  const states = [];
  let conn = new Connection({ url: 'ws://x/ws', store, onState: (m) => states.push(m.state), fetchSession: async () => 204 });
  conn.restart();
  FakeSocket.last.emit('open');
  assert.deepEqual(FakeSocket.last.sent[0], { t: 'hello', protocol: 1, client: 'pondlet-page/0.0.1', secret: 's3cret' });
  // The daemon refuses it (not this session's): signed out, forgotten.
  FakeSocket.last.emit('message', { data: JSON.stringify({ t: 'refused', error: { code: 'unknown-credential', message: 'x' } }) });
  assert.equal(conn.machine.state, 'signed-out');
  assert.equal(store.items.has(SECRET), false);
  FakeSocket.last.emit('close', { code: 1008 });
  assert.equal(conn.machine.state, 'signed-out', 'and stays so');

  // Live, then closed, and /session says 401: signed out, forgotten.
  const second = storeWith('other');
  conn = new Connection({ url: 'ws://x/ws', store: second, fetchSession: async () => 401 });
  conn.restart();
  FakeSocket.last.emit('open');
  FakeSocket.last.emit('message', { data: JSON.stringify({ t: 'hello', pid: 1 }) });
  assert.equal(conn.machine.state, 'live');
  await conn.closed({ code: 1006 });
  assert.equal(conn.machine.state, 'signed-out');
  assert.equal(second.items.has(SECRET), false);

  // Another refusal (a protocol mismatch) is a refusal, and keeps the secret.
  const third = storeWith('kept');
  conn = new Connection({ url: 'ws://x/ws', store: third });
  conn.restart();
  FakeSocket.last.emit('open');
  FakeSocket.last.emit('message', { data: JSON.stringify({ t: 'refused', error: { code: 'protocol', message: 'x' } }) });
  assert.equal(conn.machine.state, 'refused');
  assert.equal(third.items.get(SECRET), 'kept');
  delete globalThis.WebSocket;
});

// *(review)* Sign-in addresses in an open tab, and with a live cookie but no
// stored secret: the key leaves the address, is traded once, and a good one
// opens a socket that says the new secret.
const KEY = 'ab'.repeat(32);
const where = (hash) => ({ hash, pathname: '/' });
function answering(status, secret = 'fresh') {
  const posts = [];
  const post = async (url, init) => {
    posts.push([url, init]);
    return { status, text: async () => secret };
  };
  return { posts, post };
}
function withHistory() {
  const replaced = [];
  globalThis.history = { replaceState: (state, title, url) => replaced.push(url) };
  return replaced;
}

test('a key in the address: none, good, malformed', () => {
  assert.equal(keyOf(''), null);
  assert.equal(keyOf('#other'), null);
  assert.equal(keyOf(`#k=${KEY}`), KEY);
  assert.equal(keyOf(`#x=1&k=${KEY}&y=2`), KEY);
  assert.equal(keyOf('#k=zz'), '');
  assert.equal(keyOf(`#k=${KEY}0`), '');
});

test('signIn posts the key once, keeps the secret on 200 only, and says 0 when nothing answers', async () => {
  const store = storeWith(null);
  const good = answering(200, 'sec');
  assert.equal(await signIn(KEY, store, good.post), 200);
  assert.deepEqual(good.posts, [['/session', { method: 'POST', body: KEY, cache: 'no-store' }]]);
  assert.equal(store.items.get(SECRET), 'sec');
  assert.equal(await signIn(KEY, store, answering(401, 'no').post), 401);
  assert.equal(store.items.get(SECRET), 'sec');
  assert.equal(await signIn(KEY, store, async () => { throw new Error('down'); }), 0);
});

test('a key pasted into an open, signed-out tab signs it in', async () => {
  globalThis.WebSocket = FakeSocket;
  const replaced = withHistory();
  const store = storeWith('lost');
  const { posts, post } = answering(200, 'fresh');
  const conn = new Connection({ url: 'ws://x/ws', store, post });
  conn.restart();
  FakeSocket.last.emit('open');
  FakeSocket.last.emit('message', { data: JSON.stringify({ t: 'refused', error: { code: 'unknown-credential', message: 'x' } }) });
  assert.equal(conn.machine.state, 'signed-out');
  const old = FakeSocket.last;
  assert.equal(await conn.takeKey(where(`#k=${KEY}`), false), true);
  assert.deepEqual(replaced, ['/'], 'the key left the address');
  assert.equal(posts.length, 1, 'traded once');
  assert.equal(store.items.get(SECRET), 'fresh');
  assert.notEqual(FakeSocket.last, old, 'a new socket');
  assert.equal(conn.machine.state, 'connecting');
  FakeSocket.last.emit('open');
  assert.equal(FakeSocket.last.sent[0].secret, 'fresh');
  FakeSocket.last.emit('message', { data: JSON.stringify({ t: 'hello', pid: 1 }) });
  assert.equal(conn.machine.state, 'live');
  delete globalThis.WebSocket;
});

test('a key loaded with a live cookie but no stored secret signs in before the first socket', async () => {
  globalThis.WebSocket = FakeSocket;
  FakeSocket.last = null;
  const replaced = withHistory();
  const store = storeWith(null);
  const { posts, post } = answering(200, 'fresh');
  const conn = new Connection({ url: 'ws://x/ws', store, post });
  assert.equal(await conn.takeKey(where(`#k=${KEY}`), true), true);
  assert.deepEqual(replaced, ['/']);
  assert.equal(posts.length, 1);
  FakeSocket.last.emit('open');
  assert.equal(FakeSocket.last.sent[0].secret, 'fresh', 'the first hello says the new secret');
  // A load with no key: no trade, the address left alone, a socket opened.
  const plain = withHistory();
  const other = new Connection({ url: 'ws://x/ws', store, post });
  assert.equal(await other.takeKey(where(''), true), true);
  assert.deepEqual(plain, []);
  assert.equal(posts.length, 1);
  assert.equal(other.machine.state, 'connecting');
  delete globalThis.WebSocket;
});

test('a refused or malformed key in a working tab leaves it working', async () => {
  globalThis.WebSocket = FakeSocket;
  const replaced = withHistory();
  const store = storeWith('mine');
  const { posts, post } = answering(401);
  const conn = new Connection({ url: 'ws://x/ws', store, post });
  conn.restart();
  FakeSocket.last.emit('open');
  FakeSocket.last.emit('message', { data: JSON.stringify({ t: 'hello', pid: 1 }) });
  const socket = FakeSocket.last;
  assert.equal(await conn.takeKey(where(`#k=${KEY}`), false), false);
  assert.equal(await conn.takeKey(where('#k=zz'), false), false);
  assert.deepEqual(replaced, ['/', '/'], 'the key left the address each time');
  assert.equal(posts.length, 1, 'a malformed key is not sent');
  assert.equal(conn.machine.state, 'live');
  assert.equal(FakeSocket.last, socket);
  assert.equal(socket.closed, undefined);
  assert.equal(store.items.get(SECRET), 'mine');
  // A late message from a socket that was replaced changes nothing.
  const good = answering(200, 'new');
  conn.post = good.post;
  await conn.takeKey(where(`#k=${KEY}`), false);
  socket.emit('message', { data: JSON.stringify({ t: 'refused', error: { code: 'unknown-credential', message: 'x' } }) });
  assert.equal(store.items.get(SECRET), 'new');
  assert.equal(conn.machine.state, 'connecting');
  delete globalThis.WebSocket;
  delete globalThis.history;
});