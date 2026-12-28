//! SNBT as `ItemStack.serialize` writes and reads it: output as vanilla's `StringTagVisitor`
//! prints it (sorted keys, quoting and escapes), input as vanilla's `TagParser` takes it
//! (without the `bool(..)` and `uuid(..)` operations).

use anyhow::{anyhow, bail, Result};
use paper_nbt::{Compound, Tag};
use std::fmt::Write;

pub fn print(tag: &Tag) -> String {
    let mut out = String::new();
    write(&mut out, tag);
    out
}

fn quote(out: &mut String, s: &str) {
    // Vanilla takes the quote the string's first quote character is not.
    let quote = match s.chars().find(|c| matches!(c, '"' | '\'')) {
        Some('"') => '\'',
        _ => '"',
    };
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 32 => {
                let _ = write!(out, "\\x{:02X}", c as u32);
            }
            c => {
                if c == quote {
                    out.push('\\');
                }
                out.push(c);
            }
        }
    }
    out.push(quote);
}

fn key(out: &mut String, k: &str) {
    let bare = k.starts_with(|c: char| c.is_ascii_alphabetic() || c == '.' || c == '_')
        && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
        && !k.eq_ignore_ascii_case("true")
        && !k.eq_ignore_ascii_case("false");
    if bare {
        out.push_str(k);
    } else {
        quote(out, k);
    }
}

fn array<T: std::fmt::Display>(out: &mut String, prefix: &str, suffix: &str, items: impl Iterator<Item = T>) {
    out.push_str(prefix);
    for (i, item) in items.enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{item}{suffix}");
    }
    out.push(']');
}

/// Java prints floats with at least one decimal and large or tiny ones with an exponent.
fn java_float(value: f64, shortest: String) -> String {
    if value.is_finite() && value != 0.0 && !(1e-3..1e7).contains(&value.abs()) {
        let digits = format!("{:E}", shortest.parse::<f64>().unwrap_or(value));
        match digits.split_once('E') {
            Some((m, e)) if !m.contains('.') => format!("{m}.0E{e}"),
            _ => digits,
        }
    } else if value.is_nan() {
        "NaN".to_owned()
    } else if value.is_infinite() {
        if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else if shortest.contains('.') {
        shortest
    } else {
        format!("{shortest}.0")
    }
}

fn write(out: &mut String, tag: &Tag) {
    match tag {
        Tag::Byte(v) => {
            let _ = write!(out, "{v}b");
        }
        Tag::Short(v) => {
            let _ = write!(out, "{v}s");
        }
        Tag::Int(v) => {
            let _ = write!(out, "{v}");
        }
        Tag::Long(v) => {
            let _ = write!(out, "{v}L");
        }
        Tag::Float(v) => {
            out.push_str(&java_float(f64::from(*v), v.to_string()));
            out.push('f');
        }
        Tag::Double(v) => {
            out.push_str(&java_float(*v, v.to_string()));
            out.push('d');
        }
        Tag::String(s) => quote(out, s),
        Tag::ByteArray(v) => array(out, "[B;", "B", v.iter().map(|b| *b as i8)),
        Tag::IntArray(v) => array(out, "[I;", "", v.iter()),
        Tag::LongArray(v) => array(out, "[L;", "L", v.iter()),
        Tag::List(list) => {
            out.push('[');
            for (i, item) in list.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                // The wrapper NBT puts around the elements of a list of mixed types.
                match item {
                    Tag::Compound(c) if c.len() == 1 && c.get("").is_some() => write(out, c.get("").unwrap()),
                    _ => write(out, item),
                }
            }
            out.push(']');
        }
        Tag::Compound(c) => {
            let mut entries: Vec<_> = c.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            out.push('{');
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                key(out, k);
                out.push(':');
                write(out, v);
            }
            out.push('}');
        }
    }
}

const MAX_DEPTH: u32 = 512;

pub fn parse(text: &str) -> Result<Tag> {
    let mut p = Parser { rest: text, depth: 0 };
    let tag = p.value()?;
    p.space();
    if !p.rest.is_empty() {
        bail!("unexpected {:?} after the value", p.rest.chars().take(20).collect::<String>());
    }
    Ok(tag)
}

