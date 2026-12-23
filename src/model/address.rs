use std::fmt;

/// Zero-based cell coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellAddr {
    pub row: usize,
    pub col: usize,
}

impl CellAddr {
    pub const fn new(row: usize, col: usize) -> Self {
        Self { row, col }
    }

    /// Format as standard A1 notation (1-based row, letters col).
    pub fn to_a1(self) -> String {
        let mut s = col_to_letters(self.col);
        s.push_str(&(self.row + 1).to_string());
        s
    }

    /// Parse standard A1 cell notation (strips `$` anchors). Returns None if invalid.
    pub fn parse_a1(input: &str) -> Option<Self> {
        let s = input.trim();
        if s.is_empty() {
            return None;
        }
        let bytes = s.as_bytes();
        let mut i = 0;
        if i < bytes.len() && bytes[i] == b'$' {
            i += 1;
        }
        let col_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let col_end = i;
        if col_start == col_end || col_end - col_start > 3 {
            return None;
        }
        if i < bytes.len() && bytes[i] == b'$' {
            i += 1;
        }
        let row_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i != bytes.len() || row_start == i {
            return None;
        }
        let col = letters_to_col(&s[col_start..col_end])?;
        let row_1based: usize = s[row_start..].parse().ok()?;
        if row_1based == 0 || row_1based > 1_048_576 || col >= 16_384 {
            return None;
        }
        Some(Self {
            row: row_1based - 1,
            col,
        })
    }
}

impl fmt::Display for CellAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_a1())
    }
}

/// Normalized zero-based rectangular range (start <= end on both axes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RangeAddr {
    pub start: CellAddr,
    pub end: CellAddr,
}

impl RangeAddr {
    pub fn new(a: CellAddr, b: CellAddr) -> Self {
        Self {
            start: CellAddr::new(a.row.min(b.row), a.col.min(b.col)),
            end: CellAddr::new(a.row.max(b.row), a.col.max(b.col)),
        }
    }

    pub fn single(a: CellAddr) -> Self {
        Self { start: a, end: a }
    }

    pub fn is_single(&self) -> bool {
        self.start == self.end
    }

    pub fn contains(&self, addr: CellAddr) -> bool {
        addr.row >= self.start.row
            && addr.row <= self.end.row
            && addr.col >= self.start.col
            && addr.col <= self.end.col
    }

    pub fn row_count(&self) -> usize {
        self.end.row - self.start.row + 1
    }

    pub fn col_count(&self) -> usize {
        self.end.col - self.start.col + 1
    }

    pub fn to_a1(&self) -> String {
        if self.is_single() {
            self.start.to_a1()
        } else {
            format!("{}:{}", self.start.to_a1(), self.end.to_a1())
        }
    }

    /// Parse `A1`, `A1:C5`, or `$A$1:$C$5`.
    pub fn parse_a1(input: &str) -> Option<Self> {
        let s = input.trim();
        if let Some((left, right)) = s.split_once(':') {
            let a = CellAddr::parse_a1(left)?;
            let b = CellAddr::parse_a1(right)?;
            Some(Self::new(a, b))
        } else {
            CellAddr::parse_a1(s).map(Self::single)
        }
    }
}

/// Optional sheet-qualified reference like `Sheet2!A1:B4` or `'My Sheet'!C3`.
pub fn split_sheet_ref(input: &str) -> (Option<String>, &str) {
    let s = input.trim();
    if let Some(rest) = s.strip_prefix('\'') {
        let mut sheet = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((idx, ch)) = chars.next() {
            if ch == '\'' {
                if let Some(&(_, '\'')) = chars.peek() {
                    sheet.push('\'');
                    chars.next();
                } else {
                    let after = &rest[idx + ch.len_utf8()..];
                    if let Some(addr) = after.strip_prefix('!') {
                        return (Some(sheet), addr);
                    }
                    break;
                }
            } else {
                sheet.push(ch);
            }
        }
        (None, s)
    } else if let Some((sheet, addr)) = s.split_once('!') {
        if !sheet.is_empty() && !addr.is_empty() {
            (Some(sheet.to_string()), addr)
        } else {
            (None, s)
        }
    } else {
        (None, s)
    }
}

/// Zero-based column index to Excel letters: 0 -> "A", 25 -> "Z", 26 -> "AA".
pub fn col_to_letters(mut col: usize) -> String {
    let mut buf = [0u8; 8];
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'A' + (col % 26) as u8;
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("A").to_string()
}

/// Excel column letters to zero-based index: "A" -> Some(0), "AA" -> Some(26).
pub fn letters_to_col(letters: &str) -> Option<usize> {
    if letters.is_empty() {
        return None;
    }
    let mut acc: usize = 0;
    for b in letters.bytes() {
        let upper = b.to_ascii_uppercase();
        if !upper.is_ascii_uppercase() {
            return None;
        }
        let digit = (upper - b'A') as usize + 1;
        acc = acc.checked_mul(26)?.checked_add(digit)?;
    }
    Some(acc - 1)
}

/// Parse an Excel cell reference from bytes fast (used by XLSX reader).
pub fn parse_cell_ref_fast(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut col: usize = 0;
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        let u = bytes[i].to_ascii_uppercase();
        col = col.checked_mul(26)?.checked_add((u - b'A') as usize + 1)?;
        i += 1;
    }
    if i == 0 || i == bytes.len() {
        return None;
    }
    let mut row: usize = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if !b.is_ascii_digit() {
            return None;
        }
        row = row.checked_mul(10)?.checked_add((b - b'0') as usize)?;
        i += 1;
    }
    if row == 0 || row > 1_048_576 || col > 16_384 {
        return None;
    }
    Some((row - 1, col - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn col_roundtrip() {
        for c in [0, 1, 25, 26, 27, 51, 52, 701, 702, 16_383] {
            let s = col_to_letters(c);
            assert_eq!(letters_to_col(&s), Some(c), "failed for {c} -> {s}");
        }
    }

    #[test]
    fn addr_parse() {
        assert_eq!(CellAddr::parse_a1("A1"), Some(CellAddr::new(0, 0)));
        assert_eq!(CellAddr::parse_a1("$B$12"), Some(CellAddr::new(11, 1)));
        assert_eq!(CellAddr::parse_a1("aa100"), Some(CellAddr::new(99, 26)));
        assert_eq!(CellAddr::parse_a1("0A"), None);
        assert_eq!(CellAddr::parse_a1("A0"), None);
        assert_eq!(
            RangeAddr::parse_a1("C5:A2"),
            Some(RangeAddr::new(CellAddr::new(1, 0), CellAddr::new(4, 2)))
        );
        assert_eq!(
            split_sheet_ref("'Q1 ''26'' Sales'!B2:D9"),
            (Some("Q1 '26' Sales".to_string()), "B2:D9")
        );
    }
}
