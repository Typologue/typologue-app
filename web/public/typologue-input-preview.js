"use strict";

(() => {
  const graphemes = typeof Intl.Segmenter === "function"
    ? new Intl.Segmenter("ja", {granularity: "grapheme"}) : null;
  const utf8 = new TextEncoder();
  const MAX_KANA_UNITS = 64;
  const ruleCaches = new WeakMap();

  function validKey(key, ime) {
    if (typeof key !== "string" || !key) return false;
    if (!ime) return key.length === 1 && /[\x20-\x7e]/.test(key);
    if (key.length > 64 || /[\p{Cc}\p{Cs}]/u.test(key) || utf8.encode(key).length > 64) return false;
    return graphemes
      ? graphemes.segment(key).containing(0).segment === key
      : Array.from(key).length === 1;
  }

  function hiragana(ch) {
    const code = ch.charCodeAt(0);
    if (code >= 0x30a1 && code <= 0x30f6) return String.fromCharCode(code - 0x60);
    return ch;
  }

  function ruleState(rules) {
    let state = ruleCaches.get(rules);
    if (state) return state;
    const tokens = [];
    for (const [kana, spellings] of Object.entries(rules.digraphs || {})) {
      if (spellings && spellings.length) tokens.push([spellings[0], Array.from(kana)]);
    }
    for (const [kana, spellings] of Object.entries(rules.single || {})) {
      if (spellings && spellings.length) tokens.push([spellings[0], Array.from(kana)]);
    }
    tokens.sort((a, b) => b[0].length - a[0].length || (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
    state = {tokens, graphs: new Map()};
    ruleCaches.set(rules, state);
    return state;
  }

  function normalizeKana(rules, text) {
    if (typeof text !== "string" || !text) return null;
    const single = rules.single;
    const out = [];
    for (const raw of text) {
      const ch = hiragana(raw);
      if (ch === "\u309d" || ch === "\u309e" || ch === "\u30fd" || ch === "\u30fe") {
        if (!out.length) return null;
        let prev = out[out.length - 1];
        if (ch === "\u309e" || ch === "\u30fe") {
          const combined = (prev + "\u3099").normalize("NFC");
          const chars = Array.from(combined);
          if (chars.length !== 1) return null;
          prev = chars[0];
        }
        if (!Object.prototype.hasOwnProperty.call(single, prev)) return null;
        out.push(prev);
      } else if (Object.prototype.hasOwnProperty.call(single, ch)) {
        out.push(ch);
      } else {
        return null;
      }
      if (out.length > MAX_KANA_UNITS) return null;
    }
    return out.length ? out : null;
  }

  function recoverKanaFromRomaji(rules, romaji) {
    if (typeof romaji !== "string" || !romaji || romaji.length > MAX_KANA_UNITS * 4 || /[^\x00-\x7f]/.test(romaji)) {
      return null;
    }
    const {tokens} = ruleState(rules);
    const sokuon = rules.sokuon.kana;
    const moraicN = rules.moraicN.kana;
    const gemExclude = rules.sokuon.geminateExcludeInitials;
    const nExclude = rules.moraicN.singleBeforeExcludeInitials;
    const out = [];
    let rest = romaji;
    while (rest.length) {
      let matched = false;
      for (const [spelling, chars] of tokens) {
        if (rest.startsWith(spelling)) {
          for (const ch of chars) out.push(ch);
          rest = rest.slice(spelling.length);
          matched = true;
          break;
        }
      }
      if (matched) {
        if (out.length > MAX_KANA_UNITS) return null;
        continue;
      }
      if (rest.startsWith("tch")) {
        out.push(sokuon);
        rest = rest.slice(1);
        continue;
      }
      if (rest.length >= 2 && rest[0] === rest[1] && !gemExclude.includes(rest[0])) {
        out.push(sokuon);
        rest = rest.slice(1);
        continue;
      }
      if (rest.length >= 2 && rest[0] === "n" && !nExclude.includes(rest[1])) {
        out.push(moraicN);
        rest = rest.slice(1);
        continue;
      }
      return null;
    }
    return out.length ? out : null;
  }

  function buildGraph(rules, kana) {
    const n = kana.length;
    const single = rules.single;
    const digraphs = rules.digraphs;
    const sokuon = rules.sokuon.kana;
    const moraicN = rules.moraicN.kana;
    const gemExclude = rules.sokuon.geminateExcludeInitials;
    const extraPrefixes = rules.sokuon.extraPrefixes || {};
    const nExclude = rules.moraicN.singleBeforeExcludeInitials;
    const edges = new Array(n);
    for (let i = n - 1; i >= 0; i--) {
      let list = [];
      if (i + 2 <= n) {
        const pair = kana[i] + kana[i + 1];
        const spellings = digraphs[pair];
        if (spellings) {
          for (const spelling of spellings) list.push([spelling, i + 2]);
        }
      }
      const singles = single[kana[i]] || [];
      for (const spelling of singles) list.push([spelling, i + 1]);
      if (kana[i] === sokuon && i + 1 < n) {
        const geminates = [];
        const seen = new Set();
        for (const [nextSpelling, nextPos] of edges[i + 1]) {
          const initial = nextSpelling[0];
          if (!initial || gemExclude.includes(initial)) continue;
          for (const [prefix, extras] of Object.entries(extraPrefixes)) {
            if (nextSpelling.startsWith(prefix)) {
              for (const extra of extras) {
                const combined = extra + nextSpelling;
                const tag = combined + ":" + nextPos;
                if (!seen.has(tag)) {
                  seen.add(tag);
                  geminates.push([combined, nextPos]);
                }
              }
            }
          }
          const combined = initial + nextSpelling;
          const tag = combined + ":" + nextPos;
          if (!seen.has(tag)) {
            seen.add(tag);
            geminates.push([combined, nextPos]);
          }
        }
        list = geminates.concat(list);
      } else if (kana[i] === moraicN && i + 1 < n) {
        const seen = new Set();
        for (const [nextSpelling, nextPos] of edges[i + 1]) {
          const initial = nextSpelling[0];
          if (!initial || nExclude.includes(initial)) continue;
          const combined = "n" + nextSpelling;
          const tag = combined + ":" + nextPos;
          if (!seen.has(tag)) {
            seen.add(tag);
            list.push([combined, nextPos]);
          }
        }
      }
      edges[i] = list;
    }
    const primarySuffix = new Array(n + 1).fill("");
    for (let i = n - 1; i >= 0; i--) {
      if (edges[i].length) {
        const [spelling, nextPos] = edges[i][0];
        primarySuffix[i] = spelling + primarySuffix[nextPos];
      }
    }
    return {edges, primarySuffix};
  }

  function matchGraph(graph, candidate) {
    const n = graph.edges.length;
    const seen = new Set();
    let exact = false;
    let prefix = false;
    function dfs(pos, idx) {
      if (idx === candidate.length) {
        if (pos === n) exact = true;
        else prefix = true;
        return;
      }
      if (pos === n) return;
      const state = pos * (candidate.length + 1) + idx;
      if (seen.has(state)) return;
      seen.add(state);
      const rem = candidate.slice(idx);
      for (const [spelling, nextPos] of graph.edges[pos]) {
        if (rem.startsWith(spelling)) {
          dfs(nextPos, idx + spelling.length);
        } else if (spelling.startsWith(rem)) {
          prefix = true;
        }
      }
    }
    dfs(0, 0);
    return {exact, prefix};
  }

  function hintGraph(graph, typed) {
    const n = graph.edges.length;
    const seen = new Set();
    function dfs(pos, idx) {
      if (idx === typed.length) {
        return pos < n ? typed + graph.primarySuffix[pos] : null;
      }
      if (pos === n) return null;
      const state = pos * (typed.length + 1) + idx;
      if (seen.has(state)) return null;
      seen.add(state);
      const rem = typed.slice(idx);
      for (const [spelling, nextPos] of graph.edges[pos]) {
        if (rem.startsWith(spelling)) {
          const found = dfs(nextPos, idx + spelling.length);
          if (found !== null) return found;
        }
        if (spelling.startsWith(rem)) {
          return typed + spelling.slice(rem.length) + graph.primarySuffix[nextPos];
        }
      }
      return null;
    }
    return dfs(0, 0);
  }

  function buildGraphForKeys(rules, kana, keys) {
    const graph = buildGraph(rules, kana);
    const n = kana.length;
    if (n > 0 && keys && keys.length) {
      const last = kana[n - 1];
      let extraTail = null;
      if (last === "\u306f" && keys.some((k) => k.endsWith("wa"))) extraTail = "wa";
      else if (last === "\u3078" && keys.some((k) => k.endsWith("e"))) extraTail = "e";
      else if (last === "\u3092" && keys.some((k) => k.endsWith("o"))) extraTail = "o";
      if (extraTail && !graph.edges[n - 1].some(([s, next]) => s === extraTail && next === n)) {
        graph.edges[n - 1].push([extraTail, n]);
      }
    }
    const single = rules.single || {};
    for (let i = 1; i < n; i++) {
      if (kana[i] === "\u30fc") {
        const prevPrimary = (single[kana[i - 1]] || [])[0] || "";
        const match = prevPrimary.match(/[aiueo](?=[^aiueo]*$)/);
        if (match && !graph.edges[i].some(([s, next]) => s === match[0] && next === i + 1)) {
          graph.edges[i].push([match[0], i + 1]);
        }
      }
    }
    return graph;
  }

  function expandLegacyDoubleN(key) {
    let out = "";
    for (let i = 0; i < key.length; ) {
      if (i + 2 < key.length && key[i] === "n" && key[i + 1] === "n"
          && "aiueoy".includes(key[i + 2]) && (i === 0 || key[i - 1] !== "n")) {
        out += "nnn";
        i += 2;
      } else {
        out += key[i];
        i++;
      }
    }
    return out;
  }

  function unitEndsWithMoraicN(rules, unit, keys) {
    if (!rules || !unit) return false;
    const moraicN = rules.moraicN.kana;
    const source = unit.reading || unit.text || "";
    const kana = normalizeKana(rules, source);
    if (kana) return kana[kana.length - 1] === moraicN;
    if (keys && keys[0]) {
      const recovered = recoverKanaFromRomaji(rules, keys[0]);
      if (recovered) return recovered[recovered.length - 1] === moraicN;
    }
    return false;
  }

  function effectiveKeys(rules, unit, keys) {
    if (!keys || !keys.length) return [];
    if (!rules) return keys;
    const endsWithN = unitEndsWithMoraicN(rules, unit, keys);
    if (!endsWithN) return keys;
    const out = [];
    for (const key of keys) {
      const normalized = key.endsWith("n") && !key.endsWith("nn") && !key.endsWith("xn")
        ? key + "n"
        : key;
      if (!out.includes(normalized)) out.push(normalized);
    }
    return out;
  }

  function compatibleWithKeys(graph, kana, keys) {
    let hasNBeforeN = false;
    for (let i = 0; i + 1 < kana.length; i++) {
      if (kana[i] === "\u3093" && "\u306a\u306b\u306c\u306d\u306e".includes(kana[i + 1])) {
        hasNBeforeN = true;
        break;
      }
    }
    const matchedAny = keys.some((key) =>
      matchGraph(graph, key).exact || (hasNBeforeN && matchGraph(graph, expandLegacyDoubleN(key)).exact));
    return matchedAny && keys.every((key) => !matchGraph(graph, key).prefix);
  }

  function graphForUnit(rules, unit, keys) {
    if (!rules || !unit || !keys || !keys.length) return null;
    const eff = effectiveKeys(rules, unit, keys);
    const source = unit.reading || unit.text || "";
    const cacheKey = source + "\0" + eff.join("\x1f");
    const {graphs} = ruleState(rules);
    if (graphs.has(cacheKey)) return graphs.get(cacheKey);
    let result = null;
    const kana = normalizeKana(rules, source);
    if (kana) {
      const candidate = buildGraphForKeys(rules, kana, eff);
      if (compatibleWithKeys(candidate, kana, eff)) result = candidate;
    }
    if (!result && eff[0]) {
      const recovered = recoverKanaFromRomaji(rules, eff[0]);
      if (recovered) {
        const candidate = buildGraphForKeys(rules, recovered, eff);
        if (compatibleWithKeys(candidate, recovered, eff)) result = candidate;
      }
    }
    if (graphs.size > 4096) graphs.clear();
    graphs.set(cacheKey, result);
    return result;
  }

  function acceptsExact(rules, unit, keys, spelling) {
    const eff = effectiveKeys(rules, unit, keys);
    if (eff.includes(spelling)) return true;
    if (eff.some((k) => k.startsWith(spelling))) return false;
    const graph = graphForUnit(rules, unit, keys);
    return graph ? matchGraph(graph, spelling).exact : false;
  }

  function isSingleNElision(rules, unit, keys, typed) {
    if (!typed || !typed.endsWith("n") || !unitEndsWithMoraicN(rules, unit, keys)) return false;
    if (acceptsExact(rules, unit, keys, typed)) return false;
    return acceptsExact(rules, unit, keys, typed + "n");
  }

  function allowsSingleNBeforeKey(rules, key) {
    return typeof key === "string" && key.length === 1 && key >= "a" && key <= "z"
      && !rules.moraicN.singleBeforeExcludeInitials.includes(key);
  }

  function hint(unit, keys, typed, romajiRules) {
    if (!keys || !keys.length) return undefined;
    const eff = romajiRules ? effectiveKeys(romajiRules, unit, keys) : keys;
    const direct = eff.find((key) => key.startsWith(typed));
    if (direct !== undefined) return direct;
    if (romajiRules && typed) {
      const graph = graphForUnit(romajiRules, unit, keys);
      if (graph) {
        const dynamic = hintGraph(graph, typed);
        if (dynamic !== null) return dynamic;
      }
    }
    return eff[0];
  }

  function match(checkpoint, pendingKeys, target, mode, sentences, inputKeys, collect, romajiRules) {
    let {sentence, unit, typed, complete} = checkpoint;
    let rejected = false;
    const ime = mode === "japaneseIme";
    const activeRomaji = !ime && target === "ja" && romajiRules ? romajiRules : null;
    const keysAt = () => inputKeys?.[sentence]?.[unit] ?? sentences[sentence].units[unit].keys ?? [];
    const completed = [];
    let consumed = 0;
    let acceptedDelta = 0;
    let errorDelta = 0;
    let tailMistakes = 0;
    let lastRejected = false;
    let imeOffsets = [];

    for (const key of pendingKeys) {
      if (collect && (consumed === 32 || sentence !== checkpoint.sentence)) break;
      consumed++;
      rejected = !validKey(key, ime);
      if (rejected || complete) continue;

      const current = sentences[sentence].units[unit];
      const foldCase = !ime && (target !== "ko" || !/[^\x00-\x7f]/.test(current.text));
      const foldedKey = foldCase ? key.toLowerCase() : key;
      const candidate = typed + foldedKey;
      const normalized = ime ? candidate.normalize("NFC") : candidate;
      const rawKeys = keysAt();
      const keys = activeRomaji ? effectiveKeys(activeRomaji, current, rawKeys) : rawKeys;
      const effVariant = keys.indexOf(normalized);
      const rawVariant = rawKeys.indexOf(normalized);
      const explicitPrefix = effVariant < 0 && keys.some((spelling) => spelling.startsWith(normalized));
      let matchedComplete = effVariant >= 0;
      let matchedPrefix = explicitPrefix;
      let matchedSpelling = matchedComplete && (rawVariant < 0 || rawVariant !== effVariant) ? normalized : null;
      let variant = matchedSpelling === null ? rawVariant : -1;

      if (!matchedComplete && activeRomaji) {
        const graph = graphForUnit(activeRomaji, current, rawKeys);
        if (graph) {
          const outcome = matchGraph(graph, normalized);
          if (outcome.exact && !explicitPrefix) {
            matchedComplete = true;
            matchedSpelling = normalized;
          } else if (outcome.prefix) {
            matchedPrefix = true;
          }
        }
      }

      if (!matchedComplete && !matchedPrefix && activeRomaji
          && isSingleNElision(activeRomaji, current, rawKeys, typed)
          && allowsSingleNBeforeKey(activeRomaji, foldedKey)) {
        const units = sentences[sentence].units;
        const nextIdx = unit + 1;
        const nextUnit = units[nextIdx];
        const nextRawKeys = nextUnit ? (inputKeys?.[sentence]?.[nextIdx] ?? nextUnit.keys ?? []) : [];
        if (nextUnit && nextRawKeys.length) {
          const nextEffKeys = effectiveKeys(activeRomaji, nextUnit, nextRawKeys);
          const nextEffVar = nextEffKeys.indexOf(foldedKey);
          const nextRawVar = nextRawKeys.indexOf(foldedKey);
          const nextExpPrefix = nextEffVar < 0 && nextEffKeys.some((s) => s.startsWith(foldedKey));
          let nextComplete = nextEffVar >= 0;
          let nextPrefix = nextExpPrefix;
          let nextSpelling = nextComplete && (nextRawVar < 0 || nextRawVar !== nextEffVar) ? foldedKey : null;
          let nextVariant = nextSpelling === null ? nextRawVar : -1;
          if (!nextComplete) {
            const nextGraph = graphForUnit(activeRomaji, nextUnit, nextRawKeys);
            if (nextGraph) {
              const out = matchGraph(nextGraph, foldedKey);
              if (out.exact && !nextExpPrefix) {
                nextComplete = true;
                nextSpelling = foldedKey;
              } else if (out.prefix) {
                nextPrefix = true;
              }
            }
          }
          if (nextComplete || nextPrefix) {
            if (collect) {
              completed.push({
                unit,
                variant: 0,
                spelling: typed,
                mistakes: tailMistakes,
              });
              imeOffsets = [];
            }
            tailMistakes = 0;
            lastRejected = false;
            typed = "";
            unit = nextIdx;
            if (nextComplete) {
              if (collect) {
                completed.push({
                  unit,
                  variant: nextVariant >= 0 ? nextVariant : 0,
                  ...(nextSpelling !== null && {spelling: nextSpelling}),
                  mistakes: 0,
                });
              }
              acceptedDelta++;
              unit++;
              while (sentence < sentences.length) {
                const sUnits = sentences[sentence].units;
                while (unit < sUnits.length && !keysAt().length) unit++;
                if (unit < sUnits.length) break;
                sentence++;
                unit = 0;
              }
              complete = sentence === sentences.length;
            } else {
              acceptedDelta++;
              typed = foldedKey;
            }
            continue;
          }
        }
      }

      if (matchedComplete) {
        if (collect) {
          if (ime) imeOffsets.push(utf8.encode(normalized).length);
          completed.push({
            unit,
            variant: variant >= 0 ? variant : 0,
            ...(matchedSpelling !== null && {spelling: matchedSpelling}),
            mistakes: tailMistakes,
            ...(ime && {imeOffsets}),
          });
          imeOffsets = [];
        }
        acceptedDelta++;
        tailMistakes = 0;
        lastRejected = false;
        typed = "";
        unit++;
        while (sentence < sentences.length) {
          const units = sentences[sentence].units;
          while (unit < units.length && !keysAt().length) unit++;
          if (unit < units.length) break;
          sentence++;
          unit = 0;
        }
        complete = sentence === sentences.length;
      } else if (matchedPrefix) {
        if (collect && ime) imeOffsets.push(utf8.encode(normalized).length);
        acceptedDelta++;
        lastRejected = false;
        typed = normalized;
      } else {
        errorDelta++;
        tailMistakes++;
        lastRejected = true;
        rejected = true;
      }
    }

    const cursor = {sentence, unit, typed, complete};
    if (!collect) return {...cursor, rejected};
    return {
      consumed,
      batch: acceptedDelta + errorDelta > 0 ? {
        checkpoint: cursor, completed, tailMistakes, acceptedDelta, errorDelta, lastRejected,
        ...(imeOffsets.length > 0 && {tailImeOffsets: imeOffsets}),
      } : undefined,
    };
  }

  function slidingWindow(entries, activeUnit, typed, activeHint, maxChars) {
    const limit = Math.max(1, maxChars | 0);
    const items = [];
    let cursor = -1;
    for (let u = 0; u < entries.length; u++) {
      const entry = entries[u];
      const keys = entry?.keys ?? [];
      if (!keys.length) continue;
      const seq = u === activeUnit ? (activeHint || keys[0] || "") : (keys[0] || "");
      if (!seq) continue;
      const chars = Array.from(seq);
      const typedLen = u === activeUnit ? Array.from(typed || "").length : 0;
      const isSpaceUnit = /^\s+$/.test(seq);
      let nextHasSpace = false;
      for (let k = u + 1; k < entries.length; k++) {
        const nk = entries[k]?.keys ?? [];
        if (nk.length) {
          nextHasSpace = /^\s+$/.test(nk[0] || "");
          break;
        }
      }
      for (let c = 0; c < chars.length; c++) {
        let role = "upcoming";
        if (u < activeUnit) {
          role = "done";
        } else if (u === activeUnit) {
          if (c < typedLen) role = "done";
          else if (c === typedLen) {
            role = "next";
            if (cursor < 0) cursor = items.length;
          }
        }
        items.push({
          ch: chars[c],
          role,
          wordEnd: c === chars.length - 1 && !isSpaceUnit && !nextHasSpace,
        });
      }
    }
    if (cursor < 0) cursor = items.length;
    const total = items.length;
    let start = 0;
    let end = total;
    if (total > limit) {
      const lead = Math.floor((limit - 1) / 2);
      start = Math.max(0, Math.min(cursor - lead, total - limit));
      end = Math.min(total, start + limit);
    }
    const clippedLeft = start > 0;
    const clippedRight = end < total;
    const visible = [];
    for (let i = start; i < end; i++) {
      const item = items[i];
      const offset = i - start;
      const distRight = (end - 1) - i;
      let opacity = 1;
      if (item.role !== "next") {
        if (clippedLeft) {
          if (limit < 10) {
            if (offset === 0) opacity = Math.min(opacity, 0.32);
          } else {
            if (offset === 0) opacity = Math.min(opacity, 0.24);
            else if (offset === 1) opacity = Math.min(opacity, 0.56);
            else if (offset === 2) opacity = Math.min(opacity, 0.8);
          }
        }
        if (clippedRight) {
          if (limit < 10) {
            if (distRight === 0) opacity = Math.min(opacity, 0.32);
            else if (distRight === 1) opacity = Math.min(opacity, 0.65);
          } else {
            if (distRight === 0) opacity = Math.min(opacity, 0.24);
            else if (distRight === 1) opacity = Math.min(opacity, 0.56);
            else if (distRight === 2) opacity = Math.min(opacity, 0.8);
          }
        }
      }
      visible.push({
        ch: item.ch,
        role: item.role,
        wordEnd: item.wordEnd && i < end - 1,
        opacity,
      });
    }
    return {items: visible, start, end, total, cursor, clippedLeft, clippedRight, maxChars: limit};
  }

  function project(checkpoint, pendingKeys, target, mode, sentences, inputKeys, romajiRules) {
    return match(checkpoint, pendingKeys, target, mode, sentences, inputKeys, false, romajiRules);
  }

  function collect(checkpoint, pendingKeys, target, mode, sentences, inputKeys, romajiRules) {
    return match(checkpoint, pendingKeys, target, mode, sentences, inputKeys, true, romajiRules);
  }

  window.typologueInputPreview = Object.freeze({project, collect, hint, slidingWindow});
})();
