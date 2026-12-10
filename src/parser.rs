//! CAISON text parser — hand-written recursive descent.
//!
//! Parses the Crush AI-native Semantic Object Notation text format into the
//! canonical `CaisonDocument` type from the parent module.

use super::{CaisonAnnotation, CaisonDocument, CaisonKey, CaisonNode, CaisonValue};
use std::collections::HashMap;

/// A basic MVP parser for CAISON text format.
pub struct CaisonParser<'a> {
    pub input: &'a str,
    pub pos: usize,
}

impl<'a> CaisonParser<'a> {
    pub fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    pub fn error(&self, msg: &str) -> String {
        let mut line = 1;
        let mut col = 1;
        for c in self.input[..self.pos].chars() {
            if c == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
        }
        format!("{} at line {}, col {}", msg, line, col)
    }

    pub fn skip_whitespace_and_comments(&mut self) {
        while self.pos < self.input.len() {
            let rest = &self.input[self.pos..];
            if rest.starts_with("//") || rest.starts_with("#") {
                let end = rest.find('\n').unwrap_or(rest.len());
                self.pos += end;
            } else if rest.starts_with(char::is_whitespace) {
                self.pos += rest.chars().next().unwrap().len_utf8();
            } else {
                break;
            }
        }
    }

    /// Parse a double-quoted string. Escapes are exactly JSON's (SPEC §2.3):
    /// `\" \\ \/ \b \f \n \r \t` and `\uXXXX`, where a UTF-16 surrogate pair
    /// spelled as two `\u` escapes decodes to one character.
    ///
    /// Any other escape, bad hex, or a lone surrogate is a positional error.
    /// It used to be silently rewritten (`\u00e9` became `u00e9`, issue #11).
    fn parse_quoted_string(&mut self) -> Result<String, String> {
        self.pos += 1; // skip '"'
        let mut s = String::new();
        while self.pos < self.input.len() {
            let c = self.input[self.pos..].chars().next().unwrap();
            if c == '\\' {
                s.push(self.parse_escape()?);
                continue;
            }
            self.pos += c.len_utf8();
            if c == '"' {
                return Ok(s);
            }
            s.push(c);
        }
        Err(self.error("Unclosed string"))
    }

    /// Parse one escape starting at the `\` under `self.pos`. On error the
    /// position is left at that `\`, so the message points at the escape.
    fn parse_escape(&mut self) -> Result<char, String> {
        let start = self.pos;
        let Some(c) = self.input[start + 1..].chars().next() else {
            self.pos = start + 1;
            return Err(self.error("Unclosed string"));
        };
        let simple = match c {
            '"' => Some('"'),
            '\\' => Some('\\'),
            '/' => Some('/'),
            'b' => Some('\u{8}'),
            'f' => Some('\u{c}'),
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            'u' => None,
            other => {
                return Err(self.error(&format!(
                    "Invalid escape '\\{other}' in string \
                     (allowed: \\\" \\\\ \\/ \\b \\f \\n \\r \\t \\uXXXX)"
                )));
            }
        };
        if let Some(ch) = simple {
            self.pos = start + 2;
            return Ok(ch);
        }

        let hi = self.hex4(start)?;
        if (0xDC00..=0xDFFF).contains(&hi) {
            return Err(self.error(&format!("Lone surrogate \\u{hi:04x} in string")));
        }
        if !(0xD800..=0xDBFF).contains(&hi) {
            self.pos = start + 6;
            return Ok(char::from_u32(hi).expect("non-surrogate BMP code point"));
        }
        // A high surrogate must be followed directly by a `\u` low surrogate.
        let lo_at = start + 6;
        let lo = if self.input[lo_at..].starts_with("\\u") {
            self.hex4(lo_at).ok()
        } else {
            None
        };
        match lo {
            Some(lo) if (0xDC00..=0xDFFF).contains(&lo) => {
                self.pos = lo_at + 6;
                let cp = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                Ok(char::from_u32(cp).expect("valid surrogate pair"))
            }
            _ => {
                self.pos = start;
                Err(self.error(&format!("Lone surrogate \\u{hi:04x} in string")))
            }
        }
    }

