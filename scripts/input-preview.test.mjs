import {strict as assert} from 'node:assert';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {runInNewContext} from 'node:vm';

const asset = readFileSync(new URL('../web/public/typologue-input-preview.js', import.meta.url), 'utf8');
const window = {};
runInNewContext(asset, {window, TextEncoder});
const project = (...args) => ({...window.typologueInputPreview.project(...args)});
const collect = (...args) => JSON.parse(JSON.stringify(window.typologueInputPreview.collect(...args)));
const hint = (...args) => window.typologueInputPreview.hint(...args);
const slidingWindow = (...args) => window.typologueInputPreview.slidingWindow(...args);
const romajiRules = JSON.parse(
  readFileSync(new URL('../shared/rules/japanese-romaji.json', import.meta.url), 'utf8'),
);
const cursor = (sentence = 0, unit = 0, typed = '', complete = false) => ({sentence, unit, typed, complete});
const result = (sentence, unit, typed, complete, rejected = false) => ({...cursor(sentence, unit, typed, complete), rejected});
const row = (...units) => ({units: units.map(([text, ...keys]) => ({text, keys}))});

test('replays a Japanese alias from the authoritative partial cursor and retains the prefix after rejection', () => {
  const plan = [row(['し', 'shi', 'si'], ['猫', 'neko'])];
  const checkpoint = Object.freeze({...cursor(0, 0, 's'), accepted: 1, errors: 0, sequence: 9});

  assert.deepEqual(project(checkpoint, ['X'], 'ja', 'direct', plan), result(0, 0, 's', false, true));
  assert.deepEqual(project(checkpoint, ['X', 'I', 'N', 'e'], 'ja', 'direct', plan), result(0, 1, 'ne', false));
  assert.deepEqual(project(checkpoint, ['H'], 'ja', 'direct', plan), result(0, 0, 'sh', false));
  assert.deepEqual(checkpoint, {...cursor(0, 0, 's'), accepted: 1, errors: 0, sequence: 9});
});

test('finishes an exact spelling even when it prefixes another and skips display-only units', () => {
  const plan = [
    row(['ん', 'n', 'nn'], ['、'], [' ']),
    row(['。']),
    row(['「'], ['っき', 'kki'], ['」']),
    row(['。']),
  ];
  const pending = Object.freeze(['N', 'k', 'K', 'i']);

  assert.deepEqual(project(cursor(), ['N'], 'ja', 'direct', plan), result(2, 1, '', false));
  assert.deepEqual(project(cursor(), pending, 'ja', 'direct', plan), result(4, 0, '', true));
  assert.deepEqual(project(cursor(), [...pending, 'z'], 'ja', 'direct', plan), result(4, 0, '', true));
  assert.deepEqual(project(cursor(4, 0, '', true), [], 'ja', 'direct', plan), result(4, 0, '', true));
});

test('applies pinned overrides including strict spellings, explicit punctuation and empty overrides', () => {
  const plan = [row(['し', 'shi', 'si'], ['猫', 'neko'], ['。'], ['ね', 'ne'])];
  const inputKeys = [[['shi'], [], ['.']]];

  assert.deepEqual(project(cursor(), ['s', 'i'], 'ja', 'direct', plan, inputKeys), result(0, 0, 's', false, true));
  assert.deepEqual(project(cursor(), ['s', 'h', 'i'], 'ja', 'direct', plan, inputKeys), result(0, 2, '', false));
  assert.deepEqual(project(cursor(), ['s', 'h', 'i', '.', 'N', 'E'], 'ja', 'direct', plan, inputKeys), result(1, 0, '', true));
});

