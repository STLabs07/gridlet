use std::collections::{HashMap, HashSet};

use crate::model::address::{letters_to_col, parse_cell_ref_fast};
use crate::model::format::{format_value, parse_numeric_loose};
use crate::model::{CellError, CellValue, NumberFormat, Workbook};

#[derive(Debug, Clone)]
enum Token {
    Number(f64),
    String(String),
    Bool(bool),
    Ident(String),
    SheetPrefix(String), // `Sheet1` or `My Sheet` right before `!`
    LParen,
    RParen,
    Comma,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Amp,
    Percent,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    Error(CellError),
    Eof,
}

fn tokenize(input: &str) -> Result<Vec<Token>, CellError> {
    let mut tokens = Vec::new();
    let s = input.trim_start().strip_prefix('=').unwrap_or(input);
    let bytes = s.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            b':' => {
                tokens.push(Token::Colon);
                i += 1;
            }
            b'+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            b'*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            b'/' => {
                tokens.push(Token::Slash);
                i += 1;
            }
            b'^' => {
                tokens.push(Token::Caret);
                i += 1;
            }
            b'&' => {
                tokens.push(Token::Amp);
                i += 1;
            }
            b'%' => {
                tokens.push(Token::Percent);
                i += 1;
            }
            b'=' => {
                tokens.push(Token::Eq);
                i += 1;
            }
            b'<' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'>' {
                    tokens.push(Token::Neq);
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Le);
                    i += 2;
                } else {
                    tokens.push(Token::Lt);
                    i += 1;
                }
            }
            b'>' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Ge);
                    i += 2;
                } else {
                    tokens.push(Token::Gt);
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                let mut text = String::new();
                while i < bytes.len() {
                    let ch = s[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                    if ch == '"' {
                        if i < bytes.len() && bytes[i] == b'"' {
                            text.push('"');
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        text.push(ch);
                    }
                }
                tokens.push(Token::String(text));
            }
            b'\'' => {
                i += 1;
                let mut name = String::new();
                while i < bytes.len() {
                    let ch = s[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                    if ch == '\'' {
                        if i < bytes.len() && bytes[i] == b'\'' {
                            name.push('\'');
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        name.push(ch);
                    }
                }
                if i < bytes.len() && bytes[i] == b'!' {
                    i += 1;
                    tokens.push(Token::SheetPrefix(name));
                } else {
                    return Err(CellError::Ref);
                }
            }
            b'#' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric()
                        || bytes[i] == b'/'
                        || bytes[i] == b'!'
                        || bytes[i] == b'?')
                {
                    let ch = bytes[i];
                    i += 1;
                    if ch == b'!' || ch == b'?' {
                        break;
                    }
                }
                let err = CellError::parse(&s[start..i]).unwrap_or(CellError::Value);
                tokens.push(Token::Error(err));
            }
            b'0'..=b'9' | b'.' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
                    let save = i;
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                        i += 1;
                    }
                    let dstart = i;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i == dstart {
                        i = save;
                    }
                }
                let n: f64 = s[start..i].parse().map_err(|_| CellError::Value)?;
                tokens.push(Token::Number(n));
            }
            b'$' | b'_' | b'a'..=b'z' | b'A'..=b'Z' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric()
                        || bytes[i] == b'_'
                        || bytes[i] == b'$'
                        || bytes[i] == b'.')
                {
                    i += 1;
                }
                let word = &s[start..i];
                if i < bytes.len() && bytes[i] == b'!' {
                    i += 1;
                    tokens.push(Token::SheetPrefix(word.to_string()));
                } else if word.eq_ignore_ascii_case("TRUE") {
                    tokens.push(Token::Bool(true));
                } else if word.eq_ignore_ascii_case("FALSE") {
                    tokens.push(Token::Bool(false));
                } else {
                    tokens.push(Token::Ident(word.to_string()));
                }
            }
            _ => return Err(CellError::Value),
        }
    }
    tokens.push(Token::Eof);
    Ok(tokens)
}

#[derive(Debug, Clone)]
enum Expr {
    Literal(CellValue),
    CellRef {
        sheet: Option<String>,
        row: usize,
        col: usize,
    },
    RangeRef {
        sheet: Option<String>,
        r1: usize,
        c1: usize,
        r2: usize,
        c2: usize,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
    },
}

#[derive(Debug, Clone, Copy)]
enum UnaryOp {
    Neg,
    Pos,
    Percent,
}

