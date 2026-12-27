//! CSS Syntax Level 3 tokenizer, producing a tree of component values.
//!
//! The tokenizer is deliberately forgiving: malformed input never fails, it
//! degrades to delimiter tokens that later stages reject declaration by
//! declaration, which is the error-recovery model the CSS specification asks for.

/// A component value: a preserved token, a function, or a bracketed block.
#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    /// Function name (lowercased) and its arguments.
    Function(String, Vec<Tok>),
    /// At-keyword, lowercased, without the `@`.
    AtKeyword(String),
    /// `#` followed by a name: an id selector or a hex color.
    Hash(String),
    Str(String),
    Url(String),
    Number(f32),
    Percentage(f32),
    /// Value and lowercased unit.
    Dimension(f32, String),
    Whitespace,
    Colon,
    Semicolon,
    Comma,
    Delim(char),
    /// A `{}`, `[]` or `()` block, identified by its opening character.
    Block(char, Vec<Tok>),
}

impl Tok {
    pub fn is_ident(&self, name: &str) -> bool {
        matches!(self, Tok::Ident(s) if s.eq_ignore_ascii_case(name))
    }

    pub fn as_ident(&self) -> Option<&str> {
        match self {
            Tok::Ident(s) => Some(s),
            _ => None,
        }
    }
}

/// Tokenizes `input` and nests blocks and functions.
pub fn parse(input: &str) -> Vec<Tok> {
    let mut lexer = Lexer {
        chars: input.chars().collect(),
        pos: 0,
    };
    lexer.consume_list(None)
}

/// Removes leading and trailing whitespace tokens.
pub fn trim(tokens: &[Tok]) -> &[Tok] {
    let start = tokens
        .iter()
        .position(|t| *t != Tok::Whitespace)
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|t| *t != Tok::Whitespace)
        .map_or(start, |i| i + 1);
    &tokens[start..end]
}

/// Splits on top-level commas, trimming each part.
pub fn split_commas(tokens: &[Tok]) -> Vec<&[Tok]> {
    tokens.split(|t| *t == Tok::Comma).map(trim).collect()
}

