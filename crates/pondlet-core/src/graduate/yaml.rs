//! The small piece of YAML graduation writes, written by hand so that the
//! output is the same byte for byte on every run (golden files) and needs no
//! dependency.
//!
//! [`Yaml`] holds a document; a mapping keeps its keys in the order they were
//! given. [`emit`] writes block style only: two spaces per level, a sequence
//! of mappings as `- key: value`, an empty mapping as `{}` and an empty
//! sequence as `[]`.
//!
//! # Quoting
//!
//! A string is written bare only when no YAML reader could take it for
//! anything but that string: ASCII letters, digits, `_`, `-`, `.`, `/` and
//! single inner spaces; starting with a letter, `_` or `/` (so never a number,
//! a date, `-`, `.inf` or an indicator such as `@`, `#`, `&`, `*`, `!`, `|`,
//! `>`, `%`); and not one of YAML 1.1's booleans or nulls (`yes`, `no`, `on`,
//! `off`, `y`, `n`, `true`, `false`, `null`, in any case - PyYAML, which
//! KohakuTerrarium uses, still reads YAML 1.1). Everything else is
//! double-quoted, with `\\`, `\"`, newlines, tabs, carriage returns and every
//! other control or line-separator character escaped; other non-ASCII text
//! is written as it is (the files are UTF-8).
//!
//! [`parse`] reads back exactly what [`emit`] writes, so tests can check the
//! text itself rather than the tree it came from. It is not a YAML parser.

use std::fmt::Write as _;

/// A YAML value.
#[derive(Debug, Clone, PartialEq)]
pub enum Yaml {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Seq(Vec<Yaml>),
    /// Keys in the order written.
    Map(Vec<(String, Yaml)>),
}

impl Yaml {
    pub fn str(text: impl Into<String>) -> Self {
        Self::Str(text.into())
    }

    /// A sequence of strings.
    pub fn strs<S: AsRef<str>>(items: &[S]) -> Self {
        Self::Seq(items.iter().map(|item| Self::str(item.as_ref())).collect())
    }

