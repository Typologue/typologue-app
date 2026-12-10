(() => {
  const fragment = new URLSearchParams(location.hash.slice(1));
  const supplied = fragment.get('session');
  const key = 'typologue-browser-session-v1';
  let session;
  if (supplied && /^[a-f0-9]{64}$/.test(supplied)) {
    session = supplied;
    sessionStorage.setItem(key, session);
  } else {
    session = sessionStorage.getItem(key);
  }
  if (fragment.has('session')) history.replaceState(null, '', location.pathname + location.search);

  let sequence = 0;
  let connecting;
  const watchers = new Map();
  const issue = (code, detail, retryable = false) => ({code, detail, retryable});
  const lost = () => issue('connection_lost', 'The local browser connection closed.', true);

  function replyValue(found, id) {
    if (found?.version !== 1 || (found?.id !== id && found?.id !== null)) throw lost();
    if (found.error) throw found.error;
    if (found.id !== id || !Object.hasOwn(found, 'result')) throw lost();
    return found.result;
  }

  function events() {
    if (connecting) return connecting;
    connecting = new Promise((resolve) => {
      const socket = new WebSocket(`ws://${location.host}/_typologue/socket`, ['typologue.v1', session]);
      const timer = setTimeout(() => {
        socket.close();
        resolve(null);
      }, 1000);
      socket.addEventListener('open', () => {
        clearTimeout(timer);
        resolve(socket);
      });
      socket.addEventListener('close', () => {
        clearTimeout(timer);
        resolve(null);
        connecting = undefined;
        for (const waiter of watchers.values()) waiter.reject(lost());
        watchers.clear();
      });
      socket.addEventListener('message', (event) => {
        let found;
        try { found = JSON.parse(event.data); }
        catch {
          socket.close();
          return;
        }
        const waiter = watchers.get(found?.id);
        if (waiter) {
          watchers.delete(found.id);
          waiter.resolve(found);
        }
      });
    });
    return connecting;
  }

  async function invoke(command, arguments_) {
    if (command !== 'engine') {
      throw issue('unsupported_operation', 'This action requires the native application.');
    }
    if (!session) throw issue('invalid_session', 'Open the browser URL printed by the local launcher.');
    const id = String(++sequence);
    const request = arguments_?.request;
    const body = JSON.stringify({version: 1, id, request});
    if (request?.operation === 'waitForOverview' || request?.operation === 'waitForAnalysis') {
      const socket = await events();
      if (socket?.readyState === WebSocket.OPEN) {
        const found = await new Promise((resolve, reject) => {
          watchers.set(id, {resolve, reject});
          try { socket.send(body); }
          catch {
            watchers.delete(id);
            reject(lost());
          }
        });
        return replyValue(found, id);
      }
    }
    let response;
    try {
      response = await fetch('/_typologue/rpc', {
        method: 'POST',
        headers: {'Content-Type': 'application/json', 'X-Typologue-Session': session},
        body, cache: 'no-store', credentials: 'omit', redirect: 'error',
      });
    } catch { throw lost(); }
    if (response.status === 403) {
      throw issue('invalid_session', 'Reopen the browser URL printed by the local launcher.');
    }
    if (!response.headers.get('content-type')?.startsWith('application/json')) throw lost();
    return replyValue(await response.json(), id);
  }

  window.__TAURI__ = Object.freeze({core: Object.freeze({invoke})});
})();
