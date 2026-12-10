import {randomBytes, timingSafeEqual} from 'node:crypto';
import {createReadStream} from 'node:fs';
import {readFile, realpath, stat} from 'node:fs/promises';
import {createServer} from 'node:http';
import {extname, isAbsolute, relative, resolve, sep} from 'node:path';
import {pipeline} from 'node:stream/promises';
import {ENGINE_BYTES, ENGINE_PENDING, localError} from './browser-engine.mjs';
import {attachSocket, socketKey, SOCKET_PROTOCOL} from './browser-socket.mjs';

const HOST = '127.0.0.1';
const RPC_ROUTE = '/_typologue/rpc';
const SOCKET_ROUTE = '/_typologue/socket';
const BRIDGE_ROUTE = '/_typologue/bridge.js';
const disabledOperations = new Set([
  'commitResourceImport', 'getResourceImportProgress', 'cancelResourceImport', 'selectResourceRelease', 'removeResourceRelease',
  'selectInferenceRelease', 'deactivateInferenceRelease', 'removeInferenceRelease',
]);
const mime = new Map(Object.entries({
  '.bin': 'application/octet-stream', '.css': 'text/css; charset=utf-8', '.frag': 'application/octet-stream',
  '.html': 'text/html; charset=utf-8', '.ico': 'image/x-icon', '.js': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8', '.otf': 'font/otf', '.png': 'image/png',
  '.svg': 'image/svg+xml', '.ttf': 'font/ttf', '.txt': 'text/plain; charset=utf-8',
  '.wasm': 'application/wasm', '.webp': 'image/webp', '.woff': 'font/woff', '.woff2': 'font/woff2',
}));
const decoder = new TextDecoder('utf-8', {fatal: true});
const invalid = localError('invalid_request', 'The local request is invalid.');
const large = localError('request_too_large', 'The local request is too large.');
const busy = localError('busy', 'The local engine is busy.', true);

function replaceNativeCapabilities(operation, result) {
  if (operation === 'library') {
    return {
      ...result, canSaveStudyExport: false, canChooseStudyBackup: false,
      canImportResources: false, canImportModels: false, canImportTranslationModels: false,
    };
  }
  if ((operation === 'getStorageOverview' || operation === 'listStorageEntries') &&
      Array.isArray(result?.entries)) {
    return {...result, entries: result.entries.map((entry) => ({
      ...entry,
      ...(entry.release && {release: {...entry.release, canSelect: false, canRemove: false}}),
      ...(entry.modelRelease && {modelRelease: {
        ...entry.modelRelease, canSelect: false, canRemove: false, restartRequired: false,
      }}),
    }))};
  }
  return result;
}

function safePath(url) {
  if (!url?.startsWith('/') || url.startsWith('//')) return;
  const raw = url.split('?')[0];
  let pathname;
  try { pathname = decodeURIComponent(raw); }
  catch { return; }
  if (/[\\:%\x00-\x1f\x7f]/.test(pathname)) return;
  if (pathname.split('/').some((segment) => segment.startsWith('.'))) return;
  return pathname;
}

async function publicFile(root, pathname) {
  const file = await realpath(resolve(root, `.${pathname}`));
  const inside = relative(root, file);
  if (!inside || isAbsolute(inside) || inside.startsWith(`..${sep}`) || inside === '..' ||
      inside.split(sep).some((part) => part.startsWith('.'))) return;
  const info = await stat(file);
  if (!info.isFile()) return;
  return {file, size: info.size};
}

function packetId(value) {
  return typeof value === 'string' && /^[A-Za-z0-9_-]{1,64}$/.test(value) ? value : null;
}

function responseError(id, error) {
  return {version: 1, id, error};
}

