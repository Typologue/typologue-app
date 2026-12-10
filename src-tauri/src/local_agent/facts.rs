use super::harness::FactRules;

/// Brace-free translation JSON grammar: bans `{` and `}` inside `text` so repair turns
/// cannot leak template placeholders such as `{name}` or `{Priya}`.
pub(crate) const BRACE_FREE_TRANSLATION_GRAMMAR: &str = r#"
root ::= "{" space "\"text\"" space ":" space text space "}"
text ::= "\"" [^"{}\\\r\n\x00-\x1f]+ "\""
space ::= [ \t\n\r]*
"#;

#[derive(Clone, Debug, Default)]
pub(crate) struct FactSheet {
    pub entities: Vec<(String, Vec<String>)>,
    pub numbers: Vec<(String, Vec<String>)>,
    pub explicit_zero: bool,
    pub negated: bool,
}

impl FactSheet {
    pub(crate) fn extract(
        source: &str,
        source_language: &str,
        target_language: &str,
        rules: &FactRules,
    ) -> Self {
        let mut sheet = Self::default();
        let source_lower = source.to_ascii_lowercase();

        for ent in &rules.entities {
            if ent.source_language == source_language
                && ent.target_language == target_language
                && source.contains(&ent.source)
            {
                sheet
                    .entities
                    .push((ent.source.clone(), ent.accepted.clone()));
            }
        }

        for num in &rules.numerals {
            if num.language == source_language
                && (source.contains(&num.source_token)
                    || source_lower.contains(&num.source_token.to_ascii_lowercase()))
            {
                let accepted = if target_language == "zh-CN" {
                    num.accepted_zh.clone()
                } else {
                    num.accepted_en.clone()
                };
                if !sheet.numbers.iter().any(|(c, _)| c == &num.canonical) {
                    sheet.numbers.push((num.canonical.clone(), accepted));
                }
            }
        }

        sheet.explicit_zero = match source_language {
            "ja" => {
                source.contains("\u{4e00}\u{518a}\u{3082}")
                    || source.contains("\u{4e00}\u{3064}\u{3082}")
            }
            "ko" => {
                source.contains("\u{d55c} \u{ad8c}\u{b3c4}")
                    || source.contains("\u{d558}\u{b098}\u{b3c4}")
            }
            "en" => {
                source_lower.contains(" none")
                    || source_lower.contains("no books")
                    || source_lower.contains("not a single")
            }
            _ => false,
        };

        sheet.negated = sheet.explicit_zero
            || match source_language {
                "ja" => {
                    source.contains("\u{307e}\u{305b}\u{3093}")
                        || source.contains("\u{306a}\u{304b}\u{3063}\u{305f}")
                        || source.contains("\u{306a}\u{3044}")
                }
                "ko" => {
                    source.contains("\u{c54a}")
                        || source.contains("\u{bab4}")
                        || source.contains("\u{b9d0}")
                }
                "en" => {
                    source_lower.contains(" not ")
                        || source_lower.contains("n't")
                        || source_lower.contains(" never ")
                }
                _ => false,
            };

        sheet
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entities.is_empty() && self.numbers.is_empty() && !self.explicit_zero && !self.negated
    }

    pub(crate) fn prompt_block(&self, target_language: &str) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        for (src, accepted) in &self.entities {
            if let Some(first) = accepted.first() {
                let display = if target_language == "en" {
                    capitalize(first)
                } else {
                    first.clone()
                };
                lines.push(format!("- Keep proper name {src} as {display}"));
            }
        }
        for (canonical, _) in &self.numbers {
            lines.push(format!("- Preserve exact quantity {canonical}"));
        }
        if self.explicit_zero {
            lines.push("- Preserve explicit zero/none quantity".into());
        }
        if self.negated {
            lines.push("- Preserve negation polarity".into());
        }
        Some(lines.join("\n"))
    }

    pub(crate) fn verify(&self, translation: &str, target_language: &str) -> Vec<String> {
        let mut errors = Vec::new();
        let trimmed = translation.trim();
        if trimmed.is_empty() {
            return vec!["empty translation".into()];
        }
        if trimmed.contains('{') || trimmed.contains('}') {
            errors.push("remove literal curly-brace template characters".into());
        }
        let low = trimmed.to_ascii_lowercase();
        if target_language == "zh-CN" && !trimmed.chars().any(is_han) {
            errors.push("output must be written in Simplified Chinese".into());
        }
        for (src, accepted) in &self.entities {
            if !accepted
                .iter()
                .any(|cand| low.contains(&cand.to_ascii_lowercase()) || trimmed.contains(cand))
            {
                let preferred = accepted.first().map(String::as_str).unwrap_or(src);
                errors.push(format!("keep proper name {src} as {preferred}"));
            }
        }
        for (canonical, accepted) in &self.numbers {
            if !accepted
                .iter()
                .any(|cand| low.contains(&cand.to_ascii_lowercase()) || trimmed.contains(cand))
            {
                errors.push(format!("preserve exact quantity {canonical}"));
            }
        }
        if self.explicit_zero {
            let zero_ok = if target_language == "zh-CN" {
                [
                    "\u{6ca1}\u{6709}",
                    "\u{6ca1}\u{501f}",
                    "\u{4e00}\u{672c}\u{4e5f}\u{6ca1}",
                    "\u{4e00}\u{672c}\u{90fd}\u{6ca1}",
                    "\u{96f6}",
                    "0",
                ]
                .iter()
                .any(|m| trimmed.contains(m))
            } else {
                [
                    "none",
                    "zero",
                    "not a single",
                    "no book",
                    "any ",
                    "not even one",
                    "didn't borrow",
                    "did not borrow",
                ]
                .iter()
                .any(|m| low.contains(m))
            };
            if !zero_ok {
                errors.push("preserve explicit zero/none quantity".into());
            }
        }
        if self.negated {
            let neg_ok = if target_language == "zh-CN" {
                ['\u{6ca1}', '\u{4e0d}', '\u{672a}', '\u{65e0}']
                    .iter()
                    .any(|&c| trimmed.contains(c))
            } else {
                ["not", "n't", "none", "never", "no "]
                    .iter()
                    .any(|m| low.contains(m))
            };
            if !neg_ok {
                errors.push("preserve negation polarity".into());
            }
        }
        errors
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_agent::HarnessBundle;

    #[test]
    fn extracts_and_verifies_ja_ko_en_facts_and_rejects_braces() {
        let rules = HarnessBundle::builtin_default().fact_rules;

        let ja = FactSheet::extract(
            "\u{7530}\u{4e2d}\u{3055}\u{3093}\u{306f}\u{99c5}\u{306b}\u{884c}\u{304b}\u{306a}\u{304b}\u{3063}\u{305f}\u{304c}\u{3001}\u{6ce8}\u{6587}\u{3057}\u{305f}\u{4e09}\u{518a}\u{306e}\u{672c}\u{3092}\u{4e09}\u{518a}\u{501f}\u{308a}\u{305f}\u{3002}",
            "ja",
            "en",
            &rules,
        );
        assert!(
            ja.verify(
                "Tanaka did not go to the station, but borrowed the three ordered books.",
                "en"
            )
            .is_empty()
        );
        assert!(
            !ja.verify(
                "Tomita did not go to the station, but borrowed three books.",
                "en"
            )
            .is_empty()
        );
        assert!(
            !ja.verify("{Tanaka} did not go to the station, three books.", "en")
                .is_empty()
        );

        let ko = FactSheet::extract(
            "\u{c8fc}\u{bb38}\u{d55c} \u{cc45}\u{c740} \u{c5f4}\u{c138} \u{ad8c}\u{c785}\u{b2c8}\u{b2e4}.",
            "ko",
            "en",
            &rules,
        );
        assert!(ko.verify("I ordered thirteen books.", "en").is_empty());
        assert!(!ko.verify("I ordered three books.", "en").is_empty());

        let en = FactSheet::extract(
            "At the library, Priya borrowed two books and she borrowed none at school.",
            "en",
            "zh-CN",
            &rules,
        );
        assert!(
            en.verify(
                "\u{666e}\u{91cc}\u{4e9a}\u{5728}\u{56fe}\u{4e66}\u{9986}\u{501f}\u{4e86}\u{4e24}\u{672c}\u{4e66}\u{ff0c}\u{5728}\u{5b66}\u{6821}\u{6ca1}\u{6709}\u{501f}\u{4e66}\u{3002}",
                "zh-CN"
            )
            .is_empty()
        );
        assert!(
            !en.verify(
                "Priya borrowed two books at the library and none at school.",
                "zh-CN"
            )
            .is_empty()
        );
    }
}