test('folds English case but retains Dubeolsik shift in non-ASCII Korean units', () => {
  const english = [row(['HELLO', 'hello'], [' ', ' '], ['!', '!'])];
  assert.deepEqual(project(cursor(), ['h', 'E', 'l'], 'en', undefined, english), result(0, 0, 'hel', false));
  assert.deepEqual(project(cursor(0, 0, 'hel'), ['L', 'O', ' ', '!'], 'en', 'direct', english), result(1, 0, '', true));

  const korean = [row(['까', 'Rk'], ['A', 'a'], ['A한', 'A'], ['가', 'rk'])];
  assert.deepEqual(project(cursor(), ['r'], 'ko', 'direct', korean), result(0, 0, '', false, true));
  assert.deepEqual(project(cursor(), ['R', 'K'], 'ko', 'direct', korean), result(0, 0, 'R', false, true));
  assert.deepEqual(project(cursor(), ['R', 'k', 'A', 'a'], 'ko', 'direct', korean), result(0, 2, '', false, true));
  assert.deepEqual(project(cursor(), ['R', 'k', 'A', 'A', 'r', 'k'], 'ko', 'direct', korean), result(1, 0, '', true));
});

test('commits Japanese IME graphemes using NFC and punctuation from the pinned plan', () => {
  const plan = [row(['がく', 'gaku'], ['。'], ['鳥', 'tori'])];
  const inputKeys = [[['がく'], ['。'], ['鳥']]];

  assert.deepEqual(project(cursor(), ['か\u3099'], 'ja', 'japaneseIme', plan, inputKeys), result(0, 0, 'が', false));
  assert.deepEqual(project(cursor(0, 0, 'が'), ['く', '。'], 'ja', 'japaneseIme', plan, inputKeys), result(0, 2, '', false));
  assert.deepEqual(project(cursor(0, 0, 'が'), ['く', '.', '。', '鳥'], 'ja', 'japaneseIme', plan, inputKeys), result(1, 0, '', true));
});

test('invalid direct keys and malformed IME commits never move or erase the real cursor', () => {
  const direct = [row(['cat', 'cat'])];
  for (const key of ['', 'at', 'é', '\n', 'a\n', '\x7f', 'ArrowRight', null]) {
    assert.deepEqual(project(cursor(0, 0, 'c'), [key], 'en', 'direct', direct), result(0, 0, 'c', false, true));
  }

  const tooLong = 'é' + '\u0301'.repeat(32);
  for (const key of ['', '猫鳥', '\r\n', '\u0085', '\ud800', tooLong]) {
    const ime = [row([key, key])];
    assert.deepEqual(project(cursor(), [key], 'ja', 'japaneseIme', ime), result(0, 0, '', false, true));
  }
  for (const key of ['👨‍👩‍👧‍👦', 'é' + '\u0301'.repeat(31)]) {
    const ime = [row([key, key])];
    assert.deepEqual(project(cursor(), [key], 'ja', 'japaneseIme', ime), result(1, 0, '', true));
  }
});

test('collects spelling variants and aggregated mistakes up to the next sentence', () => {
  const plan = [row(['し', 'shi', 'si'], ['、'], ['猫', 'neko']), row(['です', 'desu'])];
  const input = ['x', 'x', 'I', 'N', 'e', 'a', 'k', 'o', 'd'];

  assert.deepEqual(collect(cursor(0, 0, 's'), input, 'ja', 'direct', plan), {
    consumed: 8,
    batch: {
      checkpoint: cursor(1),
      completed: [{unit: 0, variant: 1, mistakes: 2}, {unit: 2, variant: 0, mistakes: 1}],
      tailMistakes: 0, acceptedDelta: 5, errorDelta: 3, lastRejected: false,
    },
  });
  assert.deepEqual(collect(cursor(1), input.slice(8), 'ja', 'direct', plan), {
    consumed: 1,
    batch: {
      checkpoint: cursor(1, 0, 'd'), completed: [],
      tailMistakes: 0, acceptedDelta: 1, errorDelta: 0, lastRejected: false,
    },
  });
});

