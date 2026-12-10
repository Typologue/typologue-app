use std::{collections::HashSet, ops::Range};

const MAX_INITIALISMS: usize = 8;
const MAX_CONTINUATIONS: usize = 16;
const ENDINGS: &str = r#"[.!?\u3002\uff01\uff0e\uff1f]"#;
const PROSE: &str = r#"[^"\\<.!?\u3002\uff01\uff0e\uff1f\x00-\x1f]"#;
const DECIMAL_RULE: &str = r#"decimal ::= [0-9\uff10-\uff19]* ([.\uff0e] [0-9\uff10-\uff19]+)+"#;

fn digit(value: char) -> Option<char> {
    match value {
        '0'..='9' => Some(value),
        '\u{ff10}'..='\u{ff19}' => char::from_u32(value as u32 - 0xfee0),
        _ => None,
    }
}

fn period(value: char) -> bool {
    matches!(value, '.' | '\u{ff0e}')
}

fn sign(value: char) -> Option<char> {
    match value {
        '-' | '\u{2212}' | '\u{ff0d}' => Some('-'),
        '+' | '\u{ff0b}' => Some('+'),
        _ => None,
    }
}

fn number_separator(value: char) -> Option<char> {
    match value {
        '-' | '\u{2010}' | '\u{2011}' | '\u{2013}' | '\u{2212}' | '\u{ff0d}' => Some('-'),
        ':' | '\u{ff1a}' => Some(':'),
        '/' | '\u{ff0f}' => Some('/'),
        _ => None,
    }
}

fn thousands_group(tail: &str) -> bool {
    let mut chars = tail.chars();
    (0..3).all(|_| chars.next().and_then(digit).is_some()) && chars.next().and_then(digit).is_none()
}

fn numerals(text: &str) -> impl Iterator<Item = (Range<usize>, String)> + '_ {
    let mut cursor = 0;
    let mut previous = None;
    std::iter::from_fn(move || {
        while let Some(first) = text[cursor..].chars().next() {
            let start = cursor;
            cursor += first.len_utf8();
            let boundary = previous.is_none_or(|value: char| {
                value.is_whitespace()
                    || matches!(
                        value,
                        '(' | '[' | ':' | '=' | '\u{ff08}' | '\u{ff1a}' | '\u{ff1d}' | '\u{300c}'
                            | '\u{3040}'..='\u{30ff}'
                            | '\u{3400}'..='\u{9fff}'
                            | '\u{ac00}'..='\u{d7af}'
                    )
            });
            previous = Some(first);
            let (head, after_head, explicit_sign) =
                if let Some(mark) = sign(first).filter(|_| boundary) {
                    let head = text[cursor..].chars().next()?;
                    (head, cursor + head.len_utf8(), Some(mark))
                } else {
                    (first, cursor, None)
                };
            let leading_decimal = boundary
                && period(head)
                && text[after_head..].chars().next().and_then(digit).is_some();
            let mut value = explicit_sign.into_iter().collect::<String>();
            if leading_decimal {
                value.push_str("0.");
            } else if let Some(head) = digit(head) {
                value.push(head);
            } else {
                continue;
            }
            cursor = after_head;
            previous = Some(head);
            let mut decimal = leading_decimal;
            while let Some(next) = text[cursor..].chars().next() {
                let after = cursor + next.len_utf8();
                let next_is_digit = || text[after..].chars().next().and_then(digit).is_some();
                if let Some(next) = digit(next) {
                    value.push(next);
                } else if let Some(separator) = number_separator(next).filter(|_| next_is_digit()) {
                    value.push(separator);
                    decimal = false;
                } else if period(next) && next_is_digit() {
                    value.push('.');
                    decimal = true;
                } else if decimal
                    || !matches!(next, ',' | '\u{ff0c}')
                    || !thousands_group(&text[after..])
                {
                    break;
                }
                previous = Some(next);
                cursor = after;
            }
            return Some((start..cursor, value));
        }
        None
    })
}

pub(super) fn has_written_numerals(text: &str) -> bool {
    numerals(text).next().is_some()
}

pub(super) fn preserves_written_numerals(source: &str, translation: &str) -> bool {
    let mut expected: Vec<_> = numerals(source).map(|(_, value)| value).collect();
    if expected.is_empty() {
        return true;
    }
    let mut actual: Vec<_> = numerals(translation).map(|(_, value)| value).collect();
    expected.sort_unstable();
    actual.sort_unstable();
    actual == expected
}

fn calendar_date(year: &str, month: &str, day: &str) -> Option<chrono::NaiveDate> {
    if year.len() != 4 || month.len() > 2 || day.len() > 2 {
        return None;
    }
    chrono::NaiveDate::from_ymd_opt(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?)
}

fn localized_date(text: &str, values: &[(Range<usize>, String)]) -> Option<chrono::NaiveDate> {
    let [(year_span, year), (month_span, month), (day_span, day), ..] = values else {
        return None;
    };
    let year_suffix = text[year_span.end..month_span.start].trim();
    let month_suffix = text[month_span.end..day_span.start].trim();
    let day_suffix = text[day_span.end..].trim_start().chars().next();
    if !matches!(
        (year_suffix, month_suffix, day_suffix),
        ("\u{5e74}", "\u{6708}", Some('\u{65e5}')) | ("\u{b144}", "\u{c6d4}", Some('\u{c77c}'))
    ) {
        return None;
    }
    calendar_date(year, month, day)
}

fn localized_clock(text: &str, values: &[(Range<usize>, String)]) -> Option<chrono::NaiveTime> {
    let [(hour_span, hour), (minute_span, minute), ..] = values else {
        return None;
    };
    let hour_suffix = text[hour_span.end..minute_span.start].trim();
    let minute_suffix = text[minute_span.end..].trim_start().chars().next();
    if !matches!(
        (hour_suffix, minute_suffix),
        ("\u{70b9}" | "\u{6642}" | "\u{65f6}", Some('\u{5206}')) | ("\u{c2dc}", Some('\u{bd84}'))
    ) {
        return None;
    }
    chrono::NaiveTime::from_hms_opt(hour.parse().ok()?, minute.parse().ok()?, 0)
}

