//! Backtracking evaluator for `crate::pyre` with bounded fuel and recursion depth.

use super::{ClassPart, Match, Node, Regex};

/// Hard recursion bound for regex evaluation (prevents stack overflow on deep ASTs).
const MAX_EVAL_DEPTH: usize = 128;

fn atom_end(node: &Node, text: &[char], pos: usize) -> Option<usize> {
    match node {
        Node::Empty => Some(pos),
        Node::Lit(ch) => (text.get(pos) == Some(ch)).then_some(pos + 1),
        Node::Any => text.get(pos).filter(|ch| **ch != '\n').map(|_| pos + 1),
        Node::Class { negated, parts } => {
            let ch = *text.get(pos)?;
            (class_hit(ch, parts) != *negated).then_some(pos + 1)
        }
        Node::Word => text.get(pos).filter(|ch| is_word(**ch)).map(|_| pos + 1),
        Node::NotWord => text.get(pos).filter(|ch| !is_word(**ch)).map(|_| pos + 1),
        Node::Space => text
            .get(pos)
            .filter(|ch| ch.is_whitespace())
            .map(|_| pos + 1),
        Node::NotSpace => text
            .get(pos)
            .filter(|ch| !ch.is_whitespace())
            .map(|_| pos + 1),
        Node::Digit => text
            .get(pos)
            .filter(|ch| ch.is_ascii_digit())
            .map(|_| pos + 1),
        Node::NotDigit => text
            .get(pos)
            .filter(|ch| !ch.is_ascii_digit())
            .map(|_| pos + 1),
        Node::Bound => is_boundary(text, pos).then_some(pos),
        Node::NotBound => (!is_boundary(text, pos)).then_some(pos),
        Node::Start => (pos == 0).then_some(pos),
        Node::End => {
            (pos == text.len() || (pos + 1 == text.len() && text[pos] == '\n')).then_some(pos)
        }
        _ => None,
    }
}

fn class_hit(ch: char, parts: &[ClassPart]) -> bool {
    parts.iter().any(|part| match part {
        ClassPart::Char(expected) => ch == *expected,
        ClassPart::Range(lo, hi) => ch >= *lo && ch <= *hi,
        ClassPart::Word => is_word(ch),
        ClassPart::Space => ch.is_whitespace(),
        ClassPart::Digit => ch.is_ascii_digit(),
    })
}