test('bounds mistake batches and stores only the normalized IME prefix', () => {
  const plan = [row(['がく'])];
  const inputKeys = [[['がく']]];

  assert.deepEqual(collect(cursor(), ['か\u3099', ...Array(40).fill('a')], 'ja', 'japaneseIme', plan, inputKeys), {
    consumed: 32,
    batch: {
      checkpoint: cursor(0, 0, 'が'), completed: [],
      tailMistakes: 31, acceptedDelta: 1, errorDelta: 31, lastRejected: true, tailImeOffsets: [3],
    },
  });
  assert.deepEqual(collect(cursor(), ['猫鳥', '\r\n'], 'ja', 'japaneseIme', plan, inputKeys), {consumed: 2});
});

test('includes IME prefix boundaries when combining commits form a single grapheme', () => {
  const spelling = 'x\u0303';
  assert.deepEqual(collect(cursor(), ['x', '\u0303'], 'ja', 'japaneseIme', [row([spelling])], [[[spelling]]]), {
    consumed: 2,
    batch: {
      checkpoint: cursor(1, 0, '', true),
      completed: [{unit: 0, variant: 0, mistakes: 0, imeOffsets: [1, 3]}],
      tailMistakes: 0, acceptedDelta: 2, errorDelta: 0, lastRejected: false,
    },
  });
});

test('matches complete Japanese lenient romaji rules and emits spelling in batches', () => {
  const plan = [{
    units: [
      {text: 'お茶', reading: 'おちゃ', keys: ['ocha']},
      {text: '少々', reading: 'しょうしょう', keys: ['shoushou']},
      {text: '先輩', reading: 'せんぱい', keys: ['sennpai']},
      {text: 'いらっしゃいませ', keys: ['irasshaimase']},
    ],
  }];
  // Mixed Kunrei / Nihon / Hepburn / compositional / sokuon / single-n
  assert.deepEqual(
    collect(cursor(), Array.from('ocya'), 'ja', 'direct', plan, undefined, romajiRules),
    {
      consumed: 4,
      batch: {
        checkpoint: cursor(0, 1, '', false),
        completed: [{unit: 0, variant: 0, spelling: 'ocya', mistakes: 0}],
        tailMistakes: 0, acceptedDelta: 4, errorDelta: 0, lastRejected: false,
      },
    },
  );
  assert.deepEqual(
    project(cursor(0, 1), Array.from('syoushou'), 'ja', 'direct', plan, undefined, romajiRules),
    result(0, 2, '', false),
  );
  assert.deepEqual(
    project(cursor(0, 2), Array.from('senpai'), 'ja', 'direct', plan, undefined, romajiRules),
    result(0, 3, '', false),
  );
  assert.deepEqual(
    project(cursor(0, 3), Array.from('iraltusyaimase'), 'ja', 'direct', plan, undefined, romajiRules),
    result(1, 0, '', true),
  );
  // Strict mode (no romajiRules) rejects otya / ocya / syoushou / senpai
  assert.equal(project(cursor(), Array.from('ot'), 'ja', 'direct', plan).rejected, true);
  // Dynamic progress hints follow the learner's chosen lenient path
  assert.equal(hint(plan[0].units[1], ['shoushou'], '', romajiRules), 'shoushou');
  assert.equal(hint(plan[0].units[1], ['shoushou'], 'sy', romajiRules), 'syoushou');
  assert.equal(hint(plan[0].units[1], ['shoushou'], 'syousy', romajiRules), 'syousyou');
  assert.equal(hint(plan[0].units[2], ['sennpai'], 'sen', romajiRules), 'sennpai');
  assert.equal(hint(plan[0].units[2], ['sennpai'], 'senp', romajiRules), 'senpai');

  // GBoard/Mozc double-n (`nn`), apostrophe (`n'`), `xn`, and cross-unit single-n before consonant
  const moraicPlan = [{
    units: [
      {text: '日本', reading: 'にほん', keys: ['nihon']},
      {text: '語', reading: 'ご', keys: ['go']},
      {text: 'すみません', keys: ['sumimasen']},
    ],
  }];
  // GBoard double-n on legacy single-n keys
  assert.deepEqual(
    project(cursor(), Array.from('nihonngosumimasenn'), 'ja', 'direct', moraicPlan, undefined, romajiRules),
    result(1, 0, '', true),
  );
  // Cross-unit single-n auto-commit before consonant `g` + apostrophe `n'` at end
  assert.deepEqual(
    project(cursor(), Array.from("nihongosumimasen'"), 'ja', 'direct', moraicPlan, undefined, romajiRules),
    result(1, 0, '', true),
  );
  // Cross-unit batch collection records elided single-n spelling cleanly
  const collected = collect(cursor(), Array.from('nihong'), 'ja', 'direct', moraicPlan, undefined, romajiRules);
  assert.equal(collected.consumed, 6);
  assert.equal(collected.batch.completed.length, 1);
  assert.equal(collected.batch.completed[0].spelling, 'nihon');
  assert.deepEqual(collected.batch.checkpoint, {sentence: 0, unit: 1, typed: 'g', complete: false});
  // Hint upgrades legacy single-n final moraic-n to canonical `nn`
  assert.equal(hint(moraicPlan[0].units[2], ['sumimasen'], '', romajiRules), 'sumimasenn');
});