fn spaced_phone(text: &str, values: &[(Range<usize>, String)]) -> Option<String> {
    let [
        (area_span, area),
        (prefix_span, prefix),
        (line_span, line),
        ..,
    ] = values
    else {
        return None;
    };
    let prefix = prefix.strip_prefix('-')?;
    let line = line.strip_prefix('-')?;
    if [area.len(), prefix.len(), line.len()] != [3, 3, 4]
        || [area.as_str(), prefix, line]
            .into_iter()
            .any(|part| !part.bytes().all(|digit| digit.is_ascii_digit()))
        || !text[area_span.end..prefix_span.start].trim().is_empty()
        || !text[prefix_span.end..line_span.start].trim().is_empty()
    {
        return None;
    }
    Some(format!("{area}-{prefix}-{line}"))
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum DistanceUnit {
    Kilometer,
    Mile,
    Meter,
    Foot,
    Inch,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum TemperatureUnit {
    Celsius,
    Fahrenheit,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum MassUnit {
    Kilogram,
    Gram,
    Ounce,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum VolumeUnit {
    Liter,
    Milliliter,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum QuantityUnit {
    Distance(DistanceUnit),
    Speed(DistanceUnit),
    Temperature(TemperatureUnit),
    Mass(MassUnit),
    Volume(VolumeUnit),
}

fn strip_ascii_word<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    let (head, tail) = text.split_at_checked(label.len())?;
    (head.eq_ignore_ascii_case(label)
        && tail
            .chars()
            .next()
            .is_none_or(|character| !character.is_ascii_alphanumeric() && character != '_'))
    .then_some(tail)
}

fn per_hour(prefix: &str, suffix: &str) -> bool {
    if [
        "\u{6bcf}\u{5c0f}\u{65f6}",
        "\u{6642}\u{901f}",
        "\u{c2dc}\u{c18d}",
    ]
    .iter()
    .any(|label| prefix.trim_end().ends_with(label))
    {
        return true;
    }
    let suffix = suffix.trim_start();
    if let Some(unit) = suffix.strip_prefix(['/', '\u{ff0f}']) {
        let unit = unit.trim_start();
        return ["h", "hr", "hour"]
            .iter()
            .any(|label| strip_ascii_word(unit, label).is_some())
            || ["\u{5c0f}\u{65f6}", "\u{6642}", "\u{c2dc}\u{ac04}"]
                .iter()
                .any(|label| unit.starts_with(label));
    }
    strip_ascii_word(suffix, "per")
        .is_some_and(|rest| strip_ascii_word(rest.trim_start(), "hour").is_some())
        || suffix.starts_with("\u{6bcf}\u{5c0f}\u{65f6}")
        || suffix.starts_with("\u{6bce}\u{6642}")
}

fn temperature_unit(prefix: &str, suffix: &str) -> Option<TemperatureUnit> {
    let degree_label = suffix
        .strip_prefix(['\u{00b0}', '\u{5ea6}', '\u{b3c4}'])
        .or_else(|| strip_ascii_word(suffix, "degrees"))
        .or_else(|| strip_ascii_word(suffix, "degree"));
    let label = degree_label.unwrap_or(suffix).trim_start();
    let label = label
        .strip_prefix(['(', '\u{ff08}'])
        .unwrap_or(label)
        .trim_start();
    let prefix = prefix.trim_end();
    let mut leading = None;
    let mut trailing = None;
    for (unit, symbol, name, abbreviation, names) in [
        (
            TemperatureUnit::Celsius,
            '\u{2103}',
            "celsius",
            "c",
            &[
                "\u{6444}\u{6c0f}",
                "\u{651d}\u{6c0f}",
                "\u{6442}\u{6c0f}",
                "\u{c12d}\u{c528}",
            ][..],
        ),
        (
            TemperatureUnit::Fahrenheit,
            '\u{2109}',
            "fahrenheit",
            "f",
            &["\u{534e}\u{6c0f}", "\u{83ef}\u{6c0f}", "\u{d654}\u{c528}"][..],
        ),
    ] {
        if label.starts_with(symbol)
            || strip_ascii_word(label, name).is_some()
            || names.iter().any(|name| label.starts_with(name))
            || (degree_label.is_some() && strip_ascii_word(label, abbreviation).is_some())
        {
            trailing = Some(unit);
        }
        if degree_label.is_some() && names.iter().any(|name| prefix.ends_with(name)) {
            leading = Some(unit);
        }
    }
    if matches!((leading, trailing), (Some(left), Some(right)) if left != right) {
        return None;
    }
    trailing.or(leading)
}

fn quantity_unit(text: &str, span: &Range<usize>) -> Option<QuantityUnit> {
    let prefix = &text[..span.start];
    if prefix
        .chars()
        .next_back()
        .is_some_and(|value| value.is_ascii_alphabetic() || value == '_')
    {
        return None;
    }
    let suffix = text[span.end..]
        .strip_prefix(['-', '\u{2010}', '\u{2011}'])
        .unwrap_or(&text[span.end..])
        .trim_start();
    for (alias, unit) in [
        ("kmph", DistanceUnit::Kilometer),
        ("kph", DistanceUnit::Kilometer),
        ("mph", DistanceUnit::Mile),
    ] {
        if strip_ascii_word(suffix, alias).is_some() {
            return Some(QuantityUnit::Speed(unit));
        }
    }
    let unit_with_rate = |unit, tail| {
        if per_hour(prefix, tail) {
            QuantityUnit::Speed(unit)
        } else {
            QuantityUnit::Distance(unit)
        }
    };
    let words = [
        (
            DistanceUnit::Kilometer,
            &["kilometer", "kilometers", "kilometre", "kilometres", "km"][..],
        ),
        (DistanceUnit::Mile, &["mile", "miles", "mi"][..]),
        (
            DistanceUnit::Meter,
            &["meter", "meters", "metre", "metres"][..],
        ),
        (DistanceUnit::Foot, &["feet", "foot", "ft"][..]),
        (DistanceUnit::Inch, &["inch", "inches"][..]),
    ];
    for (unit, aliases) in words {
        if let Some(tail) = aliases
            .iter()
            .find_map(|alias| strip_ascii_word(suffix, alias))
        {
            return Some(unit_with_rate(unit, tail));
        }
    }
    // Standalone lowercase SI m is distinct from uppercase M in financial figures.
    if text[span.end..].starts_with(char::is_whitespace)
        && suffix.starts_with('m')
        && let Some(tail) = strip_ascii_word(suffix, "m")
    {
        return Some(unit_with_rate(DistanceUnit::Meter, tail));
    }
    let localized = [
        (
            DistanceUnit::Kilometer,
            &[
                "\u{516c}\u{91cc}",
                "\u{5343}\u{7c73}",
                "\u{30ad}\u{30ed}\u{30e1}\u{30fc}\u{30c8}\u{30eb}",
                "\u{d0ac}\u{b85c}\u{bbf8}\u{d130}",
                "\u{33a2}",
            ][..],
        ),
        (
            DistanceUnit::Mile,
            &[
                "\u{82f1}\u{91cc}",
                "\u{30de}\u{30a4}\u{30eb}",
                "\u{b9c8}\u{c77c}",
            ][..],
        ),
        (
            DistanceUnit::Meter,
            &[
                "\u{516c}\u{5c3a}",
                "\u{7c73}",
                "\u{30e1}\u{30fc}\u{30c8}\u{30eb}",
                "\u{bbf8}\u{d130}",
                "\u{334d}",
            ][..],
        ),
        (
            DistanceUnit::Foot,
            &[
                "\u{82f1}\u{5c3a}",
                "\u{82f1}\u{544e}",
                "\u{544e}",
                "\u{30d5}\u{30a3}\u{30fc}\u{30c8}",
                "\u{d53c}\u{d2b8}",
            ][..],
        ),
        (
            DistanceUnit::Inch,
            &[
                "\u{82f1}\u{5bf8}",
                "\u{82f1}\u{540b}",
                "\u{540b}",
                "\u{30a4}\u{30f3}\u{30c1}",
                "\u{c778}\u{ce58}",
            ][..],
        ),
    ];
    localized
        .into_iter()
        .find_map(|(unit, aliases)| {
            aliases
                .iter()
                .find_map(|alias| {
                    suffix.strip_prefix(alias).filter(|tail| {
                        tail.chars().next().is_none_or(|value| {
                            !matches!(value, '\u{30a1}'..='\u{30fa}' | '\u{30fc}')
                                && (*alias != "\u{7c73}"
                                    || !matches!(
                                        value,
                                        '\u{7c92}' | '\u{7c89}' | '\u{996d}' | '\u{98ef}'
                                    ))
                        })
                    })
                })
                .map(|tail| unit_with_rate(unit, tail))
        })
        .or_else(|| temperature_unit(prefix, suffix).map(QuantityUnit::Temperature))
        .or_else(|| mass_or_volume_unit(suffix))
}

fn mass_or_volume_unit(suffix: &str) -> Option<QuantityUnit> {
    let english = [
        (
            QuantityUnit::Mass(MassUnit::Kilogram),
            &[
                "kilograms",
                "kilogram",
                "kilogrammes",
                "kilogramme",
                "kgs",
                "kg",
            ][..],
        ),
        (
            QuantityUnit::Mass(MassUnit::Gram),
            &["grams", "gram", "grammes", "gramme"][..],
        ),
        (
            QuantityUnit::Mass(MassUnit::Ounce),
            &["ounces", "ounce", "oz"][..],
        ),
        (
            QuantityUnit::Volume(VolumeUnit::Milliliter),
            &[
                "milliliters",
                "milliliter",
                "millilitres",
                "millilitre",
                "ml",
            ][..],
        ),
        (
            QuantityUnit::Volume(VolumeUnit::Liter),
            &["liters", "liter", "litres", "litre"][..],
        ),
    ];
    for (unit, aliases) in english {
        if aliases
            .iter()
            .any(|alias| strip_ascii_word(suffix, alias).is_some())
        {
            return Some(unit);
        }
    }
    // Lowercase SI gram symbol 'g' is distinct from uppercase 'G' (e.g. 5G).
    if suffix.starts_with('g') && strip_ascii_word(suffix, "g").is_some() {
        return Some(QuantityUnit::Mass(MassUnit::Gram));
    }
    let localized = [
        (
            QuantityUnit::Mass(MassUnit::Kilogram),
            &[
                "\u{5343}\u{514b}",
                "\u{516c}\u{65a4}",
                "\u{30ad}\u{30ed}\u{30b0}\u{30e9}\u{30e0}",
                "\u{d0ac}\u{b85c}\u{adf8}\u{b7a8}",
                "\u{338f}",
            ][..],
        ),
        (
            QuantityUnit::Mass(MassUnit::Gram),
            &[
                "\u{514b}",
                "\u{30b0}\u{30e9}\u{30e0}",
                "\u{adf8}\u{b7a8}",
                "\u{3318}",
            ][..],
        ),
        (
            QuantityUnit::Mass(MassUnit::Ounce),
            &[
                "\u{76ce}\u{53f8}",
                "\u{5b89}\u{58eb}",
                "\u{30aa}\u{30f3}\u{30b9}",
                "\u{c628}\u{c2a4}",
            ][..],
        ),
        (
            QuantityUnit::Volume(VolumeUnit::Milliliter),
            &[
                "\u{6beb}\u{5347}",
                "\u{30df}\u{30ea}\u{30ea}\u{30c3}\u{30c8}\u{30eb}",
                "\u{bc00}\u{b9ac}\u{b9ac}\u{d130}",
                "\u{3396}",
            ][..],
        ),
        (
            QuantityUnit::Volume(VolumeUnit::Liter),
            &[
                "\u{516c}\u{5347}",
                "\u{5347}",
                "\u{30ea}\u{30c3}\u{30c8}\u{30eb}",
                "\u{b9ac}\u{d130}",
                "\u{3351}",
            ][..],
        ),
    ];
    localized.into_iter().find_map(|(unit, aliases)| {
        aliases
            .iter()
            .any(|alias| {
                suffix.strip_prefix(alias).is_some_and(|tail| {
                    tail.chars().next().is_none_or(|value| {
                        (*alias != "\u{514b}"
                            || !matches!(value, '\u{670d}' | '\u{5236}' | '\u{661f}' | '\u{9686}'))
                            && (*alias != "\u{5347}"
                                || !matches!(
                                    value,
                                    '\u{7ea7}'
                                        | '\u{5b66}'
                                        | '\u{6e29}'
                                        | '\u{964d}'
                                        | '\u{9ad8}'
                                        | '\u{804c}'
                                        | '\u{65d7}'
                                ))
                    })
                })
            })
            .then_some(unit)
    })
}

fn sentence_numerals(text: &str) -> Vec<(String, Option<QuantityUnit>)> {
    let groups: Vec<_> = numerals(text).collect();
    let mut remaining = groups.as_slice();
    let mut values = Vec::with_capacity(groups.len());
    while let Some((span, value)) = remaining.first() {
        if let Some(date) = localized_date(text, remaining) {
            values.push((date.to_string(), None));
            remaining = &remaining[3..];
            continue;
        }
        if let Some(time) = localized_clock(text, remaining) {
            values.push((time.format("%-H:%M").to_string(), None));
            remaining = &remaining[2..];
            continue;
        }
        if let Some(phone) = spaced_phone(text, remaining) {
            values.push((phone, None));
            remaining = &remaining[3..];
            continue;
        }
        let mut fields = value.split('-');
        let date = match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some(year), Some(month), Some(day), None) => calendar_date(year, month, day),
            _ => None,
        };
        let comparison = if let Some(date) = date {
            date.to_string()
        } else if value.starts_with('0')
            && value.as_bytes().get(2) == Some(&b':')
            && (chrono::NaiveTime::parse_from_str(value, "%H:%M").is_ok()
                || chrono::NaiveTime::parse_from_str(value, "%H:%M:%S").is_ok())
        {
            value[1..].to_owned()
        } else {
            value.clone()
        };
        values.push((comparison, quantity_unit(text, span)));
        remaining = &remaining[1..];
    }
    values.sort_unstable();
    values
}

pub(super) fn preserves_sentence_quantities(source: &str, translation: &str) -> bool {
    let expected = sentence_numerals(source);
    expected.is_empty() || sentence_numerals(translation) == expected
}

const WEEKDAY_NAMES: [(&str, &[&str]); 7] = [
    (
        "monday",
        &[
            "\u{6708}\u{66dc}\u{65e5}",
            "\u{c6d4}\u{c694}\u{c77c}",
            "\u{661f}\u{671f}\u{4e00}",
            "\u{5468}\u{4e00}",
        ],
    ),
    (
        "tuesday",
        &[
            "\u{706b}\u{66dc}\u{65e5}",
            "\u{d654}\u{c694}\u{c77c}",
            "\u{661f}\u{671f}\u{4e8c}",
            "\u{5468}\u{4e8c}",
        ],
    ),
    (
        "wednesday",
        &[
            "\u{6c34}\u{66dc}\u{65e5}",
            "\u{c218}\u{c694}\u{c77c}",
            "\u{661f}\u{671f}\u{4e09}",
            "\u{5468}\u{4e09}",
        ],
    ),
    (
        "thursday",
        &[
            "\u{6728}\u{66dc}\u{65e5}",
            "\u{baa9}\u{c694}\u{c77c}",
            "\u{661f}\u{671f}\u{56db}",
            "\u{5468}\u{56db}",
        ],
    ),
    (
        "friday",
        &[
            "\u{91d1}\u{66dc}\u{65e5}",
            "\u{ae08}\u{c694}\u{c77c}",
            "\u{661f}\u{671f}\u{4e94}",
            "\u{5468}\u{4e94}",
        ],
    ),
    (
        "saturday",
        &[
            "\u{571f}\u{66dc}\u{65e5}",
            "\u{d1a0}\u{c694}\u{c77c}",
            "\u{661f}\u{671f}\u{516d}",
            "\u{5468}\u{516d}",
        ],
    ),
    (
        "sunday",
        &[
            "\u{65e5}\u{66dc}\u{65e5}",
            "\u{c77c}\u{c694}\u{c77c}",
            "\u{661f}\u{671f}\u{65e5}",
            "\u{661f}\u{671f}\u{5929}",
            "\u{5468}\u{65e5}",
        ],
    ),
];

const JA_WEEK_SCOPES: [&[&str]; 3] = [
    &["\u{5148}\u{9031}", "\u{5148}\u{9031}\u{306e}"],
    &["\u{4eca}\u{9031}", "\u{4eca}\u{9031}\u{306e}"],
    &["\u{6765}\u{9031}", "\u{6765}\u{9031}\u{306e}"],
];
const KO_WEEK_SCOPES: [&[&str]; 3] = [
    &[
        "\u{c9c0}\u{b09c}",
        "\u{c9c0}\u{b09c} \u{c8fc}",
        "\u{c9c0}\u{b09c}\u{c8fc}",
    ],
    &[
        "\u{c774}\u{bc88}",
        "\u{c774}\u{bc88} \u{c8fc}",
        "\u{c774}\u{bc88}\u{c8fc}",
    ],
    &[
        "\u{b2e4}\u{c74c}",
        "\u{b2e4}\u{c74c} \u{c8fc}",
        "\u{b2e4}\u{c74c}\u{c8fc}",
    ],
];
const ZH_WEEK_SCOPES: [&[&str]; 3] = [
    &["\u{4e0a}", "\u{4e0a}\u{4e2a}"],
    &["\u{672c}", "\u{8fd9}", "\u{8fd9}\u{4e2a}"],
    &["\u{4e0b}", "\u{4e0b}\u{4e2a}"],
];

fn weekday_scope(prefix: &str, name: &str) -> usize {
    if name.is_ascii() {
        let mut words = prefix.split_ascii_whitespace().rev();
        let word = match words.next() {
            Some("week" | "week's") => words.next(),
            word => word,
        };
        return ["last", "this", "next"]
            .iter()
            .position(|&term| Some(term) == word)
            .map_or(0, |index| index + 1);
    }
    let (scopes, prefix) = if name.ends_with("\u{66dc}\u{65e5}") {
        (JA_WEEK_SCOPES, prefix.trim_end())
    } else if name.ends_with("\u{c694}\u{c77c}") {
        (KO_WEEK_SCOPES, prefix.trim_end())
    } else {
        (ZH_WEEK_SCOPES, prefix)
    };
    scopes
        .iter()
        .position(|terms| terms.iter().any(|term| prefix.ends_with(term)))
        .map_or(0, |index| index + 1)
}

fn written_weekdays(text: &str) -> [[usize; 4]; WEEKDAY_NAMES.len()] {
    let text = text.to_ascii_lowercase();
    WEEKDAY_NAMES.map(|(english, localized)| {
        let mut counts = [0; 4];
        for name in std::iter::once(english).chain(localized.iter().copied()) {
            for (start, _) in text.match_indices(name) {
                let prefix = &text[..start];
                let suffix = &text[start + name.len()..];
                if name.is_ascii()
                    && (prefix
                        .as_bytes()
                        .last()
                        .is_some_and(u8::is_ascii_alphabetic)
                        || suffix
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphabetic))
                {
                    continue;
                }
                counts[weekday_scope(prefix, name)] += 1;
            }
        }
        counts
    })
}

pub(super) fn has_written_weekdays(text: &str) -> bool {
    written_weekdays(text)
        .iter()
        .flatten()
        .any(|&count| count != 0)
}

pub(super) fn preserves_written_weekdays(source: &str, translation: &str) -> bool {
    let expected = written_weekdays(source);
    if expected.iter().flatten().all(|&count| count == 0) {
        return true;
    }
    expected
        .iter()
        .zip(written_weekdays(translation))
        .all(|(expected, actual)| {
            // An unstated scope can represent a paraphrase. Reject explicit contradictions.
            let unmatched = expected[1..]
                .iter()
                .zip(&actual[1..])
                .map(|(&expected, &actual)| expected.saturating_sub(actual))
                .sum::<usize>();
            expected.iter().sum::<usize>() == actual.iter().sum::<usize>() && unmatched <= actual[0]
        })
}

pub(super) fn supports_weekdays<'a>(
    summary: &str,
    evidence: impl IntoIterator<Item = &'a str>,
) -> bool {
    let used = written_weekdays(summary);
    if used.iter().flatten().all(|count| *count == 0) {
        return true;
    }
    let mut available = [[0usize; 4]; WEEKDAY_NAMES.len()];
    for line in evidence {
        for (day, counts) in available.iter_mut().zip(written_weekdays(line)) {
            for (scope, count) in day.iter_mut().zip(counts) {
                *scope += count;
            }
        }
    }
    used.iter().zip(available).all(|(day, evidence)| {
        (day[0] == 0 || evidence.iter().any(|count| *count > 0))
            && (1..4).all(|scope| day[scope] == 0 || evidence[scope] > 0)
    })
}

