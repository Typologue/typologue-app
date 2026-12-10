import {spawnSync} from 'node:child_process';
import {cpSync, existsSync, mkdirSync, readdirSync, readFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {flutterCommand} from './build-platform.mjs';

const app = fileURLToPath(new URL('../', import.meta.url));

function run(command, args, cwd = app, env = process.env) {
  const result = spawnSync(command, args, {cwd, env, stdio: 'inherit'});
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} exited with status ${result.status}`);
}

function findPackManifest(root, expectedId = 'typologue-starter', maxDepth = 6) {
  if (!existsSync(root)) return null;
  if (existsSync(join(root, 'manifest.json'))) return root;
  const matches = [];
  const queue = [{dir: root, depth: 0}];
  while (queue.length > 0) {
    const {dir, depth} = queue.shift();
    if (depth >= maxDepth) continue;
    let entries;
    try {
      entries = readdirSync(dir, {withFileTypes: true});
    } catch {
      continue;
    }
    for (const entry of entries) {
      if (!entry.isDirectory() || entry.name.startsWith('.') || entry.name === 'node_modules' || entry.name === 'target') {
        continue;
      }
      const next = join(dir, entry.name);
      const manifestPath = join(next, 'manifest.json');
      if (existsSync(manifestPath)) {
        try {
          const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
          if (!expectedId || manifest.id === expectedId) matches.push({dir: next, name: entry.name});
        } catch {
          // Ignore unreadable or non-pack manifests.
        }
      } else {
        queue.push({dir: next, depth: depth + 1});
      }
    }
  }
  if (matches.length === 0) return null;
  matches.sort((a, b) => Number(b.name === 'starter') - Number(a.name === 'starter') || a.dir.length - b.dir.length || a.dir.localeCompare(b.dir));
  return matches[0].dir;
}

run(process.execPath, ['--test', 'scripts/build-platform.test.mjs', 'scripts/browser-server.test.mjs',
  'scripts/input-preview.test.mjs', 'scripts/study-keyboard.test.mjs']);
if (spawnSync('cargo', ['fmt', '--version'], {cwd: app, stdio: 'ignore'}).status === 0) {
  run('cargo', ['fmt', '--manifest-path', 'src-tauri/Cargo.toml', '--check']);
}
const searchRoot = process.env.TYPOLOGUE_TEST_PACK
  ? resolve(process.env.TYPOLOGUE_TEST_PACK)
  : join(app, '../resources');
const starterPack = findPackManifest(searchRoot);
const cargoTestArgs = ['test', '--locked', '--manifest-path', 'src-tauri/Cargo.toml', '--no-default-features',
  '--features', 'daemon-cli', '-j', '2'];
if (!starterPack) {
  cargoTestArgs.push('--lib', '--bins', '--test', 'packless', '--test', 'remote_profiles');
}
run('cargo', cargoTestArgs, app, starterPack ? {...process.env, TYPOLOGUE_TEST_PACK: starterPack} : process.env);
run(process.execPath, [join(app, 'node_modules/typescript/bin/tsc'), '--project', 'web/tsconfig.json']);
const flutterRoot = join(app, 'flutter');
const flutterLocales = join(flutterRoot, 'assets/i18n');
mkdirSync(flutterLocales, {recursive: true});
for (const locale of ['en', 'zh-CN']) {
  cpSync(join(app, `shared/i18n/${locale}.json`), join(flutterLocales, `${locale}.json`));
}
cpSync(join(app, 'shared/kanji/kanjivg-components.json'), join(flutterRoot, 'assets/kanji-components.json'));
const flutter = flutterCommand(process.platform, process.env.TYPOLOGUE_FLUTTER || 'flutter', process.env.PATH);
run(flutter.executable, [...flutter.args, 'analyze'], flutterRoot, {...process.env, ...flutter.env});
