use std::collections::BTreeSet;

use super::{PassageLine, TextOutput};

pub(super) const CACHE_VERSION: &[u8] = b"/english-dialogue-subjects/1";
pub(super) const SUBJECT_INSTRUCTION: &str = " An I statement belongs to its speaker, even when they address someone by name. Keep he or she with the person it refers to.";

pub(super) fn has_speakers(language: &str, lines: &[PassageLine]) -> bool {
    language == "en" && lines.iter().any(|line| line.speaker.is_some())
}

pub(super) fn has_distinct_speakers(lines: &[PassageLine]) -> bool {
    let mut speakers = lines.iter().filter_map(|line| line.speaker.as_deref());
    speakers
        .next()
        .is_some_and(|first| speakers.any(|speaker| speaker != first))
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches([',', '.', '!', '?', ':', ';', '(', ')'])
                .replace('\u{2019}', "'")
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

pub(super) fn preserves_subjects(lines: &[PassageLine], output: &TextOutput) -> bool {
    let names: BTreeSet<_> = lines
        .iter()
        .filter_map(|line| line.speaker.as_deref())
        .map(words)
        .filter(|name| !name.is_empty())
        .collect();
    if names.len() < 2 || output.text.ends_with('?') {
        return true;
    }
    let claims: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| output.evidence.contains(&line.line))
        .filter_map(|(index, _)| spoken_statement(lines, index, &names))
        .collect();
    let summary = words(&output.text);
    for index in 0..summary.len() {
        let preceding = summary[..index].iter().rev().find(|word| *word != "both");
        if preceding.is_some_and(|word| matches!(word.as_str(), "whether" | "if")) {
            continue;
        }
        if let Some((subjects, predicate)) = named_statement(&names, &summary[index..])
            && subjects.iter().any(|&subject| {
                claims.iter().any(|claim| {
                    !claim.names.iter().any(|name| name == subject)
                        && predicate.starts_with(&claim.predicate)
                        && !claims.iter().any(|other| {
                            other.predicate == claim.predicate
                                && other.names.iter().any(|name| name == subject)
                        })
                })
            })
        {
            return false;
        }
    }
    true
}

fn named_statement<'names, 'text>(
    names: &'names BTreeSet<Vec<String>>,
    mut tokens: &'text [String],
) -> Option<(Vec<&'names [String]>, &'text [String])> {
    let mut subjects = Vec::new();
    loop {
        let name = names
            .iter()
            .filter(|name| tokens.starts_with(name))
            .max_by_key(|name| name.len())?;
        subjects.push(name.as_slice());
        match &tokens[name.len()..] {
            [word, rest @ ..] if word == "and" => tokens = rest,
            [word, rest @ ..] => {
                let copula = if subjects.len() == 1 {
                    matches!(word.as_str(), "is" | "was")
                } else {
                    matches!(word.as_str(), "are" | "were")
                };
                let predicate = match rest {
                    [first, tail @ ..] if first == "both" => tail,
                    rest => rest,
                };
                return copula.then_some((subjects, predicate));
            }
            [] => return None,
        }
    }
}

struct SpokenStatement {
    names: Vec<Vec<String>>,
    predicate: Vec<String>,
}

fn spoken_statement(
    lines: &[PassageLine],
    index: usize,
    names: &BTreeSet<Vec<String>>,
) -> Option<SpokenStatement> {
    let line = &lines[index];
    let speaker = line.speaker.as_deref()?;
    let text = line.text.trim();
    if !text.ends_with('.') || text.contains(['?', '"', '\u{201c}', '\u{201d}']) {
        return None;
    }
    let tokens = words(text);
    let tokens = match tokens.as_slice() {
        [first, tail @ ..] if matches!(first.as_str(), "and" | "both") => tail,
        tokens => tokens,
    };
    if let Some((subjects, predicate)) = named_statement(names, tokens) {
        return (predicate.len() >= 2).then(|| SpokenStatement {
            names: subjects.into_iter().map(<[String]>::to_vec).collect(),
            predicate: predicate.to_vec(),
        });
    }
    let first_person = |tokens: &[String]| match tokens {
        [head, copula, predicate @ ..]
            if head == "i" && matches!(copula.as_str(), "am" | "was") =>
        {
            Some(predicate.to_vec())
        }
        [head, predicate @ ..] if head == "i'm" => Some(predicate.to_vec()),
        _ => None,
    };
    let predicate = first_person(tokens).or_else(|| {
        text.to_ascii_lowercase().strip_prefix("you know,")?;
        text.match_indices(',')
            .find_map(|(comma, _)| first_person(&words(&text[comma + 1..])))
    });
    if let Some(predicate) = predicate {
        return (predicate.len() >= 2).then(|| SpokenStatement {
            names: vec![words(speaker)],
            predicate,
        });
    }

    let [pronoun, copula, predicate @ ..] = tokens else {
        return None;
    };
    if !matches!(pronoun.as_str(), "he" | "she") || copula != "is" || predicate.len() < 2 {
        return None;
    }
    let previous = lines.get(index.checked_sub(1)?)?;
    if previous.line.checked_add(1) != Some(line.line)
        || previous.speaker != line.speaker
        || !previous.text.trim_end().ends_with('.')
    {
        return None;
    }
    let previous = words(&previous.text);
    let [subject, verb, name @ ..] = previous.as_slice() else {
        return None;
    };
    (subject == pronoun && verb == "is" && names.contains(name)).then(|| SpokenStatement {
        names: vec![name.to_vec()],
        predicate: predicate.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_named_statement_can_support_a_shared_description() {
        let lines = [
            ("Anna", "You know, Pete, I am new to D.C."),
            ("Pete", "Anna and Pete are new to D.C."),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (speaker, text))| PassageLine {
            line: index + 1,
            speaker: Some(speaker.into()),
            text: text.into(),
        })
        .collect::<Vec<_>>();
        let mut output = TextOutput {
            text: "Anna and Pete are both new to D.C.".into(),
            evidence: vec![1],
        };
        assert!(!preserves_subjects(&lines, &output));
        output.evidence.push(2);
        assert!(preserves_subjects(&lines, &output));
    }
}