struct Parser<'a> {
    rest: &'a str,
    depth: u32,
}

impl Parser<'_> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn next(&mut self) -> Result<char> {
        let c = self.peek().ok_or_else(|| anyhow!("SNBT ends early"))?;
        self.rest = &self.rest[c.len_utf8()..];
        Ok(c)
    }

    fn eat(&mut self, c: char) -> bool {
        self.space();
        let found = self.peek() == Some(c);
        if found {
            self.rest = &self.rest[c.len_utf8()..];
        }
        found
    }

    fn expect(&mut self, c: char) -> Result<()> {
        if !self.eat(c) {
            bail!("expected '{c}' at {:?}", self.rest.chars().take(20).collect::<String>());
        }
        Ok(())
    }

    fn value(&mut self) -> Result<Tag> {
        self.space();
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            bail!("SNBT nested too deeply");
        }
        let tag = match self.peek() {
            Some('{') => self.compound(),
            Some('[') => self.list(),
            Some('"' | '\'') => Ok(Tag::String(self.quoted()?)),
            _ => self.bare(),
        };
        self.depth -= 1;
        tag
    }

    fn compound(&mut self) -> Result<Tag> {
        self.expect('{')?;
        let mut out = Compound::new();
        while !self.eat('}') {
            self.space();
            let key = match self.peek() {
                Some('"' | '\'') => self.quoted()?,
                _ => self.word()?.to_owned(),
            };
            self.expect(':')?;
            let value = self.value()?;
            out.insert(key, value);
            if !self.eat(',') {
                self.expect('}')?;
                break;
            }
        }
        Ok(Tag::Compound(out))
    }

    fn list(&mut self) -> Result<Tag> {
        self.expect('[')?;
        self.space();
        let kind = ["B;", "I;", "L;"].iter().find(|p| self.rest.starts_with(**p)).copied();
        if kind.is_some() {
            self.rest = &self.rest[2..];
        }
        let mut items = Vec::new();
        while !self.eat(']') {
            items.push(self.value()?);
            if !self.eat(',') {
                self.expect(']')?;
                break;
            }
        }
        let number = |t: &Tag| t.as_i64().ok_or_else(|| anyhow!("not a number in an array"));
        Ok(match kind {
            Some("B;") => Tag::ByteArray(items.iter().map(|t| number(t).map(|n| n as u8)).collect::<Result<_>>()?),
            Some("I;") => Tag::IntArray(items.iter().map(|t| number(t).map(|n| n as i32)).collect::<Result<_>>()?),
            Some(_) => Tag::LongArray(items.iter().map(number).collect::<Result<_>>()?),
            None => {
                // A list of mixed types is stored with every element wrapped.
                if items.windows(2).any(|w| w[0].type_id() != w[1].type_id()) {
                    items = items
                        .into_iter()
                        .map(|t| match t {
                            Tag::Compound(c) => Tag::Compound(c),
                            other => Tag::Compound(Compound::new().with("", other)),
                        })
                        .collect();
                }
                Tag::List(items)
            }
        })
    }

    fn quoted(&mut self) -> Result<String> {
        let quote = self.next()?;
        let mut out = String::new();
        loop {
            let c = self.next()?;
            if c == quote {
                return Ok(out);
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            let escaped = self.next()?;
            out.push(match escaped {
                'b' => '\u{8}',
                's' => ' ',
                't' => '\t',
                'n' => '\n',
                'f' => '\u{c}',
                'r' => '\r',
                'x' | 'u' | 'U' => {
                    let digits = match escaped {
                        'x' => 2,
                        'u' => 4,
                        _ => 8,
                    };
                    let hex = self.rest.get(..digits).ok_or_else(|| anyhow!("short escape"))?;
                    let code = u32::from_str_radix(hex, 16)?;
                    self.rest = &self.rest[digits..];
                    char::from_u32(code).ok_or_else(|| anyhow!("escape is not a character"))?
                }
                other => other,
            });
        }
    }

    fn word(&mut self) -> Result<&str> {
        let end = self.rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))).unwrap_or(self.rest.len());
        if end == 0 {
            bail!("expected a value at {:?}", self.rest.chars().take(20).collect::<String>());
        }
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        Ok(word)
    }

    fn bare(&mut self) -> Result<Tag> {
        let word = self.word()?.to_owned();
        if word.eq_ignore_ascii_case("true") {
            return Ok(Tag::Byte(1));
        }
        if word.eq_ignore_ascii_case("false") {
            return Ok(Tag::Byte(0));
        }
        if !word.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')) {
            return Ok(Tag::String(word));
        }
        number(&word).ok_or_else(|| anyhow!("not a number: {word}"))
    }
}