pub(super) fn supports_numerals<'a>(
    text: &str,
    evidence: impl IntoIterator<Item = &'a str>,
) -> bool {
    let mut missing: HashSet<_> = numerals(text).map(|(_, value)| value).collect();
    if missing.is_empty() {
        return true;
    }
    for (_, value) in evidence.into_iter().flat_map(numerals) {
        missing.remove(&value);
        if missing.is_empty() {
            return true;
        }
    }
    false
}

fn word_character(character: char) -> bool {
    character.is_ascii_alphabetic() || digit(character).is_some() || period(character)
}

fn is_initialism(word: &str) -> bool {
    (4..=12).contains(&word.len())
        && word.len().is_multiple_of(2)
        && word
            .as_bytes()
            .chunks_exact(2)
            .all(|pair| pair[0].is_ascii_uppercase() && pair[1] == b'.')
}

fn word_segments(text: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut remaining = text;
    text.split_inclusive(|character| !word_character(character))
        .map(move |segment| {
            let word = segment.trim_end_matches(|character| !word_character(character));
            let after_word = &remaining[word.len()..];
            remaining = &remaining[segment.len()..];
            (word, &segment[word.len()..], after_word)
        })
}

fn capitalized_continuation(rest: &str) -> Option<&str> {
    let next = rest.strip_prefix(char::is_whitespace)?.trim_start();
    let (word, ..) = word_segments(next).next()?;
    let word = word.trim_end_matches('.');
    word.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_uppercase)
        .then_some(word)
}