    /// Read the four hex digits of the `\u` escape whose `\` is at `at`.
    /// On error `self.pos` is set to `at`.
    fn hex4(&mut self, at: usize) -> Result<u32, String> {
        let digits = self.input.get(at + 2..at + 6);
        match digits {
            Some(d) if d.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Ok(u32::from_str_radix(d, 16).expect("checked hex"))
            }
            _ => {
                self.pos = at;
                Err(self.error("Invalid \\u escape: expected 4 hex digits"))
            }
        }
    }

    pub fn parse(&mut self) -> Result<CaisonDocument, String> {
        let mut root_obj = HashMap::new();
        let mut current_section = None;
        let mut pending_annotations = Vec::new();
        let mut document_version = "1.0".to_string();

        while self.pos < self.input.len() {
            self.skip_whitespace_and_comments();
            if self.pos >= self.input.len() {
                break;
            }

            let rest = &self.input[self.pos..];

            // 1. Annotations
            if rest.starts_with('@') {
                let ann = self.parse_annotation()?;
                // `@cson` is the pre-rename spelling, still read so existing
                // `.cson` documents keep their meaning (SPEC §2.5).
                if ann.name == "caison" || ann.name == "cson" {
                    if let Some(v) = ann.properties.get("version") {
                        document_version = v.clone();
                    } else if let Some(ref arg) = ann.args {
                        document_version = arg.trim_matches('"').to_string();
                    }
                    // `@caison` is reserved for document metadata (SPEC §2.5): it
                    // sets the version and does NOT attach to the next node.
                    continue;
                }
                pending_annotations.push(ann);
                continue;
            }

            // 2. Sections
            if rest.starts_with('[') {
                current_section = Some(self.parse_section_header()?);
                continue;
            }

            // A braced `{ … }` document is not CAISON (issue #8): without this
            // it parsed as one bare key `{"a"` and the closing `}` was dropped.
            // Whether a top-level JSON object should be accepted is an open
            // spec decision; until it is made, reject it clearly.
            if rest.starts_with('{') {
                return Err(self.error(
                    "Top-level braced object: a CAISON document is `key: value` pairs, \
                     not `{ ... }` (write `a: 1`, not `{\"a\": 1}`)",
                ));
            }

            // 3. Key-Value pairs
            if let Some((key, mut node)) = self.parse_kv_pair()? {
                node.annotations.append(&mut pending_annotations);

                if let Some(ref sec) = current_section {
                    let sec_key = sec.clone();
                    let section_node = root_obj.entry(sec_key).or_insert_with(|| CaisonNode {
                        value: CaisonValue::Object(HashMap::new()),
                        confidence: None,
                        annotations: vec![],
                    });

                    if let CaisonValue::Object(ref mut map) = section_node.value {
                        let k_str = key.to_string();
                        if map.contains_key(&k_str) {
                            return Err(self.error(&format!("Duplicate key: {}", k_str)));
                        }
                        map.insert(k_str, node);
                    }
                } else {
                    let k_str = key.to_string();
                    if root_obj.contains_key(&k_str) {
                        return Err(self.error(&format!("Duplicate key: {}", k_str)));
                    }
                    root_obj.insert(k_str, node);
                }
            } else {
                // `parse_kv_pair` declines only at `}` or `]` here (`[`, `{`
                // and `@` are handled above). Stopping would silently drop the
                // rest of the input, so leftover input is an error.
                let c = self.input[self.pos..].chars().next().unwrap_or(' ');
                return Err(self.error(&format!(
                    "Unexpected '{c}' at top level: expected `key: value` (a key must be followed by a colon)"
                )));
            }
        }

        Ok(CaisonDocument {
            version: document_version,
            root: CaisonNode {
                value: CaisonValue::Object(root_obj),
                confidence: None,
                annotations: pending_annotations,
            },
        })
    }

    /// Parse `[name]` at `self.pos`. A section name is letters, digits, `_`,
    /// `-` and `.` (SPEC §5 `name`), with optional whitespace inside the
    /// brackets. `[1, 2]` used to become a section that was silently dropped
    /// (issue #8); it is now an error at the offending character.
    fn parse_section_header(&mut self) -> Result<String, String> {
        let open = self.pos;
        self.pos += 1; // skip '['
        let end = self.input[self.pos..]
            .find(']')
            .ok_or_else(|| self.error("Unclosed section"))?;
        let close = self.pos + end;
        let raw = &self.input[self.pos..close];
        let lead = raw.len() - raw.trim_start().len();
        let name = raw.trim();
        if name.is_empty() {
            self.pos = open;
            return Err(self.error("Empty section name"));
        }
        if let Some((i, c)) = name.char_indices().find(|&(_, c)| !is_name_char(c)) {
            self.pos += lead + i;
            return Err(self.error(&format!(
                "Invalid character '{c}' in section name \
                 (allowed: letters, digits, '_', '-', '.')"
            )));
        }
        let name = name.to_string();
        self.pos = close + 1;
        Ok(name)
    }

    fn parse_annotation(&mut self) -> Result<CaisonAnnotation, String> {
        self.pos += 1; // skip '@'
        let name_end = self.input[self.pos..]
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(self.input.len() - self.pos);
        let name = self.input[self.pos..self.pos + name_end].to_string();
        self.pos += name_end;

        self.skip_whitespace_and_comments();

        let mut args = None;
        if self.pos < self.input.len() && self.input[self.pos..].starts_with('(') {
            self.pos += 1;
            let end = self.input[self.pos..]
                .find(')')
                .ok_or_else(|| self.error("Unclosed annotation args"))?;
            args = Some(self.input[self.pos..self.pos + end].to_string());
            self.pos += end + 1;
        }

        self.skip_whitespace_and_comments();

        let mut properties = HashMap::new();
        if self.pos < self.input.len() && self.input[self.pos..].starts_with('{') {
            self.pos += 1;
            loop {
                self.skip_whitespace_and_comments();
                if self.pos >= self.input.len() {
                    return Err(self.error("Unclosed annotation properties"));
                }
                if self.input[self.pos..].starts_with('}') {
                    self.pos += 1;
                    break;
                }

                let key_end = self.input[self.pos..]
                    .find(':')
                    .ok_or_else(|| self.error("Missing colon in annotation property"))?;
                let k = self.input[self.pos..self.pos + key_end].trim().to_string();
                self.pos += key_end + 1;

                self.skip_whitespace_and_comments();
                let v = if self.input[self.pos..].starts_with('"') {
                    self.parse_quoted_string()?
                } else {
                    let val_end = self.input[self.pos..]
                        .find([',', '}'])
                        .unwrap_or(self.input.len() - self.pos);
                    let v_str = self.input[self.pos..self.pos + val_end].trim().to_string();
                    self.pos += val_end;
                    v_str
                };
                properties.insert(k, v);

                self.skip_whitespace_and_comments();
                if self.pos < self.input.len() && self.input[self.pos..].starts_with(',') {
                    self.pos += 1;
                }
            }
        }

        Ok(CaisonAnnotation {
            name,
            args,
            properties,
        })
    }

    fn parse_kv_pair(&mut self) -> Result<Option<(CaisonKey, CaisonNode)>, String> {
        self.skip_whitespace_and_comments();
        if self.pos >= self.input.len() {
            return Ok(None);
        }
        // None of these can begin a key; each caller turns that into an error
        // naming what it expected. (`{` was read as the start of a bare key.)
        if self.input[self.pos..].starts_with('[')
            || self.input[self.pos..].starts_with('{')
            || self.input[self.pos..].starts_with('@')
            || self.input[self.pos..].starts_with('}')
            || self.input[self.pos..].starts_with(']')
        {
            return Ok(None);
        }

        let mut is_semantic = false;
        if self.input[self.pos..].starts_with('~') {
            is_semantic = true;
            self.pos += 1;
        }

        let key_str;
        if self.input[self.pos..].starts_with('"') {
            key_str = self.parse_quoted_string()?;
        } else {
            let end = self.input[self.pos..]
                .find(':')
                .ok_or_else(|| self.error("Missing colon in kv pair"))?;
            key_str = self.input[self.pos..self.pos + end].trim().to_string();
            self.pos += end;
        }

        let key = if is_semantic {
            CaisonKey::Semantic(key_str)
        } else {
            CaisonKey::Exact(key_str)
        };

        self.skip_whitespace_and_comments();
        if !self.input[self.pos..].starts_with(':') {
            return Err(self.error("Expected ':' after key"));
        }
        self.pos += 1;

        self.skip_whitespace_and_comments();

        let (value, mut confidence) = self.parse_value()?;

        // SPEC §3: metadata order is FREE — `v ~0.9 @wip` and `v @wip ~0.9` are the
        // same node, so confidence and annotations may interleave. parse_value
        // consumes a confidence directly after the value; one appearing after an
        // annotation is picked up here.
        //
        // Previously this loop took only `@`, so a later `~` was left unconsumed and
        // the next pair's `find(':')` swallowed it — `a: 1 @note ~0.5\nb: 2` parsed
        // to a bogus key "0.5\nb". Silent corruption, not a clean error.
        let mut annotations = Vec::new();
        loop {
            self.skip_whitespace_and_comments();
            if self.pos >= self.input.len() {
                break;
            }
            if self.input[self.pos..].starts_with('@') {
                annotations.push(self.parse_annotation()?);
                continue;
            }
            match self.parse_confidence()? {
                Some(c) => {
                    if confidence.is_some() {
                        return Err(self.error("Duplicate confidence on a node"));
                    }
                    confidence = Some(c);
                }
                None => break,
            }
        }

        Ok(Some((
            key,
            CaisonNode {
                value,
                confidence,
                annotations,
            },
        )))
    }

    /// Consume any annotations trailing a value, e.g. `"x" @note @wip { a: "b" }`.
    /// A node is `value confidence? annotation*` (SPEC §3), and that applies to
    /// array elements as much as to object values.
    fn parse_trailing_annotations(&mut self) -> Result<Vec<CaisonAnnotation>, String> {
        let mut out = Vec::new();
        loop {
            let save = self.pos;
            self.skip_whitespace_and_comments();
            if self.pos < self.input.len()
                && self.input[self.pos..].starts_with('@')
                && !self.input[self.pos..].starts_with("@synthesize")
            {
                out.push(self.parse_annotation()?);
            } else {
                self.pos = save;
                return Ok(out);
            }
        }
    }

    fn parse_value(&mut self) -> Result<(CaisonValue, Option<f64>), String> {
        self.skip_whitespace_and_comments();
        if self.pos >= self.input.len() {
            return Err(self.error("Unexpected end of input when parsing value"));
        }

        let value;
        if self.input[self.pos..].starts_with('@') {
            let ann = self.parse_annotation()?;
            if ann.name == "synthesize" {
                value = CaisonValue::Synthesize(
                    ann.args.unwrap_or_default().trim_matches('"').to_string(),
                );
            } else {
                return Err(self.error("Only @synthesize is supported as a value annotation"));
            }
        } else if self.input[self.pos..].starts_with('"') {
            value = CaisonValue::String(self.parse_quoted_string()?);
        } else if self.input[self.pos..].starts_with("true")
            && (self.pos + 4 == self.input.len()
                || !self.input[self.pos + 4..self.pos + 5]
                    .chars()
                    .next()
                    .unwrap()
                    .is_alphanumeric())
        {
            value = CaisonValue::Boolean(true);
            self.pos += 4;
        } else if self.input[self.pos..].starts_with("false")
            && (self.pos + 5 == self.input.len()
                || !self.input[self.pos + 5..self.pos + 6]
                    .chars()
                    .next()
                    .unwrap()
                    .is_alphanumeric())
        {
            value = CaisonValue::Boolean(false);
            self.pos += 5;
        } else if self.input[self.pos..].starts_with("null")
            && (self.pos + 4 == self.input.len()
                || !self.input[self.pos + 4..self.pos + 5]
                    .chars()
                    .next()
                    .unwrap()
                    .is_alphanumeric())
        {
            value = CaisonValue::Null;
            self.pos += 4;
        } else if self.input[self.pos..].starts_with('{') {
            self.pos += 1;
            let mut map = HashMap::new();
            loop {
                self.skip_whitespace_and_comments();
                if self.pos >= self.input.len() {
                    return Err(self.error("Unclosed object"));
                }
                if self.input[self.pos..].starts_with('}') {
                    self.pos += 1;
                    break;
                }
                // `parse_kv_pair` returns `None` without consuming input at
                // `[`, `]` and `@` (and `}`/EOF, handled above). Inside an
                // object that is a malformed key position, not "nothing to
                // do": erroring here is what guarantees the loop advances.
                let Some((k, v)) = self.parse_kv_pair()? else {
                    return Err(self.error("Expected key or '}'"));
                };
                let k_str = k.to_string();
                if map.contains_key(&k_str) {
                    return Err(self.error(&format!("Duplicate key: {}", k_str)));
                }
                map.insert(k_str, v);
                self.skip_whitespace_and_comments();
                if self.pos < self.input.len() && self.input[self.pos..].starts_with(',') {
                    self.pos += 1;
                }
            }
            value = CaisonValue::Object(map);
        } else if self.input[self.pos..].starts_with('[') {
            self.pos += 1;
            let mut arr = Vec::new();
            loop {
                self.skip_whitespace_and_comments();
                if self.pos >= self.input.len() {
                    return Err(self.error("Unclosed array"));
                }
                if self.input[self.pos..].starts_with(']') {
                    self.pos += 1;
                    break;
                }
                let elem_start = self.pos;
                let (v, c) = self.parse_value()?;
                // A bare value at `}` (or similar) matches the empty token and
                // consumes nothing; without this guard the loop never advances.
                if self.pos == elem_start {
                    return Err(self.error("Expected value or ']'"));
                }
                let anns = self.parse_trailing_annotations()?;
                arr.push(CaisonNode {
                    value: v,
                    confidence: c,
                    annotations: anns,
                });
                self.skip_whitespace_and_comments();
                if self.pos < self.input.len() && self.input[self.pos..].starts_with(',') {
                    self.pos += 1;
                }
            }
            value = CaisonValue::Array(arr);
        } else {
            let mut end = 0;
            let rest = &self.input[self.pos..];
            for (i, c) in rest.char_indices() {
                if c == '\n' || c == ',' || c == '}' || c == ']' || c == '~' {
                    break;
                }
                // A bare token ends at whitespace followed by an annotation
                // (`8080 @wip …`) or a comment — not at the whitespace itself
                // (quoted strings aside, bare values never contain spaces).
                if c == ' ' || c == '\t' {
                    let after = rest[i..].trim_start();
                    if after.starts_with('@') || after.starts_with('#') || after.starts_with("//") {
                        break;
                    }
                }
                if rest[i..].starts_with('#') || rest[i..].starts_with("//") {
                    break;
                }
                end += c.len_utf8();
            }
            let raw_str = self.input[self.pos..self.pos + end].trim();
            value = if let Ok(n) = raw_str.parse::<f64>() {
                CaisonValue::Number(n)
            } else if raw_str == "true" {
                CaisonValue::Boolean(true)
            } else if raw_str == "false" {
                CaisonValue::Boolean(false)
            } else if raw_str == "null" {
                CaisonValue::Null
            } else {
                CaisonValue::String(raw_str.to_string())
            };
            self.pos += end;
        }

        self.skip_whitespace_and_comments();
        let confidence = self.parse_confidence()?;

        Ok((value, confidence))
    }

    /// Consume `~<number>` if present, returning None when the next token is not
    /// a confidence.
    ///
    /// A `~` also begins a semantic KEY (§2.2), so `~"intent"` must be left alone
    /// for the next pair. Only a `~` followed by something other than a quote is
    /// a confidence.
    fn parse_confidence(&mut self) -> Result<Option<f64>, String> {
        if self.pos >= self.input.len() || !self.input[self.pos..].starts_with('~') {
            return Ok(None);
        }
        let after_tilde = &self.input[self.pos + 1..];
        if after_tilde.starts_with('"') || after_tilde.trim_start().starts_with('"') {
            return Ok(None); // a semantic key beginning the next pair
        }
        let at = self.pos;
        self.pos += 1;
        let end = self.input[self.pos..]
            .find(|c: char| c.is_whitespace() || c == ',' || c == '}' || c == ']')
            .unwrap_or(self.input.len() - self.pos);
        let text = &self.input[self.pos..self.pos + end];
        let Ok(c) = text.parse::<f64>() else {
            self.pos = at;
            return Ok(None);
        };
        self.pos += end;
        // SPEC §7: a parser must reject a confidence outside [0.0, 1.0]. This
        // check was missing entirely -- `~1.5` parsed and projected happily.
        if !(0.0..=1.0).contains(&c) {
            return Err(self.error(&format!("Confidence {c} outside [0.0, 1.0]")));
        }
        Ok(Some(c))
    }
}

