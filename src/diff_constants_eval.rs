//! Constant expression evaluator and name normalizer backing
//! `crate::diff_constants` (Idea 1.6).

use crate::diff_constants::NormalizedValue;
pub(crate) use crate::diff_constants_scan::{
    extract_enums_generic, find_top_level_semicolon, is_ident, skip_rust_literal_at,
};
use std::collections::HashMap;

/// Hard recursion bound for constant expression evaluation (prevents stack overflow).
const MAX_EXPR_DEPTH: usize = 64;

/// Internal integer value supporting the full signed `i128` and unsigned `u128`
/// ranges so `u128::MAX` hex and decimal literals evaluate identically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EvalInt {
    Signed(i128),
    Unsigned(u128),
}

impl EvalInt {
    fn from_u128(v: u128) -> Self {
        if v <= i128::MAX as u128 {
            EvalInt::Signed(v as i128)
        } else {
            EvalInt::Unsigned(v)
        }
    }

    fn as_u128(self) -> Option<u128> {
        match self {
            EvalInt::Signed(v) => u128::try_from(v).ok(),
            EvalInt::Unsigned(v) => Some(v),
        }
    }

    fn is_zero(self) -> bool {
        matches!(self, EvalInt::Signed(0) | EvalInt::Unsigned(0))
    }

    fn into_normalized(self) -> NormalizedValue {
        match self {
            EvalInt::Signed(v) => NormalizedValue::Int(v),
            EvalInt::Unsigned(v) if v <= i128::MAX as u128 => NormalizedValue::Int(v as i128),
            EvalInt::Unsigned(v) => NormalizedValue::UInt(v),
        }
    }
}

/// Normalize `CamelCase` / `snake_case` / `SCREAMING_SNAKE` into uppercase
/// snake tokens so `ErrTimeout` matches `ERR_TIMEOUT` when unambiguous.
pub(crate) fn canonical_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let chars: Vec<char> = name.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '_' {
            if !out.ends_with('_') {
                out.push('_');
            }
            continue;
        }
        if idx > 0
            && ch.is_ascii_uppercase()
            && (chars[idx - 1].is_ascii_lowercase()
                || (chars[idx - 1].is_ascii_uppercase()
                    && chars.get(idx + 1).is_some_and(|n| n.is_ascii_lowercase())))
            && !out.ends_with('_')
        {
            out.push('_');
        }
        out.push(ch.to_ascii_uppercase());
    }
    out
}

/// Evaluate scalar constant expressions into `NormalizedValue`.
/// When `c_octal` is `true` (C/C++), leading-zero octal literals like `010` evaluate to `8`,
/// and unary `!` is logical NOT (`!0 == 1`).
pub(crate) fn eval_value_with(
    raw: &str,
    env: &HashMap<String, EvalInt>,
    c_octal: bool,
) -> NormalizedValue {
    let s = strip_outer_parens(raw.trim());
    if s == "true" {
        return NormalizedValue::Bool(true);
    }
    if s == "false" {
        return NormalizedValue::Bool(false);
    }
    if let Some(v) = eval_int_expr(s, env, c_octal, 0) {
        return v.into_normalized();
    }
    NormalizedValue::Text(s.to_string())
}

