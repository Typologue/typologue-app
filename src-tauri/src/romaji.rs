use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{self, Read},
    path::Path,
};

use icu_normalizer::ComposingNormalizer;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Failure, Result, pack::Unit};

const MAX_BYTES: u64 = 256 * 1024;
const MAX_ENTRIES: usize = 512;
const MAX_SPELLING_BYTES: usize = 16;
const MAX_KANA_UNITS: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Table {
    pub schema_version: u32,
    pub id: String,
    pub language: String,
    pub edition: String,
    pub single: BTreeMap<String, Vec<String>>,
    pub digraphs: BTreeMap<String, Vec<String>>,
    pub sokuon: SokuonRules,
    pub moraic_n: MoraicNRules,
    #[serde(skip)]
    digest: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SokuonRules {
    pub kana: String,
    pub geminate_exclude_initials: String,
    pub extra_prefixes: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoraicNRules {
    pub kana: String,
    pub single_before_exclude_initials: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatchOutcome {
    Complete { variant: Option<usize> },
    Prefix,
    Rejected,
}

struct Graph {
    edges: Vec<Vec<(String, usize)>>,
    #[cfg(test)]
    primary_suffix: Vec<String>,
}

impl Table {
    pub(crate) fn open(path: &Path, expected_bytes: u64, sha256: &str) -> Result<Self> {
        if expected_bytes == 0 || expected_bytes > MAX_BYTES {
            return Err(Failure::pack("invalid Japanese romaji table size"));
        }
        let mut bytes = Vec::with_capacity(expected_bytes as usize);
        File::open(path)
            .map_err(Failure::pack)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(Failure::pack)?;
        if bytes.len() as u64 != expected_bytes {
            return Err(Failure::pack("Japanese romaji table length mismatch"));
        }
        let digest = format!("{:x}", Sha256::digest(&bytes));
        if digest != sha256 {
            return Err(Failure::pack("Japanese romaji table checksum mismatch"));
        }
        Self::from_slice(&bytes, digest)
    }

    pub(crate) fn from_slice(bytes: &[u8], digest: String) -> Result<Self> {
        let mut table: Self = serde_json::from_slice(bytes).map_err(Failure::pack)?;
        table.validate()?;
        table.digest = digest;
        Ok(table)
    }

    pub(crate) fn builtin_default() -> Self {
        let bytes = include_bytes!("../../shared/rules/japanese-romaji.json");
        let digest = format!("{:x}", Sha256::digest(bytes));
        Self::from_slice(bytes, digest).expect("bundled Japanese romaji table")
    }

    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }

    fn validate(&self) -> Result<()> {
        if self.schema_version != 1
            || self.language != "ja"
            || self.id.trim().is_empty()
            || self.id.len() > 128
            || self.edition.trim().is_empty()
            || self.edition.len() > 64
            || self.single.is_empty()
            || self.single.len() > MAX_ENTRIES
            || self.digraphs.len() > MAX_ENTRIES
        {
            return Err(Failure::pack("invalid Japanese romaji table metadata"));
        }
        for (kana, spellings) in &self.single {
            if kana.chars().count() != 1 || !valid_spellings(spellings) {
                return Err(Failure::pack("invalid single-kana romaji entry"));
            }
        }
        for (kana, spellings) in &self.digraphs {
            if kana.chars().count() != 2 || !valid_spellings(spellings) {
                return Err(Failure::pack("invalid digraph romaji entry"));
            }
        }
        if self.sokuon.kana.chars().count() != 1
            || !self.single.contains_key(&self.sokuon.kana)
            || !self.sokuon.geminate_exclude_initials.is_ascii()
            || self.moraic_n.kana.chars().count() != 1
            || !self.single.contains_key(&self.moraic_n.kana)
            || !self.moraic_n.single_before_exclude_initials.is_ascii()
        {
            return Err(Failure::pack("invalid sokuon or moraic-n romaji rule"));
        }
        for (prefix, extras) in &self.sokuon.extra_prefixes {
            if prefix.is_empty()
                || !prefix.bytes().all(|byte| byte.is_ascii_lowercase())
                || extras.is_empty()
                || extras.iter().any(|extra| {
                    extra.len() != 1 || !extra.bytes().all(|byte| byte.is_ascii_lowercase())
                })
            {
                return Err(Failure::pack("invalid sokuon extra prefix rule"));
            }
        }
        Ok(())
    }

    pub(crate) fn effective_keys(&self, unit: &Unit) -> Vec<String> {
        if unit.keys.is_empty() {
            return Vec::new();
        }
        let ends_with_n = self.unit_ends_with_moraic_n(unit);
        let mut out = Vec::with_capacity(unit.keys.len());
        for key in &unit.keys {
            let normalized = if ends_with_n
                && key.ends_with('n')
                && !key.ends_with("nn")
                && !key.ends_with("xn")
            {
                format!("{key}n")
            } else {
                key.clone()
            };
            if !out.contains(&normalized) {
                out.push(normalized);
            }
        }
        out
    }

    pub(crate) fn unit_ends_with_moraic_n(&self, unit: &Unit) -> bool {
        let moraic_n = self.moraic_n.kana.chars().next();
        let source = unit.reading.as_deref().unwrap_or(&unit.text);
        if let Some(kana) = self.normalize_kana(source) {
            return kana.last().copied() == moraic_n;
        }
        if let Some(primary) = unit.keys.first()
            && let Some(kana) = self.recover_kana_from_romaji(primary)
        {
            return kana.last().copied() == moraic_n;
        }
        false
    }

    pub(crate) fn is_single_n_elision(&self, unit: &Unit, typed: &str) -> bool {
        if typed.is_empty() || !typed.ends_with('n') || !self.unit_ends_with_moraic_n(unit) {
            return false;
        }
        if self.accepts_exact(unit, typed) {
            return false;
        }
        let doubled = format!("{typed}n");
        self.accepts_exact(unit, &doubled)
    }

    pub(crate) fn allows_single_n_before_key(&self, key: &str) -> bool {
        let mut chars = key.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        chars.next().is_none()
            && first.is_ascii_lowercase()
            && !self.moraic_n.single_before_exclude_initials.contains(first)
    }

    pub(crate) fn match_unit(&self, unit: &Unit, candidate: &str) -> MatchOutcome {
        let keys = self.effective_keys(unit);
        if let Some(index) = keys.iter().position(|key| key == candidate) {
            let exact_stored = unit.keys.iter().position(|key| key == candidate);
            return MatchOutcome::Complete {
                variant: exact_stored.filter(|_| exact_stored == Some(index)),
            };
        }
        let explicit_prefix = keys.iter().any(|key| key.starts_with(candidate));
        if let Some(graph) = self.graph_for_unit_keys(unit, &keys) {
            let (exact, prefix) = graph.match_str(candidate);
            if exact && !explicit_prefix {
                return MatchOutcome::Complete { variant: None };
            }
            if prefix || explicit_prefix {
                return MatchOutcome::Prefix;
            }
            return MatchOutcome::Rejected;
        }
        if explicit_prefix {
            MatchOutcome::Prefix
        } else {
            MatchOutcome::Rejected
        }
    }

    pub(crate) fn accepts_exact(&self, unit: &Unit, spelling: &str) -> bool {
        let keys = self.effective_keys(unit);
        if keys.iter().any(|key| key == spelling) {
            return true;
        }
        if keys.iter().any(|key| key.starts_with(spelling)) {
            return false;
        }
        self.graph_for_unit_keys(unit, &keys)
            .is_some_and(|graph| graph.exact(spelling))
    }

    #[cfg(test)]
    pub(crate) fn hint_for_unit(&self, unit: &Unit, typed: &str) -> Option<String> {
        let keys = self.effective_keys(unit);
        if let Some(existing) = keys.iter().find(|key| key.starts_with(typed)) {
            return Some(existing.clone());
        }
        if let Some(graph) = self.graph_for_unit_keys(unit, &keys)
            && let Some(hint) = graph.hint(typed)
        {
            return Some(hint);
        }
        keys.into_iter().next()
    }

    fn graph_for_unit_keys(&self, unit: &Unit, keys: &[String]) -> Option<Graph> {
        if keys.is_empty() {
            return None;
        }
        let source = unit.reading.as_deref().unwrap_or(&unit.text);
        if let Some(kana) = self.normalize_kana(source) {
            let graph = self.build_graph_for_keys(&kana, keys);
            if compatible_with_keys(&graph, &kana, keys) {
                return Some(graph);
            }
        }
        if let Some(primary) = keys.first()
            && let Some(kana) = self.recover_kana_from_romaji(primary)
        {
            let graph = self.build_graph_for_keys(&kana, keys);
            if compatible_with_keys(&graph, &kana, keys) {
                return Some(graph);
            }
        }
        None
    }

    fn normalize_kana(&self, text: &str) -> Option<Vec<char>> {
        let mut out = Vec::new();
        let nfc = ComposingNormalizer::new_nfc();
        for raw in text.chars() {
            let ch = hiragana(raw);
            if matches!(ch, '\u{309d}' | '\u{309e}' | '\u{30fd}' | '\u{30fe}') {
                let prev = *out.last()?;
                let repeated = if matches!(ch, '\u{309e}' | '\u{30fe}') {
                    let combined = format!("{prev}\u{3099}");
                    let normalized = nfc.normalize(&combined);
                    let mut chars = normalized.chars();
                    let first = chars.next()?;
                    if chars.next().is_some() {
                        return None;
                    }
                    first
                } else {
                    prev
                };
                if !self.has_single(repeated) {
                    return None;
                }
                out.push(repeated);
            } else if self.has_single(ch) {
                out.push(ch);
            } else {
                return None;
            }
            if out.len() > MAX_KANA_UNITS {
                return None;
            }
        }
        (!out.is_empty()).then_some(out)
    }

    fn has_single(&self, ch: char) -> bool {
        let mut buf = [0_u8; 4];
        self.single.contains_key(ch.encode_utf8(&mut buf) as &str)
    }

    fn single_spellings(&self, ch: char) -> &[String] {
        let mut buf = [0_u8; 4];
        self.single
            .get(ch.encode_utf8(&mut buf) as &str)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn digraph_spellings(&self, first: char, second: char) -> Option<&[String]> {
        let mut key = String::with_capacity(first.len_utf8() + second.len_utf8());
        key.push(first);
        key.push(second);
        self.digraphs.get(&key).map(Vec::as_slice)
    }

    fn build_graph_for_keys(&self, kana: &[char], keys: &[String]) -> Graph {
        let mut graph = self.build_graph(kana);
        let n = kana.len();
        if n > 0 {
            let last = kana[n - 1];
            let extra_tail = match last {
                '\u{306f}' if keys.iter().any(|key| key.ends_with("wa")) => Some("wa"),
                '\u{3078}' if keys.iter().any(|key| key.ends_with('e')) => Some("e"),
                '\u{3092}' if keys.iter().any(|key| key.ends_with('o')) => Some("o"),
                _ => None,
            };
            if let Some(spelling) = extra_tail
                && !graph.edges[n - 1]
                    .iter()
                    .any(|(existing, next)| existing == spelling && *next == n)
            {
                graph.edges[n - 1].push((spelling.to_owned(), n));
            }
        }
        for i in 1..n {
            if kana[i] == '\u{30fc}'
                && let Some(prev_primary) = self.single_spellings(kana[i - 1]).first()
                && let Some(vowel) = prev_primary
                    .chars()
                    .rev()
                    .find(|ch| matches!(ch, 'a' | 'i' | 'u' | 'e' | 'o'))
            {
                let vowel_str = vowel.to_string();
                if !graph.edges[i]
                    .iter()
                    .any(|(existing, next)| existing == &vowel_str && *next == i + 1)
                {
                    graph.edges[i].push((vowel_str, i + 1));
                }
            }
        }
        graph
    }

    fn build_graph(&self, kana: &[char]) -> Graph {
        let n = kana.len();
        let sokuon = self.sokuon.kana.chars().next().expect("validated sokuon");
        let moraic_n = self
            .moraic_n
            .kana
            .chars()
            .next()
            .expect("validated moraic_n");
        let mut edges: Vec<Vec<(String, usize)>> = vec![Vec::new(); n];
        for i in (0..n).rev() {
            let mut list = Vec::new();
            if i + 2 <= n
                && let Some(digraph) = self.digraph_spellings(kana[i], kana[i + 1])
            {
                for spelling in digraph {
                    list.push((spelling.clone(), i + 2));
                }
            }
            for spelling in self.single_spellings(kana[i]) {
                list.push((spelling.clone(), i + 1));
            }
            if kana[i] == sokuon && i + 1 < n {
                let mut geminates = Vec::new();
                let mut seen = HashSet::new();
                for (next_spelling, next_pos) in &edges[i + 1] {
                    let Some(initial) = next_spelling.chars().next() else {
                        continue;
                    };
                    if self.sokuon.geminate_exclude_initials.contains(initial) {
                        continue;
                    }
                    for (prefix, extras) in &self.sokuon.extra_prefixes {
                        if next_spelling.starts_with(prefix) {
                            for extra in extras {
                                let combined = format!("{extra}{next_spelling}");
                                if seen.insert((combined.clone(), *next_pos)) {
                                    geminates.push((combined, *next_pos));
                                }
                            }
                        }
                    }
                    let combined = format!("{initial}{next_spelling}");
                    if seen.insert((combined.clone(), *next_pos)) {
                        geminates.push((combined, *next_pos));
                    }
                }
                geminates.extend(list);
                list = geminates;
            } else if kana[i] == moraic_n && i + 1 < n {
                let mut seen = HashSet::new();
                let mut single_n = Vec::new();
                for (next_spelling, next_pos) in &edges[i + 1] {
                    let Some(initial) = next_spelling.chars().next() else {
                        continue;
                    };
                    if self
                        .moraic_n
                        .single_before_exclude_initials
                        .contains(initial)
                    {
                        continue;
                    }
                    let combined = format!("n{next_spelling}");
                    if seen.insert((combined.clone(), *next_pos)) {
                        single_n.push((combined, *next_pos));
                    }
                }
                list.extend(single_n);
            }
            edges[i] = list;
        }
        #[cfg(test)]
        let primary_suffix = {
            let mut suffixes = vec![String::new(); n + 1];
            for i in (0..n).rev() {
                if let Some((spelling, next_pos)) = edges[i].first() {
                    let mut suffix =
                        String::with_capacity(spelling.len() + suffixes[*next_pos].len());
                    suffix.push_str(spelling);
                    suffix.push_str(&suffixes[*next_pos]);
                    suffixes[i] = suffix;
                }
            }
            suffixes
        };
        Graph {
            edges,
            #[cfg(test)]
            primary_suffix,
        }
    }

    fn recover_kana_from_romaji(&self, romaji: &str) -> Option<Vec<char>> {
        if romaji.is_empty() || romaji.len() > MAX_KANA_UNITS * 4 || !romaji.is_ascii() {
            return None;
        }
        let sokuon = self.sokuon.kana.chars().next().expect("validated sokuon");
        let moraic_n = self
            .moraic_n
            .kana
            .chars()
            .next()
            .expect("validated moraic_n");
        let mut tokens: Vec<(&str, Vec<char>)> = Vec::new();
        for (kana, spellings) in &self.digraphs {
            if let Some(primary) = spellings.first() {
                tokens.push((primary.as_str(), kana.chars().collect()));
            }
        }
        for (kana, spellings) in &self.single {
            if let Some(primary) = spellings.first() {
                tokens.push((primary.as_str(), kana.chars().collect()));
            }
        }
        tokens.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(b.0)));

        let mut out = Vec::new();
        let mut rest = romaji;
        while !rest.is_empty() {
            let mut matched = false;
            for (spelling, chars) in &tokens {
                if let Some(tail) = rest.strip_prefix(spelling) {
                    out.extend_from_slice(chars);
                    rest = tail;
                    matched = true;
                    break;
                }
            }
            if matched {
                if out.len() > MAX_KANA_UNITS {
                    return None;
                }
                continue;
            }
            if rest.starts_with("tch") {
                out.push(sokuon);
                rest = &rest[1..];
                continue;
            }
            let bytes = rest.as_bytes();
            if bytes.len() >= 2
                && bytes[0] == bytes[1]
                && !self
                    .sokuon
                    .geminate_exclude_initials
                    .contains(bytes[0] as char)
            {
                out.push(sokuon);
                rest = &rest[1..];
                continue;
            }
            if bytes.len() >= 2
                && bytes[0] == b'n'
                && !self
                    .moraic_n
                    .single_before_exclude_initials
                    .contains(bytes[1] as char)
            {
                out.push(moraic_n);
                rest = &rest[1..];
                continue;
            }
            return None;
        }
        (!out.is_empty()).then_some(out)
    }
}

impl Graph {
    fn match_str(&self, candidate: &str) -> (bool, bool) {
        let mut seen = HashSet::new();
        let mut exact = false;
        let mut prefix = false;
        self.dfs(0, 0, candidate, &mut seen, &mut exact, &mut prefix);
        (exact, prefix)
    }

    fn dfs(
        &self,
        pos: usize,
        idx: usize,
        candidate: &str,
        seen: &mut HashSet<(usize, usize)>,
        exact: &mut bool,
        prefix: &mut bool,
    ) {
        let n = self.edges.len();
        if idx == candidate.len() {
            if pos == n {
                *exact = true;
            } else {
                *prefix = true;
            }
            return;
        }
        if pos == n || !seen.insert((pos, idx)) {
            return;
        }
        let rem = &candidate[idx..];
        for (spelling, next_pos) in &self.edges[pos] {
            if rem.starts_with(spelling.as_str()) {
                self.dfs(
                    *next_pos,
                    idx + spelling.len(),
                    candidate,
                    seen,
                    exact,
                    prefix,
                );
            } else if spelling.starts_with(rem) {
                *prefix = true;
            }
        }
    }

    fn exact(&self, candidate: &str) -> bool {
        self.match_str(candidate).0
    }

    fn has_strict_extension(&self, candidate: &str) -> bool {
        self.match_str(candidate).1
    }

    #[cfg(test)]
    fn hint(&self, typed: &str) -> Option<String> {
        let mut seen = HashSet::new();
        self.find_hint(0, 0, typed, &mut seen)
    }

    #[cfg(test)]
    fn find_hint(
        &self,
        pos: usize,
        idx: usize,
        typed: &str,
        seen: &mut HashSet<(usize, usize)>,
    ) -> Option<String> {
        let n = self.edges.len();
        if idx == typed.len() {
            return (pos < n).then(|| format!("{typed}{}", self.primary_suffix[pos]));
        }
        if pos == n || !seen.insert((pos, idx)) {
            return None;
        }
        let rem = &typed[idx..];
        for (spelling, next_pos) in &self.edges[pos] {
            if rem.starts_with(spelling.as_str())
                && let Some(found) = self.find_hint(*next_pos, idx + spelling.len(), typed, seen)
            {
                return Some(found);
            }
            if spelling.starts_with(rem) {
                return Some(format!(
                    "{typed}{}{}",
                    &spelling[rem.len()..],
                    self.primary_suffix[*next_pos]
                ));
            }
        }
        None
    }
}

fn compatible_with_keys(graph: &Graph, kana: &[char], keys: &[String]) -> bool {
    let has_n_followed_by_n = kana.windows(2).any(|pair| {
        pair[0] == '\u{3093}'
            && matches!(
                pair[1],
                '\u{306a}' | '\u{306b}' | '\u{306c}' | '\u{306d}' | '\u{306e}'
            )
    });
    let matched_any = keys.iter().any(|key| {
        graph.exact(key) || (has_n_followed_by_n && graph.exact(&expand_legacy_double_n(key)))
    });
    matched_any && keys.iter().all(|key| !graph.has_strict_extension(key))
}

fn expand_legacy_double_n(key: &str) -> String {
    let bytes = key.as_bytes();
    let mut out = String::with_capacity(key.len() + 2);
    let mut i = 0;
    while i < bytes.len() {
        if i + 2 < bytes.len()
            && bytes[i] == b'n'
            && bytes[i + 1] == b'n'
            && matches!(bytes[i + 2], b'a' | b'i' | b'u' | b'e' | b'o' | b'y')
            && (i == 0 || bytes[i - 1] != b'n')
        {
            out.push_str("nnn");
            i += 2;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn valid_spellings(spellings: &[String]) -> bool {
    !spellings.is_empty()
        && spellings.len() <= 16
        && spellings.iter().enumerate().all(|(index, spelling)| {
            !spelling.is_empty()
                && spelling.len() <= MAX_SPELLING_BYTES
                && spelling
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || matches!(byte, b'-' | b'\''))
                && !spellings.iter().enumerate().any(|(other_index, other)| {
                    other_index != index && other.starts_with(spelling.as_str())
                })
        })
}

fn hiragana(character: char) -> char {
    if ('\u{30a1}'..='\u{30f6}').contains(&character) {
        return char::from_u32(u32::from(character) - 0x60).unwrap_or(character);
    }
    character
}

#[allow(dead_code)]
fn _io_check(_: io::Error) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled_table() -> Table {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../shared/rules/japanese-romaji.json");
        let bytes = std::fs::read(&path).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        Table::from_slice(&bytes, digest).unwrap()
    }

    fn ja_unit(text: &str, reading: Option<&str>, keys: &[&str]) -> Unit {
        Unit {
            text: text.into(),
            reading: reading.map(str::to_owned),
            romaji: None,
            pronunciation: None,
            speech_reading: None,
            japanese_lexical: None,
            keys: keys.iter().map(|key| (*key).into()).collect(),
            gloss: Default::default(),
            gloss_senses: Default::default(),
        }
    }

    #[test]
    fn bundled_japanese_romaji_table_supports_complete_lenient_variants() {
        let table = bundled_table();

        // chi/ti, shi/si/ci, tsu/tu, fu/hu, ji/zi, sha/sya, cha/tya/cya, ja/jya/zya
        let cases: &[(&str, Option<&str>, &[&str], &[&str], &[&str])] = &[
            (
                "\u{3061}",
                None,
                &["chi"],
                &["chi", "ti"],
                &["ci", "tchi", "shi"],
            ),
            (
                "\u{3057}",
                None,
                &["shi"],
                &["shi", "si", "ci"],
                &["ti", "ji"],
            ),
            ("\u{3058}", None, &["ji"], &["ji", "zi"], &["di", "gi"]),
            ("\u{3064}", None, &["tsu"], &["tsu", "tu"], &["su", "du"]),
            ("\u{3075}", None, &["fu"], &["fu", "hu"], &["bu", "pu"]),
            (
                "\u{304a}\u{8336}",
                Some("\u{304a}\u{3061}\u{3083}"),
                &["ocha"],
                &[
                    "ocha", "otya", "ocya", "ochixya", "ochilya", "otixya", "otilya",
                ],
                &["osha", "otiya"],
            ),
            (
                "\u{5c11}\u{3005}",
                Some("\u{3057}\u{3087}\u{3046}\u{3057}\u{3087}\u{3046}"),
                &["shoushou"],
                &[
                    "shoushou",
                    "syousyou",
                    "syoushou",
                    "shousyou",
                    "shixyousyou",
                    "sixyoushou",
                    "silyoushou",
                ],
                &["shosho", "sousou"],
            ),
            (
                "\u{304b}\u{3057}\u{3053}\u{307e}\u{308a}\u{307e}\u{3057}\u{305f}",
                None,
                &["kashikomarimashita"],
                &[
                    "kashikomarimashita",
                    "kasikomarimasita",
                    "kashikomarimasita",
                    "kasikomarimashita",
                    "cacicomarimacita",
                ],
                &["kashikomarimashite"],
            ),
            (
                "\u{3044}\u{3089}\u{3063}\u{3057}\u{3083}\u{3044}\u{307e}\u{305b}",
                None,
                &["irasshaimase"],
                &[
                    "irasshaimase",
                    "irassyaimase",
                    "iraxtsushaimase",
                    "iraxtushaimase",
                    "iraltsusyaimase",
                    "iraltusyaimase",
                    "irasshixyaimase",
                    "irassixyaimase",
                    "irassilyaimase",
                    "irasshaimace",
                ],
                &["irashaimase"],
            ),
            (
                "\u{3061}\u{3063}\u{3061}\u{3083}\u{3044}",
                None,
                &["chitchai"],
                &[
                    "chitchai",
                    "chicchai",
                    "titchai",
                    "ticchai",
                    "tittyai",
                    "ticcyai",
                    "chixtsutyai",
                    "tixtutyai",
                    "tiltucyai",
                    "titixtsuyai",
                ][..9],
                &["chichai", "titiyai"],
            ),
            (
                "\u{3058}\u{3083}\u{3042}",
                None,
                &["jaa"],
                &[
                    "jaa", "jyaa", "zyaa", "jixyaa", "zixyaa", "jilyaa", "zilyaa",
                ],
                &["zaa"],
            ),
            (
                "\u{5148}\u{8f29}",
                Some("\u{305b}\u{3093}\u{3071}\u{3044}"),
                &["sennpai"],
                &[
                    "sennpai", "senpai", "sexnpai", "sen'pai", "cennpai", "cenpai",
                ],
                &["sempai"],
            ),
            (
                "\u{56f3}\u{66f8}\u{9928}",
                Some("\u{3068}\u{3057}\u{3087}\u{304b}\u{3093}"),
                &["toshokann"],
                &[
                    "toshokann",
                    "tosyokann",
                    "tosyokaxn",
                    "toshokan'",
                    "tosyocann",
                ],
                &["toshokan", "tosyokan"],
            ),
            (
                "\u{4eca}\u{591c}",
                Some("\u{3053}\u{3093}\u{3084}"),
                &["konnya"],
                &["konnya", "koxnya", "kon'ya", "connya"],
                &["konya"],
            ),
            (
                "\u{30c6}\u{30a3}\u{30fc}",
                None,
                &["ti-"],
                &["ti-", "thi-", "texi-", "teli-"],
                &["chi-"],
            ),
            (
                "\u{30d5}\u{30a1}\u{30a4}\u{30eb}",
                None,
                &["fairu"],
                &[
                    "fairu", "fwairu", "fuxairu", "huxairu", "fulairu", "hulairu",
                ],
                &["hairu"],
            ),
            (
                "\u{30c0}\u{30fb}\u{30f4}\u{30a3}\u{30f3}\u{30c1}",
                None,
                &["dabinnchi"],
                &["dabinnchi", "dabinchi", "dabinti", "dabinnti", "dabixnti"],
                &["dabichi"],
            ),
        ];

        for (text, reading, keys, accepted, rejected) in cases {
            let unit = ja_unit(text, *reading, keys);
            for spelling in *accepted {
                for len in 1..spelling.len() {
                    assert_eq!(
                        table.match_unit(&unit, &spelling[..len]),
                        MatchOutcome::Prefix,
                        "{text}: prefix {} of {spelling}",
                        &spelling[..len]
                    );
                }
                assert!(
                    matches!(
                        table.match_unit(&unit, spelling),
                        MatchOutcome::Complete { .. }
                    ),
                    "{text}: complete {spelling}"
                );
                assert!(table.accepts_exact(&unit, spelling), "{text}: {spelling}");
            }
            for bad in *rejected {
                assert!(
                    !matches!(table.match_unit(&unit, bad), MatchOutcome::Complete { .. }),
                    "{text}: must not complete on {bad}"
                );
                assert!(!table.accepts_exact(&unit, bad), "{text}: {bad}");
            }
        }
    }

    #[test]
    fn dynamic_hints_follow_primary_then_lenient_prefix() {
        let table = bundled_table();
        let senpai = ja_unit(
            "\u{5148}\u{8f29}",
            Some("\u{305b}\u{3093}\u{3071}\u{3044}"),
            &["sennpai"],
        );
        assert_eq!(table.hint_for_unit(&senpai, "").as_deref(), Some("sennpai"));
        assert_eq!(
            table.hint_for_unit(&senpai, "sen").as_deref(),
            Some("sennpai")
        );
        assert_eq!(
            table.hint_for_unit(&senpai, "senp").as_deref(),
            Some("senpai")
        );

        let shoushou = ja_unit(
            "\u{5c11}\u{3005}",
            Some("\u{3057}\u{3087}\u{3046}\u{3057}\u{3087}\u{3046}"),
            &["shoushou"],
        );
        assert_eq!(
            table.hint_for_unit(&shoushou, "").as_deref(),
            Some("shoushou")
        );
        assert_eq!(
            table.hint_for_unit(&shoushou, "sy").as_deref(),
            Some("syoushou")
        );
        assert_eq!(
            table.hint_for_unit(&shoushou, "syous").as_deref(),
            Some("syoushou")
        );
        assert_eq!(
            table.hint_for_unit(&shoushou, "syousy").as_deref(),
            Some("syousyou")
        );
    }

    #[test]
    fn gboard_and_mozc_moraic_n_and_extended_ime_variants_work() {
        let table = bundled_table();

        // Word-final moraic ん normalizes legacy single-n keys to canonical GBoard/Mozc `nn`
        // so double-n (`sumimasenn`), apostrophe (`sumimasen'`), and `xn` (`sumimasexn`) all pass,
        // while single-n stays Prefix waiting for the second `n` (or next-unit consonant elision).
        let sumimasen = ja_unit(
            "\u{3059}\u{307f}\u{307e}\u{305b}\u{3093}",
            None,
            &["sumimasen"],
        );
        assert_eq!(
            table.match_unit(&sumimasen, "sumimasen"),
            MatchOutcome::Prefix
        );
        assert!(table.is_single_n_elision(&sumimasen, "sumimasen"));
        assert!(table.allows_single_n_before_key("g"));
        assert!(!table.allows_single_n_before_key("a"));
        assert!(!table.allows_single_n_before_key("n"));
        assert!(!table.allows_single_n_before_key("y"));
        for ok in ["sumimasenn", "sumimasen'", "sumimasexn", "sumimacenn"] {
            assert!(
                matches!(
                    table.match_unit(&sumimasen, ok),
                    MatchOutcome::Complete { .. }
                ),
                "すみません should accept {ok}"
            );
            assert!(table.accepts_exact(&sumimasen, ok), "exact {ok}");
        }
        assert_eq!(
            table.hint_for_unit(&sumimasen, "").as_deref(),
            Some("sumimasenn")
        );

        // こんにちは (legacy 2-n keys still unlock GBoard 3-n `konnnichiha` / `kon'nichiha` / `konnnichiwa`)
        let konnichiwa = ja_unit(
            "\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}",
            None,
            &["konnichiwa", "konnitiwa", "konnichiha", "konnitiha"],
        );
        for ok in [
            "konnnichiha",
            "konnnitiha",
            "kon'nichiha",
            "koxnnitiha",
            "konnnichiwa",
            "konnnitiwa",
            "connnitiha",
            "konnichiwa",
            "konnichiha",
        ] {
            assert!(
                matches!(
                    table.match_unit(&konnichiwa, ok),
                    MatchOutcome::Complete { .. }
                ),
                "こんにちは should accept {ok}"
            );
        }

        // Extended Mozc/GBoard digraphs (shya/chya/t'i/d'i/t'u/d'u/fwu/kwa/qwa) & katakana ー
        let shashin = ja_unit(
            "\u{5199}\u{771f}",
            Some("\u{3057}\u{3083}\u{3057}\u{3093}"),
            &["shashin"],
        );
        for ok in [
            "shashinn",
            "syasinn",
            "shyashinn",
            "shixyasinn",
            "syashin'",
            "shasixn",
        ] {
            assert!(table.accepts_exact(&shashin, ok), "写真 should accept {ok}");
        }

        let party = ja_unit(
            "\u{30d1}\u{30fc}\u{30c6}\u{30a3}\u{30fc}",
            Some("\u{3071}\u{30fc}\u{3066}\u{3043}\u{30fc}"),
            &["pa-ti-"],
        );
        for ok in [
            "pa-ti-", "pa-thi-", "pa-t'i-", "pa-texi-", "pa-teli-", "paatii", "paat'ii",
        ] {
            assert!(
                table.accepts_exact(&party, ok),
                "パーティー should accept {ok}"
            );
        }

        let wo = ja_unit("\u{3092}", None, &["wo", "o"]);
        assert_eq!(
            table.match_unit(&wo, "wo"),
            MatchOutcome::Complete { variant: Some(0) }
        );
        assert_eq!(
            table.match_unit(&wo, "o"),
            MatchOutcome::Complete { variant: Some(1) }
        );
    }
}
