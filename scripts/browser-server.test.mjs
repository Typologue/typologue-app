import assert from 'node:assert/strict';
import {mkdir, mkdtemp, readFile, rm, symlink, writeFile} from 'node:fs/promises';
import {request as httpRequest} from 'node:http';
import {connect} from 'node:net';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import test from 'node:test';
import {runInNewContext} from 'node:vm';
import {connectEngine, ENGINE_BYTES} from './browser-engine.mjs';
import {serveBrowser} from './browser-server.mjs';

async function fixture(testContext, invoke = async ({operation}) => operation) {
  const temporary = await mkdtemp(join(tmpdir(), 'typologue-browser-test-'));
  testContext.after(() => rm(temporary, {recursive: true, force: true}));
  const ui = join(temporary, 'ui');
  await mkdir(ui);
  await writeFile(join(ui, 'typologue-frontend.json'), '{"frontend":"web"}');
  await writeFile(join(ui, 'index.html'), '<html><head></head><body><script src="/app.js"></script></body></html>');
  await writeFile(join(ui, 'app.js'), 'compiled frontend');
  await writeFile(join(ui, 'shader.frag'), 'asset');
  const server = await serveBrowser({uiDir: ui, invoke, port: 0});
  testContext.after(server.close);
  const token = new URLSearchParams(new URL(server.url).hash.slice(1)).get('session');
  return {...server, token, temporary, ui};
}

function rpc(server, operation, overrides = {}) {
  const sent = {version: 1, id: 'trial', request: {operation}};
  return fetch(server.origin + '/_typologue/rpc', {
    method: 'POST',
    headers: {
      Origin: server.origin, 'X-Typologue-Session': server.token,
      'Content-Type': 'application/json', ...overrides,
    },
    body: JSON.stringify(sent),
  });
}

function rawHttp(server, headers) {
  return new Promise((resolve, reject) => {
    const request = httpRequest(server.origin + '/_typologue/rpc', {method: 'POST', headers}, (response) => {
      response.resume();
      resolve(response.statusCode);
    });
    request.on('error', reject);
    request.end();
  });
}

test('browser serves the compiled frontend with a separate bootstrap and protects RPC', async (context) => {
  const invoked = [];
  const server = await fixture(context, async ({operation}) => {
    invoked.push(operation);
    if (operation === 'getStorageOverview' || operation === 'listStorageEntries') {
      return {entries: [{id: 'translation:fixture', modelRelease: {
        selected: true, canSelect: true, canRemove: true, restartRequired: true,
      }}]};
    }
    return {
      canImportResources: true, canImportModels: true, canImportTranslationModels: true,
      canSaveStudyExport: true, canChooseStudyBackup: true, platform: 'linux',
    };
  });
  const page = await fetch(server.origin);
  const html = await page.text();
  assert.match(html, /<script src="\/_typologue\/bridge\.js"><\/script><\/head>/);
  assert.ok(!html.includes(server.token));
  assert.equal(page.headers.get('referrer-policy'), 'no-referrer');
  assert.equal(page.headers.get('x-frame-options'), 'DENY');
  assert.match(page.headers.get('content-security-policy'), /frame-ancestors 'none'/);
  assert.equal(await (await fetch(server.origin + '/app.js')).text(), 'compiled frontend');
  assert.equal((await fetch(server.origin + '/shader.frag')).headers.get('content-type'), 'application/octet-stream');
  assert.equal((await fetch(server.origin + '/_typologue/rpc')).status, 405);
  assert.equal((await rpc(server, 'library', {'X-Typologue-Session': 'x'.repeat(64)})).status, 403);
  assert.equal((await rpc(server, 'library', {Origin: 'http://127.0.0.1:32123'})).status, 403);
  assert.equal(await rawHttp(server, {Host: 'unrelated.local', Origin: server.origin}), 403);

  for (const operation of ['commitResourceImport', 'getResourceImportProgress', 'selectInferenceRelease', 'deactivateInferenceRelease', 'removeInferenceRelease']) {
    const denied = await (await rpc(server, operation)).json();
    assert.equal(denied.error.code, 'unsupported_operation');
  }
  const allowed = await (await rpc(server, 'library')).json();
  assert.deepEqual(allowed.result, {
    canImportResources: false, canImportModels: false, canImportTranslationModels: false,
    canSaveStudyExport: false, canChooseStudyBackup: false, platform: 'linux',
  });
  const storage = await (await rpc(server, 'getStorageOverview')).json();
  assert.deepEqual(storage.result.entries[0].modelRelease, {
    selected: true, canSelect: false, canRemove: false, restartRequired: false,
  });
  const pageResult = await (await rpc(server, 'listStorageEntries')).json();
  assert.deepEqual(pageResult.result.entries, storage.result.entries);
  assert.deepEqual(invoked, ['library', 'getStorageOverview', 'listStorageEntries']);
});

