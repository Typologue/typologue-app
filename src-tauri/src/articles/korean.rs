const INITIAL: [&str; 19] = [
    "r", "R", "s", "e", "E", "f", "a", "q", "Q", "t", "T", "d", "w", "W", "c", "z", "x", "v", "g",
];
const MEDIAL: [&str; 21] = [
    "k", "o", "i", "O", "j", "p", "u", "P", "h", "hk", "ho", "hl", "y", "n", "nj", "np", "nl", "b",
    "m", "ml", "l",
];
const FINAL: [&str; 28] = [
    "", "r", "R", "rt", "s", "sw", "sg", "e", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a",
    "q", "qt", "t", "T", "d", "w", "c", "z", "x", "v", "g",
];
const COMPAT_CONSONANTS: [&str; 30] = [
    "r", "R", "rt", "s", "sw", "sg", "e", "E", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a",
    "q", "Q", "qt", "t", "T", "d", "w", "W", "c", "z", "x", "v", "g",
];

fn append(character: char, output: &mut String) -> bool {
    let value = character as usize;
    let keys = match value {
        0xAC00..=0xD7A3 => {
            let index = value - 0xAC00;
            output.push_str(INITIAL[index / (21 * 28)]);
            output.push_str(MEDIAL[index / 28 % 21]);
            output.push_str(FINAL[index % 28]);
            return true;
        }
        0x1100..=0x1112 => INITIAL[value - 0x1100],
        0x1161..=0x1175 => MEDIAL[value - 0x1161],
        0x11A8..=0x11C2 => FINAL[value - 0x11A7],
        0x3131..=0x314E => COMPAT_CONSONANTS[value - 0x3131],
        0x314F..=0x3163 => MEDIAL[value - 0x314F],
        _ => return false,
    };
    output.push_str(keys);
    true
}

pub fn leading_word(text: &str) -> Option<(&str, String)> {
    let mut keys = String::new();
    let mut end = 0;
    for (index, character) in text.char_indices() {
        if !append(character, &mut keys) {
            break;
        }
        end = index + character.len_utf8();
    }
    (end > 0).then(|| (&text[..end], keys))
}

pub(crate) fn object_particle_base(text: &str) -> Option<&str> {
    let (base, needs_coda) = if let Some(base) = text.strip_suffix('\u{c744}') {
        // KRDict 86355:1 requires a preceding nominal with a final consonant.
        (base, true)
    } else {
        // KRDict 85764:1 requires a preceding nominal without a final consonant.
        (text.strip_suffix('\u{b97c}')?, false)
    };
    if !base
        .chars()
        .all(|ch| ('\u{ac00}'..='\u{d7a3}').contains(&ch))
    {
        return None;
    }
    let last = u32::from(base.chars().next_back()?);
    let has_coda = (last - 0xac00) % FINAL.len() as u32 != 0;
    (has_coda == needs_coda).then_some(base)
}

pub(crate) fn prospective_stems(word: &str) -> Option<(String, Option<&str>)> {
    let coda = |ch| {
        ('\u{ac00}'..='\u{d7a3}')
            .contains(&ch)
            .then(|| (u32::from(ch) - 0xac00) % FINAL.len() as u32)
    };
    if !word.chars().all(|ch| coda(ch).is_some()) {
        return None;
    }
    if let Some(stem) = word.strip_suffix('\u{c744}') {
        let final_index = coda(stem.chars().next_back()?)?;
        return (!matches!(final_index, 0 | 8)).then(|| (stem.to_owned(), None));
    }
    let (index, last) = word.char_indices().next_back()?;
    if coda(last) != Some(8) {
        return None;
    }
    // The coda can be the prospective ending or part of a stem that already ends in rieul.
    let open = char::from_u32(u32::from(last) - 8)?;
    Some((format!("{}{open}", &word[..index]), Some(word)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_particles_require_the_attested_coda_and_precomposed_base() {
        for (surface, base) in [
            ("\u{cc45}\u{c744}", Some("\u{cc45}")),
            ("\u{c0ac}\u{acfc}\u{b97c}", Some("\u{c0ac}\u{acfc}")),
            ("\u{cc45}\u{b97c}", None),
            ("\u{c0ac}\u{acfc}\u{c744}", None),
            ("\u{b97c}", None),
            ("\u{1102}\u{1161}\u{b97c}", None),
            ("A\u{b098}\u{b97c}", None),
            ("\u{c0ac}\u{acfc}\u{b97c} ", None),
        ] {
            assert_eq!(object_particle_base(surface), base, "{surface}");
        }
    }

    #[test]
    fn prospective_stems_keep_both_regular_contracted_spellings() {
        for (surface, expected) in [
            ("\u{cc3e}\u{c744}", Some(("\u{cc3e}", None))),
            ("\u{c77d}\u{c744}", Some(("\u{c77d}", None))),
            ("\u{c0b4}", Some(("\u{c0ac}", Some("\u{c0b4}")))),
            (
                "\u{acf5}\u{bd80}\u{d560}",
                Some(("\u{acf5}\u{bd80}\u{d558}", Some("\u{acf5}\u{bd80}\u{d560}"))),
            ),
            ("\u{b4e4}\u{c744}", None),
            ("\u{ac00}\u{c744}", None),
            ("\u{c744}", None),
            ("\u{d558}\u{b294}", None),
            ("A\u{d560}", None),
        ] {
            let stems = prospective_stems(surface);
            assert_eq!(
                stems
                    .as_ref()
                    .map(|(stem, alternate)| (stem.as_str(), *alternate)),
                expected,
                "{surface}"
            );
        }
    }

    #[test]
    fn decomposes_initial_medial_and_final_jamo_with_shift() {
        assert_eq!(
            leading_word("\u{d55c}\u{ae00}!"),
            Some(("\u{d55c}\u{ae00}", "gksrmf".into()))
        );
        assert_eq!(
            leading_word("\u{ae4c}\u{d658}\u{ac12}"),
            Some(("\u{ae4c}\u{d658}\u{ac12}", "Rkghksrkqt".into()))
        );
        assert_eq!(
            leading_word("\u{3132}\u{3152} "),
            Some(("\u{3132}\u{3152}", "RO".into()))
        );
        assert_eq!(leading_word(".\u{d55c}"), None);
    }
}
