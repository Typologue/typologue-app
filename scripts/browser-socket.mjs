import {createHash} from 'node:crypto';

export const SOCKET_PROTOCOL = 'typologue.v1';
const MAX_MESSAGE = 64 * 1024;
const MAX_OUTPUT = 8 * 1024 * 1024;
const decoder = new TextDecoder('utf-8', {fatal: true});
const guid = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11';

export function socketKey(headers) {
  const key = headers['sec-websocket-key'];
  const connection = headers.connection?.toLowerCase().split(',').map((entry) => entry.trim());
  if (headers.upgrade?.toLowerCase() !== 'websocket' || !connection?.includes('upgrade') ||
      headers['sec-websocket-version'] !== '13' ||
      typeof key !== 'string' || !/^[A-Za-z0-9+/]{22}==$/.test(key)) return;
  const decoded = Buffer.from(key, 'base64');
  if (decoded.length !== 16 || decoded.toString('base64') !== key) return;
  return createHash('sha1').update(key + guid).digest('base64');
}

function frame(opcode, payload) {
  const size = payload.length;
  const header = Buffer.alloc(size < 126 ? 2 : size <= 0xffff ? 4 : 10);
  header[0] = 0x80 | opcode;
  if (size < 126) header[1] = size;
  else if (size <= 0xffff) {
    header[1] = 126;
    header.writeUInt16BE(size, 2);
  } else {
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(size), 2);
  }
  return Buffer.concat([header, payload]);
}

export function attachSocket(socket, head, accept, receive) {
  let buffered = Buffer.alloc(0);
  let pieces = [];
  let pieceBytes = 0;
  let fragmented = false;
  let closed = false;

  function close(code) {
    if (closed) return;
    closed = true;
    const payload = Buffer.alloc(2);
    payload.writeUInt16BE(code);
    socket.end(frame(8, payload));
  }

  function send(value) {
    if (closed || socket.destroyed) return;
    const data = Buffer.from(JSON.stringify(value));
    if (data.length + socket.writableLength > MAX_OUTPUT) {
      close(1009);
      return;
    }
    socket.write(frame(1, data));
  }

  function consume(chunk) {
    if (closed) return;
    buffered = buffered.length ? Buffer.concat([buffered, chunk]) : chunk;
    let offset = 0;
    while (!closed && buffered.length - offset >= 2) {
      const first = buffered[offset];
      const second = buffered[offset + 1];
      const final = Boolean(first & 0x80);
      const opcode = first & 0x0f;
      const control = opcode >= 8;
      let size = second & 0x7f;
      if ((first & 0x70) || !(second & 0x80) || ![0, 1, 8, 9, 10].includes(opcode) ||
          (control && (!final || size > 125)) || (opcode === 0 && !fragmented) ||
          (opcode === 1 && fragmented)) return close(1002);
      let header = 2;
      if (size === 126) {
        if (buffered.length - offset < 4) break;
        size = buffered.readUInt16BE(offset + 2);
        header = 4;
        if (size < 126) return close(1002);
      } else if (size === 127) {
        if (buffered.length - offset < 10) break;
        const long = buffered.readBigUInt64BE(offset + 2);
        if (long < 65536n || long > 0x7fffffffffffffffn) return close(1002);
        if (long > BigInt(MAX_MESSAGE)) return close(1009);
        size = Number(long);
        header = 10;
      }
      if (!control && pieceBytes + size > MAX_MESSAGE) return close(1009);
      if (buffered.length - offset < header + 4 + size) break;
      const mask = offset + header;
      const start = mask + 4;
      const payload = Buffer.allocUnsafe(size);
      for (let index = 0; index < size; index++) {
        payload[index] = buffered[start + index] ^ buffered[mask + (index % 4)];
      }
      offset = start + size;
      if (opcode === 8) {
        if (size === 1) return close(1002);
        if (size >= 2) {
          const status = payload.readUInt16BE();
          if (status < 1000 || status >= 5000 || [1004, 1005, 1006, 1015].includes(status)) return close(1002);
          try { decoder.decode(payload.subarray(2)); }
          catch { return close(1007); }
        }
        return close(1000);
      }
      if (opcode === 9) {
        if (payload.length + socket.writableLength > MAX_OUTPUT) return close(1009);
        socket.write(frame(10, payload));
      }
      if (control) continue;
      pieces.push(payload);
      pieceBytes += size;
      fragmented = !final;
      if (!final) continue;
      let text;
      try { text = decoder.decode(Buffer.concat(pieces, pieceBytes)); }
      catch { return close(1007); }
      pieces = [];
      pieceBytes = 0;
      receive(text, send);
    }
    buffered = buffered.subarray(offset);
  }

  socket.setTimeout(120_000, () => {
    close(1001);
    socket.destroySoon();
  });
  socket.on('error', () => socket.destroy());
  socket.on('close', () => { closed = true; });
  socket.on('data', consume);
  socket.write('HTTP/1.1 101 Switching Protocols\r\n' +
    'Connection: Upgrade\r\nUpgrade: websocket\r\n' +
    `Sec-WebSocket-Accept: ${accept}\r\nSec-WebSocket-Protocol: ${SOCKET_PROTOCOL}\r\n\r\n`);
  if (head.length) consume(head);
  return close;
}
