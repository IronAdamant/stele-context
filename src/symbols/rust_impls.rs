//! Rust-native `impl Trait for Type` vs inherent `impl Type` extraction and
//! per-item kind enrichment (`fn`, `struct`, `enum`, `trait`, `type`, `union`,
//! `const`, `static`, `mod`, `macro`, `field`).
//!
//! Operates strictly on comment-and-string-stripped Rust tokens so comments
//! and string/raw-string literals never emit impl blocks or definitions.

use super::rust_precision::analyze_file;
use super::Hit;
use std::collections::HashSet;

/// Extract Rust `trait_impl` (`impl Trait for Type`), `inherent_impl`
/// (`impl Type`), and precise definition `item_kind` tags from
/// comment-and-string-stripped Rust code, enriching `hits` in place.
pub fn enrich_rust_hits(content: &str, hits: &mut Vec<Hit>) {
    let stripped: String = super::rust_refs::strip(content).into_iter().collect();
    let analysis = analyze_file(content);
    let tokens = lex_simple(&stripped);

    let mut def_item_kinds: Vec<(String, u32, &str)> = Vec::new();
    let mut impl_hits: Vec<Hit> = Vec::new();
    let mut seen_impl: HashSet<(String, u32, &str)> = HashSet::new();

    for idx in 0..tokens.len() {
        let tok = &tokens[idx];
        if !tok.ident {
            continue;
        }
        match tok.text {
            "fn" | "struct" | "enum" | "trait" | "union" | "type" | "mod" => {
                if let Some(next) = tokens.get(idx + 1).filter(|t| t.ident) {
                    def_item_kinds.push((next.text.to_string(), next.line, tok.text));
                }
            }
            "const" | "static" => {
                let name_tok = match tokens.get(idx + 1) {
                    Some(t) if t.ident && t.text == "mut" => tokens.get(idx + 2),
                    other => other,
                };
                if let Some(name) = name_tok.filter(|t| t.ident) {
                    def_item_kinds.push((name.text.to_string(), name.line, tok.text));
                }
            }
            "macro_rules" if tokens.get(idx + 1).is_some_and(|t| t.text == "!") => {
                if let Some(name) = tokens.get(idx + 2).filter(|t| t.ident) {
                    def_item_kinds.push((name.text.to_string(), name.line, "macro"));
                }
            }
            "impl" => {
                if let Some(info) = parse_impl_block(&tokens, idx) {
                    let (kind, container) = match info.trait_name {
                        Some(ref tr) => ("trait_impl", format!("{tr} for {}", info.target_type)),
                        None => ("inherent_impl", info.target_type.clone()),
                    };
                    if seen_impl.insert((info.target_type.clone(), tok.line, kind)) {
                        let meta = analysis.at(tok.line);
                        impl_hits.push(Hit {
                            name: info.target_type.clone(),
                            kind: kind.to_string(),
                            role: "reference".to_string(),
                            line: tok.line,
                            container: Some(container.clone()),
                            item_kind: Some(kind.to_string()),
                            cfg_test: meta.cfg_test,
                            cfg_gates: meta.cfg_gates,
                        });
                    }
                    if let Some(tr) = info.trait_name {
                        if seen_impl.insert((tr.clone(), tok.line, "trait_impl")) {
                            let meta = analysis.at(tok.line);
                            impl_hits.push(Hit {
                                name: tr,
                                kind: "trait_impl".to_string(),
                                role: "reference".to_string(),
                                line: tok.line,
                                container: Some(container),
                                item_kind: Some("trait_impl".to_string()),
                                cfg_test: meta.cfg_test,
                                cfg_gates: meta.cfg_gates,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }

    for hit in hits.iter_mut() {
        let meta = analysis.at(hit.line);
        hit.cfg_test = meta.cfg_test;
        hit.cfg_gates = meta.cfg_gates;
        if hit.role == "definition" && hit.item_kind.is_none() {
            if let Some((_, _, ik)) = def_item_kinds
                .iter()
                .find(|(n, l, _)| *n == hit.name && *l == hit.line)
            {
                hit.item_kind = Some((*ik).to_string());
            } else if hit.kind == "field" {
                hit.item_kind = Some("field".to_string());
            }
        }
    }

    for imp in impl_hits {
        if let Some(existing) = hits
            .iter_mut()
            .find(|h| h.role == "reference" && h.name == imp.name && h.line == imp.line)
        {
            existing.kind = imp.kind;
            existing.container = imp.container;
            existing.item_kind = imp.item_kind;
        } else {
            hits.push(imp);
        }
    }
}

struct ImplInfo {
    trait_name: Option<String>,
    target_type: String,
}

fn parse_impl_block(tokens: &[SimpleTok<'_>], idx: usize) -> Option<ImplInfo> {
    if let Some(before) = idx.checked_sub(1) {
        if !matches!(
            tokens[before].text,
            "}" | ";" | "]" | "{" | "unsafe" | "default"
        ) {
            return None;
        }
    }
    let mut angle = 0i32;
    let mut open = None;
    for at in idx + 1..tokens.len() {
        match tokens[at].text {
            "<" => angle += 1,
            ">" if tokens.get(at.saturating_sub(1)).map(|t| t.text) != Some("-") => angle -= 1,
            "{" if angle <= 0 => {
                open = Some(at);
                break;
            }
            ";" if angle <= 0 => return None,
            _ => {}
        }
    }
    let open = open?;
    let mut cur = idx + 1;
    if tokens.get(cur).is_some_and(|t| t.text == "<") {
        let mut g = 0i32;
        while cur < open {
            match tokens[cur].text {
                "<" => g += 1,
                ">" => {
                    g -= 1;
                    if g == 0 {
                        cur += 1;
                        break;
                    }
                }
                _ => {}
            }
            cur += 1;
        }
    }
    let mut for_pos = None;
    let mut end = open;
    let mut depth = 0i32;
    for at in cur..open {
        match tokens[at].text {
            "<" | "(" | "[" => depth += 1,
            ">" | ")" | "]" if tokens.get(at.saturating_sub(1)).map(|t| t.text) != Some("-") => {
                depth -= 1
            }
            "for" if depth <= 0 => for_pos = Some(at),
            "where" if depth <= 0 => {
                end = at;
                break;
            }
            _ => {}
        }
    }
    match for_pos {
        Some(fp) => {
            let trait_name = last_type_ident(&tokens[cur..fp])?;
            let target_type = last_type_ident(&tokens[fp + 1..end])?;
            Some(ImplInfo {
                trait_name: Some(trait_name),
                target_type,
            })
        }
        None => {
            let target_type = last_type_ident(&tokens[cur..end])?;
            Some(ImplInfo {
                trait_name: None,
                target_type,
            })
        }
    }
}

fn last_type_ident(slice: &[SimpleTok<'_>]) -> Option<String> {
    let mut depth = 0i32;
    let mut best = None;
    for tok in slice {
        match tok.text {
            "<" | "(" | "[" => depth += 1,
            ">" | ")" | "]" => depth -= 1,
            _ if depth <= 0
                && tok.ident
                && !matches!(
                    tok.text,
                    "dyn" | "mut" | "const" | "crate" | "super" | "self"
                ) =>
            {
                best = Some(tok.text.to_string());
            }
            _ => {}
        }
    }
    best
}

struct SimpleTok<'a> {
    text: &'a str,
    ident: bool,
    line: u32,
}

fn lex_simple(code: &str) -> Vec<SimpleTok<'_>> {
    let chars: Vec<(usize, char)> = code.char_indices().collect();
    let byte = |at: usize| chars.get(at).map(|(o, _)| *o).unwrap_or(code.len());
    let mut out = Vec::new();
    let mut line = 1u32;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i].1;
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].1.is_alphanumeric() || chars[i].1 == '_') {
                i += 1;
            }
            let text = &code[byte(start)..byte(i)];
            if text == "r" && chars.get(i).map(|(_, c)| *c) == Some('#') {
                i += 1;
                continue;
            }
            out.push(SimpleTok {
                text,
                ident: true,
                line,
            });
            continue;
        }
        out.push(SimpleTok {
            text: &code[byte(i)..byte(i + 1)],
            ident: false,
            line,
        });
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_strings_do_not_produce_impl_hits() {
        let src = r#"
// #[cfg(test)]
// pub fn commented_fn() {}
/* impl FakeTrait for FakeType {} */
pub const S: &str = "pub struct InString {}";
pub struct RealType;
impl RealType {
    pub fn method(&self) {}
}
impl Display for RealType {
    fn fmt(&self) {}
}
"#;
        let mut hits = Vec::new();
        enrich_rust_hits(src, &mut hits);
        assert!(hits
            .iter()
            .any(|h| h.name == "RealType" && h.kind == "inherent_impl"));
        assert!(hits
            .iter()
            .any(|h| h.name == "RealType" && h.kind == "trait_impl"));
        assert!(hits
            .iter()
            .any(|h| h.name == "Display" && h.kind == "trait_impl"));
        assert!(hits
            .iter()
            .all(|h| h.name != "FakeType" && h.name != "FakeTrait"));
        assert!(hits
            .iter()
            .all(|h| h.name != "InString" && h.name != "commented_fn"));
    }
}
