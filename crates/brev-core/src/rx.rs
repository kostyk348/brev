//! Regex без зависимостей: компактный backtracking-матчер для текстового клея.
//!
//! Поддержано (и этого хватает для скриптов вместо Python):
//! `.` любой символ · `*` `+` `?` квантификаторы · `[abc]`, `[a-z]`, `[^...]`
//! классы · `\d \w \s` и отрицания `\D \W \S` · `^` `$` якоря · экранирование `\.`
//!
//! Осознанно НЕ поддержано (названная граница, см. SPEC §7): альтернация `|`,
//! захватывающие группы, ленивые квантификаторы, backreferences. Матчер
//! детерминирован по построению: один и тот же шаблон даёт один и тот же результат.

#[derive(Clone, Debug)]
enum Item {
    Char(char),
    Any,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
    Start,
    End,
}

#[derive(Clone, Debug)]
enum Node {
    Single(Item),
    Star(Item),
    Plus(Item),
    Opt(Item),
}

fn shorthand(letter: char) -> Option<Item> {
    let (ranges, negated) = match letter.to_ascii_lowercase() {
        'd' => (vec![('0', '9')], false),
        'w' => (vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], false),
        's' => (
            vec![(' ', ' '), ('\t', '\t'), ('\n', '\n'), ('\r', '\r')],
            false,
        ),
        _ => return None,
    };
    Some(Item::Class {
        negated: letter.is_ascii_uppercase() != negated,
        ranges,
    })
}

pub fn compile(pattern: &str) -> Result<Vec<Node>, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut nodes = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let item = match chars[index] {
            '^' => {
                nodes.push(Node::Single(Item::Start));
                index += 1;
                continue;
            }
            '$' => {
                nodes.push(Node::Single(Item::End));
                index += 1;
                continue;
            }
            '.' => Item::Any,
            '\\' => {
                index += 1;
                let Some(&escaped) = chars.get(index) else {
                    return Err("шаблон кончается на `\\`".into());
                };
                if let Some(class) = shorthand(escaped) {
                    class
                } else {
                    Item::Char(escaped)
                }
            }
            '[' => {
                index += 1;
                let negated = chars.get(index) == Some(&'^');
                if negated {
                    index += 1;
                }
                let mut ranges = Vec::new();
                while index < chars.len() && chars[index] != ']' {
                    let start = chars[index];
                    if chars.get(index + 1) == Some(&'-') {
                        let Some(&end) = chars.get(index + 2) else {
                            return Err("класс кончается на `-`".into());
                        };
                        ranges.push((start, end));
                        index += 3;
                    } else {
                        ranges.push((start, start));
                        index += 1;
                    }
                }
                if index >= chars.len() {
                    return Err("класс `[` не закрыт".into());
                }
                Item::Class { negated, ranges }
            }
            other => Item::Char(other),
        };
        // квантификатор применяется к предыдущему item
        let quantifier = chars.get(index + 1).copied();
        match quantifier {
            Some('*') => {
                nodes.push(Node::Star(item));
                index += 2;
            }
            Some('+') => {
                nodes.push(Node::Plus(item));
                index += 2;
            }
            Some('?') => {
                nodes.push(Node::Opt(item));
                index += 2;
            }
            _ => {
                nodes.push(Node::Single(item));
                index += 1;
            }
        }
    }
    Ok(nodes)
}

fn item_matches(item: &Item, character: char, at_start: bool, at_end: bool) -> bool {
    match item {
        Item::Char(expected) => *expected == character,
        Item::Any => character != '\n',
        Item::Class { negated, ranges } => {
            let inside = ranges
                .iter()
                .any(|(start, end)| character >= *start && character <= *end);
            inside != *negated
        }
        Item::Start => at_start,
        Item::End => at_end,
    }
}

