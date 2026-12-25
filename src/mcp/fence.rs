//! Prompt-injection fencing and sentinel defanging for MCP tool outputs and
//! `AGENTS.md` warnings (JSON-safe RFC 8259 semantics matching Velum v0.3.3).
//!
//! Pure `std`, zero external crates. Kept under `src/mcp/` so `src/velum/`
//! stays pinned cleanly until the workspace Velum 0.3.3 sync.

use std::cmp::Ordering;

/// Sorted inclusive code-point ranges classified as invisible/default-ignorable
/// or disallowed control characters (Unicode 15.1.0), permitting `\t`, `\n`, `\r`.
const INVISIBLE_RANGES: &[(u32, u32)] = &[
    (0x0000, 0x0008),
    (0x000B, 0x000C),
    (0x000E, 0x001F),
    (0x007F, 0x009F),
    (0x00AD, 0x00AD),
    (0x034F, 0x034F),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x115F, 0x1160),
    (0x17B4, 0x17B5),
    (0x180B, 0x180F),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x206F),
    (0x2800, 0x2800),
    (0x3164, 0x3164),
    (0xFE00, 0xFE0F),
    (0xFEFF, 0xFEFF),
    (0xFFA0, 0xFFA0),
    (0xFFF0, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1345F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0000, 0xE0FFF),
];

const SENTINEL_TAGS: &[&[u8]] = &[
    b"untrusted_source",
    b"system",
    b"instructions",
    b"tool_output",
];

/// Repo-sourced MCP read tools whose successful responses are wrapped in
/// `<stored-data>\n...\n</stored-data>`.
pub(crate) fn is_fenced_read_tool(name: &str) -> bool {
    matches!(
        name,
        "search"
            | "get_context"
            | "find_definition"
            | "find_references"
            | "agent_grep"
            | "search_text"
            | "query"
            | "map"
            | "impact_radius"
            | "coupling"
            | "get_annotations"
            | "annotations"
            | "search_annotations"
            | "get_relevant_kv"
            | "enrichment_plan"
            | "stale_chunks"
            | "get_search_history"
            | "get_session_read_files"
            | "get_chunk"
            | "get_chunks"
            | "get_chunk_history"
            | "get_dynamic_symbols"
            | "list_documents"
            | "history"
            | "get_history"
            | "get_notifications"
            | "detect_changes"
            | "project_brief"
            | "batch"
    )
}

pub(crate) fn is_invisible(ch: char) -> bool {
    let cp = ch as u32;
    if (0x20..0x7F).contains(&cp) {
        return false;
    }
    INVISIBLE_RANGES
        .binary_search_by(|&(start, end)| {
            if cp < start {
                Ordering::Greater
            } else if cp > end {
                Ordering::Less
            } else {
                Ordering::Equal
            }
        })
        .is_ok()
}

/// Neutralize every case-insensitive `stored-data` token (including tokens
/// split by invisible characters) as RFC 8259 JSON-safe `stored_data`.
pub(crate) fn defang_stored_data(content: &str) -> String {
    let stripped = strip_invisible_in_stored_data_tags(content);
    neutralize_stored_data_tokens(&stripped)
}

/// Defang `<untrusted_source`, `</untrusted_source`, `<system>`, `</system>`,
/// `<instructions>`, `</instructions>`, `<tool_output>`, `</tool_output>`
/// (case-insensitive, resilient to invisible characters and whitespace) by
/// inserting `U+200B` immediately after `<`. Valid UTF-8 inside RFC 8259 JSON strings.
pub(crate) fn defang_prompt_sentinels(content: &str) -> String {
    if !content.contains('<') {
        return content.to_string();
    }
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 32);
    let mut last = 0usize;
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'<' && is_sentinel_tag_at(content, i) {
            out.push_str(&content[last..=i]);
            if !content[i + 1..].starts_with('\u{200B}') {
                out.push('\u{200B}');
            }
            last = i + 1;
        }
        i += 1;
    }
    if last == 0 {
        return content.to_string();
    }
    out.push_str(&content[last..]);
    out
}

/// Defang both `stored-data` tags and outer prompt sentinel tags without adding
/// an outer `<stored-data>` wrapper.
pub(crate) fn defang_all(content: &str) -> String {
    defang_stored_data(&defang_prompt_sentinels(content))
}

/// Wrap `content` in `<stored-data>\n...\n</stored-data>` after neutralizing
/// both inner `stored-data` tags and outer prompt sentinels.
pub(crate) fn fence_stored_data(content: &str) -> String {
    let safe = defang_all(content);
    let mut out = String::with_capacity(safe.len() + 32);
    out.push_str("<stored-data>\n");
    out.push_str(&safe);
    out.push_str("\n</stored-data>");
    out
}

/// Sanitize and length-cap an untrusted token from `AGENTS.md` / `GEMINI.md`
/// before echoing it inside `initialize.instructions` or `doctor` warnings.
pub(crate) fn sanitize_warning_token(raw: &str, max_chars: usize) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(max_chars + 4));
    for ch in raw.chars() {
        if is_invisible(ch) || ch.is_control() || matches!(ch, '<' | '>' | '"' | '\'' | '\\' | '`')
        {
            continue;
        }
        if ch.is_whitespace() {
            if !cleaned.ends_with(' ') && !cleaned.is_empty() {
                cleaned.push(' ');
            }
            continue;
        }
        cleaned.push(ch);
    }
    let defanged = defang_stored_data(cleaned.trim());
    let count = defanged.chars().count();
    if count <= max_chars {
        return defanged;
    }
    let mut clipped: String = defanged.chars().take(max_chars.saturating_sub(3)).collect();
    clipped.push_str("...");
    clipped
}

