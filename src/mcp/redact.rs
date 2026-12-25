//! High-confidence secret redaction for MCP and HTTP read outputs (`C1-RT-12`).
//!
//! Pure `std`, O(N) linear scan, idempotent, and JSON-safe. Applied recursively
//! to `crate::json::Value` strings before serialization so raw secrets embedded
//! in indexed code snippets, search results, definitions, references, context
//! dumps, annotations, or error messages are never exfiltrated verbatim.

use super::fence::is_invisible;
use super::redact_url::match_url_credentials;
use crate::json::Value;

const PEM_BEGIN: &[u8] = b"-----BEGIN ";
const PEM_END: &[u8] = b"-----END ";
const PEM_DASHES: &[u8] = b"-----";
const MAX_PEM_LABEL: usize = 64;
const MAX_PEM_SEARCH: usize = 16 * 1024;

/// Invisible-stripped projection of `input` mapping clean spans back to exact
/// original UTF-8 byte offsets (neutralizes Unicode 15.1.0 ZWSP/bidi splits).
enum CleanView<'a> {
    Borrowed(&'a str),
    Stripped {
        text: String,
        orig_byte_of: Vec<usize>,
    },
}

impl<'a> CleanView<'a> {
    fn build(input: &'a str) -> Self {
        let has_invisible = if input.is_ascii() {
            input
                .bytes()
                .any(|b| (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || b == 0x7F)
        } else {
            input.chars().any(is_invisible)
        };
        if !has_invisible {
            return CleanView::Borrowed(input);
        }
        let mut text = String::with_capacity(input.len());
        let mut orig_byte_of = Vec::with_capacity(input.len());
        for (byte_idx, ch) in input.char_indices() {
            if !is_invisible(ch) {
                text.push(ch);
                for k in 0..ch.len_utf8() {
                    orig_byte_of.push(byte_idx + k);
                }
            }
        }
        CleanView::Stripped { text, orig_byte_of }
    }

    fn as_str(&self) -> &str {
        match self {
            CleanView::Borrowed(s) => s,
            CleanView::Stripped { text, .. } => text.as_str(),
        }
    }

    fn map_span(&self, start: usize, end: usize) -> (usize, usize) {
        match self {
            CleanView::Borrowed(_) => (start, end),
            CleanView::Stripped { orig_byte_of, .. } => {
                debug_assert!(start < end && end <= orig_byte_of.len());
                (orig_byte_of[start], orig_byte_of[end - 1] + 1)
            }
        }
    }
}

/// Recursively redact high-confidence secrets in every string within `value`.
pub(crate) fn redact_value(value: Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) => value,
        Value::String(text) => Value::String(redact_secrets(&text)),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_value).collect()),
        Value::Object(pairs) => Value::Object(
            pairs
                .into_iter()
                .map(|(k, v)| (k, redact_value(v)))
                .collect(),
        ),
    }
}

/// Redact high-confidence secrets in `input` in a single linear pass.
///
/// Covered high-confidence patterns:
/// - PEM private keys (`-----BEGIN *PRIVATE KEY*-----` ... `-----END ...-----`,
///   including truncated/unclosed PEM blocks and `\n`-escaped code literals)
/// - GitHub tokens (`github_pat_`, `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`)
/// - OpenAI & Anthropic API keys (`sk-proj-`, `sk-svcacct-`, `sk-admin-`,
///   `sk-None-`, `sk-ant-`, legacy `sk-`)
/// - AWS access key IDs (`(AKIA|ASIA|ABIA|ACCA)[A-Z0-9]{16}`)
/// - HTTP `Bearer <token>` credentials
/// - Embedded URL credentials (`scheme://user:pass@host`)
pub(crate) fn redact_secrets(input: &str) -> String {
    if input.len() < 10 {
        return input.to_string();
    }
    let view = CleanView::build(input);
    let clean = view.as_str();
    if clean.len() < 10 {
        return input.to_string();
    }
    let bytes = clean.as_bytes();
    let len = bytes.len();
    let mut out = String::new();
    let mut last = 0usize;
    let mut i = 0usize;

    while i < len {
        let hit = match bytes[i] {
            b'-' => match_pem_private_key(bytes, i),
            b'g' => match_github_token(bytes, i),
            b's' => match_sk_token(bytes, i).or_else(|| match_url_credentials(bytes, i)),
            b'A' => match_aws_key(bytes, i).or_else(|| match_url_credentials(bytes, i)),
            b'B' | b'b' => match_bearer_token(bytes, i),
            b'h' | b'H' | b'p' | b'P' | b'm' | b'M' | b'r' | b'R' | b'a' | b'f' | b'F' | b'S'
            | b'w' | b'W' | b'l' | b'L' => match_url_credentials(bytes, i),
            _ => None,
        };
        if let Some((c_start, c_end, replacement, next_i)) = hit {
            if c_start < c_end && c_end <= len {
                let (raw_start, raw_end) = view.map_span(c_start, c_end);
                if raw_start >= last && raw_end <= input.len() && raw_start < raw_end {
                    if last == 0 {
                        out.reserve(input.len());
                    }
                    out.push_str(&input[last..raw_start]);
                    out.push_str(replacement);
                    last = raw_end;
                    i = next_i.max(c_end);
                    continue;
                }
            }
        }
        i += 1;
    }

    if last == 0 {
        return input.to_string();
    }
    out.push_str(&input[last..]);
    out
}

