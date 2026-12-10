import {spawn} from 'node:child_process';

// A portable 64 MiB backup plus its base64 and request envelope fit within this bound.
export const ENGINE_BYTES = 96 * 1024 * 1024;
export const ENGINE_PENDING = 16;
const decoder = new TextDecoder('utf-8', {fatal: true});

export function localError(code, detail, retryable = false) {
  return {code, detail, retryable};
}

export function connectEngine(executable, args) {
  const separateProcessGroup = process.platform !== 'win32';
  const child = spawn(executable, args, {
    stdio: ['pipe', 'pipe', 'inherit'],
    windowsHide: true,
    detached: separateProcessGroup,
  });
  const pending = new Map();
  let nextId = 0;
  let inputBytes = 0;
  let closed = false;
  let exited = false;
  let resolveStopped;
  const stopped = new Promise((resolve) => { resolveStopped = resolve; });

  function fail() {
    if (closed) return;
    closed = true;
    child.stdin.destroy();
    if (!exited) child.kill();
    for (const request of pending.values()) {
      clearTimeout(request.timer);
      request.reject(localError('engine_unavailable', 'The local engine stopped responding.', true));
    }
    pending.clear();
    inputBytes = 0;
  }

  child.on('error', fail);
  child.stdin.on('error', fail);
  child.on('close', () => {
    exited = true;
    fail();
    resolveStopped();
  });

  async function receive() {
    let chunks = [];
    let bytes = 0;
    for await (const data of child.stdout) {
      let start = 0;
      while (start < data.length) {
        const newline = data.indexOf(10, start);
        const part = data.subarray(start, newline === -1 ? data.length : newline);
        bytes += part.length;
        if (bytes > ENGINE_BYTES) throw new Error('The local engine response exceeded the line limit.');
        chunks.push(part);
        if (newline < 0) break;
        const message = JSON.parse(decoder.decode(Buffer.concat(chunks, bytes)));
        const request = pending.get(message?.id);
        if (message?.version !== 1 || !request ||
            Object.hasOwn(message, 'result') === Object.hasOwn(message, 'error')) {
          throw new Error('Invalid local engine response.');
        }
        pending.delete(message.id);
        inputBytes -= request.bytes;
        clearTimeout(request.timer);
        if (Object.hasOwn(message, 'error')) request.reject(message.error);
        else request.resolve(message.result);
        chunks = [];
        bytes = 0;
        start = newline + 1;
      }
    }
    if (bytes) throw new Error('The local engine left an incomplete response.');
  }

  void receive().catch(fail);

  function invoke(request) {
    if (closed || child.stdin.writableEnded) {
      return Promise.reject(localError('engine_unavailable', 'The local engine is unavailable.', true));
    }
    if (pending.size >= ENGINE_PENDING) {
      return Promise.reject(localError('busy', 'The local engine is busy.', true));
    }
    const id = String(++nextId);
    const line = JSON.stringify({version: 1, id, request});
    const bytes = Buffer.byteLength(line);
    if (bytes > ENGINE_BYTES) {
      return Promise.reject(localError('request_too_large', 'The local engine request is too large.'));
    }
    if (inputBytes + bytes > ENGINE_BYTES) {
      return Promise.reject(localError('busy', 'The local engine is busy.', true));
    }
    inputBytes += bytes;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(fail, 180_000);
      timer.unref();
      pending.set(id, {resolve, reject, timer, bytes});
      child.stdin.write(line + '\n');
    });
  }

  async function close() {
    if (!closed) child.stdin.end();
    const timer = setTimeout(() => {
      fail();
      if (!exited && separateProcessGroup && child.pid) {
        try { process.kill(-child.pid, 'SIGKILL'); }
        catch { /* The isolated daemon group already exited. */ }
      } else if (!exited) {
        child.kill('SIGKILL');
      }
    }, 70_000);
    timer.unref();
    await stopped;
    clearTimeout(timer);
  }

  return {invoke, close, stopped};
}
