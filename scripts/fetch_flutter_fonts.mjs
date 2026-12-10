import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, readFileSync, renameSync, unlinkSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

const app = fileURLToPath(new URL('../', import.meta.url));
const fontsDir = join(app, 'shared/fonts');
const target = join(fontsDir, 'NotoSansCJKsc-Regular.otf');
const FONT_URL = 'https://raw.githubusercontent.com/notofonts/noto-cjk/Sans2.004/Sans/OTF/SimplifiedChinese/NotoSansCJKsc-Regular.otf';
const EXPECTED_SHA256 = '2c76254f6fc379fddfce0a7e84fb5385bb135d3e399294f6eeb6680d0365b74b';

function sha256(file) {
  return createHash('sha256').update(readFileSync(file)).digest('hex');
}

export async function ensureFlutterCjkFont(directory = fontsDir) {
  const dest = join(directory, 'NotoSansCJKsc-Regular.otf');
  if (existsSync(dest)) {
    if (sha256(dest) === EXPECTED_SHA256) return dest;
    throw new Error(`Checksum mismatch for ${dest}`);
  }
  mkdirSync(directory, {recursive: true});
  process.stdout.write(`Fetching pinned NotoSansCJKsc-Regular.otf (Sans2.004)...\n`);
  const response = await fetch(FONT_URL);
  if (!response.ok) throw new Error(`Failed to fetch ${FONT_URL}: HTTP ${response.status}`);
  const bytes = Buffer.from(await response.arrayBuffer());
  const actual = createHash('sha256').update(bytes).digest('hex');
  if (actual !== EXPECTED_SHA256) {
    throw new Error(`Downloaded NotoSansCJKsc-Regular.otf sha256 ${actual} != ${EXPECTED_SHA256}`);
  }
  const tmp = `${dest}.tmp.${process.pid}`;
  try {
    writeFileSync(tmp, bytes);
    renameSync(tmp, dest);
  } catch (error) {
    if (existsSync(tmp)) unlinkSync(tmp);
    throw error;
  }
  return dest;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  await ensureFlutterCjkFont();
  process.stdout.write(`Ready: ${target}\n`);
}
