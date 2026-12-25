//! Literal-aware scanning and enum body extraction backing `crate::diff_constants`.

use crate::diff_constants::{ConstantEntry, NormalizedValue};
use crate::diff_constants_eval::{eval_value_with, EvalInt};
use std::collections::HashMap;

/// Skips a Rust or C string literal (`"..."`), raw string (`r"..."`, `r#"..."#`,
/// `br#"..."#`, `cr#"..."#`), or char literal (`'...'`, `b'...'`) starting at `idx`.
/// Returns `Some((next_idx, newlines_crossed))`.
pub(crate) fn skip_rust_literal_at(chars: &[(usize, char)], idx: usize) -> Option<(usize, u32)> {
    let ch = chars.get(idx)?.1;
    let next = chars.get(idx + 1).map(|(_, c)| *c);
    if (ch == 'r' || ((ch == 'b' || ch == 'c') && next == Some('r')))
        && !idx
            .checked_sub(1)
            .is_some_and(|p| chars[p].1.is_alphanumeric() || chars[p].1 == '_')
    {
        let mut at = idx + if ch == 'r' { 1 } else { 2 };
        let mut hashes = 0usize;
        while chars.get(at).map(|(_, c)| *c) == Some('#') {
            hashes += 1;
            at += 1;
        }
        if chars.get(at).map(|(_, c)| *c) == Some('"') {
            let mut end = at + 1;
            let mut nl = 0u32;
            while end < chars.len() {
                if chars[end].1 == '\n' {
                    nl += 1;
                }
                if chars[end].1 == '"'
                    && (0..hashes).all(|k| chars.get(end + 1 + k).map(|(_, c)| *c) == Some('#'))
                {
                    return Some((end + 1 + hashes, nl));
                }
                end += 1;
            }
            return Some((chars.len(), nl));
        }
    }
    let plain_chars: Vec<char> = chars[idx..(idx + 16).min(chars.len())]
        .iter()
        .map(|(_, c)| *c)
        .collect();
    let prev_ident = idx
        .checked_sub(1)
        .is_some_and(|p| chars[p].1.is_alphanumeric() || chars[p].1 == '_');
    if !(ch == 'b' && prev_ident) {
        if let Some(rel_end) = crate::symbols::rust_cfg::skip_char_literal(&plain_chars, 0) {
            return Some((idx + rel_end, 0));
        }
    }
    if ch == '"' {
        let mut at = idx + 1;
        let mut nl = 0u32;
        while at < chars.len() && chars[at].1 != '"' {
            if chars[at].1 == '\\' {
                at += 1;
                if at < chars.len() {
                    if chars[at].1 == '\n' {
                        nl += 1;
                    }
                    at += 1;
                }
                continue;
            }
            if chars[at].1 == '\n' {
                nl += 1;
            }
            at += 1;
        }
        return Some(((at + 1).min(chars.len()), nl));
    }
    None
}

/// Finds the byte index of the first `;` at nesting depth 0 outside string, raw-string,
/// and char literals starting at `start_idx`.
pub(crate) fn find_top_level_semicolon(
    clean: &str,
    chars: &[(usize, char)],
    start_idx: usize,
) -> usize {
    let mut i = start_idx;
    let mut depth = 0usize;
    while i < chars.len() {
        if let Some((next_i, _)) = skip_rust_literal_at(chars, i) {
            i = next_i;
            continue;
        }
        match chars[i].1 {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => return chars[i].0,
            _ => {}
        }
        i += 1;
    }
    clean.len()
}

pub(crate) fn extract_enums_generic(
    clean: &str,
    c_octal: bool,
    env: &mut HashMap<String, EvalInt>,
    out: &mut Vec<ConstantEntry>,
) {
    let chars: Vec<(usize, char)> = clean.char_indices().collect();
    let mut i = 0usize;
    let mut line = 1u32;
    while i < chars.len() {
        if chars[i].1 == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if let Some((next_i, nl)) = skip_rust_literal_at(&chars, i) {
            line += nl;
            i = next_i;
            continue;
        }
        if chars[i].1 == 'e' && matches_kw(clean, chars[i].0, "enum") {
            let mut cur = i + 4;
            while cur < chars.len() && chars[cur].1 != '{' && chars[cur].1 != ';' {
                if chars[cur].1 == '\n' {
                    line += 1;
                }
                cur += 1;
            }
            if cur < chars.len() && chars[cur].1 == '{' {
                let start_line = line;
                let (body, end_idx, body_lines) = read_braced_body(clean, &chars, cur);
                parse_enum_body(&body, start_line, c_octal, env, out);
                line += body_lines;
                i = end_idx;
                continue;
            }
        }
        i += 1;
    }
}

