//! Python-compatible regular expressions for the patterns Stele already uses.
//!
//! The matcher is leftmost-first with greedy quantifiers, Unicode `\w` / `\s`,
//! and the lookaround those patterns contain. User-facing search rejects
//! lookaround and backreferences with a structured error; chunk and symbol
//! patterns are trusted and may use the features they were written with.

mod eval;

pub use eval::find_at;

/// Maximum group/expression nesting depth allowed while parsing a regex pattern.
const MAX_REGEX_DEPTH: usize = 64;

#[derive(Clone, Debug)]
pub(super) enum Node {
    Empty,
    Lit(char),
    Any,
    Class {
        negated: bool,
        parts: Vec<ClassPart>,
    },
    Word,
    NotWord,
    Space,
    NotSpace,
    Digit,
    NotDigit,
    Bound,
    NotBound,
    Start,
    End,
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        inner: Box<Node>,
        min: u32,
        max: Option<u32>,
    },
    Group {
        index: usize,
        inner: Box<Node>,
    },
    Look {
        behind: bool,
        negative: bool,
        inner: Box<Node>,
    },
}

#[derive(Clone, Debug)]
pub(super) enum ClassPart {
    Char(char),
    Range(char, char),
    Word,
    Space,
    Digit,
}

#[derive(Clone, Debug)]
pub struct Regex {
    pub(super) root: Node,
    pub(super) groups: usize,
    lookaround: bool,
    backref: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    pub groups: Vec<Option<(usize, usize)>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexError {
    pub code: &'static str,
    pub message: String,
}

impl Regex {
    pub fn compile(pattern: &str) -> Result<Regex, RegexError> {
        let mut parser = Parser {
            chars: pattern.chars().collect(),
            index: 0,
            groups: 0,
            depth: 0,
            lookaround: false,
            backref: false,
        };
        let root = parser.alt()?;
        if parser.index != parser.chars.len() {
            return Err(parser.error("unparsed trailing pattern"));
        }
        Ok(Regex {
            root,
            groups: parser.groups,
            lookaround: parser.lookaround,
            backref: parser.backref,
        })
    }

    /// Linear-time subset. Lookaround and backreferences are rejected.
    pub fn compile_linear(pattern: &str) -> Result<Regex, RegexError> {
        let regex = Regex::compile(pattern)?;
        if regex.backref {
            return Err(RegexError {
                code: "regex_backreference",
                message: "backreferences are not supported".to_string(),
            });
        }
        if regex.lookaround {
            return Err(RegexError {
                code: "regex_lookaround",
                message: "lookahead and lookbehind are not supported".to_string(),
            });
        }
        Ok(regex)
    }

    pub fn find_iter(&self, text: &str) -> Vec<Match> {
        self.find_iter_bt(text)
    }

    pub fn search(&self, text: &str) -> Option<Match> {
        self.find_iter(text).into_iter().next()
    }

    pub fn find_iter_bt(&self, text: &str) -> Vec<Match> {
        let chars: Vec<char> = text.chars().collect();
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos <= chars.len() {
            if let Some(found) = eval::find_at_chars(self, &chars, pos) {
                let end = found.end;
                out.push(found);
                pos = if end == pos { pos + 1 } else { end };
            } else {
                pos += 1;
            }
        }
        out
    }
}

struct Parser {
    chars: Vec<char>,
    index: usize,
    groups: usize,
    depth: usize,
    lookaround: bool,
    backref: bool,
}

impl Parser {
    fn error(&self, message: &str) -> RegexError {
        RegexError {
            code: "regex_syntax",
            message: format!("{message} at {}", self.index),
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.index).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.index += 1;
        Some(ch)
    }

    fn alt(&mut self) -> Result<Node, RegexError> {
        let mut arms = vec![self.concat()?];
        while self.peek() == Some('|') {
            self.bump();
            arms.push(self.concat()?);
        }
        Ok(if arms.len() == 1 {
            arms.pop().unwrap()
        } else {
            Node::Alt(arms)
        })
    }