fn strip_outer_parens(mut s: &str) -> &str {
    for _ in 0..MAX_EXPR_DEPTH {
        let trimmed = s.trim();
        if !(trimmed.starts_with('(') && trimmed.ends_with(')')) {
            return trimmed;
        }
        let mut depth = 0usize;
        let mut wraps = true;
        for (i, ch) in trimmed.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && i + 1 < trimmed.len() {
                        wraps = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if wraps {
            s = &trimmed[1..trimmed.len() - 1];
        } else {
            return trimmed;
        }
    }
    s.trim()
}

fn strip_rust_as_cast(s: &str) -> Option<&str> {
    let (lhs, rhs) = s.rsplit_once(" as ")?;
    let ty = rhs.trim();
    let is_int_ty = matches!(
        ty,
        "i8" | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
    );
    (is_int_ty && !lhs.trim().is_empty()).then_some(lhs.trim())
}

fn eval_int_expr(
    raw: &str,
    env: &HashMap<String, EvalInt>,
    c_octal: bool,
    depth: usize,
) -> Option<EvalInt> {
    if depth >= MAX_EXPR_DEPTH {
        return None;
    }
    let s = strip_outer_parens(raw);
    if s.is_empty() {
        return None;
    }
    if !c_octal {
        if let Some(inner) = strip_rust_as_cast(s) {
            return eval_int_expr(inner, env, c_octal, depth + 1);
        }
    }
    for ops in [
        &["|"][..],
        &["^"][..],
        &["&"][..],
        &["<<", ">>"][..],
        &["+", "-"][..],
        &["*", "/", "%"][..],
    ] {
        if let Some((lhs, op, rhs)) = split_binop(s, ops) {
            let a = eval_int_expr(lhs, env, c_octal, depth + 1)?;
            let b = eval_int_expr(rhs, env, c_octal, depth + 1)?;
            return eval_binop(a, op, b);
        }
    }
    if let Some(rest) = s.strip_prefix('-') {
        return match eval_int_expr(rest, env, c_octal, depth + 1)? {
            EvalInt::Signed(v) => v.checked_neg().map(EvalInt::Signed),
            EvalInt::Unsigned(v) if v == (i128::MAX as u128) + 1 => {
                Some(EvalInt::Signed(i128::MIN))
            }
            EvalInt::Unsigned(_) => None,
        };
    }
    if let Some(rest) = s.strip_prefix('+') {
        return eval_int_expr(rest, env, c_octal, depth + 1);
    }
    if let Some(rest) = s.strip_prefix('~') {
        return match eval_int_expr(rest, env, c_octal, depth + 1)? {
            EvalInt::Signed(v) => Some(EvalInt::Signed(!v)),
            EvalInt::Unsigned(v) => Some(EvalInt::from_u128(!v)),
        };
    }
    if let Some(rest) = s.strip_prefix('!') {
        let v = eval_int_expr(rest, env, c_octal, depth + 1)?;
        return if c_octal {
            Some(EvalInt::Signed(i128::from(v.is_zero())))
        } else {
            match v {
                EvalInt::Signed(n) => Some(EvalInt::Signed(!n)),
                EvalInt::Unsigned(n) => Some(EvalInt::from_u128(!n)),
            }
        };
    }
    if let Some(&v) = env.get(s) {
        return Some(v);
    }
    parse_char_literal(s).or_else(|| parse_int_literal(s, c_octal))
}

fn eval_binop(a: EvalInt, op: &str, b: EvalInt) -> Option<EvalInt> {
    if let (EvalInt::Signed(x), EvalInt::Signed(y)) = (a, b) {
        return match op {
            "|" => Some(EvalInt::Signed(x | y)),
            "^" => Some(EvalInt::Signed(x ^ y)),
            "&" => Some(EvalInt::Signed(x & y)),
            "<<" => x.checked_shl(u32::try_from(y).ok()?).map(EvalInt::Signed),
            ">>" => x.checked_shr(u32::try_from(y).ok()?).map(EvalInt::Signed),
            "+" => x.checked_add(y).map(EvalInt::Signed),
            "-" => x.checked_sub(y).map(EvalInt::Signed),
            "*" => x.checked_mul(y).map(EvalInt::Signed),
            "/" => (y != 0)
                .then(|| x.checked_div(y))
                .flatten()
                .map(EvalInt::Signed),
            "%" => (y != 0)
                .then(|| x.checked_rem(y))
                .flatten()
                .map(EvalInt::Signed),
            _ => None,
        };
    }
    let (x, y) = (a.as_u128()?, b.as_u128()?);
    let out = match op {
        "|" => x | y,
        "^" => x ^ y,
        "&" => x & y,
        "<<" => x.checked_shl(u32::try_from(y).ok()?)?,
        ">>" => x.checked_shr(u32::try_from(y).ok()?)?,
        "+" => x.checked_add(y)?,
        "-" => x.checked_sub(y)?,
        "*" => x.checked_mul(y)?,
        "/" => (y != 0).then(|| x / y)?,
        "%" => (y != 0).then(|| x % y)?,
        _ => return None,
    };
    Some(EvalInt::from_u128(out))
}

fn split_binop<'a>(s: &'a str, ops: &[&'static str]) -> Option<(&'a str, &'static str, &'a str)> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        if bytes[i] == b'\'' && (i == 0 || bytes[i - 1] != b'\\') {
            in_single = !in_single;
            continue;
        }
        if in_single {
            continue;
        }
        match bytes[i] {
            b')' => depth += 1,
            b'(' => depth = depth.saturating_sub(1),
            _ if depth == 0 => {
                for &op in ops {
                    let len = op.len();
                    if i + 1 >= len && &bytes[i + 1 - len..=i] == op.as_bytes() {
                        let start = i + 1 - len;
                        let lhs = s[..start].trim();
                        let rhs = s[i + 1..].trim();
                        if lhs.is_empty() || rhs.is_empty() {
                            continue;
                        }
                        if matches!(op, "+" | "-")
                            && lhs.bytes().last().is_some_and(|c| {
                                matches!(
                                    c,
                                    b'+' | b'-'
                                        | b'*'
                                        | b'/'
                                        | b'%'
                                        | b'|'
                                        | b'&'
                                        | b'^'
                                        | b'<'
                                        | b'>'
                                )
                            })
                        {
                            continue;
                        }
                        return Some((lhs, op, rhs));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_char_literal(raw: &str) -> Option<EvalInt> {
    let s = raw.trim();
    let inner = s
        .strip_prefix("b'")
        .or_else(|| s.strip_prefix('\''))?
        .strip_suffix('\'')?;
    if inner.is_empty() {
        return None;
    }
    let ch = if let Some(esc) = inner.strip_prefix('\\') {
        match esc {
            "n" => '\n',
            "r" => '\r',
            "t" => '\t',
            "0" => '\0',
            "\\" => '\\',
            "'" => '\'',
            "\"" => '"',
            hex if hex.starts_with('x') && hex.len() == 3 => {
                u8::from_str_radix(&hex[1..], 16).ok()? as char
            }
            _ => return None,
        }
    } else {
        let mut chars = inner.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        c
    };
    Some(EvalInt::Signed(ch as u32 as i128))
}

fn parse_int_literal(raw: &str, c_octal: bool) -> Option<EvalInt> {
    let mut s = raw.trim().replace('_', "");
    let mut stripped = false;
    for suffix in [
        "usize", "isize", "u128", "i128", "u64", "i64", "u32", "i32", "u16", "i16", "u8", "i8",
    ] {
        if let Some(rest) = s.strip_suffix(suffix) {
            if !rest.is_empty() {
                s = rest.to_string();
                stripped = true;
                break;
            }
        }
    }
    if !stripped {
        let lower = s.to_ascii_lowercase();
        for suffix in ["ull", "llu", "ul", "lu", "ll", "u", "l"] {
            if lower.ends_with(suffix) && s.len() > suffix.len() {
                s.truncate(s.len() - suffix.len());
                break;
            }
        }
    }
    let (digits, radix) = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (hex, 16)
    } else if let Some(bin) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        (bin, 2)
    } else if let Some(oct) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        (oct, 8)
    } else if c_octal
        && s.len() > 1
        && s.starts_with('0')
        && s.bytes().all(|b| (b'0'..=b'7').contains(&b))
    {
        (&s[1..], 8)
    } else {
        (s.as_str(), 10)
    };
    if let Ok(v) = i128::from_str_radix(digits, radix) {
        return Some(EvalInt::Signed(v));
    }
    u128::from_str_radix(digits, radix)
        .ok()
        .map(EvalInt::from_u128)
}
