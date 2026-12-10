use std::collections::BTreeMap;

use icu_normalizer::ComposingNormalizer;
use serde::{Deserialize, Serialize};

use super::{Element, PAGE_SIZE};
use crate::{articles::text::hiragana, pack::Grammar};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ElementOrder {
    #[default]
    Appearance,
    Form,
}

pub(super) enum PageBuilder {
    Appearance {
        remaining_skip: usize,
        page: Vec<Element>,
    },
    Form {
        offset: usize,
        ordinal: usize,
        prefix: BTreeMap<(String, usize), Element>,
    },
}

impl PageBuilder {
    pub(super) fn new(order: ElementOrder, offset: usize) -> Self {
        match order {
            ElementOrder::Appearance => Self::Appearance {
                remaining_skip: offset,
                page: Vec::new(),
            },
            ElementOrder::Form => Self::Form {
                offset,
                ordinal: 0,
                prefix: BTreeMap::new(),
            },
        }
    }

    pub(super) fn push(&mut self, element: Element, language: &str) -> bool {
        match self {
            Self::Appearance {
                remaining_skip,
                page,
            } => {
                if *remaining_skip == 0 {
                    page.push(element);
                } else {
                    *remaining_skip -= 1;
                }
                page.len() <= PAGE_SIZE
            }
            Self::Form {
                offset,
                ordinal,
                prefix,
            } => {
                let key = (form_key(&element, language), *ordinal);
                *ordinal += 1;
                prefix.insert(key, element);
                if prefix.len() > offset.saturating_add(PAGE_SIZE + 1) {
                    prefix.pop_last();
                }
                true
            }
        }
    }

    pub(super) fn extend(&mut self, elements: impl IntoIterator<Item = Element>, language: &str) {
        for element in elements {
            if !self.push(element, language) {
                break;
            }
        }
    }

    pub(super) fn finish(self) -> Vec<Element> {
        match self {
            Self::Appearance { page, .. } => page,
            Self::Form { offset, prefix, .. } => prefix.into_values().skip(offset).collect(),
        }
    }
}

fn form_key(element: &Element, language: &str) -> String {
    let text = if language == "ja" {
        element.reading.as_deref().unwrap_or(&element.label)
    } else {
        &element.label
    };
    let normalizer = ComposingNormalizer::new_nfkc();
    normalizer
        .normalize(text.trim())
        .chars()
        .map(|character| {
            if language == "ja" {
                hiragana(character)
            } else {
                character
            }
        })
        .flat_map(char::to_lowercase)
        .collect()
}

pub(super) fn grammar_in_source_order(points: &[Grammar]) -> Vec<(usize, &Grammar)> {
    let mut by_start: Vec<_> = points.iter().enumerate().collect();
    by_start.sort_by_key(|(_, point)| point.anchor[0]);
    by_start
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{personal::Target, practice::Selection};
    use serde_json::json;

    fn element(label: &str, reading: Option<&str>) -> Element {
        Element {
            target: Target::Sentence {
                selection: Selection {
                    track_id: "ja-en".into(),
                    lesson_id: "article".into(),
                    revision: 1,
                },
                sentence: 0,
            },
            label: label.into(),
            reading: reading.map(str::to_owned),
            gloss: None,
            article_title: None,
        }
    }

    #[test]
    fn form_keys_fold_width_case_and_japanese_kana() {
        let cat = element("\u{732b}", Some("\u{ff88}\u{ff7a}"));
        assert_eq!(form_key(&cat, "ja"), "\u{306d}\u{3053}");
        assert_eq!(form_key(&cat, "ko"), "\u{732b}");
        assert_eq!(form_key(&element("\u{ff22}eta", Some("bee")), "en"), "beta");
        assert_eq!(
            form_key(&element("\u{30b3}\u{30b3}", None), "ja"),
            "\u{3053}\u{3053}"
        );
    }

    #[test]
    fn form_pages_use_the_complete_order_and_break_ties_by_appearance() {
        let page = |offset| {
            let mut page = PageBuilder::new(ElementOrder::Form, offset);
            for n in (0..50).rev() {
                page.push(element(&format!("Word {n:02}"), None), "en");
            }
            for label in ["z", "Z", "\u{ff5a}"] {
                page.push(element(label, None), "en");
            }
            page.finish()
                .into_iter()
                .map(|item| item.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            page(0),
            (0..=PAGE_SIZE)
                .map(|n| format!("Word {n:02}"))
                .collect::<Vec<_>>()
        );
        let expected = (PAGE_SIZE..50)
            .map(|n| format!("Word {n:02}"))
            .chain(["z", "Z", "\u{ff5a}"].map(str::to_owned))
            .collect::<Vec<_>>();
        assert_eq!(page(PAGE_SIZE), expected);
        assert!(page(53).is_empty());
    }

    #[test]
    fn source_order_keeps_grammar_request_indices() {
        let grammar = |start| {
            serde_json::from_value::<Grammar>(json!({
                "form": "pattern", "source": "fixture", "anchor": [start, start + 1], "explanation": {}
            })).unwrap()
        };
        let points = [grammar(4), grammar(0), grammar(0), grammar(2)];
        assert_eq!(
            grammar_in_source_order(&points)
                .into_iter()
                .map(|(index, _)| index)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 0]
        );
    }
}