fn number(word: &str) -> Option<Tag> {
    let text = word.replace('_', "");
    let unsigned_prefix = text.trim_start_matches(['+', '-']);
    let radix = if unsigned_prefix.starts_with("0x") || unsigned_prefix.starts_with("0X") {
        16
    } else if (unsigned_prefix.starts_with("0b") || unsigned_prefix.starts_with("0B")) && matches!(unsigned_prefix.as_bytes().get(2), Some(b'0' | b'1')) {
        2
    } else {
        10
    };
    let lower = text.to_ascii_lowercase();
    if radix == 10 && (lower.ends_with('f') || lower.ends_with('d') || lower.contains('.') || lower.contains('e')) {
        let body = lower.strip_suffix(['f', 'd']).unwrap_or(&lower);
        return if lower.ends_with('f') { body.parse().ok().map(Tag::Float) } else { body.parse().ok().map(Tag::Double) };
    }
    // The type suffix, with an optional signedness before it.
    let (mut body, kind) = match lower.chars().last()? {
        c @ ('b' | 's' | 'i' | 'l') if !(radix == 16 && c == 'b') => (&lower[..lower.len() - 1], c),
        _ => (lower.as_str(), 'i'),
    };
    let mut unsigned = radix != 10;
    if let Some(b) = body.strip_suffix('u') {
        (body, unsigned) = (b, true);
    } else if radix != 16 || kind != 'i' {
        if let Some(b) = body.strip_suffix('s') {
            (body, unsigned) = (b, false);
        }
    }
    let negative = body.starts_with('-');
    let mut digits = body.trim_start_matches(['+', '-']);
    if radix != 10 {
        digits = &digits[2..];
    }
    let magnitude = i128::from(u64::from_str_radix(digits, radix).ok()?);
    let value = if negative { -magnitude } else { magnitude };
    let fits = |bits: u32| {
        let (min, max) = if unsigned && !negative { (0, (1i128 << bits) - 1) } else { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) };
        (min..=max).contains(&value)
    };
    Some(match kind {
        'b' if fits(8) => Tag::Byte(value as i8),
        's' if fits(16) => Tag::Short(value as i16),
        'i' if fits(32) => Tag::Int(value as i32),
        'l' if fits(64) => Tag::Long(value as i64),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printed_tags_read_back() {
        for text in [
            r#"{a:1b,b:"x",c:[1L,2L],d:[B;1B,-2B],e:[I;1,2],f:[L;3L],g:1.5f,h:2.0d,i:[],j:{},k:5s,"l m":'say "hi"',n:"it's\n"}"#,
            r#"{"minecraft:sharpness":3}"#,
            r#""true""#,
        ] {
            let tag = parse(text).unwrap();
            assert_eq!(print(&tag), text);
        }
    }

    #[test]
    fn other_spellings_are_read() {
        assert_eq!(parse("{ a : true , b : 0x10 , c : 5uB , d : minecraft_x }").unwrap(), parse("{a:1b,b:16,c:5b,d:\"minecraft_x\"}").unwrap());
        assert_eq!(parse("[1,\"a\"]").unwrap(), parse("[{\"\":1},{\"\":\"a\"}]").unwrap());
        assert!(parse("{a:1").is_err());
        assert!(parse("300b").is_err());
    }
}
