import {spawnSync} from 'node:child_process';
import {cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {ensureFlutterCjkFont} from './fetch_flutter_fonts.mjs';
import {browserBuild, bundledArtifacts, desktopBuild, flutterCommand, tauriBuildArguments} from './build-platform.mjs';

const app = fileURLToPath(new URL('../', import.meta.url));
const [frontend, ...options] = process.argv.slice(2);
const flags = new Set(options);
const android = flags.has('--android');
const ios = flags.has('--ios');
const mobile = android || ios;
const browser = flags.has('--browser');
// The stock Android 11 WebView ships with Chromium 83.
const androidWebView = 'chrome83';
if (!['web', 'flutter'].includes(frontend) ||
    options.some((flag) => !['--android', '--ios', '--browser', '--debug', '--no-bundle', '--ui-only'].includes(flag)) ||
    (android && ios) || (mobile && flags.has('--no-bundle')) ||
    (browser && (mobile || flags.has('--no-bundle') || flags.has('--ui-only')))) {
  throw new Error('Usage: npm run build -- web|flutter [--android | --ios | --browser | --no-bundle] [--debug] [--ui-only]');
}
if (ios && process.platform !== 'darwin' && !flags.has('--ui-only')) {
  throw new Error('iOS packaging requires Xcode on macOS');
}
const stage = join(app, 'src-tauri/generated');
const desktop = mobile || browser ? undefined : desktopBuild(process.platform);
let temporary;
let desktopLock;
const env = {...process.env, CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS || '2', TYPOLOGUE_FRONTEND: frontend};
let target = env.CARGO_BUILD_TARGET;
let browserPlan = browser ? browserBuild(process.platform, {debug: flags.has('--debug'), target}) : undefined;
if (!mobile && process.platform === 'linux' && (!browser || browserPlan.platform === 'linux')) {
  if (env.TYPOLOGUE_LINUX_SYSROOT) {
    if (process.arch !== 'x64') throw new Error('The Ubuntu 22.04 sysroot build targets Linux x86_64');
    const sysroot = resolve(env.TYPOLOGUE_LINUX_SYSROOT);
    const libraryPath = join(sysroot, 'usr/lib/x86_64-linux-gnu');
    const compiler = join(app, 'scripts/linux-sysroot-cc.sh');
    if (!browser && !existsSync(join(libraryPath, 'pkgconfig/webkit2gtk-4.1.pc'))) {
      throw new Error('Install the Ubuntu 22.04 WebKitGTK development packages in the sysroot');
    }
    target = 'x86_64-unknown-linux-gnu';
    if (browser) browserPlan = browserBuild(process.platform, {debug: flags.has('--debug'), target});
    Object.assign(env, {
      TYPOLOGUE_LINUX_SYSROOT: sysroot,
      TYPOLOGUE_MINIMUM_GLIBC: '2.35',
      CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER: compiler,
      CC_x86_64_unknown_linux_gnu: compiler,
      PKG_CONFIG_SYSROOT_DIR: sysroot,
      PKG_CONFIG_LIBDIR: `${libraryPath}/pkgconfig:${sysroot}/usr/share/pkgconfig`,
    });
  } else {
    const host = spawnSync('getconf', ['GNU_LIBC_VERSION'], {encoding: 'utf8'});
    if (host.status !== 0 || !/^glibc [0-9]+\.[0-9]+/.test(host.stdout)) throw new Error('Unable to identify host glibc');
    env.TYPOLOGUE_MINIMUM_GLIBC = host.stdout.trim().split(' ')[1];
  }
}

function run(command, arguments_, cwd = app, options = {}) {
  const result = spawnSync(command, arguments_, {cwd, env, stdio: 'inherit', ...options});
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} exited with status ${result.status}`);
  return result.stdout;
}

function runNode(entry, args) {
  run(process.execPath, [join(app, 'node_modules', entry), ...args]);
}

function cargoOutput(configuration) {
  const {target_directory: directory} = JSON.parse(run('cargo', [
    'metadata', '--locked', '--no-deps', '--format-version', '1',
  ], join(app, 'src-tauri'), {encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit']}));
  return join(directory, ...(target ? [target] : []), configuration);
}

function verifyGlibc(executable) {
  const glibc = env.TYPOLOGUE_MINIMUM_GLIBC;
  if (process.platform !== 'linux' || !glibc) return;
  const symbols = spawnSync('readelf', ['--version-info', executable], {encoding: 'utf8'});
  if (symbols.status !== 0) throw new Error('Unable to inspect executable glibc version requirements');
  const cap = glibc.split('.').map(Number);
  const incompatible = [...symbols.stdout.matchAll(/Name: GLIBC_(\d+)\.(\d+)/g)].find(([, major, minor]) =>
    Number(major) > cap[0] || (Number(major) === cap[0] && Number(minor) > cap[1]));
  if (incompatible) throw new Error(`Executable requires GLIBC_${incompatible[1]}.${incompatible[2]} despite baseline ${glibc}`);
}

function publishBrowserPackage(plan, executable) {
  const artifacts = join(app, 'artifacts', 'browser', frontend, plan.configuration);
  const platform = target ?? `${process.platform}-${process.arch}`;
  const name = `Typologue-browser-${frontend}-${platform}.tar`;
  mkdirSync(artifacts, {recursive: true});
  const staging = mkdtempSync(join(artifacts, '.browser-build-'));
  try {
    const packageRoot = join(staging, 'package');
    mkdirSync(packageRoot);
    const scripts = ['launch.mjs', 'browser-launcher.mjs', 'browser-engine.mjs',
      'browser-server.mjs', 'browser-socket.mjs', 'browser-bridge.js'];
    for (const file of scripts) cpSync(join(app, 'scripts', file), join(packageRoot, file));
    cpSync(executable, join(packageRoot, plan.executable));
    cpSync(join(stage, 'ui'), join(packageRoot, 'ui'), {recursive: true});
    const archive = join(staging, name);
    run('tar', ['-cf', name, '-C', 'package', '.'], staging);
    const destination = join(artifacts, name);
    renameSync(archive, destination);
    process.stdout.write(`Browser package: ${destination}\n`);
  } finally {
    rmSync(staging, {recursive: true, force: true});
  }
}

function stageMobileRuntime(platform, target, runtime) {
  const variable = `TYPOLOGUE_${platform.toUpperCase()}_${runtime.toUpperCase()}_ROOT`;
  if (!env[variable]) return;
  const root = resolve(env[variable]);
  const directory = join(root, target);
  const archive = join(directory, runtime === 'inference' ? 'libtypologue_gguf.a' : `libtypologue_mobile_${runtime}.a`);
  const licenses = join(directory, 'licenses');
  if (!existsSync(archive)) throw new Error(`Missing ${runtime} runtime: ${archive}`);
  if (!existsSync(licenses)) throw new Error(`Missing ${runtime} runtime licenses: ${licenses}`);
  cpSync(licenses, join(stage, 'ui', 'licenses', `${platform}-${runtime}`), {recursive: true});
  // Tauri forwards TAURI_ variables to the Cargo command in its native build scripts.
  env[`TAURI_${variable}`] = root;
}

if (process.platform === 'linux' && process.env.TYPOLOGUE_BUILD_LOCKED !== '1') {
  const lock = join(app, 'src-tauri/.build.lock');
  const result = spawnSync('flock', ['--nonblock', '--conflict-exit-code', '75', lock,
    process.execPath, fileURLToPath(import.meta.url), frontend, ...options], {
    env: {...process.env, TYPOLOGUE_BUILD_LOCKED: '1'}, stdio: 'inherit',
  });
  if (result.error) throw result.error;
  if (result.status === 75) throw new Error('Another Typologue build owns the staging directory');
  process.exit(result.status ?? 1);
}

try {
  if (process.platform !== 'linux') {
    mkdirSync(stage, {recursive: true});
    const lock = join(stage, '.build.lock');
    try {
      mkdirSync(lock);
    } catch (error) {
      if (error.code === 'EEXIST') throw new Error(`Another Typologue build owns the staging directory: ${lock}`, {cause: error});
      throw error;
    }
    desktopLock = lock;
  }
  temporary = mkdtempSync(join(app, 'src-tauri/.stage-'));
  const ui = join(temporary, 'ui');
  if (frontend === 'web') {
    runNode('typescript/bin/tsc', ['--project', 'web/tsconfig.json']);
    runNode('vite/bin/vite.js', ['build', 'web', '--outDir', ui, ...(android ? ['--target', androidWebView] : [])]);
  } else {
    const flutter = flutterCommand(process.platform, process.env.TYPOLOGUE_FLUTTER || 'flutter', process.env.PATH);
    const root = join(app, 'flutter');
    const locales = join(root, 'assets/i18n');
    mkdirSync(locales, {recursive: true});
    for (const locale of ['en', 'zh-CN']) {
      cpSync(join(app, `shared/i18n/${locale}.json`), join(locales, `${locale}.json`));
    }
    cpSync(join(app, 'shared/kanji/kanjivg-components.json'), join(root, 'assets/kanji-components.json'));
    const fonts = join(root, 'assets/fonts');
    mkdirSync(fonts, {recursive: true});
    const fontSource = process.env.TYPOLOGUE_CJK_FONT_DIR ? resolve(process.env.TYPOLOGUE_CJK_FONT_DIR) : join(app, 'shared/fonts');
    const cjkFont = await ensureFlutterCjkFont(fontSource);
    cpSync(cjkFont, join(fonts, 'NotoSansCJKsc-Regular.otf'));
    cpSync(join(app, 'shared/fonts/DejaVuSans-IPA.ttf'), join(fonts, 'DejaVuSans-IPA.ttf'));
    const flutterEnv = {env: {...env, ...flutter.env}};
    run(flutter.executable, [...flutter.args, 'pub', 'get'], root, flutterEnv);
    run(flutter.executable, [...flutter.args, 'build', 'web', '--release', '--base-href', '/', '--no-web-resources-cdn', '--output', ui], root, flutterEnv);
    if (android) {
      const messages = Object.fromEntries(['en', 'zh-CN'].map((locale) => {
        const catalog = JSON.parse(readFileSync(join(locales, `${locale}.json`), 'utf8'));
        return [locale, [catalog['android.webview_required'], catalog['android.webview_update']]];
      }));
      const bootstrap = join(ui, 'flutter_bootstrap.js');
      const launcher = readFileSync(join(root, 'android-bootstrap.js'), 'utf8');
      renameSync(bootstrap, join(ui, 'flutter_engine_bootstrap.js'));
      writeFileSync(bootstrap, `${launcher}\nstartFlutterOnAndroid(${JSON.stringify(messages)});\n`);
    }
  }
  if (frontend === 'flutter') {
    cpSync(join(app, 'web/public/typologue-epub.js'), join(ui, 'typologue-epub.js'));
    cpSync(join(app, 'web/public/typologue-input-preview.js'), join(ui, 'typologue-input-preview.js'));
    cpSync(join(app, 'web/public/typologue-study-keyboard.js'), join(ui, 'typologue-study-keyboard.js'));
    cpSync(join(app, 'shared/licenses/NotoSansCJK-LICENSE.txt'), join(ui, 'NotoSansCJK-LICENSE.txt'));
  }
  mkdirSync(join(ui, 'licenses'), {recursive: true});
  cpSync(join(app, 'shared/licenses/kanjivg.txt'), join(ui, 'licenses', 'kanjivg.txt'));
  cpSync(join(app, 'shared/licenses/DejaVu-LICENSE.txt'), join(ui, 'licenses', 'DejaVu-LICENSE.txt'));
  writeFileSync(join(ui, 'typologue-frontend.json'), JSON.stringify({frontend}) + '\n');
  mkdirSync(stage, {recursive: true});
  // Tauri resolves a single UI asset root; language packs are always loaded externally at runtime.
  for (const name of ['ui', 'pack']) rmSync(join(stage, name), {recursive: true, force: true});
  cpSync(ui, join(stage, 'ui'), {recursive: true});
  if (flags.has('--ui-only')) process.exitCode = 0;
  else if (android) {
    const abi = env.TYPOLOGUE_ANDROID_TARGET || 'aarch64';
    if (!['aarch64', 'x86_64'].includes(abi)) {
      throw new Error('TYPOLOGUE_ANDROID_TARGET must be aarch64 or x86_64');
    }
    stageMobileRuntime('android', `${abi}-linux-android`, 'translation');
    stageMobileRuntime('android', `${abi}-linux-android`, 'speech');
    stageMobileRuntime('android', `${abi}-linux-android`, 'inference');
    rmSync(join(app, 'src-tauri/gen/android/app/src/main/assets/pack'), {recursive: true, force: true});
    const profile = flags.has('--debug') ? 'debug' : 'release';
    const arguments_ = ['android', 'build', '--ci', '--apk', '--target', abi];
    if (flags.has('--debug')) arguments_.push('--debug');
    runNode('@tauri-apps/cli/tauri.js', arguments_);
    const config = JSON.parse(readFileSync(join(app, 'src-tauri/tauri.conf.json'), 'utf8'));
    const gradle = join(app, 'src-tauri/gen/android/app/build/outputs/apk/universal', profile);
    const releaseApk = join(gradle, 'app-universal-release.apk');
    const source = profile === 'debug'
      ? join(gradle, 'app-universal-debug.apk')
      : (existsSync(releaseApk) ? releaseApk : join(gradle, 'app-universal-release-unsigned.apk'));
    const artifacts = join(app, 'artifacts/android', frontend, profile);
    mkdirSync(artifacts, {recursive: true});
    cpSync(source, join(artifacts, `${config.productName}_${config.version}_${abi}-${frontend}.apk`));
    process.stdout.write(`Artifacts: ${artifacts}\n`);
  } else if (ios) {
    const iosTarget = env.TYPOLOGUE_IOS_TARGET || 'aarch64';
    const architectures = new Map([
      ['aarch64', ['arm64', 'aarch64-apple-ios']],
      ['aarch64-sim', ['arm64-sim', 'aarch64-apple-ios-sim']],
      ['x86_64', ['x86_64', 'x86_64-apple-ios']],
    ]);
    const selected = architectures.get(iosTarget);
    if (!selected) throw new Error('TYPOLOGUE_IOS_TARGET must be aarch64, aarch64-sim, or x86_64');
    const [arch, rustTarget] = selected;
    stageMobileRuntime('ios', rustTarget, 'translation');
    stageMobileRuntime('ios', rustTarget, 'speech');
    stageMobileRuntime('ios', rustTarget, 'inference');
    const project = join(app, 'src-tauri/gen/apple');
    if (!existsSync(join(project, 'typologue.xcodeproj/project.pbxproj'))) {
      throw new Error('Initialize the iOS project with npm run tauri -- ios init');
    }
    const icons = join(temporary, 'icons');
    runNode('@tauri-apps/cli/tauri.js', ['icon', join(app, 'src-tauri/icons/icon.png'), '--output', icons]);
    cpSync(join(icons, 'ios'), join(project, 'Assets.xcassets/AppIcon.appiconset'), {recursive: true});
    rmSync(join(project, 'assets/pack'), {recursive: true, force: true});

    const profile = flags.has('--debug') ? 'debug' : 'release';
    const args = ['ios', 'build', '--ci', '--no-sign', '--target', iosTarget];
    if (flags.has('--debug')) args.push('--debug');
    runNode('@tauri-apps/cli/tauri.js', args);

    const config = JSON.parse(readFileSync(join(app, 'src-tauri/tauri.conf.json'), 'utf8'));
    const simulator = iosTarget !== 'aarch64';
    const extension = simulator ? 'app' : 'ipa';
    const source = join(project, 'build', arch, `${config.productName}.${extension}`);
    const artifacts = join(app, 'artifacts/ios', frontend, profile);
    const destination = join(artifacts, `${config.productName}_${config.version}_${arch}-${frontend}.${extension}`);
    mkdirSync(artifacts, {recursive: true});
    if (simulator) rmSync(destination, {recursive: true, force: true});
    if (!simulator && !existsSync(source)) {
      const appBundle = [
        join(project, 'build', arch, `${config.productName}.xcarchive/Products/Applications/${config.productName}.app`),
        join(project, 'build', `${arch}-${profile}.xcarchive/Products/Applications/${config.productName}.app`),
        join(project, 'build', `${config.productName}.xcarchive/Products/Applications/${config.productName}.app`),
        join(project, 'build', arch, `${config.productName}.app`),
      ].find((candidate) => existsSync(candidate));
      if (!appBundle) throw new Error(`Missing iOS archive output: ${source}`);
      const payloadStage = mkdtempSync(join(temporary, 'ipa-'));
      mkdirSync(join(payloadStage, 'Payload'), {recursive: true});
      cpSync(appBundle, join(payloadStage, 'Payload', `${config.productName}.app`), {recursive: true, verbatimSymlinks: true});
      rmSync(destination, {force: true});
      run('ditto', ['-c', '-k', '--sequesterRsrc', '--keepParent', 'Payload', destination], payloadStage);
    } else {
      cpSync(source, destination, {recursive: simulator, verbatimSymlinks: true});
    }
    process.stdout.write(`Artifacts: ${artifacts}\n`);
  } else if (browser) {
    run('cargo', browserPlan.args, join(app, 'src-tauri'));
    const executable = join(cargoOutput(browserPlan.configuration), browserPlan.executable);
    if (browserPlan.platform === 'linux') verifyGlibc(executable);
    publishBrowserPackage(browserPlan, executable);
  } else {
    const configuration = flags.has('--debug') ? 'debug' : 'release';
    const buildOutput = cargoOutput(configuration);
    const artifacts = join(app, 'artifacts', frontend, configuration);
    if (desktop.icon) {
      const icons = join(temporary, 'icons');
      runNode('@tauri-apps/cli/tauri.js', ['icon', join(app, 'src-tauri/icons/icon.png'), '--output', icons]);
      mkdirSync(join(stage, 'icons'), {recursive: true});
      cpSync(join(icons, desktop.icon), join(stage, 'icons', desktop.icon));
    }
    const glibc = process.platform === 'linux' ? env.TYPOLOGUE_MINIMUM_GLIBC : undefined;
    runNode('@tauri-apps/cli/tauri.js', tauriBuildArguments(desktop, {
      debug: flags.has('--debug'), noBundle: flags.has('--no-bundle'), target, glibc,
    }));
    const executable = join(buildOutput, desktop.executable);
    verifyGlibc(executable);
    const config = JSON.parse(readFileSync(join(app, 'src-tauri/tauri.conf.json'), 'utf8'));
    const packages = flags.has('--no-bundle') ? [] : bundledArtifacts(desktop, buildOutput, config, frontend);
    mkdirSync(artifacts, {recursive: true});
    cpSync(executable, join(artifacts, desktop.executable));
    rmSync(join(artifacts, 'pack'), {recursive: true, force: true});
    for (const item of packages) {
      const destination = join(artifacts, item.name);
      if (item.directory) rmSync(destination, {recursive: true, force: true});
      cpSync(item.source, destination, {recursive: item.directory ?? false, verbatimSymlinks: true});
    }
    process.stdout.write(`Artifacts: ${artifacts}\n`);
  }
} finally {
  try {
    if (temporary) rmSync(temporary, {recursive: true, force: true});
  } finally {
    if (desktopLock) rmSync(desktopLock, {recursive: true, force: true});
  }
}