/// Serializes tokens back to CSS text. Used for diagnostics only.
pub fn to_css(tokens: &[Tok]) -> String {
    let mut out = String::new();
    for tok in tokens {
        match tok {
            Tok::Ident(s) => out.push_str(s),
            Tok::Function(name, args) => {
                out.push_str(name);
                out.push('(');
                out.push_str(&to_css(args));
                out.push(')');
            }
            Tok::AtKeyword(s) => {
                out.push('@');
                out.push_str(s);
            }
            Tok::Hash(s) => {
                out.push('#');
                out.push_str(s);
            }
            Tok::Str(s) => {
                out.push('"');
                out.push_str(s);
                out.push('"');
            }
            Tok::Url(s) => {
                out.push_str("url(");
                out.push_str(s);
                out.push(')');
            }
            Tok::Number(n) => out.push_str(&n.to_string()),
            Tok::Percentage(n) => {
                out.push_str(&n.to_string());
                out.push('%');
            }
            Tok::Dimension(n, unit) => {
                out.push_str(&n.to_string());
                out.push_str(unit);
            }
            Tok::Whitespace => out.push(' '),
            Tok::Colon => out.push(':'),
            Tok::Semicolon => out.push(';'),
            Tok::Comma => out.push(','),
            Tok::Delim(c) => out.push(*c),
            Tok::Block(open, inner) => {
                let close = match open {
                    '{' => '}',
                    '[' => ']',
                    _ => ')',
                };
                out.push(*open);
                out.push_str(&to_css(inner));
                out.push(close);
            }
        }
    }
    out
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_name_char(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-'
}

impl Lexer {
    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    /// Consumes component values until `closing` (or end of input).
    fn consume_list(&mut self, closing: Option<char>) -> Vec<Tok> {
        let mut out = Vec::new();
        while let Some(c) = self.peek(0) {
            if Some(c) == closing {
                self.pos += 1;
                break;
            }
            match c {
                '/' if self.peek(1) == Some('*') => self.skip_comment(),
                c if c.is_whitespace() => {
                    while self.peek(0).is_some_and(char::is_whitespace) {
                        self.pos += 1;
                    }
                    // Comments can leave two runs side by side: keep one token.
                    if out.last() != Some(&Tok::Whitespace) {
                        out.push(Tok::Whitespace);
                    }
                }
                '"' | '\'' => {
                    self.pos += 1;
                    out.push(Tok::Str(self.consume_string(c)));
                }
                '{' | '[' | '(' => {
                    self.pos += 1;
                    let close = match c {
                        '{' => '}',
                        '[' => ']',
                        _ => ')',
                    };
                    out.push(Tok::Block(c, self.consume_list(Some(close))));
                }
                // A stray closer: skip it rather than ending an outer block early.
                '}' | ']' | ')' => self.pos += 1,
                ':' => {
                    self.pos += 1;
                    out.push(Tok::Colon);
                }
                ';' => {
                    self.pos += 1;
                    out.push(Tok::Semicolon);
                }
                ',' => {
                    self.pos += 1;
                    out.push(Tok::Comma);
                }
                '#' if self.peek(1).is_some_and(|n| is_name_char(n) || n == '\\') => {
                    self.pos += 1;
                    out.push(Tok::Hash(self.consume_name()));
                }
                '@' if self.starts_identifier(1) => {
                    self.pos += 1;
                    out.push(Tok::AtKeyword(self.consume_name().to_ascii_lowercase()));
                }
                '<' if self.lookahead("<!--") => self.pos += 4,
                '-' if self.lookahead("-->") => self.pos += 3,
                c if self.starts_number() => {
                    let _ = c;
                    out.push(self.consume_numeric());
                }
                _ if self.starts_identifier(0) => out.push(self.consume_ident_like()),
                _ => {
                    self.pos += 1;
                    out.push(Tok::Delim(c));
                }
            }
        }
        out
    }

    fn lookahead(&self, text: &str) -> bool {
        text.chars()
            .enumerate()
            .all(|(i, c)| self.peek(i) == Some(c))
    }

    fn skip_comment(&mut self) {
        self.pos += 2;
        while self.pos < self.chars.len() {
            if self.lookahead("*/") {
                self.pos += 2;
                return;
            }
            self.pos += 1;
        }
    }

    fn starts_identifier(&self, offset: usize) -> bool {
        match self.peek(offset) {
            Some('-') => match self.peek(offset + 1) {
                Some(c) => is_name_start(c) || c == '-' || c == '\\',
                None => false,
            },
            Some('\\') => self.peek(offset + 1).is_some_and(|c| c != '\n'),
            Some(c) => is_name_start(c),
            None => false,
        }
    }

    fn starts_number(&self) -> bool {
        match self.peek(0) {
            Some('+') | Some('-') => match self.peek(1) {
                Some(c) if c.is_ascii_digit() => true,
                Some('.') => self.peek(2).is_some_and(|c| c.is_ascii_digit()),
                _ => false,
            },
            Some('.') => self.peek(1).is_some_and(|c| c.is_ascii_digit()),
            Some(c) => c.is_ascii_digit(),
            None => false,
        }
    }

    fn consume_escape(&mut self) -> char {
        // Called with `pos` just after the backslash.
        let mut hex = String::new();
        while hex.len() < 6 && self.peek(0).is_some_and(|c| c.is_ascii_hexdigit()) {
            hex.push(self.chars[self.pos]);
            self.pos += 1;
        }
        if hex.is_empty() {
            let c = self.peek(0).unwrap_or('\u{fffd}');
            self.pos += 1;
            return c;
        }
        if self.peek(0).is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
        u32::from_str_radix(&hex, 16)
            .ok()
            .and_then(char::from_u32)
            .filter(|c| *c != '\0')
            .unwrap_or('\u{fffd}')
    }

    fn consume_name(&mut self) -> String {
        let mut name = String::new();
        while let Some(c) = self.peek(0) {
            if is_name_char(c) {
                name.push(c);
                self.pos += 1;
            } else if c == '\\' && self.peek(1).is_some_and(|n| n != '\n') {
                self.pos += 1;
                name.push(self.consume_escape());
            } else {
                break;
            }
        }
        name
    }

    fn consume_string(&mut self, quote: char) -> String {
        let mut value = String::new();
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            match c {
                c if c == quote => break,
                // An unescaped newline ends a (bad) string.
                '\n' => break,
                '\\' => match self.peek(0) {
                    Some('\n') => self.pos += 1,
                    Some(_) => value.push(self.consume_escape()),
                    None => {}
                },
                c => value.push(c),
            }
        }
        value
    }

    fn consume_numeric(&mut self) -> Tok {
        let start = self.pos;
        if matches!(self.peek(0), Some('+') | Some('-')) {
            self.pos += 1;
        }
        while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek(0) == Some('.') && self.peek(1).is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
            while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(0), Some('e') | Some('E')) {
            let sign = usize::from(matches!(self.peek(1), Some('+') | Some('-')));
            if self.peek(1 + sign).is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1 + sign;
                while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let value = text.parse::<f32>().unwrap_or(0.0);
        if self.peek(0) == Some('%') {
            self.pos += 1;
            Tok::Percentage(value)
        } else if self.starts_identifier(0) {
            Tok::Dimension(value, self.consume_name().to_ascii_lowercase())
        } else {
            Tok::Number(value)
        }
    }

    fn consume_ident_like(&mut self) -> Tok {
        let name = self.consume_name();
        if self.peek(0) != Some('(') {
            return Tok::Ident(name);
        }
        self.pos += 1;
        let lower = name.to_ascii_lowercase();
        if lower == "url" {
            return self.consume_url();
        }
        Tok::Function(lower, self.consume_list(Some(')')))
    }

    fn consume_url(&mut self) -> Tok {
        while self.peek(0).is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
        let value = match self.peek(0) {
            Some(q @ ('"' | '\'')) => {
                self.pos += 1;
                self.consume_string(q)
            }
            _ => {
                let mut raw = String::new();
                while let Some(c) = self.peek(0) {
                    if c == ')' || c.is_whitespace() {
                        break;
                    }
                    self.pos += 1;
                    if c == '\\' {
                        raw.push(self.consume_escape());
                    } else {
                        raw.push(c);
                    }
                }
                raw
            }
        };
        // Skip anything up to the closing parenthesis.
        while let Some(c) = self.peek(0) {
            self.pos += 1;
            if c == ')' {
                break;
            }
        }
        Tok::Url(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_declarations() {
        let toks = parse("margin:23.55mm -1em 0 50%;");
        assert_eq!(
            toks,
            vec![
                Tok::Ident("margin".into()),
                Tok::Colon,
                Tok::Dimension(23.55, "mm".into()),
                Tok::Whitespace,
                Tok::Dimension(-1.0, "em".into()),
                Tok::Whitespace,
                Tok::Number(0.0),
                Tok::Whitespace,
                Tok::Percentage(50.0),
                Tok::Semicolon,
            ]
        );
    }

    #[test]
    fn nests_blocks_and_functions() {
        let toks = parse("a{b:url( 'x y' ) c(1,2)} /* c */ @page :first{}");
        assert_eq!(toks.len(), 8);
        match &toks[1] {
            Tok::Block('{', inner) => {
                assert_eq!(inner[2], Tok::Url("x y".into()));
                assert!(
                    matches!(&inner[4], Tok::Function(name, args) if name == "c" && args.len() == 3)
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(toks[3], Tok::AtKeyword("page".into()));
    }

    #[test]
    fn handles_escapes_and_hashes() {
        assert_eq!(parse("#frais"), vec![Tok::Hash("frais".into())]);
        assert_eq!(parse("\"\\201c\""), vec![Tok::Str("\u{201c}".into())]);
        assert_eq!(
            parse("--value-size"),
            vec![Tok::Ident("--value-size".into())]
        );
        assert_eq!(parse(".5pt"), vec![Tok::Dimension(0.5, "pt".into())]);
    }
}