/// A character of a SPEC §5 `name`: a letter or digit (Unicode alphabetic or
/// numeric, as `char::is_alphanumeric`), `_`, `-` or `.`.
fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_parse() {
        let input = r#"
            name: "test-agent"
            version: 1.0
            active: true
            port: 8080  # the port
            
            ~"routing rules": { 
                priority: 5 ~0.9
                handler: "default"
            }
        "#;
        let mut parser = CaisonParser::new(input);
        let doc = parser.parse().unwrap();
        assert_eq!(doc.version, "1.0");

        if let CaisonValue::Object(ref map) = doc.root.value {
            assert!(map.contains_key("name"));
            assert!(map.contains_key("version"));
            assert!(map.contains_key("active"));
            assert_eq!(map.get("port").unwrap().value, CaisonValue::Number(8080.0));
        } else {
            panic!("Expected Object root");
        }
    }

    #[test]
    fn test_version_parsing() {
        let input = r#"@caison { version: "2.0" }
            key: "value"
        "#;
        let mut parser = CaisonParser::new(input);
        let doc = parser.parse().unwrap();
        assert_eq!(doc.version, "2.0");
    }

    #[test]
    fn test_issue_escaped_string() {
        let input = r#"msg: "he said \"hi\"""#;
        let mut parser = CaisonParser::new(input);
        let doc = parser.parse().unwrap();
        if let CaisonValue::Object(map) = doc.root.value {
            assert_eq!(
                map.get("msg").unwrap().value,
                CaisonValue::String("he said \"hi\"".to_string())
            );
        } else {
            panic!();
        }
    }

    fn parse_str(src: &str) -> Result<String, String> {
        let doc = CaisonParser::new(src).parse()?;
        let CaisonValue::Object(map) = doc.root.value else {
            panic!("Expected Object root");
        };
        match &map.get("s").expect("key s").value {
            CaisonValue::String(s) => Ok(s.clone()),
            other => panic!("expected string, got {other:?}"),
        }
    }

    // Issue #11: the JSON escape set, with UTF-16 surrogate pairs.
    #[test]
    fn json_escapes_decode() {
        assert_eq!(
            parse_str(r#"s: "caf\u00e9 \ud83d\ude00""#).unwrap(),
            "café 😀"
        );
        assert_eq!(
            parse_str(r#"s: "\"\\\/\b\f\n\r\t""#).unwrap(),
            "\"\\/\u{8}\u{c}\n\r\t"
        );
        assert_eq!(parse_str(r#"s: "\u00C9\u00e9""#).unwrap(), "Éé");
    }

    #[test]
    fn json_escapes_in_annotation_property() {
        let doc = CaisonParser::new(r#"k: 1 @note { by: "Ren\u00e9" }"#)
            .parse()
            .unwrap();
        let CaisonValue::Object(map) = doc.root.value else {
            panic!();
        };
        let ann = &map["k"].annotations[0];
        assert_eq!(ann.properties["by"], "René");
    }

    #[test]
    fn bad_escapes_are_positional_errors() {
        for (src, needle, col) in [
            (r#"s: "a\qb""#, "Invalid escape '\\q'", 6),
            (
                r#"s: "caf\u00zz""#,
                "Invalid \\u escape: expected 4 hex digits",
                8,
            ),
            (
                r#"s: "\u12""#,
                "Invalid \\u escape: expected 4 hex digits",
                5,
            ),
            (r#"s: "\ud83d""#, "Lone surrogate \\ud83d", 5),
            (r#"s: "\ud83dx""#, "Lone surrogate \\ud83d", 5),
            (r#"s: "\ud83d\u0041""#, "Lone surrogate \\ud83d", 5),
            (r#"s: "\ude00x""#, "Lone surrogate \\ude00", 5),
        ] {
            let err = parse_str(src).expect_err(src);
            assert!(err.contains(needle), "{src}: {err:?} lacks {needle:?}");
            let at = format!("at line 1, col {col}");
            assert!(err.ends_with(&at), "{src}: {err:?} not {at}");
        }
    }

    // Issue #8, case 1: a braced top-level object is not a document.
    #[test]
    fn top_level_braced_object_is_rejected() {
        let err = CaisonParser::new(r#"{"a": 1}"#).parse().unwrap_err();
        assert!(err.contains("braced"), "{err}");
        assert!(err.contains("`key: value`"), "{err}");
        assert!(err.ends_with("at line 1, col 1"), "{err}");
    }

    // Issue #8 + altair's comment: leftover input at top level is an error,
    // never a silent truncation.
    #[test]
    fn top_level_leftover_is_rejected() {
        for (src, needle) in [
            ("a: 1\n}\n", "Unexpected '}'"),
            ("}\n", "Unexpected '}'"),
            ("a: 1\n]\nb: 2\n", "Unexpected ']'"),
            ("]\n", "Unexpected ']'"),
        ] {
            let err = CaisonParser::new(src).parse().expect_err(src);
            assert!(err.contains(needle), "{src:?}: {err}");
            assert!(err.contains("at line"), "{src:?}: {err}");
        }
    }

    #[test]
    fn open_brace_at_nested_key_is_rejected() {
        let err = CaisonParser::new("a: { {b: 1} }").parse().unwrap_err();
        assert!(err.contains("Expected key or '}'"), "{err}");
    }

    // Issue #8, case 2: `[1, 2]` is not a section.
    #[test]
    fn section_name_charset() {
        let err = CaisonParser::new("[1, 2]").parse().unwrap_err();
        assert!(
            err.contains("Invalid character ',' in section name"),
            "{err}"
        );
        assert!(err.ends_with("at line 1, col 3"), "{err}");
        let err = CaisonParser::new("[]\nx: 1").parse().unwrap_err();
        assert!(err.contains("Empty section name"), "{err}");
        let err = CaisonParser::new("[a b]\nx: 1").parse().unwrap_err();
        assert!(
            err.contains("Invalid character ' ' in section name"),
            "{err}"
        );

        let doc = CaisonParser::new("[ server-1.eu_west ]\nport: 1")
            .parse()
            .unwrap();
        let CaisonValue::Object(map) = doc.root.value else {
            panic!();
        };
        assert!(map.contains_key("server-1.eu_west"));
    }

    #[test]
    fn test_issue_annotation_comma() {
        let input = r#"@module { purpose: "parse a, b, c" }
        key: 1"#;
        let mut parser = CaisonParser::new(input);
        let doc = parser.parse().unwrap();
        if let CaisonValue::Object(map) = doc.root.value {
            assert_eq!(
                map.get("key").unwrap().annotations[0]
                    .properties
                    .get("purpose")
                    .unwrap(),
                "parse a, b, c"
            );
        } else {
            panic!();
        }
    }
}