test('slidingWindow caps mobile to 6 and desktop to 12 chars with edge opacity fade', () => {
  const irasshaimase = [{keys: ['irasshaimase']}];
  // Desktop fits all 12 chars without clipping
  const wide = slidingWindow(irasshaimase, 0, 'irassh', 'irasshaimase', 12);
  assert.equal(wide.items.length, 12);
  assert.equal(wide.clippedLeft, false);
  assert.equal(wide.clippedRight, false);
  assert.equal(wide.items.map((item) => item.ch).join(''), 'irasshaimase');
  assert.equal(wide.items[6].role, 'next');
  assert.equal(wide.items[6].opacity, 1);

  // Mobile slices to at most 6 chars and fades left/right boundary characters
  const mobileStart = slidingWindow(irasshaimase, 0, '', 'irasshaimase', 6);
  assert.equal(mobileStart.items.length, 6);
  assert.equal(mobileStart.items.map((item) => item.ch).join(''), 'irassh');
  assert.equal(mobileStart.clippedLeft, false);
  assert.equal(mobileStart.clippedRight, true);
  assert.equal(mobileStart.items[0].role, 'next');
  assert.equal(mobileStart.items[0].opacity, 1);
  assert.ok(mobileStart.items[5].opacity < 0.35);
  assert.ok(mobileStart.items[4].opacity < 0.7);

  const mobileMid = slidingWindow(irasshaimase, 0, 'irassh', 'irasshaimase', 6);
  assert.equal(mobileMid.items.length, 6);
  assert.equal(mobileMid.clippedLeft, true);
  assert.equal(mobileMid.clippedRight, true);
  assert.equal(mobileMid.items.map((item) => item.ch).join(''), 'shaima');
  assert.equal(mobileMid.items[2].ch, 'a');
  assert.equal(mobileMid.items[2].role, 'next');
  assert.equal(mobileMid.items[2].opacity, 1);
  assert.ok(mobileMid.items[0].opacity < 0.35);
  assert.ok(mobileMid.items[5].opacity < 0.35);

  // Multi-word Japanese focus sentence slides smoothly on desktop (<= 12 chars)
  const soseki = [{keys: ['wagahai']}, {keys: ['ha']}, {keys: ['neko']}, {keys: ['dearu']}];
  const sosekiWide = slidingWindow(soseki, 1, '', 'ha', 12);
  assert.equal(sosekiWide.items.length, 12);
  assert.equal(sosekiWide.clippedLeft, true);
  assert.equal(sosekiWide.clippedRight, true);
  assert.equal(sosekiWide.items.map((item) => item.ch).join(''), 'gahaihanekod');
  assert.equal(sosekiWide.items.find((item) => item.role === 'next')?.ch, 'h');
  assert.ok(sosekiWide.items[0].opacity < 0.35);
  assert.ok(sosekiWide.items[11].opacity < 0.35);
});
