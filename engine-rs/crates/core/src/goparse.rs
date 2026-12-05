//! Go-compatible number parsing and `fmt.Sscanf`, for the places where a playlist or a config value is read the
//! way Go reads it: `strconv.ParseFloat` accepts `1_0`, `0x1p-2`, `inf` and rejects ` 1`, and `Sscanf("%d")`
//! skips leading spaces, takes a sign and ignores whatever follows the number.

/// What `strconv` reports: bad syntax, or a value outside the type's range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumError {
    Syntax,
    Range,
}

fn lower(c: u8) -> u8 {
    c | 0x20
}

/// `strconv`'s `underscoreOK`: underscores may only separate digits (a base prefix counts as a digit).
fn underscore_ok(s: &[u8]) -> bool {
    let mut s = s;
    if let [b'-' | b'+', rest @ ..] = s {
        s = rest;
    }
    let mut saw = b'^';
    let mut i = 0;
    let mut hex = false;
    if s.len() >= 2 && s[0] == b'0' && matches!(lower(s[1]), b'b' | b'o' | b'x') {
        i = 2;
        saw = b'0';
        hex = lower(s[1]) == b'x';
    }
    while i < s.len() {
        let c = s[i];
        if c.is_ascii_digit() || (hex && (b'a'..=b'f').contains(&lower(c))) {
            saw = b'0';
        } else if c == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
        } else {
            if saw == b'_' {
                return false;
            }
            saw = b'!';
        }
        i += 1;
    }
    saw != b'_'
}

/// `strconv.ParseFloat(s, 64)`. An overflow is `Range` (Go also returns the infinity; callers here only test
/// for the error).
pub fn parse_float(s: &str) -> Result<f64, NumError> {
    let b = s.as_bytes();
    if b.is_empty() {
        return Err(NumError::Syntax);
    }
    // Infinity and NaN (case-insensitive; NaN takes no sign).
    {
        let (neg, body) = match b[0] {
            b'+' => (false, &b[1..]),
            b'-' => (true, &b[1..]),
            _ => (false, b),
        };
        let signed = body.len() != b.len();
        let word = body.to_ascii_lowercase();
        if word == b"inf" || word == b"infinity" {
            return Ok(if neg { f64::NEG_INFINITY } else { f64::INFINITY });
        }
        if !signed && word == b"nan" {
            return Ok(f64::NAN);
        }
    }
    let mut i = 0;
    let neg = match b[0] {
        b'+' => {
            i = 1;
            false
        }
        b'-' => {
            i = 1;
            true
        }
        _ => false,
    };
    let mut base16 = false;
    if i + 2 < b.len() && b[i] == b'0' && lower(b[i + 1]) == b'x' {
        base16 = true;
        i += 2;
    }
    let mut int_digits = Vec::new();
    let mut frac_digits = Vec::new();
    let mut saw_dot = false;
    let mut saw_digits = false;
    let mut underscores = false;
    while i < b.len() {
        let c = b[i];
        if c == b'_' {
            underscores = true;
        } else if c == b'.' {
            if saw_dot {
                break;
            }
            saw_dot = true;
        } else if c.is_ascii_digit() || (base16 && (b'a'..=b'f').contains(&lower(c))) {
            saw_digits = true;
            if saw_dot {
                frac_digits.push(c);
            } else {
                int_digits.push(c);
            }
        } else {
            break;
        }
        i += 1;
    }
    if !saw_digits {
        return Err(NumError::Syntax);
    }
    let exp_char = if base16 { b'p' } else { b'e' };
    let mut exp: i64 = 0;
    if i < b.len() && lower(b[i]) == exp_char {
        i += 1;
        if i >= b.len() {
            return Err(NumError::Syntax);
        }
        let mut esign = 1;
        if b[i] == b'+' {
            i += 1;
        } else if b[i] == b'-' {
            i += 1;
            esign = -1;
        }
        if i >= b.len() || !b[i].is_ascii_digit() {
            return Err(NumError::Syntax);
        }
        let mut e = 0i64;
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
            if b[i] == b'_' {
                underscores = true;
            } else if e < 10000 {
                e = e * 10 + i64::from(b[i] - b'0');
            }
            i += 1;
        }
        exp = e * esign;
    } else if base16 {
        return Err(NumError::Syntax);
    }
    if i != b.len() {
        return Err(NumError::Syntax);
    }
    if underscores && !underscore_ok(b) {
        return Err(NumError::Syntax);
    }
    let value = if base16 {
        hex_float(&int_digits, &frac_digits, exp)
    } else {
        let mut t = String::new();
        t.push_str(std::str::from_utf8(&int_digits).unwrap_or("0"));
        if !frac_digits.is_empty() {
            t.push('.');
            t.push_str(std::str::from_utf8(&frac_digits).unwrap_or("0"));
        }
        t.push('e');
        t.push_str(&exp.to_string());
        t.parse::<f64>().map_err(|_| NumError::Syntax)?
    };
    if value.is_infinite() {
        return Err(NumError::Range);
    }
    Ok(if neg { -value } else { value })
}