fn match_here(
    nodes: &[Node],
    text: &[char],
    position: usize,
    at_start_anchor: bool,
) -> Option<usize> {
    let Some((node, rest)) = nodes.split_first() else {
        return Some(position);
    };
    let attempt = |item: &Item, index: usize| -> Option<usize> {
        if index >= text.len() {
            if matches!(item, Item::Start | Item::End) {
                return match_here(rest, text, index, at_start_anchor)
                    .filter(|_| item_matches(item, '\0', index == 0, index == text.len()))
                    .map(|end| end);
            }
            return None;
        }
        let character = text[index];
        if item_matches(item, character, index == 0, index == text.len()) {
            match_here(rest, text, index + 1, at_start_anchor)
        } else {
            None
        }
    };
    match node {
        // Якоря НЕ потребляют символ. Построчный режим (как в grep): `^` — начало
        // строки, `$` — её конец. Скриптовая работа почти всегда построчная.
        Node::Single(Item::Start) => {
            if position == 0 || text.get(position.wrapping_sub(1)) == Some(&'\n') {
                match_here(rest, text, position, at_start_anchor)
            } else {
                None
            }
        }
        Node::Single(Item::End) => {
            if position == text.len() || text.get(position) == Some(&'\n') {
                match_here(rest, text, position, at_start_anchor)
            } else {
                None
            }
        }
        Node::Single(item) => attempt(item, position),
        Node::Opt(item) => {
            attempt(item, position).or_else(|| match_here(rest, text, position, at_start_anchor))
        }
        Node::Star(item) => {
            let mut furthest = position;
            while furthest < text.len()
                && item_matches(item, text[furthest], furthest == 0, furthest == text.len())
                && !matches!(item, Item::Start)
            {
                furthest += 1;
            }
            let mut end = furthest;
            loop {
                if let Some(found) = match_here(rest, text, end, at_start_anchor) {
                    return Some(found);
                }
                if end == position {
                    return None;
                }
                end -= 1;
            }
        }
        Node::Plus(item) => {
            if position >= text.len()
                || !item_matches(item, text[position], position == 0, position == text.len())
            {
                return None;
            }
            let mut furthest = position + 1;
            while furthest < text.len()
                && item_matches(item, text[furthest], false, furthest == text.len())
            {
                furthest += 1;
            }
            let mut end = furthest;
            loop {
                if let Some(found) = match_here(rest, text, end, at_start_anchor) {
                    return Some(found);
                }
                if end == position + 1 {
                    return None;
                }
                end -= 1;
            }
        }
    }
}

/// Все неперекрывающиеся совпадения: `(начало, конец)` в байтах строки.
pub fn find_all(pattern: &str, text: &str) -> Result<Vec<(usize, usize)>, String> {
    let nodes = compile(pattern)?;
    let chars: Vec<char> = text.chars().collect();
    let offsets: Vec<usize> = text
        .char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .collect();
    let mut results = Vec::new();
    let mut position = 0;
    while position <= chars.len() {
        let mut matched = None;
        for start in position..=chars.len() {
            if let Some(end) = match_here(&nodes, &chars, start, true) {
                matched = Some((start, end));
                break;
            }
        }
        let Some((start, end)) = matched else { break };
        if end == start {
            // пустое совпадение: не зацикливаемся
            position = start + 1;
            continue;
        }
        results.push((offsets[start], offsets[end]));
        position = end;
    }
    Ok(results)
}

pub fn replace(pattern: &str, text: &str, replacement: &str) -> Result<String, String> {
    let matches = find_all(pattern, text)?;
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end) in matches {
        out.push_str(&text[last..start]);
        out.push_str(replacement);
        last = end;
    }
    out.push_str(&text[last..]);
    Ok(out)
}

pub fn is_match(pattern: &str, text: &str) -> Result<bool, String> {
    Ok(!find_all(pattern, text)?.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_and_anchors() {
        assert!(is_match("^abc$", "abc").unwrap());
        assert!(!is_match("^abc$", "xabc").unwrap());
        assert!(is_match("^x", "xyz").unwrap());
        assert!(is_match("z$", "xyz").unwrap());
    }

    #[test]
    fn dot_and_quantifiers() {
        assert!(is_match("a.c", "abc").unwrap());
        assert!(is_match("ab*c", "ac").unwrap());
        assert!(is_match("ab*c", "abbbc").unwrap());
        assert!(is_match("ab+c", "abbbc").unwrap());
        assert!(!is_match("ab+c", "ac").unwrap());
        assert!(is_match("ab?c", "ac").unwrap());
    }

    #[test]
    fn classes() {
        assert!(is_match("[0-9]+", "x42y").unwrap());
        assert!(!is_match("[^0-9]+$", "x42").unwrap());
        assert!(is_match("\\d+", "abc123").unwrap());
        assert!(is_match("\\w+", "hello_world").unwrap());
        assert!(!is_match("^\\W$", "a").unwrap());
    }

    #[test]
    fn captures_offsets_and_replace() {
        let found = find_all("[0-9]+", "a12b345c").unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(&"a12b345c"[found[0].0..found[0].1], "12");
        assert_eq!(replace("[0-9]+", "a12b345c", "#").unwrap(), "a#b#c");
    }

    #[test]
    fn bad_patterns_are_errors_not_panics() {
        assert!(compile("[").is_err());
        assert!(compile("a\\").is_err());
    }
}