pub(super) struct SummarySentence<'a> {
    initialisms: Vec<&'a str>,
    continuations: Vec<(&'a str, &'a str)>,
    has_decimal: bool,
}

impl<'a> SummarySentence<'a> {
    pub(super) fn new(source: impl IntoIterator<Item = &'a str>) -> Self {
        let mut initialisms = Vec::new();
        let mut continuations = Vec::new();
        let mut has_decimal = false;
        for line in source {
            has_decimal = has_decimal || numerals(line).any(|(_, value)| value.contains('.'));
            for (word, _, rest) in word_segments(line).filter(|(word, ..)| is_initialism(word)) {
                if !initialisms.contains(&word) {
                    if initialisms.len() == MAX_INITIALISMS {
                        continue;
                    }
                    initialisms.push(word);
                }
                if continuations.len() < MAX_CONTINUATIONS
                    && let Some(next) = capitalized_continuation(rest)
                    && !continuations.contains(&(word, next))
                {
                    continuations.push((word, next));
                }
            }
        }
        Self {
            initialisms,
            continuations,
            has_decimal,
        }
    }

    pub(super) fn text_rule(&self, repetition: &str) -> String {
        if self.initialisms.is_empty() && !self.has_decimal {
            return format!("text ::= \"\\\"\" {PROSE}{repetition} {ENDINGS} \"\\\"\"\n");
        }
        let mut rules = String::new();
        let mut plain = vec![PROSE];
        let mut final_unit = vec![ENDINGS];
        if !self.initialisms.is_empty() {
            let initialisms = self
                .initialisms
                .iter()
                .map(|word| format!("\"{word}\""))
                .collect::<Vec<_>>()
                .join(" | ");
            rules.push_str(&format!("initialism ::= {initialisms}\n"));
            plain.push("initialism");
            final_unit.push("initialism");
        }
        if self.has_decimal {
            rules.push_str(DECIMAL_RULE);
            rules.push('\n');
            plain.push("decimal");
        }
        format!(
            "text ::= \"\\\"\" ({}){repetition} ({}) \"\\\"\"\n{rules}",
            plain.join(" | "),
            final_unit.join(" | "),
        )
    }