fn is_word(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn is_boundary(text: &[char], pos: usize) -> bool {
    let left = pos > 0 && is_word(text[pos - 1]);
    let right = pos < text.len() && is_word(text[pos]);
    left != right
}

/// Backtracking matcher with continuation support for greedy quantifiers.
pub fn find_at(regex: &Regex, text: &str, start: usize) -> Option<Match> {
    let chars: Vec<char> = text.chars().collect();
    if start > chars.len() {
        return None;
    }
    find_at_chars(regex, &chars, start)
}

pub(super) fn find_at_chars(regex: &Regex, chars: &[char], start: usize) -> Option<Match> {
    let mut caps = vec![None; regex.groups + 1];
    let end = eval_bt(&regex.root, chars, start, &mut caps, &mut 400_000, 0)?;
    caps[0] = Some((start, end));
    Some(Match {
        start,
        end,
        groups: caps,
    })
}

fn eval_bt(
    node: &Node,
    text: &[char],
    pos: usize,
    caps: &mut Vec<Option<(usize, usize)>>,
    fuel: &mut u32,
    depth: usize,
) -> Option<usize> {
    if *fuel == 0 || depth > MAX_EVAL_DEPTH {
        return None;
    }
    *fuel -= 1;
    match node {
        Node::Concat(parts) => eval_concat(parts, 0, text, pos, caps, fuel, depth + 1),
        Node::Alt(arms) => {
            for arm in arms {
                let saved = caps.clone();
                if let Some(end) = eval_bt(arm, text, pos, caps, fuel, depth + 1) {
                    return Some(end);
                }
                *caps = saved;
            }
            None
        }
        Node::Group { index, inner } => {
            let saved = caps.get(*index).copied().flatten();
            if let Some(slot) = caps.get_mut(*index) {
                *slot = Some((pos, pos));
            }
            match eval_bt(inner, text, pos, caps, fuel, depth + 1) {
                Some(end) => {
                    if let Some(slot) = caps.get_mut(*index) {
                        *slot = Some((pos, end));
                    }
                    Some(end)
                }
                None => {
                    if let Some(slot) = caps.get_mut(*index) {
                        *slot = saved;
                    }
                    None
                }
            }
        }
        Node::Look {
            behind,
            negative,
            inner,
        } => {
            let saved = caps.clone();
            let hit = if *behind {
                let start = pos.saturating_sub(64);
                (start..=pos).rev().any(|from| {
                    let mut trial = saved.clone();
                    eval_bt(inner, text, from, &mut trial, fuel, depth + 1) == Some(pos)
                })
            } else {
                eval_bt(inner, text, pos, caps, fuel, depth + 1).is_some()
            };
            if hit == *negative || *behind {
                *caps = saved;
            }
            (hit != *negative).then_some(pos)
        }
        Node::Repeat { inner, min, max } => {
            let mut ends = vec![pos];
            let mut at = pos;
            let mut snapshots = vec![caps.clone()];
            let limit = max.unwrap_or(10_000);
            while (ends.len() as u32 - 1) < limit && *fuel > 0 {
                let mut trial = caps.clone();
                match eval_bt(inner, text, at, &mut trial, fuel, depth + 1) {
                    Some(next) if next > at => {
                        at = next;
                        ends.push(at);
                        snapshots.push(trial);
                    }
                    _ => break,
                }
            }
            let floor = *min as usize;
            if ends.len() <= floor {
                return None;
            }
            *caps = snapshots[ends.len() - 1].clone();
            Some(ends[ends.len() - 1])
        }
        other => atom_end(other, text, pos),
    }
}

fn eval_concat(
    parts: &[Node],
    mut index: usize,
    text: &[char],
    mut pos: usize,
    caps: &mut Vec<Option<(usize, usize)>>,
    fuel: &mut u32,
    depth: usize,
) -> Option<usize> {
    if depth > MAX_EVAL_DEPTH {
        return None;
    }
    let saved_entry = caps.clone();
    while index < parts.len() {
        if *fuel == 0 {
            *caps = saved_entry;
            return None;
        }
        match &parts[index] {
            Node::Repeat { inner, min, max } => {
                let mut ends = vec![pos];
                let mut at = pos;
                let mut snapshots = vec![caps.clone()];
                let limit = max.unwrap_or(10_000);
                while (ends.len() as u32 - 1) < limit && *fuel > 0 {
                    let mut trial = caps.clone();
                    match eval_bt(inner, text, at, &mut trial, fuel, depth + 1) {
                        Some(next) if next > at => {
                            at = next;
                            ends.push(at);
                            snapshots.push(trial);
                        }
                        _ => break,
                    }
                }
                let floor = *min as usize;
                if ends.len() <= floor {
                    *caps = saved_entry;
                    return None;
                }
                for choice in (floor..ends.len()).rev() {
                    let saved = caps.clone();
                    *caps = snapshots[choice].clone();
                    if let Some(end) =
                        eval_concat(parts, index + 1, text, ends[choice], caps, fuel, depth + 1)
                    {
                        return Some(end);
                    }
                    *caps = saved;
                }
                *caps = saved_entry;
                return None;
            }
            other => match eval_bt(other, text, pos, caps, fuel, depth + 1) {
                Some(next) => {
                    pos = next;
                    index += 1;
                }
                None => {
                    *caps = saved_entry;
                    return None;
                }
            },
        }
    }
    Some(pos)
}
