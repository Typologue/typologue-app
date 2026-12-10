import {existsSync, readdirSync, statSync} from 'node:fs';
import {join, win32} from 'node:path';
import {daemonName} from './browser-launcher.mjs';

export function desktopBuild(platform) {
  switch (platform) {
    case 'linux': return {executable: 'typologue', targets: ['deb'], installers: [['deb', '.deb']]};
    case 'darwin': return {executable: 'typologue', targets: ['app', 'dmg'], installers: [['dmg', '.dmg']], icon: 'icon.icns'};
    case 'win32': return {executable: 'typologue.exe', targets: ['nsis'], installers: [['nsis', '-setup.exe']], icon: 'icon.ico'};
    default: throw new Error(`Unsupported desktop build platform: ${platform}`);
  }
}

export function browserBuild(platform, {debug, target} = {}) {
  const supported = ['linux', 'darwin', 'win32'];
  if (target) {
    const parts = /^(?:aarch64|i686|x86_64)-[a-z0-9_]+-(linux|windows|darwin)(?:-[a-z0-9_]+)?$/.exec(target);
    if (!parts || target.endsWith('-android')) throw new Error(`Unsupported browser build target: ${target}`);
    platform = parts[1] === 'windows' ? 'win32' : parts[1];
  } else if (!supported.includes(platform)) {
    throw new Error(`Unsupported browser build platform: ${platform}`);
  }
  return {
    platform,
    executable: daemonName(platform),
    configuration: debug ? 'debug' : 'release',
    args: ['build', '--locked', '--no-default-features', '--features', 'daemon-cli', '--bin', 'typologue-daemon',
      ...(debug ? [] : ['--release']), ...(target ? ['--target', target] : [])],
  };
}

export function tauriBuildArguments(desktop, {debug, noBundle, target, glibc}) {
  const args = ['build'];
  if (debug) args.push('--debug');
  if (noBundle) args.push('--no-bundle');
  else args.push('--bundles', desktop.targets.join(','));
  if (target) args.push('--target', target);
  const bundle = {};
  if (desktop.icon) bundle.icon = [`generated/icons/${desktop.icon}`, 'icons/icon.png'];
  if (glibc) bundle.linux = {deb: {depends: ['fonts-noto-cjk', `libc6 (>= ${glibc})`]}};
  if (Object.keys(bundle).length) args.push('--config', JSON.stringify({bundle}));
  return args;
}

export function bundledArtifacts(desktop, buildOutput, {productName, version}, frontend) {
  const artifacts = desktop.installers.map(([directory, suffix]) => {
    const root = join(buildOutput, 'bundle', directory);
    const files = readdirSync(root, {withFileTypes: true}).filter((file) =>
      file.isFile() && file.name.startsWith(`${productName}_${version}_`) && file.name.endsWith(suffix));
    if (files.length !== 1) throw new Error(`Expected one ${directory} package for ${version}, found ${files.length}`);
    const [{name}] = files;
    const extension = name.lastIndexOf('.');
    return {source: join(root, name), name: `${name.slice(0, extension)}-${frontend}${name.slice(extension)}`};
  });
  if (desktop.targets.includes('app')) {
    const name = `${productName}.app`;
    const source = join(buildOutput, 'bundle', 'macos', name);
    if (!existsSync(source) || !statSync(source).isDirectory()) throw new Error(`Missing application bundle: ${source}`);
    artifacts.push({source, name, directory: true});
  }
  return artifacts;
}

export function flutterCommand(platform, executable, searchPath, exists = existsSync) {
  if (platform !== 'win32') return {executable, args: [], env: {}};
  const names = win32.extname(executable) ? [executable] : [`${executable}.exe`, `${executable}.bat`];
  const candidates = /[\\/]/.test(executable) || win32.isAbsolute(executable)
    ? names.map((name) => win32.resolve(name))
    : (searchPath || '').split(';').filter(Boolean).flatMap((directory) =>
      names.map((name) => win32.join(directory.replace(/^"|"$/g, ''), name)));
  const launcher = candidates.find(exists);
  if (!launcher) throw new Error('Flutter executable not found. Set TYPOLOGUE_FLUTTER to the Flutter SDK bin\\flutter.bat or put Flutter on PATH.');
  if (launcher.toLowerCase().endsWith('.exe')) return {executable: launcher, args: [], env: {}};
  if (!launcher.toLowerCase().endsWith('.bat')) throw new Error('Set TYPOLOGUE_FLUTTER to the Flutter SDK bin\\flutter.bat or a native .exe.');
  // Invoke the prepared SDK tool directly so paths remain arguments to Dart, including on Windows.
  const root = win32.dirname(win32.dirname(launcher));
  const dart = win32.join(root, 'bin', 'cache', 'dart-sdk', 'bin', 'dart.exe');
  const snapshot = win32.join(root, 'bin', 'cache', 'flutter_tools.snapshot');
  const packages = win32.join(root, 'packages', 'flutter_tools', '.dart_tool', 'package_config.json');
  if (![dart, snapshot, packages].every(exists)) throw new Error(`Run Flutter precache --web with ${launcher} before building.`);
  return {executable: dart, args: [`--packages=${packages}`, snapshot], env: {FLUTTER_ROOT: root}};
}
