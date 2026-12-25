//! Rust `#[cfg(...)]` / `#[test]` attribute parser, gate matching, and
//! comment-only stripper used by [`super::rust_precision`].
//!
//! First-principles design:
//! - `strip_comments_only` blanks `//` and nested `/* ... */` comments while
//!   preserving string/raw-string literals and newlines, so `#[cfg(target_os = "windows")]`
//!   keeps its string payload intact while commented-out attributes vanish.
//! - `parse_attribute` normalizes `#[test]`, `#[cfg(test)]`, `#[cfg(windows)]`,
//!   `#[cfg(not(windows))]`, `#[cfg(unix)]`, `#[cfg(target_os = "...")]`, and
//!   nested `all(...)` / `any(...)` / `cfg_attr(...)` forms into canonical
//!   gate strings for exact and semantic (`unix` <-> `linux`/`macos`) matching.

#[derive(Default)]
pub(crate) struct ParsedAttr {
    pub cfg_test: bool,
    pub cfg_gates: Vec<String>,
}

/// Parse an outer/inner attribute body (between `[` and `]`) for test markers
/// and platform `cfg(...)` gates.
pub(crate) fn parse_attribute(raw: &str) -> ParsedAttr {
    let trimmed = raw.trim();
    let mut out = ParsedAttr::default();
    if trimmed == "test"
        || trimmed.ends_with("::test")
        || trimmed.starts_with("test(")
        || trimmed.contains("::test(")
    {
        out.cfg_test = true;
        return out;
    }
    let Some(inner) = strip_call(trimmed, "cfg") else {
        if let Some(attr_inner) = strip_call(trimmed, "cfg_attr") {
            let parts = split_top_level(attr_inner, ',');
            if let Some(cond) = parts.first() {
                extract_cfg_predicate(cond, &mut out);
            }
            if parts.iter().skip(1).any(|p| p.trim() == "test") {
                out.cfg_test = true;
            }
        }
        return out;
    };
    extract_cfg_predicate(inner, &mut out);
    out
}

fn strip_call<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(name)?.trim_start();
    let rest = rest.strip_prefix('(')?;
    rest.strip_suffix(')')
}

/// Hard recursion cap for nested `#[cfg(all(any(...)))]` predicates.
const MAX_CFG_DEPTH: usize = 64;

fn extract_cfg_predicate(expr: &str, out: &mut ParsedAttr) {
    extract_cfg_predicate_depth(expr, out, 0);
}

fn extract_cfg_predicate_depth(expr: &str, out: &mut ParsedAttr, depth: usize) {
    if depth >= MAX_CFG_DEPTH {
        return;
    }
    let expr = expr.trim();
    if expr.is_empty() {
        return;
    }
    if expr == "test" {
        out.cfg_test = true;
        return;
    }
    if let Some(inner) = strip_call(expr, "all").or_else(|| strip_call(expr, "any")) {
        for part in split_top_level(inner, ',') {
            extract_cfg_predicate_depth(&part, out, depth + 1);
        }
        return;
    }
    if let Some(inner) = strip_call(expr, "not") {
        let norm = normalize_single_gate(inner);
        if norm == "test" {
            push_unique(&mut out.cfg_gates, "not(test)".to_string());
        } else if !norm.is_empty() {
            push_unique(&mut out.cfg_gates, format!("not({norm})"));
        }
        return;
    }
    let norm = normalize_single_gate(expr);
    if !norm.is_empty() {
        push_unique(&mut out.cfg_gates, norm);
    }
}

fn normalize_single_gate(expr: &str) -> String {
    let compact: String = expr
        .trim()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    if let Some((lhs, rhs)) = compact.split_once('=') {
        let val = rhs.trim_matches('"');
        if !lhs.is_empty() && !val.is_empty() {
            return format!("{lhs}={val}");
        }
    }
    compact
}