test('browser rejects oversized requests, protected assets and internal error details', async (context) => {
  const server = await fixture(context, async () => {
    throw {code: 'storage_failure', retryable: true, detail: '/private/profile/config.json'};
  });
  const headers = {
    Origin: server.origin, 'X-Typologue-Session': server.token,
    'Content-Type': 'application/json', 'Content-Length': String(ENGINE_BYTES + 1),
  };
  assert.equal(await rawHttp(server, headers), 413);
  if (process.platform !== 'win32') {
    const secret = join(server.temporary, 'private.json');
    await writeFile(secret, 'outside the chosen UI assets');
    await symlink(secret, join(server.ui, 'external.json'));
    assert.equal((await fetch(server.origin + '/external.json')).status, 404);
  }
  assert.equal((await fetch(server.origin + '/.hidden.json')).status, 404);
  const {error} = await (await rpc(server, 'open')).json();
  assert.equal(error.code, 'storage_failure');
  assert.equal(error.retryable, true);
  assert.ok(!error.detail.includes('/private'));
});

async function websocket(server, {origin = server.origin, token = server.token} = {}) {
  const url = new URL(server.origin);
  const socket = connect({host: url.hostname, port: Number(url.port)});
  socket.setTimeout(3000, () => socket.destroy(new Error('Socket test timed out.')));
  const input = socket[Symbol.asyncIterator]();
  let buffered = Buffer.alloc(0);
  async function load() {
    const next = await input.next();
    assert.equal(next.done, false);
    buffered = Buffer.concat([buffered, next.value]);
  }
  async function take(length) {
    while (buffered.length < length) await load();
    const result = buffered.subarray(0, length);
    buffered = buffered.subarray(length);
    return result;
  }
  socket.write(
    'GET /_typologue/socket HTTP/1.1\r\n' +
    `Host: ${url.host}\r\nOrigin: ${origin}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n` +
    'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n' +
    `Sec-WebSocket-Protocol: typologue.v1, ${token}\r\n\r\n`,
  );
  let end;
  while ((end = buffered.indexOf('\r\n\r\n')) < 0) await load();
  const header = (await take(end + 4)).toString();
  return {
    header, socket,
    read: async () => {
      const prefix = await take(2);
      const width = prefix[1] === 126 ? (await take(2)).readUInt16BE()
        : prefix[1] === 127 ? Number((await take(8)).readBigUInt64BE()) : prefix[1];
      return {opcode: prefix[0] & 0xf, payload: await take(width)};
    },
  };
}

function smallFrame(opcode, text, final = true) {
  const data = Buffer.from(text);
  assert.ok(data.length < 126);
  const mask = Buffer.from([13, 7, 61, 59]);
  const masked = Buffer.from(data.map((byte, index) => byte ^ mask[index % 4]));
  return Buffer.concat([Buffer.from([opcode | (final ? 0x80 : 0), 0x80 | data.length]), mask, masked]);
}