fn strip_invisible_in_stored_data_tags(input: &str) -> String {
    if !input.contains('<') || !input.chars().any(is_invisible) {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'<' {
            let max_end = len.min(i + 512);
            let mut j = i + 1;
            let mut found_gt = false;
            while j < max_end {
                if bytes[j] == b'>' {
                    found_gt = true;
                    break;
                }
                if bytes[j] == b'<' || bytes[j] == b'\n' || bytes[j] == b'\r' {
                    break;
                }
                j += 1;
            }
            if found_gt {
                let tag_span = &input[i..=j];
                if is_stored_data_tag(tag_span) {
                    for ch in tag_span.chars() {
                        if !is_invisible(ch) {
                            out.push(ch);
                        }
                    }
                } else {
                    out.push_str(tag_span);
                }
                i = j + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_stored_data_tag(tag_span: &str) -> bool {
    const TARGET: &[u8] = b"stored-data";
    let mut chars = tag_span.chars();
    if chars.next() != Some('<') {
        return false;
    }
    let mut next_ch = loop {
        match chars.next() {
            Some(c) if is_invisible(c) || c.is_ascii_whitespace() => continue,
            other => break other,
        }
    };
    if next_ch == Some('/') {
        next_ch = loop {
            match chars.next() {
                Some(c) if is_invisible(c) || c.is_ascii_whitespace() => continue,
                other => break other,
            }
        };
    }
    let mut matched = 0usize;
    let mut cur = next_ch;
    while let Some(c) = cur {
        if is_invisible(c) {
            cur = chars.next();
            continue;
        }
        if matched < TARGET.len() {
            if c.is_ascii() && (c as u8).to_ascii_lowercase() == TARGET[matched] {
                matched += 1;
                cur = chars.next();
                continue;
            }
            return false;
        }
        return true;
    }
    matched == TARGET.len()
}

fn neutralize_stored_data_tokens(input: &str) -> String {
    const TARGET: &[u8] = b"stored-data";
    if !input.chars().any(is_invisible) {
        return replace_ascii_ci(input, TARGET, "stored_data");
    }
    let mut clean = String::with_capacity(input.len());
    let mut orig_byte_of = Vec::with_capacity(input.len());
    for (byte_idx, ch) in input.char_indices() {
        if !is_invisible(ch) {
            clean.push(ch);
            for k in 0..ch.len_utf8() {
                orig_byte_of.push(byte_idx + k);
            }
        }
    }
    let clean_bytes = clean.as_bytes();
    if clean_bytes.len() < TARGET.len() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len() + 16);
    let mut orig_cursor = 0usize;
    let mut ci = 0usize;
    while ci + TARGET.len() <= clean_bytes.len() {
        if clean_bytes[ci..ci + TARGET.len()].eq_ignore_ascii_case(TARGET) {
            let orig_start = orig_byte_of[ci];
            let orig_end = orig_byte_of[ci + TARGET.len() - 1] + 1;
            out.push_str(&input[orig_cursor..orig_start]);
            out.push_str("stored_data");
            orig_cursor = orig_end;
            ci += TARGET.len();
        } else {
            ci += 1;
        }
    }
    if orig_cursor == 0 {
        return input.to_string();
    }
    out.push_str(&input[orig_cursor..]);
    out
}

fn replace_ascii_ci(input: &str, target: &[u8], replacement: &str) -> String {
    let bytes = input.as_bytes();
    if bytes.len() < target.len() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len() + 16);
    let mut last = 0usize;
    let mut i = 0usize;
    while i + target.len() <= bytes.len() {
        if bytes[i..i + target.len()].eq_ignore_ascii_case(target) {
            out.push_str(&input[last..i]);
            out.push_str(replacement);
            i += target.len();
            last = i;
        } else {
            i += 1;
        }
    }
    if last == 0 {
        return input.to_string();
    }
    out.push_str(&input[last..]);
    out
}

fn is_sentinel_tag_at(content: &str, lt_pos: usize) -> bool {
    let mut chars = content[lt_pos + 1..].chars();
    let mut next_ch = loop {
        match chars.next() {
            Some('<') => return false,
            Some(c) if is_invisible(c) || c.is_ascii_whitespace() => continue,
            other => break other,
        }
    };
    if next_ch == Some('/') {
        next_ch = loop {
            match chars.next() {
                Some('<') => return false,
                Some(c) if is_invisible(c) || c.is_ascii_whitespace() => continue,
                other => break other,
            }
        };
    }
    let mut tag_buf = [0u8; 24];
    let mut tag_len = 0usize;
    let mut cur = next_ch;
    while let Some(c) = cur {
        if c == '<' {
            return false;
        }
        if is_invisible(c) {
            cur = chars.next();
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '_' {
            if tag_len >= tag_buf.len() {
                return false;
            }
            tag_buf[tag_len] = (c as u8).to_ascii_lowercase();
            tag_len += 1;
            cur = chars.next();
        } else {
            break;
        }
    }
    let tag = &tag_buf[..tag_len];
    if !SENTINEL_TAGS.contains(&tag) {
        return false;
    }
    match cur {
        None => true,
        Some(c) => c == '>' || c == '/' || c.is_ascii_whitespace() || tag == b"untrusted_source",
    }
}