fn split_top_level(s: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_str = false;
    for (idx, ch) in s.char_indices() {
        if ch == '"' {
            in_str = !in_str;
            continue;
        }
        if in_str {
            continue;
        }
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => {
                out.push(s[start..idx].trim().to_string());
                start = idx + c.len_utf8();
            }
            _ => {}
        }
    }
    if start <= s.len() {
        let tail = s[start..].trim();
        if !tail.is_empty() {
            out.push(tail.to_string());
        }
    }
    out
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// Skips a Rust or C/C++ character literal (`'a'`, `'"'`, `'\''`, `'\\'`,
/// `'\x7f'`, `'\u{1F980}'`, `b'"'`, `b'\''`) starting at `i` without matching
/// Rust lifetimes (`'a`, `'static`, `'_`). Returns the index immediately after
/// the closing single quote.
pub(crate) fn skip_char_literal(chars: &[char], i: usize) -> Option<usize> {
    let ch = *chars.get(i)?;
    let q = if ch == '\'' {
        i
    } else if ch == 'b'
        && chars.get(i + 1) == Some(&'\'')
        && !i
            .checked_sub(1)
            .is_some_and(|p| chars[p].is_alphanumeric() || chars[p] == '_')
    {
        i + 1
    } else {
        return None;
    };
    let next = *chars.get(q + 1)?;
    if next == '\\' {
        // Must have at least one escaped char after `\` (not a newline), then
        // search for the closing `'` strictly AFTER that escaped char so `'\''`
        // and `'\\'` never close prematurely.
        let esc = *chars.get(q + 2)?;
        if esc == '\n' || esc == '\r' {
            return None;
        }
        let mut k = q + 3;
        let limit = (q + 16).min(chars.len());
        while k < limit {
            let c = chars[k];
            if c == '\'' {
                return Some(k + 1);
            }
            if c == '\n' || c == '\r' {
                return None;
            }
            k += 1;
        }
        return None;
    }
    if next != '\'' && next != '\n' && next != '\r' && chars.get(q + 2) == Some(&'\'') {
        return Some(q + 3);
    }
    None
}

/// Blank `//` and nested `/* ... */` comments while preserving newlines and
/// keeping string and char literals intact (needed so `#[cfg(target_os = "windows")]`
/// keeps `"windows"` and `'"'` / `'\''` never invert string state).
pub fn strip_comments_only(content: &str) -> String {
    let chars: Vec<char> = content.chars().collect();
    let mut out = chars.clone();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();
        if (ch == 'r' || ((ch == 'b' || ch == 'c') && next == Some('r')))
            && !i
                .checked_sub(1)
                .is_some_and(|b| chars[b].is_alphanumeric() || chars[b] == '_')
        {
            let mut at = i + if ch == 'r' { 1 } else { 2 };
            let mut hashes = 0usize;
            while chars.get(at) == Some(&'#') {
                hashes += 1;
                at += 1;
            }
            if chars.get(at) == Some(&'"') {
                let mut end = at + 1;
                while end < chars.len() {
                    if chars[end] == '"'
                        && (0..hashes).all(|k| chars.get(end + 1 + k) == Some(&'#'))
                    {
                        end += 1 + hashes;
                        break;
                    }
                    end += 1;
                }
                i = end;
                continue;
            }
        }
        if let Some(end) = skip_char_literal(&chars, i) {
            i = end;
            continue;
        }
        if ch == '"' {
            let mut at = i + 1;
            while at < chars.len() && chars[at] != '"' {
                if chars[at] == '\\' {
                    at += 1;
                }
                at += 1;
            }
            i = (at + 1).min(chars.len());
            continue;
        }
        if ch == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                out[i] = ' ';
                i += 1;
            }
            continue;
        }
        if ch == '/' && next == Some('*') {
            let mut depth = 0i32;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    out[i] = ' ';
                    out[i + 1] = ' ';
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    out[i] = ' ';
                    out[i + 1] = ' ';
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if out[i] != '\n' {
                        out[i] = ' ';
                    }
                    i += 1;
                }
            }
            continue;
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// Returns `true` when `gates` satisfies a caller's `cfg_gate` filter string
/// (e.g., `"windows"`, `"not(windows)"`, `"unix"`, `"target_os=linux"`).
pub fn matches_cfg_gate(gates: &[String], wanted: &str) -> bool {
    let norm = normalize_single_gate(wanted).to_ascii_lowercase();
    if norm.is_empty() {
        return true;
    }
    gates.iter().any(|g| {
        let gl = g.to_ascii_lowercase();
        if gl == norm {
            return true;
        }
        if norm == "windows" && gl == "target_os=windows" {
            return true;
        }
        if norm == "not(windows)" && gl == "not(target_os=windows)" {
            return true;
        }
        if norm == "unix" && matches!(gl.as_str(), "target_os=linux" | "target_os=macos") {
            return true;
        }
        false
    })
}

/// Returns `true` when a symbol row matches an optional `kind_filter`
/// (`"definition"`, `"trait_impl"`, `"inherent_impl"`, `"fn"`, `"struct"`,
/// `"enum"`, `"trait"`, `"type"`, `"const"`, `"static"`, etc.).
pub fn matches_kind_filter(role: &str, kind: &str, item_kind: Option<&str>, filter: &str) -> bool {
    let f = filter.trim().to_ascii_lowercase();
    if f.is_empty() {
        return true;
    }
    match f.as_str() {
        "definition" | "def" => role == "definition",
        "impl" => matches!(kind, "trait_impl" | "inherent_impl"),
        "trait_impl" => kind == "trait_impl" || item_kind == Some("trait_impl"),
        "inherent_impl" => kind == "inherent_impl" || item_kind == Some("inherent_impl"),
        other => {
            item_kind.is_some_and(|ik| ik.eq_ignore_ascii_case(other))
                || kind.eq_ignore_ascii_case(other)
        }
    }
}