/// Redact high-confidence secrets in `input` BEFORE slicing to at most
/// `max_chars` Unicode scalar values (appending `ellipsis` when truncated).
/// Prevents secrets straddling a preview boundary from leaking half-truncated.
pub(crate) fn redact_preview(input: &str, max_chars: usize, ellipsis: &str) -> String {
    let safe = redact_secrets(input);
    if safe.chars().count() <= max_chars {
        return safe;
    }
    let mut out: String = safe.chars().take(max_chars).collect();
    out.push_str(ellipsis);
    out
}

fn is_left_ident_boundary(bytes: &[u8], i: usize) -> bool {
    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
}

fn is_left_dash_boundary(bytes: &[u8], i: usize) -> bool {
    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'_' | b'-'))
}

fn is_right_ident_boundary(bytes: &[u8], end: usize) -> bool {
    end >= bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
}

fn scan_while(bytes: &[u8], mut i: usize, pred: fn(u8) -> bool) -> usize {
    while i < bytes.len() && pred(bytes[i]) {
        i += 1;
    }
    i
}

fn is_repeated_char(slice: &[u8]) -> bool {
    slice
        .first()
        .is_some_and(|&first| slice.iter().all(|&b| b == first))
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_alnum_under(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_b64url(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn is_bearer_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
}

fn match_aws_key(bytes: &[u8], i: usize) -> Option<(usize, usize, &'static str, usize)> {
    if !is_left_ident_boundary(bytes, i) || i + 20 > bytes.len() {
        return None;
    }
    let pfx = &bytes[i..i + 4];
    if pfx != b"AKIA" && pfx != b"ASIA" && pfx != b"ABIA" && pfx != b"ACCA" {
        return None;
    }
    if !bytes[i + 4..i + 20]
        .iter()
        .all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return None;
    }
    let end = i + 20;
    if !is_right_ident_boundary(bytes, end) {
        return None;
    }
    Some((i, end, "[REDACTED:aws_access_key]", end))
}

fn match_github_token(bytes: &[u8], i: usize) -> Option<(usize, usize, &'static str, usize)> {
    if !is_left_ident_boundary(bytes, i) {
        return None;
    }
    let rest = &bytes[i..];
    let pfx_len = if rest.starts_with(b"github_pat_") {
        11
    } else if rest.starts_with(b"ghp_")
        || rest.starts_with(b"gho_")
        || rest.starts_with(b"ghu_")
        || rest.starts_with(b"ghs_")
        || rest.starts_with(b"ghr_")
    {
        4
    } else {
        return None;
    };
    let end = scan_while(bytes, i + pfx_len, is_alnum_under);
    let body = &bytes[i + pfx_len..end];
    if body.len() < 16 || is_repeated_char(body) {
        return None;
    }
    Some((i, end, "[REDACTED:github_token]", end))
}

fn match_sk_token(bytes: &[u8], i: usize) -> Option<(usize, usize, &'static str, usize)> {
    if !is_left_dash_boundary(bytes, i) {
        return None;
    }
    let rest = &bytes[i..];
    if rest.starts_with(b"sk-ant-") {
        let end = scan_while(bytes, i + 7, is_b64url);
        let body = &bytes[i + 7..end];
        if body.len() >= 16 && !is_repeated_char(body) {
            return Some((i, end, "[REDACTED:anthropic_key]", end));
        }
        return None;
    }
    for pfx in [
        &b"sk-proj-"[..],
        &b"sk-svcacct-"[..],
        &b"sk-admin-"[..],
        &b"sk-None-"[..],
    ] {
        if rest.starts_with(pfx) {
            let end = scan_while(bytes, i + pfx.len(), is_b64url);
            let body = &bytes[i + pfx.len()..end];
            if body.len() >= 16 && !is_repeated_char(body) {
                return Some((i, end, "[REDACTED:openai_key]", end));
            }
            return None;
        }
    }
    if rest.starts_with(b"sk-") {
        let alnum_end = scan_while(bytes, i + 3, is_alnum);
        let alnum_body = &bytes[i + 3..alnum_end];
        if alnum_body.len() >= 16
            && !is_repeated_char(alnum_body)
            && is_right_ident_boundary(bytes, alnum_end)
            && bytes.get(alnum_end) != Some(&b'-')
        {
            return Some((i, alnum_end, "[REDACTED:openai_key]", alnum_end));
        }
        let wide_end = scan_while(bytes, i + 3, is_b64url);
        let wide_body = &bytes[i + 3..wide_end];
        if wide_body.len() >= 20
            && !is_repeated_char(wide_body)
            && wide_body.iter().any(u8::is_ascii_digit)
        {
            return Some((i, wide_end, "[REDACTED:openai_key]", wide_end));
        }
    }
    None
}

fn match_bearer_token(bytes: &[u8], i: usize) -> Option<(usize, usize, &'static str, usize)> {
    if !is_left_ident_boundary(bytes, i) || i + 7 > bytes.len() {
        return None;
    }
    if !bytes[i..i + 6].eq_ignore_ascii_case(b"Bearer") {
        return None;
    }
    let mut k = i + 6;
    if !matches!(bytes.get(k), Some(b' ' | b'\t')) {
        return None;
    }
    while k < bytes.len() && matches!(bytes[k], b' ' | b'\t') {
        k += 1;
    }
    let tok_start = k;
    let tok_end = scan_while(bytes, tok_start, is_bearer_char);
    let token = &bytes[tok_start..tok_end];
    if token.len() < 16 || is_repeated_char(token) {
        return None;
    }
    Some((tok_start, tok_end, "[REDACTED:bearer_token]", tok_end))
}

fn match_pem_private_key(bytes: &[u8], i: usize) -> Option<(usize, usize, &'static str, usize)> {
    let (label, header_end) = parse_pem_header(bytes, i)?;
    let search_limit = bytes.len().min(header_end + MAX_PEM_SEARCH);
    let mut j = header_end;
    let mut body_end = header_end;
    let mut in_body = true;

    while j < search_limit {
        if bytes[j] == b'-' {
            if let Some(end_after) = match_pem_end(bytes, j, label) {
                return Some((i, end_after, "[REDACTED:pem_private_key]", end_after));
            }
            if j > header_end && parse_pem_header(bytes, j).is_some() {
                let end = body_end.max(header_end);
                return Some((i, end, "[REDACTED:pem_private_key]", j));
            }
        }
        if in_body {
            if is_pem_body_byte(bytes[j]) {
                j += 1;
                body_end = j;
                continue;
            }
            if bytes[j] == b'\\' && j + 1 < search_limit && matches!(bytes[j + 1], b'n' | b'r') {
                j += 2;
                body_end = j;
                continue;
            }
            if bytes[j] == b':' && body_end > header_end {
                // Armor headers such as `Proc-Type: 4,ENCRYPTED` or `DEK-Info: ...`.
                j += 1;
                body_end = j;
                continue;
            }
            in_body = false;
        }
        j += 1;
    }
    let end = trim_trailing_pem_ws(bytes, body_end.max(header_end));
    Some((i, end, "[REDACTED:pem_private_key]", end))
}

fn parse_pem_header(bytes: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    if bytes.len().saturating_sub(pos) < PEM_BEGIN.len() + PEM_DASHES.len() {
        return None;
    }
    if !bytes[pos..pos + PEM_BEGIN.len()].eq_ignore_ascii_case(PEM_BEGIN) {
        return None;
    }
    let label_start = pos + PEM_BEGIN.len();
    let max_end = bytes.len().min(label_start + MAX_PEM_LABEL);
    let mut k = label_start;
    while k < max_end {
        let b = bytes[k];
        if b == b'-' {
            if bytes[k..].starts_with(PEM_DASHES) {
                let label = &bytes[label_start..k];
                if contains_ci(label, b"PRIVATE KEY") {
                    return Some((label, k + PEM_DASHES.len()));
                }
                return None;
            }
            if k > label_start
                && k + 1 < max_end
                && bytes[k - 1].is_ascii_alphanumeric()
                && bytes[k + 1].is_ascii_alphanumeric()
            {
                k += 1;
                continue;
            }
            return None;
        }
        if !(b.is_ascii_alphanumeric() || b == b' ') {
            return None;
        }
        k += 1;
    }
    None
}

fn match_pem_end(bytes: &[u8], pos: usize, label: &[u8]) -> Option<usize> {
    let need = PEM_END.len() + label.len() + PEM_DASHES.len();
    if bytes.len().saturating_sub(pos) < need {
        return None;
    }
    let after_pfx = pos + PEM_END.len();
    let after_lbl = after_pfx + label.len();
    if bytes[pos..after_pfx].eq_ignore_ascii_case(PEM_END)
        && bytes[after_pfx..after_lbl].eq_ignore_ascii_case(label)
        && &bytes[after_lbl..after_lbl + PEM_DASHES.len()] == PEM_DASHES
    {
        Some(after_lbl + PEM_DASHES.len())
    } else {
        None
    }
}

fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn is_pem_body_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'+' | b'/' | b'=' | b'\r' | b'\n' | b' ' | b'\t' | b'-' | b','
        )
}