export async function serveBrowser({uiDir, invoke, port = 40582}) {
  const root = await realpath(uiDir);
  const marker = await publicFile(root, '/typologue-frontend.json');
  if (!marker || marker.size > 8192 ||
      !['web', 'flutter'].includes(JSON.parse(await readFile(marker.file, 'utf8')).frontend)) {
    throw new Error('The UI directory does not contain a compiled Typologue frontend.');
  }
  const index = await publicFile(root, '/index.html');
  if (!index || index.size > 256 * 1024) throw new Error('The compiled frontend index is missing or too large.');
  const page = await readFile(index.file, 'utf8');
  if (!/<\/head>/i.test(page)) throw new Error('The compiled frontend index has no HTML head.');
  const indexPage = Buffer.from(page.replace(/<\/head>/i, `<script src="${BRIDGE_ROUTE}"></script>$&`));
  const browserScript = await readFile(new URL('./browser-bridge.js', import.meta.url));
  const token = randomBytes(32).toString('hex');
  const tokenBytes = Buffer.from(token, 'ascii');
  const peers = new Map();
  let buffered = 0;
  let inFlight = 0;
  let host;
  let origin;

  function validToken(value) {
    return typeof value === 'string' && /^[a-f0-9]{64}$/.test(value) &&
      timingSafeEqual(Buffer.from(value, 'ascii'), tokenBytes);
  }

  function validHost(request) {
    return request.socket.remoteAddress === HOST && request.headersDistinct.host?.length === 1 &&
      request.headers.host === host;
  }

  function sameOrigin(request) {
    return request.headersDistinct.origin?.length === 1 && request.headers.origin === origin;
  }

  function standardHeaders(response) {
    response.setHeader('Cache-Control', 'no-store');
    response.setHeader('Referrer-Policy', 'no-referrer');
    response.setHeader('X-Frame-Options', 'DENY');
    response.setHeader('X-Content-Type-Options', 'nosniff');
    response.setHeader('Content-Security-Policy',
      `default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; ` +
      `connect-src 'self' ws://${host}; img-src 'self' data: blob:; font-src 'self' data: blob:; ` +
      "media-src 'self' data: blob:; worker-src 'self' blob:; frame-ancestors 'none'; object-src 'none'; base-uri 'self'; form-action 'none'");
  }

  function send(response, status, type, contents, head = false) {
    if (response.destroyed) return;
    response.writeHead(status, {'Content-Type': type, 'Content-Length': Buffer.byteLength(contents)});
    response.end(head ? undefined : contents);
  }

  function body(request) {
    return new Promise((accept, reject) => {
      const parts = [];
      let size = 0;
      let settled = false;
      function finish(error) {
        if (settled) return;
        settled = true;
        request.off('data', append);
        request.off('end', end);
        request.off('aborted', aborted);
        buffered -= size;
        if (error) reject(error);
        else accept(Buffer.concat(parts, size));
      }
      function append(chunk) {
        if (size + chunk.length > ENGINE_BYTES || buffered + chunk.length > ENGINE_BYTES) {
          request.pause();
          finish(large);
          return;
        }
        size += chunk.length;
        buffered += chunk.length;
        parts.push(chunk);
      }
      const end = () => finish();
      const aborted = () => finish(invalid);
      request.on('data', append);
      request.once('end', end);
      request.once('aborted', aborted);
      request.once('error', aborted);
    });
  }

  async function engineMessage(text, onlyNotifications = false) {
    let message;
    try { message = JSON.parse(text); }
    catch { return responseError(null, invalid); }
    const id = packetId(message?.id);
    const request = message?.request;
    if (!id || message.version !== 1 || !request || Array.isArray(request) ||
        typeof request.operation !== 'string' || !/^[a-z][a-zA-Z]{0,63}$/.test(request.operation)) {
      return responseError(id, invalid);
    }
    const {operation, payload} = request;
    if (disabledOperations.has(operation) ||
        (onlyNotifications && operation !== 'waitForOverview' && operation !== 'waitForAnalysis')) {
      return responseError(id, localError('unsupported_operation', 'This operation is unavailable through this transport.'));
    }
    if (inFlight >= ENGINE_PENDING) return responseError(id, busy);
    inFlight++;
    try {
      const result = replaceNativeCapabilities(operation, await invoke({operation, payload}));
      return {version: 1, id, result};
    } catch (failure) {
      const code = typeof failure?.code === 'string' && /^[a-z_]{1,64}$/.test(failure.code)
        ? failure.code : 'engine_error';
      return responseError(id, localError(code, 'The local engine could not complete the request.', failure?.retryable === true));
    } finally {
      inFlight--;
    }
  }

  let httpPending = 0;
  async function handle(request, response) {
    standardHeaders(response);
    if (!validHost(request)) return send(response, 403, 'text/plain', 'Local endpoint unavailable.');
    const pathname = safePath(request.url);
    if (pathname === RPC_ROUTE) {
      if (request.method !== 'POST') return send(response, 405, 'text/plain', 'Use POST.');
      if (!sameOrigin(request) || request.headersDistinct['x-typologue-session']?.length !== 1 ||
          !validToken(request.headers['x-typologue-session'])) {
        return send(response, 403, 'text/plain', 'Local session unavailable.');
      }
      if (request.headers['content-type'] !== 'application/json' || request.headers['content-encoding']) {
        return send(response, 415, 'text/plain', 'Use application/json.');
      }
      if (Number(request.headers['content-length']) > ENGINE_BYTES) {
        response.setHeader('Connection', 'close');
        return send(response, 413, 'application/json', JSON.stringify(responseError(null, large)));
      }
      if (httpPending >= ENGINE_PENDING) {
        response.setHeader('Connection', 'close');
        return send(response, 503, 'application/json', JSON.stringify(responseError(null, busy)));
      }
      httpPending++;
      try {
        const reply = await engineMessage(decoder.decode(await body(request)));
        return send(response, 200, 'application/json', JSON.stringify(reply));
      } catch (error) {
        response.setHeader('Connection', 'close');
        return send(response, error === large ? 413 : 400, 'application/json',
          JSON.stringify(responseError(null, error === large ? large : invalid)));
      } finally {
        httpPending--;
      }
    }
    if (request.method !== 'GET' && request.method !== 'HEAD') {
      return send(response, 405, 'text/plain', 'Use GET or HEAD.');
    }
    const head = request.method === 'HEAD';
    if (pathname === '/' || pathname === '/index.html') {
      return send(response, 200, mime.get('.html'), indexPage, head);
    }
    if (pathname === BRIDGE_ROUTE) return send(response, 200, mime.get('.js'), browserScript, head);
    const type = pathname && (mime.get(extname(pathname)) ||
      (pathname === '/assets/NOTICES' ? 'text/plain; charset=utf-8' : undefined));
    if (!type || pathname.startsWith('/_typologue/')) return send(response, 404, 'text/plain', 'Asset unavailable.', head);
    let file;
    try { file = await publicFile(root, pathname); }
    catch { /* Missing files use the same response as files outside the UI. */ }
    if (!file) return send(response, 404, 'text/plain', 'Asset unavailable.', head);
    response.writeHead(200, {'Content-Type': type, 'Content-Length': file.size});
    if (head) response.end();
    else await pipeline(createReadStream(file.file), response).catch(() => response.destroy());
  }

  const server = createServer({
    maxHeaderSize: 8192, headersTimeout: 5000, requestTimeout: 15_000, keepAliveTimeout: 1000,
  }, (request, response) => {
    void handle(request, response).catch(() => {
      if (response.headersSent) response.destroy();
      else send(response, 500, 'text/plain', 'Local endpoint unavailable.');
    });
  });
  server.maxConnections = 32;
  server.maxHeadersCount = 32;
  server.on('upgrade', (request, socket, head) => {
    const offered = request.headers['sec-websocket-protocol']?.split(',').map((part) => part.trim());
    const accepted = socketKey(request.headers);
    if (request.method !== 'GET' || request.url !== SOCKET_ROUTE || !validHost(request) ||
        !sameOrigin(request) || !accepted || offered?.length !== 2 || offered[0] !== SOCKET_PROTOCOL ||
        !validToken(offered[1]) || peers.size >= 8) {
      socket.end('HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n');
      return;
    }
    const close = attachSocket(socket, head, accepted, (text, sendReply) => {
      void engineMessage(text, true).then(sendReply);
    });
    peers.set(socket, close);
    socket.once('close', () => peers.delete(socket));
  });

  await new Promise((accept, reject) => {
    server.once('error', reject);
    server.listen(port, HOST, () => {
      host = `${HOST}:${server.address().port}`;
      origin = `http://${host}`;
      server.off('error', reject);
      accept();
    });
  });

  return {
    origin,
    url: `${origin}/#session=${token}`,
    close: async () => {
      for (const [socket, close] of peers) {
        close(1001);
        socket.destroySoon();
      }
      const ended = new Promise((accept) => server.close(accept));
      server.closeAllConnections();
      await ended;
    },
  };
}