#[derive(Debug, Clone, Copy)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }
    fn next(&mut self) -> Token {
        let tok = self.tokens.get(self.pos).cloned().unwrap_or(Token::Eof);
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn parse(&mut self) -> Result<Expr, CellError> {
        let expr = self.parse_compare()?;
        if !matches!(self.peek(), Token::Eof) {
            return Err(CellError::Value);
        }
        Ok(expr)
    }

    fn parse_compare(&mut self) -> Result<Expr, CellError> {
        let mut left = self.parse_concat()?;
        loop {
            let op = match self.peek() {
                Token::Eq => BinOp::Eq,
                Token::Neq => BinOp::Neq,
                Token::Lt => BinOp::Lt,
                Token::Le => BinOp::Le,
                Token::Gt => BinOp::Gt,
                Token::Ge => BinOp::Ge,
                _ => break,
            };
            self.next();
            let right = self.parse_concat()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_concat(&mut self) -> Result<Expr, CellError> {
        let mut left = self.parse_add()?;
        while matches!(self.peek(), Token::Amp) {
            self.next();
            let right = self.parse_add()?;
            left = Expr::Binary {
                op: BinOp::Concat,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr, CellError> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Token::Plus => BinOp::Add,
                Token::Minus => BinOp::Sub,
                _ => break,
            };
            self.next();
            let right = self.parse_mul()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr, CellError> {
        let mut left = self.parse_pow()?;
        loop {
            let op = match self.peek() {
                Token::Star => BinOp::Mul,
                Token::Slash => BinOp::Div,
                _ => break,
            };
            self.next();
            let right = self.parse_pow()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_pow(&mut self) -> Result<Expr, CellError> {
        let mut left = self.parse_unary()?;
        if matches!(self.peek(), Token::Caret) {
            self.next();
            let right = self.parse_pow()?;
            left = Expr::Binary {
                op: BinOp::Pow,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, CellError> {
        match self.peek() {
            Token::Minus => {
                self.next();
                let e = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(e),
                })
            }
            Token::Plus => {
                self.next();
                let e = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Pos,
                    expr: Box::new(e),
                })
            }
            _ => {
                let mut e = self.parse_primary()?;
                while matches!(self.peek(), Token::Percent) {
                    self.next();
                    e = Expr::Unary {
                        op: UnaryOp::Percent,
                        expr: Box::new(e),
                    };
                }
                Ok(e)
            }
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, CellError> {
        match self.next() {
            Token::Number(n) => Ok(Expr::Literal(CellValue::Number(n))),
            Token::String(s) => Ok(Expr::Literal(CellValue::Text(s.into()))),
            Token::Bool(b) => Ok(Expr::Literal(CellValue::Bool(b))),
            Token::Error(e) => Ok(Expr::Literal(CellValue::Error(e))),
            Token::LParen => {
                let e = self.parse_compare()?;
                if !matches!(self.next(), Token::RParen) {
                    return Err(CellError::Value);
                }
                Ok(e)
            }
            Token::SheetPrefix(sheet_name) => {
                let first = match self.next() {
                    Token::Ident(id) => id,
                    _ => return Err(CellError::Ref),
                };
                self.parse_ref_or_range(Some(sheet_name), &first)
            }
            Token::Ident(name) => {
                if matches!(self.peek(), Token::LParen) {
                    self.next();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Token::RParen) {
                        loop {
                            args.push(self.parse_compare()?);
                            if matches!(self.peek(), Token::Comma) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                    }
                    if !matches!(self.next(), Token::RParen) {
                        return Err(CellError::Value);
                    }
                    Ok(Expr::Call {
                        name: name.to_ascii_uppercase(),
                        args,
                    })
                } else {
                    self.parse_ref_or_range(None, &name)
                }
            }
            _ => Err(CellError::Value),
        }
    }

    fn parse_ref_or_range(&mut self, sheet: Option<String>, first: &str) -> Result<Expr, CellError> {
        let cleaned = first.replace('$', "");
        if matches!(self.peek(), Token::Colon) {
            self.next();
            let second_tok = self.next();
            let second = match second_tok {
                Token::Ident(id) => id.replace('$', ""),
                _ => return Err(CellError::Ref),
            };
            // Support whole-column range like `A:A` or `A:C`
            if let (Some(c1), Some(c2)) = (letters_to_col(&cleaned), letters_to_col(&second)) {
                return Ok(Expr::RangeRef {
                    sheet,
                    r1: 0,
                    c1: c1.min(c2),
                    r2: 1_048_575,
                    c2: c1.max(c2),
                });
            }
            let (r1, c1) = parse_cell_ref_fast(&cleaned).ok_or(CellError::Ref)?;
            let (r2, c2) = parse_cell_ref_fast(&second).ok_or(CellError::Ref)?;
            return Ok(Expr::RangeRef {
                sheet,
                r1: r1.min(r2),
                c1: c1.min(c2),
                r2: r1.max(r2),
                c2: c1.max(c2),
            });
        }
        let (row, col) = parse_cell_ref_fast(&cleaned).ok_or(CellError::Name)?;
        Ok(Expr::CellRef { sheet, row, col })
    }
}

struct Evaluator<'a> {
    wb: &'a Workbook,
    cache: HashMap<(usize, usize, usize), CellValue>,
    visiting: HashSet<(usize, usize, usize)>,
    preserve_cached_unknown: bool,
}

impl<'a> Evaluator<'a> {
    fn eval_cell(&mut self, sheet_idx: usize, row: usize, col: usize) -> CellValue {
        let key = (sheet_idx, row, col);
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        let Some(sheet) = self.wb.sheets.get(sheet_idx) else {
            return CellValue::Error(CellError::Ref);
        };
        let Some(formula) = sheet.get_formula(row, col) else {
            return sheet.get_value(row, col).clone();
        };
        if !self.visiting.insert(key) {
            return CellValue::Error(CellError::Cycle);
        }
        let res = match tokenize(formula).and_then(|t| Parser { tokens: t, pos: 0 }.parse()) {
            Ok(ast) => self.eval_expr(&ast, sheet_idx),
            Err(e) => {
                if self.preserve_cached_unknown && !sheet.get_value(row, col).is_empty() {
                    sheet.get_value(row, col).clone()
                } else {
                    CellValue::Error(e)
                }
            }
        };
        let final_val = if self.preserve_cached_unknown
            && matches!(res, CellValue::Error(CellError::Name))
            && !sheet.get_value(row, col).is_empty()
        {
            sheet.get_value(row, col).clone()
        } else {
            res
        };
        self.visiting.remove(&key);
        self.cache.insert(key, final_val.clone());
        final_val
    }

    fn resolve_sheet(&self, cur: usize, name: &Option<String>) -> Option<usize> {
        match name {
            None => Some(cur),
            Some(n) => self.wb.sheet_index_by_name(n),
        }
    }

    fn eval_expr(&mut self, expr: &Expr, sheet_idx: usize) -> CellValue {
        match expr {
            Expr::Literal(v) => v.clone(),
            Expr::CellRef { sheet, row, col } => {
                let Some(si) = self.resolve_sheet(sheet_idx, sheet) else {
                    return CellValue::Error(CellError::Ref);
                };
                self.eval_cell(si, *row, *col)
            }
            Expr::RangeRef { .. } => CellValue::Error(CellError::Value),
            Expr::Unary { op, expr } => {
                let v = self.eval_expr(expr, sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                let Some(n) = to_number(&v) else {
                    return CellValue::Error(CellError::Value);
                };
                match op {
                    UnaryOp::Neg => CellValue::Number(-n),
                    UnaryOp::Pos => CellValue::Number(n),
                    UnaryOp::Percent => CellValue::Number(n / 100.0),
                }
            }
            Expr::Binary { op, left, right } => {
                let lv = self.eval_expr(left, sheet_idx);
                if let CellValue::Error(e) = lv {
                    return CellValue::Error(e);
                }
                let rv = self.eval_expr(right, sheet_idx);
                if let CellValue::Error(e) = rv {
                    return CellValue::Error(e);
                }
                match op {
                    BinOp::Concat => {
                        let ls = value_to_plain_str(&lv);
                        let rs = value_to_plain_str(&rv);
                        CellValue::Text(format!("{ls}{rs}").into())
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow => {
                        let (Some(a), Some(b)) = (to_number(&lv), to_number(&rv)) else {
                            return CellValue::Error(CellError::Value);
                        };
                        let r = match op {
                            BinOp::Add => a + b,
                            BinOp::Sub => a - b,
                            BinOp::Mul => a * b,
                            BinOp::Div => {
                                if b == 0.0 {
                                    return CellValue::Error(CellError::Div0);
                                }
                                a / b
                            }
                            BinOp::Pow => a.powf(b),
                            _ => unreachable!(),
                        };
                        if !r.is_finite() {
                            CellValue::Error(CellError::Num)
                        } else {
                            CellValue::Number(r)
                        }
                    }
                    BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let ord = compare_values(&lv, &rv);
                        let ok = match op {
                            BinOp::Eq => ord == std::cmp::Ordering::Equal,
                            BinOp::Neq => ord != std::cmp::Ordering::Equal,
                            BinOp::Lt => ord == std::cmp::Ordering::Less,
                            BinOp::Le => ord != std::cmp::Ordering::Greater,
                            BinOp::Gt => ord == std::cmp::Ordering::Greater,
                            BinOp::Ge => ord != std::cmp::Ordering::Less,
                            _ => unreachable!(),
                        };
                        CellValue::Bool(ok)
                    }
                }
            }
            Expr::Call { name, args } => self.eval_call(name, args, sheet_idx),
        }
    }

    fn collect_values(&mut self, args: &[Expr], sheet_idx: usize) -> Result<Vec<CellValue>, CellError> {
        let mut out = Vec::new();
        for arg in args {
            match arg {
                Expr::RangeRef { sheet, r1, c1, r2, c2 } => {
                    let si = self.resolve_sheet(sheet_idx, sheet).ok_or(CellError::Ref)?;
                    let max_r = self.wb.sheets[si].used_bounds().0;
                    let end_r = (*r2).min(max_r.saturating_sub(1).max(*r1));
                    let end_c = (*c2).min(self.wb.sheets[si].max_col.saturating_sub(1).max(*c1));
                    for r in *r1..=end_r {
                        for c in *c1..=end_c {
                            out.push(self.eval_cell(si, r, c));
                        }
                    }
                }
                _ => out.push(self.eval_expr(arg, sheet_idx)),
            }
        }
        Ok(out)
    }

    fn collect_range_cells(&mut self, arg: &Expr, sheet_idx: usize) -> Result<Vec<CellValue>, CellError> {
        match arg {
            Expr::RangeRef { sheet, r1, c1, r2, c2 } => {
                let si = self.resolve_sheet(sheet_idx, sheet).ok_or(CellError::Ref)?;
                let max_r = self.wb.sheets[si].used_bounds().0;
                let end_r = (*r2).min(max_r.saturating_sub(1));
                if max_r == 0 || *r1 > end_r {
                    return Ok(Vec::new());
                }
                let mut out = Vec::new();
                for r in *r1..=end_r {
                    for c in *c1..=*c2 {
                        out.push(self.eval_cell(si, r, c));
                    }
                }
                Ok(out)
            }
            _ => Ok(vec![self.eval_expr(arg, sheet_idx)]),
        }
    }

    fn eval_call(&mut self, name: &str, args: &[Expr], sheet_idx: usize) -> CellValue {
        match name {
            "SUM" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let mut sum = 0.0;
                for v in vals {
                    match v {
                        CellValue::Error(e) => return CellValue::Error(e),
                        CellValue::Number(n) => sum += n,
                        _ => {}
                    }
                }
                CellValue::Number(sum)
            }
            "AVERAGE" | "AVG" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let mut sum = 0.0;
                let mut cnt = 0usize;
                for v in vals {
                    match v {
                        CellValue::Error(e) => return CellValue::Error(e),
                        CellValue::Number(n) => {
                            sum += n;
                            cnt += 1;
                        }
                        _ => {}
                    }
                }
                if cnt == 0 {
                    CellValue::Error(CellError::Div0)
                } else {
                    CellValue::Number(sum / cnt as f64)
                }
            }
            "COUNT" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let cnt = vals.iter().filter(|v| matches!(v, CellValue::Number(_))).count();
                CellValue::Number(cnt as f64)
            }
            "COUNTA" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let cnt = vals
                    .iter()
                    .filter(|v| match v {
                        CellValue::Empty => false,
                        CellValue::Text(s) => !s.is_empty(),
                        _ => true,
                    })
                    .count();
                CellValue::Number(cnt as f64)
            }
            "COUNTBLANK" => {
                let mut blanks = 0usize;
                for arg in args {
                    match arg {
                        Expr::RangeRef { sheet, r1, c1, r2, c2 } => {
                            let Some(si) = self.resolve_sheet(sheet_idx, sheet) else {
                                return CellValue::Error(CellError::Ref);
                            };
                            let end_r = (*r2).min(self.wb.sheets[si].rows.len().max(*r1 + 10_000));
                            for r in *r1..=end_r.min(*r2) {
                                for c in *c1..=*c2 {
                                    let v = self.eval_cell(si, r, c);
                                    if matches!(v, CellValue::Empty)
                                        || matches!(&v, CellValue::Text(s) if s.is_empty())
                                    {
                                        blanks += 1;
                                    }
                                }
                            }
                        }
                        _ => {
                            let v = self.eval_expr(arg, sheet_idx);
                            if matches!(v, CellValue::Empty)
                                || matches!(&v, CellValue::Text(s) if s.is_empty())
                            {
                                blanks += 1;
                            }
                        }
                    }
                }
                CellValue::Number(blanks as f64)
            }
            "MIN" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let mut m: Option<f64> = None;
                for v in vals {
                    match v {
                        CellValue::Error(e) => return CellValue::Error(e),
                        CellValue::Number(n) => m = Some(m.map_or(n, |cur| cur.min(n))),
                        _ => {}
                    }
                }
                CellValue::Number(m.unwrap_or(0.0))
            }
            "MAX" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let mut m: Option<f64> = None;
                for v in vals {
                    match v {
                        CellValue::Error(e) => return CellValue::Error(e),
                        CellValue::Number(n) => m = Some(m.map_or(n, |cur| cur.max(n))),
                        _ => {}
                    }
                }
                CellValue::Number(m.unwrap_or(0.0))
            }
            "ROUND" => {
                if args.is_empty() || args.len() > 2 {
                    return CellValue::Error(CellError::Value);
                }
                let x = match self.eval_num(&args[0], sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let digits = if args.len() == 2 {
                    match self.eval_num(&args[1], sheet_idx) {
                        Ok(v) => v.trunc() as i32,
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    0
                };
                let factor = 10f64.powi(digits);
                CellValue::Number((x * factor).round() / factor)
            }
            "ABS" => {
                if args.len() != 1 {
                    return CellValue::Error(CellError::Value);
                }
                match self.eval_num(&args[0], sheet_idx) {
                    Ok(v) => CellValue::Number(v.abs()),
                    Err(e) => CellValue::Error(e),
                }
            }
            "IF" => {
                if args.len() < 2 || args.len() > 3 {
                    return CellValue::Error(CellError::Value);
                }
                let cond = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = cond {
                    return CellValue::Error(e);
                }
                let truthy = match to_bool(&cond) {
                    Some(b) => b,
                    None => return CellValue::Error(CellError::Value),
                };
                if truthy {
                    self.eval_expr(&args[1], sheet_idx)
                } else if args.len() == 3 {
                    self.eval_expr(&args[2], sheet_idx)
                } else {
                    CellValue::Bool(false)
                }
            }
            "IFERROR" => {
                if args.len() != 2 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if matches!(v, CellValue::Error(_)) {
                    self.eval_expr(&args[1], sheet_idx)
                } else {
                    v
                }
            }
            "AND" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let mut saw = false;
                for v in vals {
                    if let CellValue::Error(e) = v {
                        return CellValue::Error(e);
                    }
                    if let Some(b) = to_bool(&v) {
                        saw = true;
                        if !b {
                            return CellValue::Bool(false);
                        }
                    }
                }
                if saw {
                    CellValue::Bool(true)
                } else {
                    CellValue::Error(CellError::Value)
                }
            }
            "OR" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let mut saw = false;
                for v in vals {
                    if let CellValue::Error(e) = v {
                        return CellValue::Error(e);
                    }
                    if let Some(b) = to_bool(&v) {
                        saw = true;
                        if b {
                            return CellValue::Bool(true);
                        }
                    }
                }
                if saw {
                    CellValue::Bool(false)
                } else {
                    CellValue::Error(CellError::Value)
                }
            }
            "NOT" => {
                if args.len() != 1 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                match to_bool(&v) {
                    Some(b) => CellValue::Bool(!b),
                    None => CellValue::Error(CellError::Value),
                }
            }
            "CONCAT" | "CONCATENATE" => {
                let vals = match self.collect_values(args, sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let mut out = String::new();
                for v in vals {
                    if let CellValue::Error(e) = v {
                        return CellValue::Error(e);
                    }
                    out.push_str(&value_to_plain_str(&v));
                }
                CellValue::Text(out.into())
            }
            "LEN" => {
                if args.len() != 1 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                CellValue::Number(value_to_plain_str(&v).chars().count() as f64)
            }
            "LOWER" => {
                if args.len() != 1 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                CellValue::Text(value_to_plain_str(&v).to_lowercase().into())
            }
            "UPPER" => {
                if args.len() != 1 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                CellValue::Text(value_to_plain_str(&v).to_uppercase().into())
            }
            "TRIM" => {
                if args.len() != 1 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                let collapsed = value_to_plain_str(&v)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                CellValue::Text(collapsed.into())
            }
            "LEFT" => {
                if args.is_empty() || args.len() > 2 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                let n = if args.len() == 2 {
                    match self.eval_num(&args[1], sheet_idx) {
                        Ok(k) if k >= 0.0 => k.floor() as usize,
                        _ => return CellValue::Error(CellError::Value),
                    }
                } else {
                    1
                };
                let s: String = value_to_plain_str(&v).chars().take(n).collect();
                CellValue::Text(s.into())
            }
            "RIGHT" => {
                if args.is_empty() || args.len() > 2 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                let n = if args.len() == 2 {
                    match self.eval_num(&args[1], sheet_idx) {
                        Ok(k) if k >= 0.0 => k.floor() as usize,
                        _ => return CellValue::Error(CellError::Value),
                    }
                } else {
                    1
                };
                let chars: Vec<char> = value_to_plain_str(&v).chars().collect();
                let start = chars.len().saturating_sub(n);
                let s: String = chars[start..].iter().collect();
                CellValue::Text(s.into())
            }
            "MID" => {
                if args.len() != 3 {
                    return CellValue::Error(CellError::Value);
                }
                let v = self.eval_expr(&args[0], sheet_idx);
                if let CellValue::Error(e) = v {
                    return CellValue::Error(e);
                }
                let start = match self.eval_num(&args[1], sheet_idx) {
                    Ok(k) if k >= 1.0 => (k.floor() as usize) - 1,
                    _ => return CellValue::Error(CellError::Value),
                };
                let len = match self.eval_num(&args[2], sheet_idx) {
                    Ok(k) if k >= 0.0 => k.floor() as usize,
                    _ => return CellValue::Error(CellError::Value),
                };
                let s: String = value_to_plain_str(&v).chars().skip(start).take(len).collect();
                CellValue::Text(s.into())
            }
            "COUNTIF" => {
                if args.len() != 2 {
                    return CellValue::Error(CellError::Value);
                }
                let range_vals = match self.collect_range_cells(&args[0], sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let crit = self.eval_expr(&args[1], sheet_idx);
                let cnt = range_vals
                    .iter()
                    .filter(|v| matches_criteria(v, &crit))
                    .count();
                CellValue::Number(cnt as f64)
            }
            "SUMIF" => {
                if args.len() < 2 || args.len() > 3 {
                    return CellValue::Error(CellError::Value);
                }
                let crit_vals = match self.collect_range_cells(&args[0], sheet_idx) {
                    Ok(v) => v,
                    Err(e) => return CellValue::Error(e),
                };
                let crit = self.eval_expr(&args[1], sheet_idx);
                let sum_vals = if args.len() == 3 {
                    match self.collect_range_cells(&args[2], sheet_idx) {
                        Ok(v) => v,
                        Err(e) => return CellValue::Error(e),
                    }
                } else {
                    crit_vals.clone()
                };
                let mut sum = 0.0;
                for (cv, sv) in crit_vals.iter().zip(sum_vals.iter()) {
                    if matches_criteria(cv, &crit)
                        && let CellValue::Number(n) = sv
                    {
                        sum += *n;
                    }
                }
                CellValue::Number(sum)
            }
            _ => CellValue::Error(CellError::Name),
        }
    }

    fn eval_num(&mut self, expr: &Expr, sheet_idx: usize) -> Result<f64, CellError> {
        let v = self.eval_expr(expr, sheet_idx);
        if let CellValue::Error(e) = v {
            return Err(e);
        }
        to_number(&v).ok_or(CellError::Value)
    }
}

fn to_number(v: &CellValue) -> Option<f64> {
    match v {
        CellValue::Empty => Some(0.0),
        CellValue::Number(n) => Some(*n),
        CellValue::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        CellValue::Text(s) => parse_numeric_loose(s),
        CellValue::Error(_) => None,
    }
}

fn to_bool(v: &CellValue) -> Option<bool> {
    match v {
        CellValue::Empty => Some(false),
        CellValue::Bool(b) => Some(*b),
        CellValue::Number(n) => Some(*n != 0.0),
        CellValue::Text(s) => {
            if s.eq_ignore_ascii_case("true") {
                Some(true)
            } else if s.eq_ignore_ascii_case("false") {
                Some(false)
            } else {
                None
            }
        }
        CellValue::Error(_) => None,
    }
}

fn value_to_plain_str(v: &CellValue) -> String {
    format_value(v, &NumberFormat::General, crate::model::DateSystem::Date1900)
}

fn compare_values(a: &CellValue, b: &CellValue) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (CellValue::Empty, CellValue::Empty) => Ordering::Equal,
        (CellValue::Empty, CellValue::Number(n)) => 0.0f64.partial_cmp(n).unwrap_or(Ordering::Equal),
        (CellValue::Number(n), CellValue::Empty) => n.partial_cmp(&0.0).unwrap_or(Ordering::Equal),
        (CellValue::Empty, CellValue::Text(s)) => "".cmp(s.as_ref()),
        (CellValue::Text(s), CellValue::Empty) => s.as_ref().cmp(""),
        (CellValue::Number(x), CellValue::Number(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (CellValue::Bool(x), CellValue::Bool(y)) => x.cmp(y),
        (CellValue::Text(x), CellValue::Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (CellValue::Number(_), CellValue::Text(_)) => Ordering::Less,
        (CellValue::Text(_), CellValue::Number(_)) => Ordering::Greater,
        (CellValue::Bool(_), _) => Ordering::Greater,
        (_, CellValue::Bool(_)) => Ordering::Less,
        _ => value_to_plain_str(a)
            .to_lowercase()
            .cmp(&value_to_plain_str(b).to_lowercase()),
    }
}

fn matches_criteria(val: &CellValue, crit: &CellValue) -> bool {
    let cs = value_to_plain_str(crit);
    if let Some(rest) = cs.strip_prefix(">=") {
        if let (Some(a), Some(b)) = (to_number(val), parse_numeric_loose(rest)) {
            return a >= b;
        }
    } else if let Some(rest) = cs.strip_prefix("<=") {
        if let (Some(a), Some(b)) = (to_number(val), parse_numeric_loose(rest)) {
            return a <= b;
        }
    } else if let Some(rest) = cs.strip_prefix("<>") {
        let target = rest.trim();
        return !value_to_plain_str(val).eq_ignore_ascii_case(target);
    } else if let Some(rest) = cs.strip_prefix('>') {
        if let (Some(a), Some(b)) = (to_number(val), parse_numeric_loose(rest)) {
            return a > b;
        }
    } else if let Some(rest) = cs.strip_prefix('<') {
        if let (Some(a), Some(b)) = (to_number(val), parse_numeric_loose(rest)) {
            return a < b;
        }
    } else if let Some(rest) = cs.strip_prefix('=') {
        return value_to_plain_str(val).eq_ignore_ascii_case(rest.trim());
    }
    compare_values(val, crit) == std::cmp::Ordering::Equal
}

/// Evaluate all formulas across the workbook, writing computed values into `sheet.rows`.
pub fn recalculate_workbook(wb: &mut Workbook) {
    recalculate_inner(wb, false);
}

/// Same as `recalculate_workbook`, except imported formulas using unsupported advanced functions
/// preserve their existing cached value from the file instead of showing `#NAME?`.
pub fn recalculate_on_load(wb: &mut Workbook) {
    recalculate_inner(wb, true);
}

fn recalculate_inner(wb: &mut Workbook, preserve_cached_unknown: bool) {
    let has_any = wb.sheets.iter().any(|s| !s.formulas.is_empty());
    if !has_any {
        return;
    }
    let mut keys = Vec::new();
    for (si, s) in wb.sheets.iter().enumerate() {
        for &(r, c) in s.formulas.keys() {
            keys.push((si, r, c));
        }
    }
    let results: Vec<((usize, usize, usize), CellValue)> = {
        let mut ev = Evaluator {
            wb,
            cache: HashMap::with_capacity(keys.len()),
            visiting: HashSet::new(),
            preserve_cached_unknown,
        };
        keys.into_iter()
            .map(|k| (k, ev.eval_cell(k.0, k.1, k.2)))
            .collect()
    };
    for ((si, r, c), val) in results {
        wb.sheets[si].set_value(r, c, val);
    }
}