    fn concat(&mut self) -> Result<Node, RegexError> {
        let mut parts = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            parts.push(self.piece()?);
        }
        Ok(if parts.is_empty() {
            Node::Empty
        } else if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            Node::Concat(parts)
        })
    }

    fn piece(&mut self) -> Result<Node, RegexError> {
        let atom = self.atom()?;
        let (min, max) = match self.peek() {
            Some('*') => {
                self.bump();
                (0, None)
            }
            Some('+') => {
                self.bump();
                (1, None)
            }
            Some('?') => {
                self.bump();
                (0, Some(1))
            }
            Some('{') => self.brace()?,
            _ => return Ok(atom),
        };
        if self.peek() == Some('?') {
            self.bump();
        }
        Ok(Node::Repeat {
            inner: Box::new(atom),
            min,
            max,
        })
    }

    fn brace(&mut self) -> Result<(u32, Option<u32>), RegexError> {
        self.bump();
        let min = self.number()?;
        let max = if self.peek() == Some(',') {
            self.bump();
            if self.peek() == Some('}') {
                None
            } else {
                Some(self.number()?)
            }
        } else {
            Some(min)
        };
        if self.bump() != Some('}') {
            return Err(self.error("expected '}'"));
        }
        Ok((min, max))
    }

    fn number(&mut self) -> Result<u32, RegexError> {
        let start = self.index;
        while matches!(self.peek(), Some('0'..='9')) {
            self.bump();
        }
        if start == self.index {
            return Err(self.error("expected a number"));
        }
        let text: String = self.chars[start..self.index].iter().collect();
        text.parse::<u32>()
            .map_err(|_| self.error("number out of range"))
    }

    fn atom(&mut self) -> Result<Node, RegexError> {
        match self.bump() {
            Some('.') => Ok(Node::Any),
            Some('^') => Ok(Node::Start),
            Some('$') => Ok(Node::End),
            Some('[') => self.class(),
            Some('(') => self.group(),
            Some('\\') => self.escape(false),
            Some(ch) if ")*+?|{}".contains(ch) => Err(self.error("unexpected metacharacter")),
            Some(ch) => Ok(Node::Lit(ch)),
            None => Err(self.error("unexpected end")),
        }
    }

    fn group(&mut self) -> Result<Node, RegexError> {
        if self.depth >= MAX_REGEX_DEPTH {
            return Err(self.error("maximum regex nesting depth exceeded"));
        }
        self.depth += 1;
        let res = self.group_inner();
        self.depth -= 1;
        res
    }

    fn group_inner(&mut self) -> Result<Node, RegexError> {
        if self.peek() == Some('?') {
            self.bump();
            return self.extension();
        }
        self.groups += 1;
        let index = self.groups;
        let inner = self.alt()?;
        if self.bump() != Some(')') {
            return Err(self.error("unclosed group"));
        }
        Ok(Node::Group {
            index,
            inner: Box::new(inner),
        })
    }

    fn extension(&mut self) -> Result<Node, RegexError> {
        match self.bump() {
            Some(':') => {
                let inner = self.alt()?;
                if self.bump() != Some(')') {
                    return Err(self.error("unclosed group"));
                }
                Ok(inner)
            }
            Some('=') => self.look(false, false),
            Some('!') => self.look(false, true),
            Some('<') => match self.bump() {
                Some('=') => self.look(true, false),
                Some('!') => self.look(true, true),
                _ => Err(self.error("unsupported group extension")),
            },
            Some(ch) => {
                self.backref = true;
                Err(RegexError {
                    code: "regex_syntax",
                    message: format!("unsupported group extension '?{ch}'"),
                })
            }
            None => Err(self.error("unclosed group")),
        }
    }

    fn look(&mut self, behind: bool, negative: bool) -> Result<Node, RegexError> {
        self.lookaround = true;
        let inner = self.alt()?;
        if self.bump() != Some(')') {
            return Err(self.error("unclosed lookaround"));
        }
        Ok(Node::Look {
            behind,
            negative,
            inner: Box::new(inner),
        })
    }

    fn class(&mut self) -> Result<Node, RegexError> {
        let negated = self.peek() == Some('^');
        if negated {
            self.bump();
        }
        let mut parts = Vec::new();
        while self.peek().is_some() && self.peek() != Some(']') {
            if self.peek() == Some('\\') {
                self.bump();
                match self.bump() {
                    Some('w') => parts.push(ClassPart::Word),
                    Some('d') => parts.push(ClassPart::Digit),
                    Some('s') => parts.push(ClassPart::Space),
                    Some('n') => parts.push(ClassPart::Char('\n')),
                    Some('t') => parts.push(ClassPart::Char('\t')),
                    Some('r') => parts.push(ClassPart::Char('\r')),
                    Some(ch) => parts.push(ClassPart::Char(ch)),
                    None => return Err(self.error("bad class escape")),
                }
            } else {
                let ch = self.bump().unwrap();
                if self.peek() == Some('-') && self.chars.get(self.index + 1).copied() != Some(']')
                {
                    self.bump();
                    let end = self.bump().ok_or_else(|| self.error("bad range"))?;
                    parts.push(ClassPart::Range(ch, end));
                } else {
                    parts.push(ClassPart::Char(ch));
                }
            }
        }
        if self.bump() != Some(']') {
            return Err(self.error("unclosed class"));
        }
        Ok(Node::Class { negated, parts })
    }

    fn escape(&mut self, _in_class: bool) -> Result<Node, RegexError> {
        match self.bump() {
            Some('n') => Ok(Node::Lit('\n')),
            Some('t') => Ok(Node::Lit('\t')),
            Some('r') => Ok(Node::Lit('\r')),
            Some('w') => Ok(Node::Word),
            Some('W') => Ok(Node::NotWord),
            Some('s') => Ok(Node::Space),
            Some('S') => Ok(Node::NotSpace),
            Some('d') => Ok(Node::Digit),
            Some('D') => Ok(Node::NotDigit),
            Some('b') => Ok(Node::Bound),
            Some('B') => Ok(Node::NotBound),
            Some(ch) if ch.is_ascii_digit() => {
                self.backref = true;
                Err(RegexError {
                    code: "regex_backreference",
                    message: format!("backreference \\{ch} is not supported"),
                })
            }
            Some(ch) => Ok(Node::Lit(ch)),
            None => Err(self.error("trailing escape")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternation_and_anchors_match_python_finditer() {
        let regex = Regex::compile(r"(?:^|\n)(?:pub\s+)?(?:async\s+)?fn\s+\w+").unwrap();
        let text = "fn alpha() {}\npub async fn beta() {}";
        let hits = regex.find_iter_bt(text);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].start, 0);
        assert_eq!(&text[hits[1].start..hits[1].end], "\npub async fn beta");
    }

    #[test]
    fn negative_lookahead_skips_return() {
        let regex = Regex::compile(r"(?!(?:return|if)[ \t])[A-Za-z_]\w*").unwrap();
        let hits = regex.find_iter_bt("return Compute");
        let words: Vec<_> = hits
            .iter()
            .map(|hit| "return Compute"[hit.start..hit.end].to_string())
            .collect();
        assert!(words.contains(&"Compute".to_string()));
        assert!(!words.contains(&"return".to_string()));
    }

    #[test]
    fn linear_compile_rejects_lookaround() {
        let error = Regex::compile_linear(r"(?!x)y").unwrap_err();
        assert_eq!(error.code, "regex_lookaround");
    }

    #[test]
    fn deep_group_nesting_rejected_without_stack_overflow() {
        let pat = format!("{}a{}", "(".repeat(20_000), ")".repeat(20_000));
        let err = Regex::compile_linear(&pat).unwrap_err();
        assert_eq!(err.code, "regex_syntax");
        assert!(err.message.contains("depth"), "{}", err.message);
    }
}