test('WebSocket authenticates an origin and keeps notifications independent of HTTP operations', async (context) => {
  let finish;
  const notification = new Promise((resolve) => { finish = resolve; });
  const server = await fixture(context, async ({operation}) =>
    operation === 'waitForOverview' || operation === 'waitForAnalysis' ? notification : operation);
  const rejected = await websocket(server, {origin: 'http://127.0.0.1:54321'});
  assert.match(rejected.header, /^HTTP\/1\.1 403 /);
  rejected.socket.destroy();
  const badToken = await websocket(server, {token: 'x'.repeat(64)});
  assert.match(badToken.header, /^HTTP\/1\.1 403 /);
  badToken.socket.destroy();
  const accepted = await websocket(server);
  context.after(() => accepted.socket.destroy());
  assert.match(accepted.header, /^HTTP\/1\.1 101 /);
  assert.match(accepted.header, /Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK\+xOo=/);
  assert.ok(!accepted.header.includes(server.token));
  const data = JSON.stringify({version: 1, id: 'notify', request: {operation: 'waitForOverview'}});
  accepted.socket.write(Buffer.concat([
    smallFrame(1, data.slice(0, 24), false),
    smallFrame(9, 'live'),
    smallFrame(0, data.slice(24)),
  ]));
  const pong = await accepted.read();
  assert.equal(pong.opcode, 10);
  assert.equal(pong.payload.toString(), 'live');
  assert.equal((await (await rpc(server, 'input')).json()).result, 'input');
  accepted.socket.write(smallFrame(1, JSON.stringify({
    version: 1, id: 'sentence', request: {operation: 'waitForAnalysis'},
  })));
  finish({changed: true});
  const notifications = [];
  for (const id of ['notify', 'sentence']) {
    const received = await accepted.read();
    assert.equal(received.opcode, 1);
    notifications.push(JSON.parse(received.payload));
  }
  assert.deepEqual(notifications.sort((first, second) => first.id.localeCompare(second.id)), [
    {version: 1, id: 'notify', result: {changed: true}},
    {version: 1, id: 'sentence', result: {changed: true}},
  ]);

  const limited = Buffer.alloc(10);
  limited[0] = 0x81;
  limited[1] = 0xff;
  limited.writeBigUInt64BE(65537n, 2);
  accepted.socket.write(limited);
  const close = await accepted.read();
  assert.equal(close.opcode, 8);
  assert.equal(close.payload.readUInt16BE(), 1009);
});

test('bridge moves the token to tab storage and only invokes the engine command', async () => {
  const script = await readFile(new URL('./browser-bridge.js', import.meta.url), 'utf8');
  const values = new Map();
  const requests = [];
  const window = {};
  const token = 'a'.repeat(64);
  let scrubbed;
  runInNewContext(script, {
    window, URLSearchParams,
    location: {hash: '#session=' + token, pathname: '/', search: ''},
    history: {replaceState: (state, title, url) => { scrubbed = url; }},
    sessionStorage: {getItem: (key) => values.get(key), setItem: (key, value) => values.set(key, value)},
    fetch: async (url, options) => {
      requests.push({url, options});
      const {id} = JSON.parse(options.body);
      return new Response(JSON.stringify({version: 1, id, result: {ready: true}}), {
        headers: {'Content-Type': 'application/json'},
      });
    },
  });
  assert.equal(scrubbed, '/');
  assert.equal([...values.values()][0], token);
  await assert.rejects(window.__TAURI__.core.invoke('choose_resource_file', {}), {code: 'unsupported_operation'});
  assert.equal((await window.__TAURI__.core.invoke('engine', {request: {operation: 'library'}})).ready, true);
  assert.equal(requests[0].options.headers['X-Typologue-Session'], token);
  assert.equal(requests[0].url, '/_typologue/rpc');
});

test('engine child responses are correlated even when a notification returns later', async (context) => {
  const engine = connectEngine(process.execPath, ['-e', `
    const input = require('node:readline').createInterface({input: process.stdin});
    input.on('line', line => {
      const {id, request} = JSON.parse(line);
      const answer = () => process.stdout.write(JSON.stringify({version: 1, id, result: request.operation}) + '\\n');
      if (request.operation === 'waitForOverview') setTimeout(answer, 60);
      else answer();
    });
  `]);
  context.after(engine.close);
  const pending = engine.invoke({operation: 'waitForOverview'});
  assert.equal(await engine.invoke({operation: 'library'}), 'library');
  assert.equal(await pending, 'waitForOverview');
});