    pub(super) fn valid(&self, text: &str) -> bool {
        let is_ending = |character| {
            matches!(
                character,
                '.' | '!' | '?' | '\u{3002}' | '\u{ff01}' | '\u{ff0e}' | '\u{ff1f}'
            )
        };
        if !text.chars().last().is_some_and(is_ending) {
            return false;
        }
        let mut decimals = numerals(text)
            .filter_map(|(range, value)| value.contains('.').then_some(range))
            .peekable();
        let mut endings = 0;
        for (word, delimiter, rest) in word_segments(text) {
            if self.initialisms.contains(&word) {
                if rest.is_empty() {
                    endings += 1;
                } else if let Some(next) = capitalized_continuation(rest)
                    && !self.continuations.contains(&(word, next))
                {
                    return false;
                }
            } else {
                if word.ends_with('.') && self.initialisms.iter().any(|form| form.starts_with(word))
                {
                    return false;
                }
                let start = text.len() - rest.len() - word.len();
                for (offset, _) in word.char_indices().filter(|(_, value)| period(*value)) {
                    let at = start + offset;
                    while decimals.next_if(|range| range.end <= at).is_some() {}
                    if !decimals.peek().is_some_and(|range| range.contains(&at)) {
                        endings += 1;
                    }
                }
            }
            endings += delimiter.chars().filter(|&c| is_ending(c)).count();
        }
        endings == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_decimal_periods_without_accepting_extra_sentences() {
        let sentence = SummarySentence::new(["The trail is 2.5 kilometers long."]);
        for text in [
            "Engineers measured a 2.5-kilometer trail.",
            "The values are 1,234.56 and .5.",
            "The value was \u{2212}.5.",
            "The figure was \u{ff12}\u{ff0e}\u{ff15}\u{3002}",
            "Version 1.2.3 is available.",
        ] {
            assert!(sentence.valid(text), "{text}");
        }
        for text in [
            "The trail is 2.5. It was measured.",
            "The trail was measured. 2.5 kilometers.",
            "The value was 2.5",
            "The number was 2..5.",
        ] {
            assert!(!sentence.valid(text), "{text}");
        }
        assert!(sentence.text_rule("+").contains("decimal ::="));
        assert!(
            !SummarySentence::new(["A short trail."])
                .text_rule("+")
                .contains("decimal ::=")
        );
    }

    #[test]
    fn supports_only_numeric_atoms_written_in_the_evidence() {
        let source = [
            "The reading was -0.5 and the route was 1,234.56 meters.",
            "Rooms 3,4 are at kilometer \u{ff12}\u{ff0e}\u{ff15}.",
        ];
        assert!(supports_numerals(
            "At kilometer 2.5, the reading was \u{2212}.5 and the route was 1234.56 meters.",
            source,
        ));
        assert!(supports_numerals("Room 4 is on the route.", source));
        assert!(!supports_numerals("The reading was 0.5.", source));
        assert!(!supports_numerals("The route was 1,234 meters.", source));
        assert!(!supports_numerals("The route was 12,3456 meters.", source));
        assert!(!supports_numerals("It is at kilometer 2.5.", [source[0]]));
        assert!(supports_numerals(
            "Engineers measured the route.",
            ["The trail is 2.5 kilometers long."]
        ));
    }

    #[test]
    fn keeps_written_phone_numbers_dates_and_times_together() {
        let evidence = [
            "Call 202-555-1212 between 08:30 and 12:45.",
            "Call 301-555-3434 on 2026/12/09.",
        ];
        assert!(supports_numerals(
            "Call 202\u{2011}555\u{2011}1212 at 08\u{ff1a}30 or 301-555-3434 on 2026\u{ff0f}12\u{ff0f}09.",
            evidence,
        ));
        for text in [
            "Call 202-555-3434.",
            "Call at 08:45.",
            "Call on 2026/12/12.",
            "Call 555-1212.",
            "Call at 08.",
        ] {
            assert!(!supports_numerals(text, evidence), "{text}");
        }
        assert!(supports_numerals(
            "The route is 2.5\u{2013}4.5 miles long.",
            ["The route is 2.5-4.5 miles long."],
        ));
    }

    #[test]
    fn translations_preserve_signed_and_repeated_written_numerals() {
        let source = "The three readings were -0.5, 2.5 and 2.5 at 08:30.";
        assert!(preserves_written_numerals(
            source,
            "08\u{ff1a}30\u{7684}\u{8bfb}\u{6570}\u{4e3a}\u{2212}.5\u{3001}\u{ff12}\u{ff0e}\u{ff15}\u{3001}2.5\u{3002}"
        ));
        for changed in [
            "At 08:30, the readings were 0.5, 2.5 and 2.5.",
            "At 08:30, the readings were -0.5 and 2.5.",
            "At 08:30, the readings were -0.5, 2.5, 2.5 and 3.",
        ] {
            assert!(!preserves_written_numerals(source, changed), "{changed}");
        }
        assert!(preserves_written_numerals(
            "There is one reading.",
            "There is 1 reading."
        ));
    }

    #[test]
    fn sentence_translations_accept_equivalent_date_clock_and_phone_formats() {
        let source = "Call 301-555-0102 at 08:45 on 2026-12-09 for the 2.5-mile route.";
        let chinese = "2026\u{5e74}12\u{6708}9\u{65e5}8\u{70b9}45\u{5206}\u{ff0c}\u{8bf7}\u{81f4}\u{7535}301 -555 -0102\u{67e5}\u{8be2}2.5\u{82f1}\u{91cc}\u{7684}\u{8def}\u{7ebf}\u{3002}";
        assert!(preserves_sentence_quantities(source, chinese));
        assert!(preserves_sentence_quantities(
            source,
            "Call 301-555-0102 at 8:45 on 2026-12-9 for the 2.5-mile route."
        ));
        for changed in [
            chinese.replace("9\u{65e5}", "29\u{65e5}"),
            chinese.replace("45\u{5206}", "40\u{5206}"),
            chinese.replace("0102", "0103"),
            chinese.replace("2.5", "2.6"),
            chinese.replace("\u{82f1}\u{91cc}", "\u{516c}\u{91cc}"),
            chinese.replace("\u{82f1}\u{91cc}", ""),
            chinese.replace("301 -555 -0102", "301 -0102 -555"),
        ] {
            assert!(
                !preserves_sentence_quantities(source, &changed),
                "{changed}"
            );
        }
    }

    #[test]
    fn sentence_translations_keep_distance_values_with_their_units() {
        let source = "Walk 2.5 miles, then another 2 kilometres.";
        for equivalent in [
            "2 km follows the 2.5-mile walk.",
            "\u{ff12}\u{ff0e}\u{ff15}\u{30de}\u{30a4}\u{30eb}\u{3092}\u{6b69}\u{304d}\u{3001}\u{ff12}\u{33a2}\u{3092}\u{9032}\u{3080}\u{3002}",
            "2.5\u{b9c8}\u{c77c}\u{acfc} 2 \u{d0ac}\u{b85c}\u{bbf8}\u{d130}.",
        ] {
            assert!(
                preserves_sentence_quantities(source, equivalent),
                "{equivalent}"
            );
        }
        for changed in [
            "Walk 2.5 km and then 2 mi.",
            "Walk 2.5 and then 2 km.",
            "Walk 2.5 miles and then 2 kmph.",
            "Walk 4 km and then 2 km.",
        ] {
            assert!(!preserves_sentence_quantities(source, changed), "{changed}");
        }
        assert!(preserves_sentence_quantities(
            "Log 2 milestones.",
            "2\u{30de}\u{30a4}\u{30eb}\u{30b9}\u{30c8}\u{30fc}\u{30f3}\u{3092}\u{8a18}\u{9332}\u{3057}\u{305f}\u{3002}"
        ));
    }

    #[test]
    fn sentence_translations_keep_written_speeds_distinct_from_distances() {
        let source = "The truck traveled 25 kilometers at 25 km/h.";
        for equivalent in [
            "The truck drove at 25 kph for 25 kilometers.",
            "The truck drove 25 kilometres at 25 kilometers per hour.",
            "\u{8fd9}\u{8f86}\u{5361}\u{8f66}\u{884c}\u{9a76}\u{4e86}25\u{516c}\u{91cc}\u{ff0c}\u{901f}\u{5ea6}\u{4e3a}25\u{516c}\u{91cc}/\u{5c0f}\u{65f6}\u{3002}",
            "\u{6642}\u{901f}25\u{30ad}\u{30ed}\u{30e1}\u{30fc}\u{30c8}\u{30eb}\u{3067}25\u{33a2}\u{8d70}\u{3063}\u{305f}\u{3002}",
            "\u{c2dc}\u{c18d} 25\u{d0ac}\u{b85c}\u{bbf8}\u{d130}\u{b85c} 25\u{d0ac}\u{b85c}\u{bbf8}\u{d130}\u{b97c} \u{ac14}\u{b2e4}.",
        ] {
            assert!(
                preserves_sentence_quantities(source, equivalent),
                "{equivalent}"
            );
        }
        for changed in [
            "The truck drove 25 kilometers at 25 km.",
            "The truck drove 25 kilometers at 25 mph.",
            "The truck drove at 25 kph for 25 kph.",
            "The truck drove 25 kilometers at 25.",
        ] {
            assert!(!preserves_sentence_quantities(source, changed), "{changed}");
        }
        assert!(preserves_sentence_quantities(
            "Drive at 35 mph.",
            "Drive at 35 mi/hr."
        ));
        assert!(preserves_sentence_quantities(
            "Drive at 35 mph.",
            "Drive at 35 miles per hour."
        ));
        assert!(preserves_sentence_quantities(
            "The bus traveled at 25 km/h.",
            "\u{516c}\u{4ea4}\u{8f66}\u{4ee5}\u{6bcf}\u{5c0f}\u{65f6}25\u{516c}\u{91cc}\u{7684}\u{901f}\u{5ea6}\u{884c}\u{9a76}\u{3002}"
        ));
    }

    #[test]
    fn sentence_translations_preserve_written_feet_inches_and_meters() {
        let source = "The shelf is 2 feet wide and 3 inches thick.";
        for equivalent in [
            "The 3-inch shelf is 2 ft wide.",
            "\u{4e66}\u{67b6}\u{5bbd}2\u{82f1}\u{5c3a}\u{ff0c}\u{539a}3\u{82f1}\u{5bf8}\u{3002}",
            "\u{5e45}2\u{30d5}\u{30a3}\u{30fc}\u{30c8}\u{3001}\u{539a}\u{3055}3\u{30a4}\u{30f3}\u{30c1}\u{3002}",
            "\u{b108}\u{be44}2\u{d53c}\u{d2b8}\u{c5d0} \u{b450}\u{aed8}3\u{c778}\u{ce58}\u{c785}\u{b2c8}\u{b2e4}.",
        ] {
            assert!(
                preserves_sentence_quantities(source, equivalent),
                "{equivalent}"
            );
        }
        for changed in [
            "The shelf is 3 feet wide and 2 inches thick.",
            "The shelf is 2 meters wide and 3 inches thick.",
            "\u{4e66}\u{67b6}\u{5bbd}2\u{5c3a}\u{ff0c}\u{539a}3\u{5bf8}\u{3002}",
        ] {
            assert!(!preserves_sentence_quantities(source, changed), "{changed}");
        }
        for equivalent in [
            "The table is 2 m long.",
            "\u{8fd9}\u{5f20}\u{684c}\u{5b50}\u{957f}2\u{7c73}\u{3002}",
            "\u{9577}\u{3055}2\u{30e1}\u{30fc}\u{30c8}\u{30eb}\u{3002}",
            "\u{ae38}\u{c774}2\u{bbf8}\u{d130}.",
        ] {
            assert!(preserves_sentence_quantities(
                "The table is 2 metres long.",
                equivalent
            ));
        }
        assert!(preserves_sentence_quantities(
            "Keep 3 in the box.",
            "\u{76d2}\u{5b50}\u{91cc}\u{653e}3\u{7c73}\u{7c92}\u{3002}"
        ));
        assert!(preserves_sentence_quantities(
            "An investment of 3 M.",
            "Invest 3."
        ));
    }

    #[test]
    fn sentence_translations_keep_written_temperature_scales() {
        let source = "Keep the room at 70 degrees Fahrenheit.";
        for equivalent in [
            "Keep the room at 70 \u{00b0}F.",
            "Keep the room at 70\u{2109}.",
            "\u{5ba4}\u{6e29}\u{7ef4}\u{6301}\u{5728}\u{534e}\u{6c0f}70\u{5ea6}\u{3002}",
            "\u{5ba4}\u{6e29}\u{306f}70\u{5ea6}\u{ff08}\u{83ef}\u{6c0f}\u{ff09}\u{3002}",
            "\u{c628}\u{b3c4}\u{b294} \u{d654}\u{c528} 70\u{b3c4}\u{c785}\u{b2c8}\u{b2e4}.",
        ] {
            assert!(
                preserves_sentence_quantities(source, equivalent),
                "{equivalent}"
            );
        }
        for changed in [
            "Keep the room at 70 degrees.",
            "Keep the room at 70 \u{00b0}C.",
            "Keep the room at 70\u{2103}.",
            "\u{4fdd}\u{6301}\u{623f}\u{95f4}\u{5728}70\u{5ea6}\u{6444}\u{6c0f}\u{5ea6}\u{3002}",
            "\u{4fdd}\u{6301}\u{534e}\u{6c0f}70\u{5ea6}\u{ff08}\u{6444}\u{6c0f}\u{ff09}\u{3002}",
        ] {
            assert!(!preserves_sentence_quantities(source, changed), "{changed}");
        }
        assert!(preserves_sentence_quantities(
            "The thermometer read -4 degrees Celsius.",
            "\u{ae30}\u{c628}\u{b294} \u{c12d}\u{c528} -4\u{b3c4}\u{c600}\u{c2b5}\u{b2c8}\u{b2e4}."
        ));
        assert!(preserves_sentence_quantities(
            "Rotate by 70 degrees.",
            "Turn 70\u{00b0}."
        ));
    }

    #[test]
    fn translations_preserve_written_weekdays_across_supported_languages() {
        let source = "\u{d654}\u{c694}\u{c77c}\u{ae4c}\u{c9c0}\u{0020}\u{bc18}\u{b0a9}\u{d574}\u{0020}\u{c8fc}\u{c138}\u{c694}.";
        for faithful in [
            "Please return it by next Tuesday.",
            "\u{8bf7}\u{5728}\u{661f}\u{671f}\u{4e8c}\u{524d}\u{5f52}\u{8fd8}\u{3002}",
            "\u{706b}\u{66dc}\u{65e5}\u{307e}\u{3067}\u{306b}\u{8fd4}\u{3057}\u{3066}\u{304f}\u{3060}\u{3055}\u{3044}\u{3002}",
        ] {
            assert!(preserves_written_weekdays(source, faithful), "{faithful}");
        }
        for incorrect in [
            "Please return it by next Wednesday.",
            "Please return it next week.",
            "Return it on Tuesday or Wednesday.",
            "It was Tuesday last week and it is still Tuesday.",
        ] {
            assert!(
                !preserves_written_weekdays(source, incorrect),
                "{incorrect}"
            );
        }
        assert!(preserves_written_weekdays(
            "Come on Monday and Saturday.",
            "Saturday and MONDAY."
        ));
        assert!(!has_written_weekdays(
            "Types Mondayish and Sundayer are filled."
        ));
    }

    #[test]
    fn translations_reject_conflicting_explicit_week_scopes() {
        let source = "Last Tuesday, this Friday, and next Monday.";
        for faithful in [
            "next Monday, LAST Tuesday, this Friday",
            "next week Monday, last week Tuesday, this week Friday",
            "\u{5148}\u{9031}\u{306e}\u{706b}\u{66dc}\u{65e5}\u{3001}\u{4eca}\u{9031}\u{306e}\u{91d1}\u{66dc}\u{65e5}\u{3001}\u{6765}\u{9031}\u{306e}\u{6708}\u{66dc}\u{65e5}",
            "\u{c9c0}\u{b09c} \u{c8fc} \u{d654}\u{c694}\u{c77c}, \u{c774}\u{bc88}\u{c8fc} \u{ae08}\u{c694}\u{c77c}, \u{b2e4}\u{c74c} \u{c8fc} \u{c6d4}\u{c694}\u{c77c}",
            "\u{4e0a}\u{4e2a}\u{661f}\u{671f}\u{4e8c}\u{3001}\u{672c}\u{5468}\u{4e94}\u{3001}\u{4e0b}\u{5468}\u{4e00}",
            "Tuesday, this Friday, and next Monday",
        ] {
            assert!(preserves_written_weekdays(source, faithful), "{faithful}");
        }
        for incorrect in [
            "next Tuesday, this Friday, and next Monday",
            "last Tuesday, next Friday, and this Monday",
            "last Tuesday, next week Friday, and this week's Monday",
            "\u{4e0a}\u{5468}\u{4e8c}\u{3001}\u{4e0b}\u{5468}\u{4e94}\u{3001}\u{672c}\u{5468}\u{4e00}",
        ] {
            assert!(
                !preserves_written_weekdays(source, incorrect),
                "{incorrect}"
            );
        }
        assert!(!preserves_written_weekdays(
            "Last Tuesday and next Tuesday.",
            "Next Tuesday and next Tuesday."
        ));
        assert!(preserves_written_weekdays(
            "Last Tuesday and next Tuesday.",
            "Next Tuesday and Tuesday."
        ));
        assert!(preserves_written_weekdays(
            "Tuesday and next Tuesday.",
            "Next Tuesday and next Tuesday."
        ));
    }

    #[test]
    fn accepts_complete_source_initialisms_and_rejects_their_fragments() {
        let sentence = SummarySentence::new([
            "Anna is new to D.C.",
            "The U.S.A. trip began.",
            "Jon saw the D.C. Public Library.",
        ]);
        for text in [
            "Anna is new to D.C.",
            "Anna arrives in D.C. and meets Pete.",
            "The trip to the U.S.A. began in D.C.",
            "The D.C. Public Library opened early.",
            "Did Anna arrive in D.C.?",
        ] {
            assert!(sentence.valid(text), "{text}");
        }
        for text in [
            "Anna is new to D.",
            "The trip to the U.S.",
            "Anna met Pete in L.A.",
            "Anna arrived in D.C..",
            "Anna moved. Pete met her in D.C.",
            "Anna is new to D.C. Jonathan lives in apartment B4.",
            "Anna met Pete",
        ] {
            assert!(!sentence.valid(text), "{text}");
        }
        let grammar = sentence.text_rule("{1,63}");
        assert!(grammar.contains("initialism ::= \"D.C.\" | \"U.S.A.\""));
        assert!(grammar.contains("{1,63}"));
        assert!(SummarySentence::new(["Anna arrived."]).valid("Anna met Pete."));
    }

    #[test]
    fn sentence_translations_preserve_written_mass_and_volume_units() {
        assert!(preserves_sentence_quantities(
            "Add 3 ounces of flour and 250 grams of sugar.",
            "\u{52a0}\u{5165}3\u{76ce}\u{53f8}\u{9762}\u{7c89}\u{548c}250\u{514b}\u{7cd6}\u{3002}",
        ));
        assert!(preserves_sentence_quantities(
            "Buy 2 kilograms of rice and 500 milliliters of milk.",
            "\u{4e70}2\u{516c}\u{65a4}\u{5927}\u{7c73}\u{548c}500\u{6beb}\u{5347}\u{725b}\u{5976}\u{3002}",
        ));
        assert!(preserves_sentence_quantities(
            "Fill the 2 liters bottle with 250 g of water.",
            "\u{305d}\u{306e}2\u{30ea}\u{30c3}\u{30c8}\u{30eb}\u{30dc}\u{30c8}\u{30eb}\u{306b}250\u{30b0}\u{30e9}\u{30e0}\u{5165}\u{308c}\u{308b}\u{3002}",
        ));
        assert!(preserves_sentence_quantities(
            "\u{c124}\u{d0d5} 2\u{d0ac}\u{b85c}\u{adf8}\u{b7a8}\u{acfc} \u{bb3c} 500\u{bc00}\u{b9ac}\u{b9ac}\u{d130}\u{b97c} \u{b123}\u{c5b4}\u{c8fc}\u{c138}\u{c694}.",
            "Add 2 kg of sugar and 500 mL of water.",
        ));
        assert!(preserves_sentence_quantities(
            "Connect to the 5G network.",
            "\u{8fde}\u{63a5}\u{5230}5G\u{7f51}\u{7edc}\u{3002}",
        ));
        for (source, bad) in [
            (
                "Add 3 ounces of flour.",
                "\u{52a0}\u{5165}3\u{514b}\u{9762}\u{7c89}\u{3002}",
            ),
            (
                "Buy 2 kilograms of rice.",
                "\u{4e70}2\u{65a4}\u{5927}\u{7c73}\u{3002}",
            ),
            (
                "Pour 500 milliliters of milk.",
                "\u{5012}\u{5165}500\u{5347}\u{725b}\u{5976}\u{3002}",
            ),
            (
                "Drink 2 liters of water.",
                "\u{559d}2\u{6beb}\u{5347}\u{6c34}\u{3002}",
            ),
            (
                "Add 250 grams of sugar.",
                "\u{52a0}\u{5165}250\u{516c}\u{65a4}\u{7cd6}\u{3002}",
            ),
        ] {
            assert!(
                !preserves_sentence_quantities(source, bad),
                "{source} => {bad}"
            );
        }
    }
}