fn trim_trailing_pem_ws(bytes: &[u8], mut end: usize) -> usize {
    while end > 0 && matches!(bytes[end - 1], b'\r' | b'\n' | b' ' | b'\t') {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_all_high_confidence_secret_classes_and_is_idempotent() {
        let sample = concat!(
            "gh = \"ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6\";\n",
            "pat = \"github_pat_11AAAAAA00000000000000_BBBBBBBBBBBBBBBBBBBB\";\n",
            "oai = \"sk-proj-AbCdEf1234567890_GhIjKlMnOpQrSt\";\n",
            "leg = \"sk-1234567890abcdef1234567890abcdef\";\n",
            "ant = \"sk-ant-api03-AbCdEf1234567890GhIj\";\n",
            "aws = \"AKIA9X8W7V6U5T4S3R2Q\";\n",
            "hdr = \"Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload1234567890\";\n",
            "url = \"https://admin:SuperSecretPass99@internal.example.com/api\";\n",
            "pem = \"-----BEGIN OPENSSH PRIVATE KEY-----\\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmU=\\n-----END OPENSSH PRIVATE KEY-----\";\n",
        );
        let out = redact_secrets(sample);
        assert_eq!(redact_secrets(&out), out, "redaction must be idempotent");
        for leak in [
            "ghp_A1b2",
            "github_pat_11",
            "sk-proj-AbCd",
            "sk-12345678",
            "sk-ant-api03",
            "AKIA9X8W7V6U5T4S3R2Q",
            "eyJhbGciOiJIUzI1NiJ9",
            "SuperSecretPass99",
            "b3BlbnNzaC1rZXktdjE",
        ] {
            assert!(!out.contains(leak), "leaked {leak} in: {out}");
        }
        assert!(out.contains("[REDACTED:github_token]"));
        assert!(out.contains("[REDACTED:openai_key]"));
        assert!(out.contains("[REDACTED:anthropic_key]"));
        assert!(out.contains("[REDACTED:aws_access_key]"));
        assert!(out.contains("Bearer [REDACTED:bearer_token]"));
        assert!(out.contains("https://[REDACTED:url_credentials]@internal.example.com/api"));
        assert!(out.contains("[REDACTED:pem_private_key]"));
    }

    #[test]
    fn redacts_zwsp_split_secrets_and_escaped_url_credentials() {
        let sample = concat!(
            "aws = \"AKIA\u{200B}9X8W7V6U5T4S3R2Z\";\n",
            "gh = \"ghp_\u{200B}A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6\";\n",
            "url1 = \"https://admin:UrlEscPass77\\u0040internal.example.com/api\";\n",
            "url2 = \"https://admin\\u003aColonEscPass88\\u0040internal.example.com/api\";\n",
        );
        let out = redact_secrets(sample);
        assert_eq!(redact_secrets(&out), out, "must be idempotent");
        for leak in [
            "9X8W7V6U5T4S3R2Z",
            "A1b2C3d4E5f6",
            "UrlEscPass77",
            "ColonEscPass88",
        ] {
            assert!(!out.contains(leak), "leaked {leak} in: {out}");
        }
        assert!(out.contains("aws = \"[REDACTED:aws_access_key]\";"));
        assert!(out.contains("gh = \"[REDACTED:github_token]\";"));
        assert!(out.contains("https://[REDACTED:url_credentials]\\u0040internal.example.com/api"));
    }

    #[test]
    fn preserves_non_secret_code_and_redacts_truncated_pem() {
        let safe = "let x = \"disk-1234567890abcdef1234\"; let u = \"https://example.com/api\"; let p = \"postgres://user:${DB_PASS}@localhost/db\";";
        assert_eq!(redact_secrets(safe), safe);

        let cut_pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEA0Z3VS5JJcds3xfn";
        let out = redact_secrets(cut_pem);
        assert_eq!(out, "[REDACTED:pem_private_key]");
    }
}
