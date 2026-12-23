use std::borrow::Cow;

use super::IoError;

const MAX_XML_DEPTH: usize = 256;

#[derive(Debug, Clone)]
pub enum XmlEvent<'a> {
    Start {
        name: &'a str,
        raw_attrs: &'a str,
        empty: bool,
    },
    End {
        name: &'a str,
    },
    Text(Cow<'a, str>),
}

/// Strip XML namespace prefix: `"x:row"` -> `"row"`, `"table:table-cell"` -> `"table-cell"`.
pub fn local_name(name: &str) -> &str {
    name.split_once(':').map(|(_, l)| l).unwrap_or(name)
}

/// Streaming zero-copy XML pull reader (safe against malformed XML and deeply nested bombs).
pub struct XmlReader<'a> {
    input: &'a str,
    pos: usize,
    depth: usize,
}

impl<'a> XmlReader<'a> {
    pub fn new(input: &'a str) -> Self {
        let trimmed = input.strip_prefix('\u{feff}').unwrap_or(input);
        Self {
            input: trimmed,
            pos: 0,
            depth: 0,
        }
    }

    pub fn next_event(&mut self) -> Result<Option<XmlEvent<'a>>, IoError> {
        let bytes = self.input.as_bytes();
        while self.pos < bytes.len() {
            if bytes[self.pos] == b'<' {
                let rest = &self.input[self.pos..];
                if rest.starts_with("<!--") {
                    if let Some(end) = rest.find("-->") {
                        self.pos += end + 3;
                        continue;
                    }
                    return Err(IoError::Corrupt("Unterminated XML comment".into()));
                }
                if rest.starts_with("<?") {
                    if let Some(end) = rest.find("?>") {
                        self.pos += end + 2;
                        continue;
                    }
                    return Err(IoError::Corrupt("Unterminated XML processing instruction".into()));
                }
                if rest.starts_with("<![CDATA[") {
                    if let Some(end) = rest.find("]]>") {
                        let text = &rest[9..end];
                        self.pos += end + 3;
                        return Ok(Some(XmlEvent::Text(Cow::Borrowed(text))));
                    }
                    return Err(IoError::Corrupt("Unterminated XML CDATA section".into()));
                }
                if rest.starts_with("<!") {
                    // DOCTYPE or declaration — skip safely without expanding external entities (XXE-proof!).
                    if let Some(end) = rest.find('>') {
                        self.pos += end + 1;
                        continue;
                    }
                    return Err(IoError::Corrupt("Unterminated XML declaration".into()));
                }
                if rest.starts_with("</") {
                    let close = rest
                        .find('>')
                        .ok_or_else(|| IoError::Corrupt("Unterminated closing XML tag".into()))?;
                    let name = rest[2..close].trim();
                    self.pos += close + 1;
                    self.depth = self.depth.saturating_sub(1);
                    return Ok(Some(XmlEvent::End { name }));
                }
                // Opening or self-closing tag — scan honoring quoted attribute values that may contain '>'!
                let tag_end = find_tag_end(rest)
                    .ok_or_else(|| IoError::Corrupt("Unterminated opening XML tag".into()))?;
                let inner = &rest[1..tag_end];
                self.pos += tag_end + 1;
                let (trimmed, empty) = match inner.strip_suffix('/') {
                    Some(s) => (s, true),
                    None => (inner, false),
                };
                let name_end = trimmed
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(trimmed.len());
                let name = &trimmed[..name_end];
                let raw_attrs = &trimmed[name_end..];
                if !empty {
                    self.depth += 1;
                    if self.depth > MAX_XML_DEPTH {
                        return Err(IoError::Corrupt("XML nesting depth limit exceeded".into()));
                    }
                }
                return Ok(Some(XmlEvent::Start {
                    name,
                    raw_attrs,
                    empty,
                }));
            } else {
                let start = self.pos;
                let rel = memchr::memchr(b'<', &bytes[start..]).unwrap_or(bytes.len() - start);
                self.pos = start + rel;
                let raw = &self.input[start..self.pos];
                return Ok(Some(XmlEvent::Text(unescape_xml(raw))));
            }
        }
        Ok(None)
    }
}

fn find_tag_end(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut i = 1;
    let mut quote: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'"' || b == b'\'' {
            quote = b;
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Iterate `(name, decoded_value)` pairs from a tag's `raw_attrs` slice.
pub fn parse_attrs(raw_attrs: &str) -> AttrIter<'_> {
    AttrIter { s: raw_attrs, pos: 0 }
}

pub struct AttrIter<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Iterator for AttrIter<'a> {
    type Item = (&'a str, Cow<'a, str>);

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.s.as_bytes();
        while self.pos < bytes.len() && bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
        if self.pos >= bytes.len() {
            return None;
        }
        let name_start = self.pos;
        while self.pos < bytes.len()
            && !bytes[self.pos].is_ascii_whitespace()
            && bytes[self.pos] != b'='
            && bytes[self.pos] != b'/'
        {
            self.pos += 1;
        }
        let name = &self.s[name_start..self.pos];
        if name.is_empty() {
            return None;
        }
        while self.pos < bytes.len() && bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
        if self.pos >= bytes.len() || bytes[self.pos] != b'=' {
            return Some((name, Cow::Borrowed("")));
        }
        self.pos += 1;
        while self.pos < bytes.len() && bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
        if self.pos >= bytes.len() {
            return Some((name, Cow::Borrowed("")));
        }
        let quote = bytes[self.pos];
        if quote == b'"' || quote == b'\'' {
            self.pos += 1;
            let val_start = self.pos;
            while self.pos < bytes.len() && bytes[self.pos] != quote {
                self.pos += 1;
            }
            let raw_val = &self.s[val_start..self.pos];
            if self.pos < bytes.len() {
                self.pos += 1;
            }
            Some((name, unescape_xml(raw_val)))
        } else {
            let val_start = self.pos;
            while self.pos < bytes.len() && !bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            Some((name, unescape_xml(&self.s[val_start..self.pos])))
        }
    }
}

pub fn get_attr<'a>(raw_attrs: &'a str, target_local: &str) -> Option<Cow<'a, str>> {
    for (k, v) in parse_attrs(raw_attrs) {
        if local_name(k) == target_local {
            return Some(v);
        }
    }
    None
}

pub fn get_attr_exact<'a>(raw_attrs: &'a str, target: &str) -> Option<Cow<'a, str>> {
    for (k, v) in parse_attrs(raw_attrs) {
        if k == target {
            return Some(v);
        }
    }
    None
}

/// Unescape XML character entities (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&#N;`, `&#xH;`).
pub fn unescape_xml<'a>(s: &'a str) -> Cow<'a, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';').filter(|&i| i <= 10) {
            let ent = &after[..semi];
            let replaced = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = replaced {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Decode Excel OOXML `_xHHHH_` escape sequences (e.g., `_x000A_` -> `\n`).
pub fn unescape_excel_x(s: &str) -> String {
    if !s.contains("_x") {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 7 <= bytes.len()
            && bytes[i] == b'_'
            && bytes[i + 1] == b'x'
            && bytes[i + 6] == b'_'
            && bytes[i + 2..i + 6].iter().all(|b| b.is_ascii_hexdigit())
            && let Ok(code) = u32::from_str_radix(&s[i + 2..i + 6], 16)
            && let Some(ch) = char::from_u32(code)
        {
            out.push(ch);
            i += 7;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Escape text safely for XML element body or attribute value (stripping illegal XML 1.0 control chars).
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Legal XML 1.0 whitespace
            '\t' | '\n' | '\r' => out.push(ch),
            // Strip illegal XML 1.0 control chars
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}
