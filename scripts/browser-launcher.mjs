import {existsSync, statSync} from 'node:fs';
import {resolve} from 'node:path';
import {parseArgs} from 'node:util';
import {connectEngine} from './browser-engine.mjs';
import {serveBrowser} from './browser-server.mjs';

export function daemonName(platform) {
  return platform === 'win32' ? 'typologue-daemon.exe' : 'typologue-daemon';
}

export async function launchBrowser(command, defaults, args = process.argv.slice(2)) {
  const usage = `Usage: ${command} --data-dir PATH [--ui PATH] [--pack PATH] [--daemon PATH] [--port NUMBER]`;
  const options = {
    ui: {type: 'string', default: defaults.ui},
    pack: {type: 'string'},
    daemon: {type: 'string', default: defaults.daemon},
    'data-dir': {type: 'string'},
    port: {type: 'string', default: '40582'},
    help: {type: 'boolean', short: 'h'},
  };
  if (defaults.pack) options.pack.default = defaults.pack;
  const {values} = parseArgs({args, options});
  if (values.help) {
    process.stdout.write(usage + '\n');
    return;
  }
  if (!values['data-dir'] || !/^\d{1,5}$/.test(values.port) || Number(values.port) > 65535) {
    process.stderr.write(usage + '\n');
    process.exitCode = 2;
    return;
  }

  const daemonArgs = ['--data-dir', resolve(values['data-dir'])];
  if (values.pack && existsSync(resolve(values.pack)) && statSync(resolve(values.pack)).isDirectory()) {
    daemonArgs.unshift('--pack', resolve(values.pack));
  }
  const engine = connectEngine(resolve(values.daemon), daemonArgs);
  let browser;
  let stopping = false;

  async function shutdown() {
    if (stopping) return;
    stopping = true;
    await browser?.close();
    await engine.close();
  }

  try {
    await engine.invoke({operation: 'library'});
    browser = await serveBrowser({uiDir: resolve(values.ui), invoke: engine.invoke, port: Number(values.port)});
    process.stdout.write(`Open ${browser.url}\n`);
    for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => { void shutdown(); });
    void engine.stopped.then(() => {
      if (stopping) return;
      process.stderr.write('The local Typologue engine stopped.\n');
      process.exitCode = 1;
      return shutdown();
    });
  } catch (error) {
    process.stderr.write(`Unable to launch Typologue: ${error.detail ?? error.message}\n`);
    process.exitCode = 1;
    await shutdown();
  }
}
