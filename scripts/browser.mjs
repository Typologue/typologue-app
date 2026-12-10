import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {daemonName, launchBrowser} from './browser-launcher.mjs';

const app = fileURLToPath(new URL('../', import.meta.url));
await launchBrowser('npm run browser --', {
  ui: resolve(app, 'src-tauri/generated/ui'),
  daemon: resolve(app, 'src-tauri/target/debug', daemonName(process.platform)),
});
