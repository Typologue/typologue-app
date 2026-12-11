import assert from 'node:assert/strict';
import {mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {dirname, join, win32} from 'node:path';
import test from 'node:test';
import {runInNewContext} from 'node:vm';
import {browserBuild, bundledArtifacts, desktopBuild, flutterCommand, tauriBuildArguments} from './build-platform.mjs';

test('Tauri arguments select explicit native bundles and preserve the Linux baseline', () => {
  assert.deepEqual(tauriBuildArguments(desktopBuild('linux'), {
    debug: true, noBundle: false, target: 'x86_64-unknown-linux-gnu', glibc: '2.35',
  }), ['build', '--debug', '--bundles', 'deb', '--target', 'x86_64-unknown-linux-gnu', '--config',
    '{"bundle":{"linux":{"deb":{"depends":["fonts-noto-cjk","libc6 (>= 2.35)"]}}}}']);
  assert.deepEqual(tauriBuildArguments(desktopBuild('darwin'), {}), [
    'build', '--bundles', 'app,dmg', '--config', '{"bundle":{"icon":["generated/icons/icon.icns","icons/icon.png"]}}',
  ]);
  assert.deepEqual(tauriBuildArguments(desktopBuild('win32'), {}), [
    'build', '--bundles', 'nsis', '--config', '{"bundle":{"icon":["generated/icons/icon.ico","icons/icon.png"]}}',
  ]);
  assert.deepEqual(tauriBuildArguments(desktopBuild('win32'), {noBundle: true}), [
    'build', '--no-bundle', '--config', '{"bundle":{"icon":["generated/icons/icon.ico","icons/icon.png"]}}',
  ]);
});

test('browser builds select the daemon and executable name for the target desktop', () => {
  assert.deepEqual(browserBuild('linux'), {
    platform: 'linux', executable: 'typologue-daemon', configuration: 'release',
    args: ['build', '--locked', '--no-default-features', '--features', 'daemon-cli', '--bin', 'typologue-daemon', '--release'],
  });
  const windows = browserBuild('linux', {debug: true, target: 'x86_64-pc-windows-gnu'});
  assert.equal(windows.executable, 'typologue-daemon.exe');
  assert.equal(windows.configuration, 'debug');
  assert.equal(windows.platform, 'win32');
  assert.deepEqual(windows.args.slice(-2), ['--target', 'x86_64-pc-windows-gnu']);
  assert.equal(browserBuild('win32').executable, 'typologue-daemon.exe');
  assert.equal(browserBuild('darwin').platform, 'darwin');
  assert.equal(browserBuild('linux', {target: 'aarch64-apple-darwin'}).platform, 'darwin');
  assert.throws(() => browserBuild('linux', {target: 'aarch64-linux-android'}), /Unsupported browser build target/);
  assert.throws(() => browserBuild('linux', {target: 'aarch64-apple-ios'}), /Unsupported browser build target/);
});

test('collects native output names under a build path with spaces and ignores stale versions', () => {
  const output = mkdtempSync(join(tmpdir(), 'typologue build paths '));
  try {
    const config = {productName: 'Typologue', version: '0.1.4'};
    for (const item of ['deb/Typologue_0.1.4_amd64.deb', 'nsis/Typologue_0.1.4_x64-setup.exe',
      'nsis/Typologue_0.1.3_x64-setup.exe', 'dmg/Typologue_0.1.4_aarch64.dmg']) {
      const file = join(output, 'bundle', item);
      mkdirSync(dirname(file), {recursive: true});
      writeFileSync(file, 'fixture');
    }
    mkdirSync(join(output, 'bundle/macos/Typologue.app'), {recursive: true});
    assert.equal(desktopBuild('linux').executable, 'typologue');
    assert.equal(desktopBuild('darwin').executable, 'typologue');
    assert.equal(desktopBuild('win32').executable, 'typologue.exe');
    assert.deepEqual(bundledArtifacts(desktopBuild('linux'), output, config, 'flutter').map((item) => item.name),
      ['Typologue_0.1.4_amd64-flutter.deb']);
    assert.deepEqual(bundledArtifacts(desktopBuild('win32'), output, config, 'web').map((item) => item.name),
      ['Typologue_0.1.4_x64-setup-web.exe']);
    assert.deepEqual(bundledArtifacts(desktopBuild('darwin'), output, config, 'web').map((item) => [item.name, !!item.directory]),
      [['Typologue_0.1.4_aarch64-web.dmg', false], ['Typologue.app', true]]);
    assert.throws(() => bundledArtifacts(desktopBuild('win32'), output, {...config, version: '0.1.0'}, 'web'), /Expected one nsis package/);
  } finally {
    rmSync(output, {recursive: true, force: true});
  }
});

test('passes Windows Flutter SDK paths as native Dart arguments', () => {
  const sdk = 'D:\\Local & Tools 100%!\\Flutter SDK';
  const launcher = win32.join(sdk, 'bin/flutter.bat');
  const snapshot = win32.join(sdk, 'bin/cache/flutter_tools.snapshot');
  const packages = win32.join(sdk, 'packages/flutter_tools/.dart_tool/package_config.json');
  const dart = win32.join(sdk, 'bin/cache/dart-sdk/bin/dart.exe');
  const files = new Set([launcher, snapshot, packages, dart]);
  const expected = {executable: dart, args: [`--packages=${packages}`, snapshot], env: {FLUTTER_ROOT: sdk}};
  assert.deepEqual(flutterCommand('win32', launcher, '', (path) => files.has(path)), expected);
  assert.deepEqual(flutterCommand('win32', 'flutter', `C:\\other;"${win32.dirname(launcher)}"`, (path) => files.has(path)), expected);
  files.delete(snapshot);
  assert.throws(() => flutterCommand('win32', launcher, '', (path) => files.has(path)), /precache --web/);
  const exe = 'C:\\Programs and Tools\\flutter.exe';
  assert.deepEqual(flutterCommand('win32', exe, '', (path) => path === exe), {executable: exe, args: [], env: {}});
  assert.deepEqual(flutterCommand('darwin', '/a path/bin/flutter', ''), {executable: '/a path/bin/flutter', args: [], env: {}});
});

test('Android Flutter starts the renderer only when WebAssembly can compile', async () => {
  const source = readFileSync(new URL('../flutter/android-bootstrap.js', import.meta.url), 'utf8');
  const messages = {'en': ['Update WebView', 'Reopen Typologue'], 'zh-CN': ['Update in Chinese', 'Reopen in Chinese']};
  const element = (tag) => ({
    tag, children: [], attributes: {},
    append(...nodes) { this.children.push(...nodes); },
    setAttribute(name, value) { this.attributes[name] = value; },
  });

  for (const [locale, supported] of [['en', true], ['en', false], [null, false]]) {
    const document = {body: element('body'), documentElement: {}, createElement: element};
    const denied = {compile() { return Promise.reject(new Error('WebAssembly denied by policy')); }};
    const start = runInNewContext(`${source}\nstartFlutterOnAndroid;`, {
      document, localStorage: {getItem: () => locale}, WebAssembly: supported ? WebAssembly : denied,
      console: {warn() {}},
    });
    await start(messages);
    assert.equal(document.body.children.length, 1);
    const [result] = document.body.children;
    if (supported) {
      assert.equal(result.tag, 'script');
      assert.equal(result.src, 'flutter_engine_bootstrap.js');
    } else {
      const language = locale ?? 'zh-CN';
      assert.equal(document.documentElement.lang, language);
      assert.equal(result.tag, 'main');
      assert.equal(result.attributes.role, 'alert');
      assert.deepEqual(result.children.map(({textContent}) => textContent), messages[language]);
    }
  }
});

test('iOS bundle frameworks do not duplicate Tauri template SDK frameworks', () => {
  const iosConfig = JSON.parse(readFileSync(new URL('../src-tauri/tauri.ios.conf.json', import.meta.url), 'utf8'));
  const frameworks = iosConfig?.bundle?.iOS?.frameworks ?? [];
  const tauriBuiltinFrameworks = new Set([
    'CoreGraphics', 'Metal', 'MetalKit', 'QuartzCore', 'Security', 'UIKit', 'WebKit',
  ]);
  assert.equal(new Set(frameworks).size, frameworks.length);
  for (const framework of frameworks) {
    const normalized = framework.replace(/\.framework$/, '');
    assert.equal(tauriBuiltinFrameworks.has(normalized), false,
      `tauri.ios.conf.json must not duplicate built-in Tauri framework ${normalized}`);
  }
});

test('GitHub release workflow filters Windows NSIS installers without matching raw typologue.exe', () => {
  const workflow = readFileSync(new URL('../.github/workflows/build.yml', import.meta.url), 'utf8');
  assert.match(workflow, /-name "\*-setup-\*\.exe"/);
  assert.doesNotMatch(workflow, /-name "\*\.exe"/);
});

test('GitHub iOS workflow selects an Xcode with an available matching iOS runtime and verifies archive destinations', () => {
  const workflow = readFileSync(new URL('../.github/workflows/build.yml', import.meta.url), 'utf8');
  assert.match(workflow, /--sdk",\s*"iphoneos",\s*"--show-sdk-version"/);
  assert.match(workflow, /isAvailable/);
  assert.match(workflow, /-project src-tauri\/gen\/apple\/typologue\.xcodeproj -scheme typologue_iOS -showdestinations/);
  assert.match(workflow, /name:Any iOS Device/);
  assert.doesNotMatch(workflow, /simctl list runtimes --json \| grep -q/);
});

test('iOS build script packages unsigned xcarchive fallback when IPA is not directly exported', () => {
  const buildScript = readFileSync(new URL('./build.mjs', import.meta.url), 'utf8');
  assert.match(buildScript, /\.xcarchive\/Products\/Applications\//);
  assert.match(buildScript, /run\('ditto',\s*\['-c', '-k', '--sequesterRsrc', '--keepParent', 'Payload', destination\]/);
});

test('all app packaging manifests and lockfiles declare the same strict numeric version', () => {
  const read = (rel) => readFileSync(new URL(rel, import.meta.url), 'utf8');
  const tauriVersion = JSON.parse(read('../src-tauri/tauri.conf.json')).version;
  const packageJson = JSON.parse(read('../package.json'));
  const packageLock = JSON.parse(read('../package-lock.json'));
  const cargoToml = read('../src-tauri/Cargo.toml');
  const cargoLock = read('../src-tauri/Cargo.lock');
  const pubspec = read('../flutter/pubspec.yaml');

  assert.match(tauriVersion, /^\d+\.\d+\.\d+$/, 'tauri.conf.json version must be strict numeric MAJOR.MINOR.PATCH');
  assert.equal(packageJson.version, tauriVersion);
  assert.equal(packageLock.version, tauriVersion);
  assert.equal(packageLock.packages?.['']?.version, tauriVersion);
  assert.match(cargoToml, new RegExp(`^version\\s*=\\s*"${tauriVersion.replaceAll('.', '\\.')}"`, 'm'));
  assert.match(cargoLock, new RegExp(`name = "typologue"\\r?\\nversion = "${tauriVersion.replaceAll('.', '\\.')}"`, 'm'));
  assert.match(pubspec, new RegExp(`^version:\\s*${tauriVersion.replaceAll('.', '\\.')}\\s*$`, 'm'));

  const workflow = read('../.github/workflows/build.yml');
  assert.match(workflow, /Verify release tag matches app version manifests/);
});

test('Flutter web bootstrap forces CanvasKit CPU software rasterization without inline scripts', () => {
  const bootstrap = readFileSync(new URL('../flutter/web/flutter_bootstrap.js', import.meta.url), 'utf8');
  assert.match(bootstrap, /\{\{flutter_js\}\}/);
  assert.match(bootstrap, /\{\{flutter_build_config\}\}/);
  assert.match(bootstrap, /canvasKitForceCpuOnly:\s*true/);
  const indexHtml = readFileSync(new URL('../flutter/web/index.html', import.meta.url), 'utf8');
  assert.doesNotMatch(indexHtml, /<script(?![^>]*\bsrc=)/i);
});

test('Linux desktop entrypoint disables WebKitGTK DMABUF renderer by default when unset', () => {
  const mainRs = readFileSync(new URL('../src-tauri/src/main.rs', import.meta.url), 'utf8');
  assert.match(mainRs, /#\[cfg\(target_os = "linux"\)\]/);
  assert.match(mainRs, /var_os\("WEBKIT_DISABLE_DMABUF_RENDERER"\)\.is_none\(\)/);
  assert.match(mainRs, /set_var\("WEBKIT_DISABLE_DMABUF_RENDERER",\s*"1"\)/);
});

test('resource file pickers accept .gguf alongside .typopack and .tar across desktop, Android, and iOS', () => {
  const read = (rel) => readFileSync(new URL(rel, import.meta.url), 'utf8');
  const dialog = read('../src-tauri/src/resource_install/dialog.rs');
  assert.match(dialog, /&?\["typopack", "tar", "gguf"\]/);
  assert.match(dialog, /mobile_filename_matches\(&filename, "\.gguf"\)/);
  const androidHost = read('../src-tauri/gen/android/app/src/main/java/org/typologue/desktop/MobileHost.kt');
  assert.match(androidHost, /add\("\.gguf"\)/);
  const iosDocRs = read('../src-tauri/src/platform/ios/document.rs');
  assert.match(iosDocRs, /mobile_filename_matches\(filename, "\.gguf"\)/);
  const iosDocM = read('../src-tauri/src/platform/ios/document.m');
  assert.match(iosDocM, /org\.typologue\.desktop\.gguf-model/);
  const iosPlist = read('../src-tauri/Info.ios.plist');
  assert.match(iosPlist, /<string>gguf<\/string>/);
});
