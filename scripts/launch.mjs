import {fileURLToPath} from 'node:url';
import {daemonName, launchBrowser} from './browser-launcher.mjs';

await launchBrowser('node launch.mjs', {
  ui: fileURLToPath(new URL('./ui/', import.meta.url)),
  daemon: fileURLToPath(new URL(daemonName(process.platform), import.meta.url)),
});
