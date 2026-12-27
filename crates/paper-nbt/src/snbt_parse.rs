//! Reading stringified NBT: compounds, lists, typed arrays, quoted and bare strings,
//! numbers with their type suffixes and `true`/`false`. Vanilla's later additions
//! (`bool()`, `uuid()`, hex literals) are not read.

use crate::{Compound, Tag, MAX_DEPTH};

/// Parses one SNBT value; `None` if the text is not one.
pub fn parse_snbt(text: &str) -> Option<Tag> {
    let mut p = Parser { chars: text.chars().collect(), at: 0 };
    let tag = p.value(0)?;
    p.space();
    (p.at == p.chars.len()).then_some(tag)
}

struct Parser {
    chars: Vec<char>,
    at: usize,
}

impl Parser {
    fn space(&mut self) {
        while self.chars.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.space();
        self.chars.get(self.at).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.at += 1;
        }
        found
    }

    fn value(&mut self, depth: usize) -> Option<Tag> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            '{' => self.compound(depth),
            '[' => self.list(depth),
            '"' | '\'' => Some(Tag::String(self.quoted()?)),
            _ => {
                let word = self.bare()?;
                Some(scalar(&word))
            }
        }
    }

    fn compound(&mut self, depth: usize) -> Option<Tag> {
        self.at += 1;
        let mut out = Compound::new();
        while !self.eat('}') {
            let key = match self.peek()? {
                '"' | '\'' => self.quoted()?,
                _ => self.bare()?,
            };
            if !self.eat(':') {
                return None;
            }
            let value = self.value(depth + 1)?;
            out.insert(key, value);
            if !self.eat(',') {
                return self.eat('}').then_some(Tag::Compound(out));
            }
        }
        Some(Tag::Compound(out))
    }

    fn list(&mut self, depth: usize) -> Option<Tag> {
        self.at += 1;
        let array = match (self.chars.get(self.at), self.chars.get(self.at + 1)) {
            (Some(&c @ ('B' | 'I' | 'L')), Some(';')) => {
                self.at += 2;
                Some(c)
            }
            _ => None,
        };
        let mut items = Vec::new();
        while !self.eat(']') {
            items.push(self.value(depth + 1)?);
            if !self.eat(',') {
                if !self.eat(']') {
                    return None;
                }
                break;
            }
        }
        let number = |t: &Tag| match t {
            Tag::Byte(v) => Some(*v as i64),
            Tag::Short(v) => Some(*v as i64),
            Tag::Int(v) => Some(*v as i64),
            Tag::Long(v) => Some(*v),
            _ => None,
        };
        Some(match array {
            Some('B') => Tag::ByteArray(items.iter().map(|t| number(t).map(|v| v as u8)).collect::<Option<_>>()?),
            Some('I') => Tag::IntArray(items.iter().map(|t| number(t).map(|v| v as i32)).collect::<Option<_>>()?),
            Some(_) => Tag::LongArray(items.iter().map(number).collect::<Option<_>>()?),
            None => Tag::List(items),
        })
    }

    fn quoted(&mut self) -> Option<String> {
        let quote = *self.chars.get(self.at)?;
        self.at += 1;
        let mut out = String::new();
        loop {
            let c = *self.chars.get(self.at)?;
            self.at += 1;
            if c == quote {
                return Some(out);
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            let escaped = *self.chars.get(self.at)?;
            self.at += 1;
            out.push(match escaped {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                other => other,
            });
        }
    }

    fn bare(&mut self) -> Option<String> {
        self.space();
        let start = self.at;
        while self.chars.get(self.at).is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')) {
            self.at += 1;
        }
        (self.at > start).then(|| self.chars[start..self.at].iter().collect())
    }
}

/// A bare word: a number if it looks like one, `true`/`false` as bytes, else a string.
fn scalar(word: &str) -> Tag {
    match word {
        "true" => return Tag::Byte(1),
        "false" => return Tag::Byte(0),
        _ => {}
    }
    let numeric = word.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'));
    if numeric {
        let (body, suffix) = match word.char_indices().last() {
            Some((i, c)) if c.is_ascii_alphabetic() => (&word[..i], Some(c.to_ascii_lowercase())),
            _ => (word, None),
        };
        let parsed = match suffix {
            Some('b') => body.parse().ok().map(Tag::Byte),
            Some('s') => body.parse().ok().map(Tag::Short),
            Some('l') => body.parse().ok().map(Tag::Long),
            Some('f') => body.parse().ok().map(Tag::Float),
            Some('d') => body.parse().ok().map(Tag::Double),
            Some(_) => None,
            None if body.contains(['.', 'e', 'E']) => body.parse().ok().map(Tag::Double),
            None => body.parse().ok().map(Tag::Int),
        };
        if let Some(tag) = parsed {
            return tag;
        }
    }
    Tag::String(word.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_is_written() {
        let text = r#"{a:1,b:2b,c:"x \"y\"",d:[1.5f,2f],e:{f:[I;1,2]},g:-3L,h:word}"#;
        let tag = parse_snbt(text).unwrap();
        assert_eq!(parse_snbt(&tag.to_string()), Some(tag.clone()));
        assert_eq!(tag.as_compound().unwrap().get("b"), Some(&Tag::Byte(2)));
        assert_eq!(parse_snbt("{a:}"), None);
        assert_eq!(parse_snbt("{a:1} x"), None);
    }
}