fn hex_float(int_digits: &[u8], frac_digits: &[u8], exp: i64) -> f64 {
    let mut mant: u128 = 0;
    let mut dropped_exp: i64 = 0;
    let mut sticky = false;
    for (idx, &c) in int_digits.iter().chain(frac_digits).enumerate() {
        let d = u128::from(if c.is_ascii_digit() {
            c - b'0'
        } else {
            lower(c) - b'a' + 10
        });
        let in_frac = idx >= int_digits.len();
        if mant >> 120 == 0 {
            mant = mant << 4 | d;
            if in_frac {
                dropped_exp -= 4;
            }
        } else {
            sticky |= d != 0;
            if !in_frac {
                dropped_exp += 4;
            }
        }
    }
    if sticky {
        mant |= 1;
    }
    let mut v = mant as f64;
    let mut e = exp + dropped_exp;
    while e > 0 && v.is_finite() {
        let step = e.min(1000);
        v *= 2f64.powi(step as i32);
        e -= step;
    }
    while e < 0 && v != 0.0 {
        let step = (-e).min(1000);
        v *= 2f64.powi(-(step as i32));
        e += step;
    }
    v
}

/// `strconv.ParseInt(s, 10, 64)`.
pub fn parse_int(s: &str) -> Result<i64, NumError> {
    let b = s.as_bytes();
    let (neg, digits) = match b.first() {
        Some(b'+') => (false, &b[1..]),
        Some(b'-') => (true, &b[1..]),
        _ => (false, b),
    };
    let u = parse_uint_digits(digits)?;
    if neg {
        if u > 1 << 63 {
            return Err(NumError::Range);
        }
        Ok((u as i64).wrapping_neg())
    } else if u > i64::MAX as u64 {
        Err(NumError::Range)
    } else {
        Ok(u as i64)
    }
}

/// `strconv.Atoi` on a 64-bit platform: the same as [`parse_int`].
pub fn atoi(s: &str) -> Result<i64, NumError> {
    parse_int(s)
}

fn parse_uint_digits(b: &[u8]) -> Result<u64, NumError> {
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
        return Err(NumError::Syntax);
    }
    let mut v: u64 = 0;
    for &c in b {
        v = v
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(c - b'0')))
            .ok_or(NumError::Range)?;
    }
    Ok(v)
}

/// `strconv.ParseUint(s, 10, 64)`.
pub fn parse_uint(s: &str) -> Result<u64, NumError> {
    parse_uint_digits(s.as_bytes())
}

/// The scanning half of `fmt.Sscanf`, for the few formats the engine uses. Each method is one verb or
/// literal; the first failure is the whole scan failing, and trailing input is never an error.
pub struct Scanner<'a> {
    rest: &'a str,
}

/// A failed scan (the text does not matter to callers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanError;

impl<'a> Scanner<'a> {
    pub fn new(s: &'a str) -> Self {
        Scanner { rest: s }
    }

    /// A literal run of the format: every character must match the input exactly.
    pub fn literal(&mut self, lit: &str) -> Result<(), ScanError> {
        self.rest = self.rest.strip_prefix(lit).ok_or(ScanError)?;
        Ok(())
    }

    /// A space in the format: the input must have at least one space here (or have ended), and any further
    /// spaces are skipped. A newline is not a space for this purpose.
    pub fn space(&mut self) -> Result<(), ScanError> {
        let Some(c) = self.rest.chars().next() else {
            return Ok(());
        };
        if c == '\n' || !c.is_whitespace() {
            return Err(ScanError);
        }
        self.rest = self.rest.trim_start_matches(|c: char| c != '\n' && c.is_whitespace());
        Ok(())
    }

