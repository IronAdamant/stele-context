//! Rust-native `#[cfg(test)]` and platform `#[cfg(...)]` gate analyzer.
//!
//! First-principles design:
//! 1. Comments (`//`, `/* nested /* */ */`) are stripped via
//!    [`super::rust_cfg::strip_comments_only`] while keeping line breaks, so
//!    commented-out attributes never leak into results.
//! 2. Outer (`#[...]`) and inner (`#![...]`) attributes are parsed BEFORE
//!    string literals are blanked, because platform gates carry string values
//!    such as `#[cfg(target_os = "windows")]`.
//! 3. Attributes attach to the next Rust item and propagate through its braced
//!    body (`mod tests { ... }`, `impl ... { ... }`, `fn ... { ... }`), so
//!    items and callers inside a `#[cfg(test)]` module or `#[cfg(windows)]`
//!    block inherit the enclosing `cfg_test` flag and `cfg_gates` list even
//!    when a large Rust file spans multiple index chunks.

use super::rust_cfg::parse_attribute;
pub use super::rust_cfg::{matches_cfg_gate, matches_kind_filter, strip_comments_only};

/// Per-line conditional-compilation metadata for a Rust source file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RustLineMeta {
    pub cfg_test: bool,
    pub cfg_gates: Vec<String>,
}

/// Complete file-level precision metadata for a Rust file.
#[derive(Clone, Debug, Default)]
pub struct RustFileAnalysis {
    /// 1-based line metadata (`lines[line]` for 1-based `line`).
    pub lines: Vec<RustLineMeta>,
}

impl RustFileAnalysis {
    /// Lookup metadata for a 1-based line number.
    pub fn at(&self, line: u32) -> RustLineMeta {
        self.lines.get(line as usize).cloned().unwrap_or_default()
    }
}

/// Analyze a Rust source file (or chunk) and produce 1-based per-line
/// `cfg_test` and `cfg_gates` metadata.
pub fn analyze_file(content: &str) -> RustFileAnalysis {
    let no_comments = strip_comments_only(content);
    let line_count = content.matches('\n').count() + 2;
    let mut lines = vec![RustLineMeta::default(); line_count];

    let chars: Vec<char> = no_comments.chars().collect();
    let mut active_test: Vec<usize> = Vec::new();
    let mut active_gates: Vec<(usize, Vec<String>)> = Vec::new();
    let mut pending_test = false;
    let mut pending_gates: Vec<String> = Vec::new();
    let mut brace_depth = 0usize;
    let mut line = 1usize;
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            apply_line_meta(
                &mut lines,
                line,
                &active_test,
                &active_gates,
                pending_test,
                &pending_gates,
            );
            line += 1;
            i += 1;
            continue;
        }
        // Skip string/raw-string/char literals when tracking braces and attributes.
        if let Some(end) = skip_literal(
            &chars,
            i,
            &mut line,
            &mut lines,
            &active_test,
            &active_gates,
            pending_test,
            &pending_gates,
        ) {
            i = end;
            continue;
        }
        if ch == '#'
            && (chars.get(i + 1) == Some(&'[')
                || (chars.get(i + 1) == Some(&'!') && chars.get(i + 2) == Some(&'[')))
        {
            let inner = chars.get(i + 1) == Some(&'!');
            let bracket_start = if inner { i + 2 } else { i + 1 };
            let (attr_text, end_idx, attr_lines) = read_balanced_brackets(&chars, bracket_start);
            let parsed = parse_attribute(&attr_text);
            if inner {
                if parsed.cfg_test {
                    active_test.push(brace_depth);
                }
                if !parsed.cfg_gates.is_empty() {
                    active_gates.push((brace_depth, parsed.cfg_gates));
                }
            } else {
                if parsed.cfg_test {
                    pending_test = true;
                }
                for gate in parsed.cfg_gates {
                    if !pending_gates.contains(&gate) {
                        pending_gates.push(gate);
                    }
                }
            }
            for offset in 0..=attr_lines {
                apply_line_meta(
                    &mut lines,
                    line + offset,
                    &active_test,
                    &active_gates,
                    pending_test,
                    &pending_gates,
                );
            }
            line += attr_lines;
            i = end_idx;
            continue;
        }
        if ch == '{' {
            apply_line_meta(
                &mut lines,
                line,
                &active_test,
                &active_gates,
                pending_test,
                &pending_gates,
            );
            brace_depth += 1;
            if pending_test {
                active_test.push(brace_depth);
                pending_test = false;
            }
            if !pending_gates.is_empty() {
                active_gates.push((brace_depth, std::mem::take(&mut pending_gates)));
            }
            i += 1;
            continue;
        }
        if ch == '}' {
            apply_line_meta(
                &mut lines,
                line,
                &active_test,
                &active_gates,
                pending_test,
                &pending_gates,
            );
            active_test.retain(|&d| d < brace_depth);
            active_gates.retain(|(d, _)| *d < brace_depth);
            brace_depth = brace_depth.saturating_sub(1);
            pending_test = false;
            pending_gates.clear();
            i += 1;
            continue;
        }
        if ch == ';' {
            apply_line_meta(
                &mut lines,
                line,
                &active_test,
                &active_gates,
                pending_test,
                &pending_gates,
            );
            pending_test = false;
            pending_gates.clear();
            i += 1;
            continue;
        }
        i += 1;
    }
    apply_line_meta(
        &mut lines,
        line,
        &active_test,
        &active_gates,
        pending_test,
        &pending_gates,
    );
    RustFileAnalysis { lines }
}