fn parse_enum_body(
    body: &str,
    start_line: u32,
    c_octal: bool,
    env: &mut HashMap<String, EvalInt>,
    out: &mut Vec<ConstantEntry>,
) {
    let chars: Vec<(usize, char)> = body.char_indices().collect();
    let mut next_val: i128 = 0;
    let mut line_offset = 0u32;
    let mut depth = 0usize;
    let mut seg_start = 0usize;
    let mut seg_line = start_line;
    let mut i = 0usize;
    while i < chars.len() {
        if let Some((next_i, nl)) = skip_rust_literal_at(&chars, i) {
            line_offset += nl;
            i = next_i;
            continue;
        }
        let (byte_idx, ch) = chars[i];
        if ch == '\n' {
            line_offset += 1;
        }
        match ch {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                process_enum_variant(
                    &body[seg_start..byte_idx],
                    seg_line,
                    c_octal,
                    &mut next_val,
                    env,
                    out,
                );
                seg_start = byte_idx + 1;
                seg_line = start_line + line_offset;
            }
            _ => {}
        }
        i += 1;
    }
    if seg_start < body.len() {
        process_enum_variant(
            &body[seg_start..],
            seg_line,
            c_octal,
            &mut next_val,
            env,
            out,
        );
    }
}

fn process_enum_variant(
    raw: &str,
    line: u32,
    c_octal: bool,
    next_val: &mut i128,
    env: &mut HashMap<String, EvalInt>,
    out: &mut Vec<ConstantEntry>,
) {
    let mut s = raw.trim();
    while s.starts_with("#[") {
        let Some(close) = s.find(']') else { break };
        s = s[close + 1..].trim_start();
    }
    if s.is_empty() || s.contains('{') || s.contains('(') {
        return;
    }
    let (name, explicit) = match s.split_once('=') {
        Some((lhs, rhs)) => (lhs.trim(), Some(rhs.trim())),
        None => (s.trim(), None),
    };
    if !is_ident(name) {
        return;
    }
    let (raw_value, normalized) = match explicit {
        Some(rhs) => {
            let val = eval_value_with(rhs, env, c_octal);
            match val {
                NormalizedValue::Int(n) => {
                    *next_val = n.saturating_add(1);
                    env.insert(name.to_string(), EvalInt::Signed(n));
                }
                NormalizedValue::UInt(n) => {
                    env.insert(name.to_string(), EvalInt::Unsigned(n));
                }
                _ => {}
            }
            (rhs.to_string(), val)
        }
        None => {
            let n = *next_val;
            *next_val = n.saturating_add(1);
            env.insert(name.to_string(), EvalInt::Signed(n));
            (n.to_string(), NormalizedValue::Int(n))
        }
    };
    out.push(ConstantEntry {
        name: name.to_string(),
        raw_value,
        normalized,
        kind: "enum_variant",
        line,
    });
}

fn read_braced_body(clean: &str, chars: &[(usize, char)], open: usize) -> (String, usize, u32) {
    let mut depth = 0usize;
    let mut newlines = 0u32;
    let mut i = open;
    let start_byte = chars.get(open + 1).map(|(b, _)| *b).unwrap_or(clean.len());
    while i < chars.len() {
        if let Some((next_i, nl)) = skip_rust_literal_at(chars, i) {
            newlines += nl;
            i = next_i;
            continue;
        }
        let ch = chars[i].1;
        if ch == '\n' {
            newlines += 1;
        }
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return (clean[start_byte..chars[i].0].to_string(), i + 1, newlines);
            }
        }
        i += 1;
    }
    (clean[start_byte..].to_string(), chars.len(), newlines)
}

fn matches_kw(src: &str, byte_idx: usize, kw: &str) -> bool {
    if !src[byte_idx..].starts_with(kw) {
        return false;
    }
    let before_ok = byte_idx == 0
        || !src[..byte_idx]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
    let after_ok = !src[byte_idx + kw.len()..]
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_');
    before_ok && after_ok
}

pub(crate) fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