    fn skip_space(&mut self) -> Result<(), ScanError> {
        loop {
            let mut it = self.rest.chars();
            match it.next() {
                None => return Ok(()),
                Some('\r') if it.as_str().starts_with('\n') => self.rest = it.as_str(),
                Some('\n') => return Err(ScanError),
                Some(c) if c.is_whitespace() => self.rest = it.as_str(),
                Some(_) => return Ok(()),
            }
        }
    }

    fn not_eof(&self) -> Result<(), ScanError> {
        if self.rest.is_empty() { Err(ScanError) } else { Ok(()) }
    }

    fn take_digits(&mut self) -> Result<&'a str, ScanError> {
        let n = self.rest.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return Err(ScanError);
        }
        let (d, r) = self.rest.split_at(n);
        self.rest = r;
        Ok(d)
    }

    /// `%d` into an `int64`.
    pub fn int(&mut self) -> Result<i64, ScanError> {
        self.skip_space()?;
        self.not_eof()?;
        let mut tok = String::new();
        if let Some(c) = self.rest.chars().next().filter(|c| matches!(c, '+' | '-')) {
            tok.push(c);
            self.rest = &self.rest[1..];
        }
        tok.push_str(self.take_digits()?);
        parse_int(&tok).map_err(|_| ScanError)
    }

    /// `%d` into an unsigned integer of `bits` bits (no sign accepted).
    pub fn uint(&mut self, bits: u32) -> Result<u64, ScanError> {
        self.skip_space()?;
        self.not_eof()?;
        let tok = self.take_digits()?;
        let v = parse_uint(tok).map_err(|_| ScanError)?;
        if bits < 64 && v >> bits != 0 {
            return Err(ScanError);
        }
        Ok(v)
    }

    /// `%f` into a `float64`.
    pub fn float(&mut self) -> Result<f64, ScanError> {
        self.skip_space()?;
        self.not_eof()?;
        let b = self.rest.as_bytes();
        let accept = |i: &mut usize, set: &[u8]| -> bool {
            if *i < b.len() && set.contains(&b[*i]) {
                *i += 1;
                true
            } else {
                false
            }
        };
        let mut i = 0;
        let tok_end;
        'tok: {
            if accept(&mut i, b"nN") && accept(&mut i, b"aA") && accept(&mut i, b"nN") {
                tok_end = i;
                break 'tok;
            }
            accept(&mut i, b"+-");
            if accept(&mut i, b"iI") && accept(&mut i, b"nN") && accept(&mut i, b"fF") {
                tok_end = i;
                break 'tok;
            }
            let mut digits: &[u8] = b"0123456789_";
            let mut exp: &[u8] = b"eEpP";
            if accept(&mut i, b"0") && accept(&mut i, b"xX") {
                digits = b"0123456789abcdefABCDEF_";
                exp = b"pP";
            }
            while accept(&mut i, digits) {}
            if accept(&mut i, b".") {
                while accept(&mut i, digits) {}
            }
            if accept(&mut i, exp) {
                accept(&mut i, b"+-");
                while accept(&mut i, b"0123456789_") {}
            }
            tok_end = i;
        }
        let tok = &self.rest[..tok_end];
        self.rest = &self.rest[tok_end..];
        // Go evaluates a decimal mantissa with a power-of-two exponent by hand (hex floats go to ParseFloat whole).
        if let Some(p) = tok.find('p').filter(|_| !tok.contains(['x', 'X'])) {
            let f = parse_float(&tok[..p]).map_err(|_| ScanError)?;
            let m = atoi(&tok[p + 1..]).map_err(|_| ScanError)?;
            return Ok(f * 2f64.powi(m.clamp(-5000, 5000) as i32));
        }
        parse_float(tok).map_err(|_| ScanError)
    }

    /// `%s` into a string: the next run of non-space characters.
    pub fn string(&mut self) -> Result<&'a str, ScanError> {
        self.skip_space()?;
        self.not_eof()?;
        let n = self.rest.find(char::is_whitespace).unwrap_or(self.rest.len());
        let (t, r) = self.rest.split_at(n);
        self.rest = r;
        Ok(t)
    }
}

#[cfg(test)]
mod tests;