    /// The value under `key`, when this is a mapping that has it.
    pub fn get(&self, key: &str) -> Option<&Yaml> {
        match self {
            Self::Map(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Every string anywhere in this value (keys excluded), depth first.
    pub fn strings(&self) -> Vec<&str> {
        let mut found = Vec::new();
        let mut stack = vec![self];
        while let Some(value) = stack.pop() {
            match value {
                Self::Str(text) => found.push(text.as_str()),
                Self::Seq(items) => stack.extend(items.iter().rev()),
                Self::Map(entries) => stack.extend(entries.iter().rev().map(|(_, value)| value)),
                _ => {}
            }
        }
        found
    }

    fn is_block(&self) -> bool {
        match self {
            Self::Seq(items) => !items.is_empty(),
            Self::Map(entries) => !entries.is_empty(),
            _ => false,
        }
    }
}

/// Builds a mapping from `(key, value)` pairs, keeping their order.
pub fn map<K: Into<String>>(entries: impl IntoIterator<Item = (K, Yaml)>) -> Yaml {
    Yaml::Map(
        entries
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

/// The document as YAML text, ending in a newline.
pub fn emit(document: &Yaml) -> String {
    let mut out = String::new();
    if document.is_block() {
        write_block(&mut out, document, 0);
    } else {
        out.push_str(&scalar(document));
        out.push('\n');
    }
    out
}

fn write_block(out: &mut String, value: &Yaml, indent: usize) {
    let pad = " ".repeat(indent);
    match value {
        Yaml::Map(entries) => {
            for (key, value) in entries {
                if value.is_block() {
                    let _ = writeln!(out, "{pad}{}:", quote(key));
                    write_block(out, value, indent + 2);
                } else {
                    let _ = writeln!(out, "{pad}{}: {}", quote(key), scalar(value));
                }
            }
        }
        Yaml::Seq(items) => {
            for item in items {
                match item {
                    Yaml::Map(_) if item.is_block() => {
                        // The mapping's first key shares the dash's line.
                        let mut inner = String::new();
                        write_block(&mut inner, item, indent + 2);
                        out.push_str(&pad);
                        out.push_str("- ");
                        out.push_str(&inner[indent + 2..]);
                    }
                    Yaml::Seq(_) if item.is_block() => {
                        let _ = writeln!(out, "{pad}-");
                        write_block(out, item, indent + 2);
                    }
                    _ => {
                        let _ = writeln!(out, "{pad}- {}", scalar(item));
                    }
                }
            }
        }
        _ => {
            let _ = writeln!(out, "{pad}{}", scalar(value));
        }
    }
}

/// A value that fits on one line: a scalar or an empty collection.
fn scalar(value: &Yaml) -> String {
    match value {
        Yaml::Bool(value) => value.to_string(),
        Yaml::Int(value) => value.to_string(),
        Yaml::Float(value) => float(*value),
        Yaml::Str(text) => quote(text),
        Yaml::Seq(_) => "[]".to_owned(),
        Yaml::Map(_) => "{}".to_owned(),
    }
}

fn float(value: f64) -> String {
    if value.is_nan() {
        ".nan".to_owned()
    } else if value.is_infinite() {
        if value > 0.0 { ".inf" } else { "-.inf" }.to_owned()
    } else {
        let text = format!("{value:?}");
        if text.contains(['.', 'e', 'E']) {
            text
        } else {
            format!("{text}.0")
        }
    }
}

/// YAML 1.1's booleans and nulls, lower case.
const RESERVED: [&str; 12] = [
    "y", "n", "yes", "no", "on", "off", "true", "false", "null", "~", "nan", "inf",
];

/// Whether `text` may be written without quotes (see the module docs).
pub fn is_plain_safe(text: &str) -> bool {
    let bytes = text.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"_-./ ".contains(&byte);
    (first.is_ascii_alphabetic() || first == b'_' || first == b'/')
        && bytes.iter().all(|&byte| allowed(byte))
        && !text.ends_with(' ')
        && !text.contains("  ")
        && !RESERVED.contains(&text.to_ascii_lowercase().as_str())
}

/// `text` as a YAML scalar: bare when that is safe, else double-quoted.
pub fn quote(text: &str) -> String {
    if is_plain_safe(text) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{85}' => out.push_str("\\N"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            ch if ch.is_control() || ch == '\u{feff}' => {
                let _ = write!(out, "\\u{:04x}", u32::from(ch));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Reads back what [`emit`] writes. Anything else is an error; this is
/// a test aid, not a YAML parser.
pub fn parse(text: &str) -> Result<Yaml, String> {
    let lines: Vec<(usize, String)> = text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(number, line)| (number + 1, line.to_owned()))
        .collect();
    if lines.is_empty() {
        return Err("empty document".to_owned());
    }
    let mut reader = Reader { lines, at: 0 };
    let first_indent = indent_of(&reader.lines[0].1);
    let value = reader.block(first_indent)?;
    if reader.at < reader.lines.len() {
        let (number, line) = &reader.lines[reader.at];
        return Err(format!("line {number}: unexpected `{line}`"));
    }
    Ok(value)
}

struct Reader {
    lines: Vec<(usize, String)>,
    at: usize,
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

impl Reader {
    fn block(&mut self, indent: usize) -> Result<Yaml, String> {
        let (_, line) = &self.lines[self.at];
        let rest = &line[indent..];
        if rest == "-" || rest.starts_with("- ") {
            self.seq(indent)
        } else {
            self.map(indent)
        }
    }

    fn seq(&mut self, indent: usize) -> Result<Yaml, String> {
        let mut items = Vec::new();
        while self.at < self.lines.len() {
            let (number, line) = self.lines[self.at].clone();
            if indent_of(&line) != indent {
                break;
            }
            let rest = &line[indent..];
            if rest == "-" {
                self.at += 1;
                let child = self.child(indent, number)?;
                items.push(child);
            } else if let Some(item) = rest.strip_prefix("- ") {
                if split_key(item)?.is_some() {
                    // A mapping whose first key shares the dash's line.
                    self.lines[self.at].1 = format!("{}{item}", " ".repeat(indent + 2));
                    items.push(self.map(indent + 2)?);
                } else {
                    self.at += 1;
                    items.push(
                        parse_scalar(item).map_err(|error| format!("line {number}: {error}"))?,
                    );
                }
            } else {
                break;
            }
        }
        Ok(Yaml::Seq(items))
    }

    fn map(&mut self, indent: usize) -> Result<Yaml, String> {
        let mut entries: Vec<(String, Yaml)> = Vec::new();
        while self.at < self.lines.len() {
            let (number, line) = self.lines[self.at].clone();
            let here = indent_of(&line);
            if here < indent {
                break;
            }
            if here > indent {
                return Err(format!("line {number}: unexpected indentation"));
            }
            let rest = &line[indent..];
            if rest.starts_with("- ") || rest == "-" {
                break;
            }
            let Some((key, value)) = split_key(rest)? else {
                return Err(format!("line {number}: expected `key: value`"));
            };
            if entries.iter().any(|(existing, _)| *existing == key) {
                return Err(format!("line {number}: duplicate key `{key}`"));
            }
            self.at += 1;
            let value = if value.is_empty() {
                self.child(indent, number)?
            } else {
                parse_scalar(value).map_err(|error| format!("line {number}: {error}"))?
            };
            entries.push((key, value));
        }
        Ok(Yaml::Map(entries))
    }

    /// The block under a line at `indent` that ended in `:` or `-`.
    fn child(&mut self, indent: usize, number: usize) -> Result<Yaml, String> {
        match self.lines.get(self.at) {
            Some((_, next)) if indent_of(next) > indent => {
                let inner = indent_of(next);
                self.block(inner)
            }
            _ => Err(format!("line {number}: a key with no value")),
        }
    }
}

/// Splits `key: value` (or `key:`); `None` when the text is not a mapping
/// entry.
fn split_key(text: &str) -> Result<Option<(String, &str)>, String> {
    if text.starts_with('"') {
        let (key, used) = read_quoted(text)?;
        let rest = &text[used..];
        return Ok(if rest == ":" {
            Some((key, ""))
        } else {
            rest.strip_prefix(": ").map(|value| (key, value))
        });
    }
    // A bare scalar never holds a colon, so the first one ends the key.
    match text.find(':') {
        Some(at) if text[at + 1..].is_empty() || text[at + 1..].starts_with(' ') => {
            let value = text[at + 1..].strip_prefix(' ').unwrap_or("");
            Ok(Some((text[..at].to_owned(), value)))
        }
        _ => Ok(None),
    }
}

fn parse_scalar(text: &str) -> Result<Yaml, String> {
    if text.starts_with('"') {
        let (value, used) = read_quoted(text)?;
        if used != text.len() {
            return Err(format!("text after a quoted string: `{text}`"));
        }
        return Ok(Yaml::Str(value));
    }
    Ok(match text {
        "[]" => Yaml::Seq(Vec::new()),
        "{}" => Yaml::Map(Vec::new()),
        "true" => Yaml::Bool(true),
        "false" => Yaml::Bool(false),
        _ => {
            if let Ok(value) = text.parse::<i64>() {
                Yaml::Int(value)
            } else if text.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-')
                && let Ok(value) = text.parse::<f64>()
            {
                Yaml::Float(value)
            } else if is_plain_safe(text) {
                Yaml::Str(text.to_owned())
            } else {
                return Err(format!("`{text}` is not something emit writes bare"));
            }
        }
    })
}

/// A double-quoted string at the start of `text`: its value and the bytes
/// it used, quotes included.
fn read_quoted(text: &str) -> Result<(String, usize), String> {
    let mut value = String::new();
    let mut chars = text.char_indices().skip(1);
    while let Some((at, ch)) = chars.next() {
        match ch {
            '"' => return Ok((value, at + 1)),
            '\\' => {
                let Some((_, escape)) = chars.next() else {
                    break;
                };
                match escape {
                    '\\' => value.push('\\'),
                    '"' => value.push('"'),
                    'n' => value.push('\n'),
                    't' => value.push('\t'),
                    'r' => value.push('\r'),
                    'N' => value.push('\u{85}'),
                    'L' => value.push('\u{2028}'),
                    'P' => value.push('\u{2029}'),
                    'u' => {
                        let hex: String = (0..4)
                            .filter_map(|_| chars.next().map(|(_, c)| c))
                            .collect();
                        let code = u32::from_str_radix(&hex, 16)
                            .map_err(|_| format!("bad escape \\u{hex}"))?;
                        value.push(char::from_u32(code).ok_or("bad escape")?);
                    }
                    other => return Err(format!("unknown escape \\{other}")),
                }
            }
            ch => value.push(ch),
        }
    }
    Err(format!("unterminated string: `{text}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_a_reader_could_take_for_something_else_are_quoted() {
        let cases = [
            // Looks like a number, a boolean or null in YAML 1.1.
            ("123", "\"123\""),
            ("1.5", "\"1.5\""),
            ("0x1f", "\"0x1f\""),
            ("1e3", "\"1e3\""),
            ("2001-12-14", "\"2001-12-14\""),
            ("12:30", "\"12:30\""),
            ("yes", "\"yes\""),
            ("No", "\"No\""),
            ("ON", "\"ON\""),
            ("off", "\"off\""),
            ("y", "\"y\""),
            ("n", "\"n\""),
            ("true", "\"true\""),
            ("False", "\"False\""),
            ("null", "\"null\""),
            ("~", "\"~\""),
            (".inf", "\".inf\""),
            ("", "\"\""),
            // Indicators and structure.
            ("@kt-biome/creatures/swe", "\"@kt-biome/creatures/swe\""),
            ("#tasks", "\"#tasks\""),
            ("-x", "\"-x\""),
            ("- item", "\"- item\""),
            ("a: b", "\"a: b\""),
            ("a:b", "\"a:b\""),
            ("x #y", "\"x #y\""),
            ("*ref", "\"*ref\""),
            ("&anchor", "\"&anchor\""),
            ("!tag", "\"!tag\""),
            ("|", "\"|\""),
            (">", "\">\""),
            ("%x", "\"%x\""),
            ("{a}", "\"{a}\""),
            ("[a]", "\"[a]\""),
            ("'s", "\"'s\""),
            (" lead", "\" lead\""),
            ("lead ", "\"lead \""),
            // Escapes.
            ("two\nlines", "\"two\\nlines\""),
            ("tab\there", "\"tab\\there\""),
            ("say \"hi\"", "\"say \\\"hi\\\"\""),
            ("back\\slash", "\"back\\\\slash\""),
            ("bell\u{7}", "\"bell\\u0007\""),
            ("line\u{2028}sep", "\"line\\Lsep\""),
            // Non-ASCII is kept, quoted.
            ("審查", "\"審查\""),
            ("café", "\"café\""),
            // Bare.
            ("lead", "lead"),
            ("review-team", "review-team"),
            ("creatures/lead", "creatures/lead"),
            ("../../creatures/lead", "\"../../creatures/lead\""),
            ("system.md", "system.md"),
            ("Incoming coding tasks", "Incoming coding tasks"),
            ("_private", "_private"),
            ("yes-please", "yes-please"),
            ("nan-bread", "nan-bread"),
        ];
        for (text, expected) in cases {
            assert_eq!(quote(text), expected, "{text:?}");
        }
    }

    #[test]
    fn every_quoted_string_reads_back_as_itself() {
        let texts = [
            "123",
            "yes",
            "a: b",
            "#x",
            "@p/q",
            "two\nlines\n",
            "審查 ✓",
            "\u{7}\u{1b}[31m",
            "\u{feff}bom",
            "quote \" and \\",
            "  ",
            "-",
            "",
            "x\u{85}y\u{2028}z\u{2029}",
        ];
        for text in texts {
            let document = map([("k", Yaml::str(text)), (text, Yaml::Int(1))]);
            let written = emit(&document);
            assert_eq!(parse(&written).unwrap(), document, "{written}");
        }
    }

    #[test]
    fn block_style_is_stable() {
        let document = map([(
            "terrarium",
            map([
                ("name", Yaml::str("team")),
                ("max_creatures", Yaml::Int(8)),
                (
                    "creatures",
                    Yaml::Seq(vec![map([
                        ("name", Yaml::str("dev")),
                        (
                            "channels",
                            map([
                                ("listen", Yaml::strs(&["tasks"])),
                                ("can_send", Yaml::Seq(vec![])),
                            ]),
                        ),
                    ])]),
                ),
                (
                    "channels",
                    map([
                        ("tasks", map([("description", Yaml::str("x"))])),
                        ("empty", map::<String>([])),
                    ]),
                ),
                ("ratio", Yaml::Float(2700.0)),
                ("half", Yaml::Float(0.5)),
                ("on", Yaml::Bool(false)),
            ]),
        )]);
        let expected = "terrarium:\n  name: team\n  max_creatures: 8\n  creatures:\n    - name: dev\n      channels:\n        listen:\n          - tasks\n        can_send: []\n  channels:\n    tasks:\n      description: x\n    empty: {}\n  ratio: 2700.0\n  half: 0.5\n  \"on\": false\n";
        assert_eq!(emit(&document), expected);
        assert_eq!(parse(expected).unwrap(), document);
    }

    #[test]
    fn nested_sequences_and_scalar_items_read_back() {
        let document = map([(
            "x",
            Yaml::Seq(vec![
                Yaml::str("a"),
                Yaml::Seq(vec![Yaml::Int(1), Yaml::Bool(true)]),
                map([("k", Yaml::Seq(vec![map([("deep", Yaml::str("1"))])]))]),
                Yaml::Seq(vec![]),
            ]),
        )]);
        let written = emit(&document);
        assert_eq!(parse(&written).unwrap(), document, "{written}");
    }

    #[test]
    fn parse_refuses_what_emit_never_writes() {
        for text in [
            "a: 'single'",
            "a: b: c",
            "a:\n b",
            "- x\ny: 1",
            "a: 1\na: 2",
        ] {
            assert!(parse(text).is_err(), "{text:?}");
        }
    }
}