fn apply_line_meta(
    lines: &mut [RustLineMeta],
    line: usize,
    active_test: &[usize],
    active_gates: &[(usize, Vec<String>)],
    pending_test: bool,
    pending_gates: &[String],
) {
    let Some(slot) = lines.get_mut(line) else {
        return;
    };
    if !active_test.is_empty() || pending_test {
        slot.cfg_test = true;
    }
    for (_, gates) in active_gates {
        for g in gates {
            if !slot.cfg_gates.contains(g) {
                slot.cfg_gates.push(g.clone());
            }
        }
    }
    for g in pending_gates {
        if !slot.cfg_gates.contains(g) {
            slot.cfg_gates.push(g.clone());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn skip_literal(
    chars: &[char],
    i: usize,
    line: &mut usize,
    lines: &mut [RustLineMeta],
    active_test: &[usize],
    active_gates: &[(usize, Vec<String>)],
    pending_test: bool,
    pending_gates: &[String],
) -> Option<usize> {
    let ch = chars[i];
    let next = chars.get(i + 1).copied();
    // Raw string: r"...", r#"..."#, br#"..."#, cr#"..."#.
    let is_raw = (ch == 'r' || ((ch == 'b' || ch == 'c') && next == Some('r')))
        && !i
            .checked_sub(1)
            .is_some_and(|b| chars[b].is_alphanumeric() || chars[b] == '_');
    if is_raw {
        let mut at = i + if ch == 'r' { 1 } else { 2 };
        let mut hashes = 0usize;
        while chars.get(at) == Some(&'#') {
            hashes += 1;
            at += 1;
        }
        if chars.get(at) == Some(&'"') {
            let mut end = at + 1;
            while end < chars.len() {
                if chars[end] == '\n' {
                    apply_line_meta(
                        lines,
                        *line,
                        active_test,
                        active_gates,
                        pending_test,
                        pending_gates,
                    );
                    *line += 1;
                }
                if chars[end] == '"' && (0..hashes).all(|k| chars.get(end + 1 + k) == Some(&'#')) {
                    return Some(end + 1 + hashes);
                }
                end += 1;
            }
            return Some(chars.len());
        }
    }
    if ch == '"' {
        let mut at = i + 1;
        while at < chars.len() && chars[at] != '"' {
            if chars[at] == '\\' {
                at += 1;
                if at < chars.len() {
                    if chars[at] == '\n' {
                        apply_line_meta(
                            lines,
                            *line,
                            active_test,
                            active_gates,
                            pending_test,
                            pending_gates,
                        );
                        *line += 1;
                    }
                    at += 1;
                }
                continue;
            }
            if chars[at] == '\n' {
                apply_line_meta(
                    lines,
                    *line,
                    active_test,
                    active_gates,
                    pending_test,
                    pending_gates,
                );
                *line += 1;
            }
            at += 1;
        }
        return Some((at + 1).min(chars.len()));
    }
    if let Some(end) = super::rust_cfg::skip_char_literal(chars, i) {
        return Some(end);
    }
    None
}

fn read_balanced_brackets(chars: &[char], start: usize) -> (String, usize, usize) {
    let mut depth = 0usize;
    let mut out = String::new();
    let mut newlines = 0usize;
    let mut i = start;
    let mut in_str = false;
    let mut esc = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            newlines += 1;
        }
        if in_str {
            out.push(ch);
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match ch {
            '"' => {
                in_str = true;
                out.push(ch);
            }
            '[' => {
                if depth > 0 {
                    out.push(ch);
                }
                depth += 1;
            }
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (out, i + 1, newlines);
                }
                out.push(ch);
            }
            _ => out.push(ch),
        }
        i += 1;
    }
    (out, chars.len(), newlines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_cfg_test_and_platform_gates_across_blocks() {
        let src = r#"
pub fn cross_platform() {}

#[cfg(windows)]
pub fn win_only() {
    let _ = "not a } brace";
}

#[cfg(not(windows))]
pub fn non_win() {}

#[cfg(target_os = "linux")]
pub fn linux_only() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_win() {
        cross_platform();
    }
}
"#;
        let analysis = analyze_file(src);
        assert!(!analysis.at(2).cfg_test);
        assert!(analysis.at(2).cfg_gates.is_empty());
        assert_eq!(analysis.at(5).cfg_gates, vec!["windows".to_string()]);
        assert_eq!(analysis.at(10).cfg_gates, vec!["not(windows)".to_string()]);
        assert_eq!(
            analysis.at(13).cfg_gates,
            vec!["target_os=linux".to_string()]
        );
        assert!(analysis.at(20).cfg_test);
        assert!(analysis.at(21).cfg_test);
        assert!(matches_cfg_gate(&analysis.at(5).cfg_gates, "windows"));
        assert!(matches_cfg_gate(&analysis.at(10).cfg_gates, "not(windows)"));
        assert!(matches_cfg_gate(&analysis.at(13).cfg_gates, "unix"));
    }

    #[test]
    fn char_literals_quote_and_escaped_quote_do_not_corrupt_cfg_tracking() {
        let src = r#"
pub fn lexer_chars<'a>(x: &'a str) -> (char, char, u8, &'a str) {
    let q = '"';
    let s = '\'';
    let b = b'"';
    (q, s, b, x)
}

#[cfg(windows)]
pub fn after_char_literals_win() {}

#[cfg(test)]
mod after_char_tests {
    #[test]
    fn works() {}
}
"#;
        let analysis = analyze_file(src);
        assert!(!analysis.at(2).cfg_test);
        assert_eq!(analysis.at(10).cfg_gates, vec!["windows".to_string()]);
        assert!(analysis.at(13).cfg_test);
        assert!(analysis.at(15).cfg_test);
    }
}
