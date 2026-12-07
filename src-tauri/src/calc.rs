//! The calculator (plan 0.2 §1.2): a small recursive-descent parser, no dependencies.
//!
//! ```text
//! expr    := term (('+' | '-') term)*
//! term    := unary (('*' | '/' | '%') unary)*
//! unary   := ('-' | '+') unary | power
//! power   := primary ('^' unary)?           right-associative; 2^-1 = 0.5
//! primary := number | constant | call | '(' expr ')'
//! call    := name '(' expr ')'
//! ```

const MAX_LEN: usize = 200;
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Name(String),
    Op(char),
    Open,
    Close,
}

fn tokenize(s: &str) -> Option<Vec<Tok>> {
    let c: Vec<char> = s.chars().collect();
    let (mut i, mut out) = (0, Vec::new());
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < c.len() && c[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit() || ch == '.' {
            // \d*\.?\d+([eE][+-]?\d+)? — only this text reaches f64::parse, so Rust's own
            // "inf"/"nan" spellings can never sneak in.
            let start = i;
            let int = digits(&mut i);
            if i < c.len() && c[i] == '.' {
                i += 1;
                if !digits(&mut i) {
                    return None; // "5." or a lone "."
                }
            } else if !int {
                return None;
            }
            if i < c.len() && (c[i] == 'e' || c[i] == 'E') {
                let mut j = i + 1;
                if j < c.len() && (c[j] == '+' || c[j] == '-') {
                    j += 1;
                }
                if j < c.len() && c[j].is_ascii_digit() {
                    i = j;
                    digits(&mut i);
                }
            }
            out.push(Tok::Num(c[start..i].iter().collect::<String>().parse().ok()?));
        } else if ch.is_ascii_alphabetic() {
            let start = i;
            while i < c.len() && c[i].is_ascii_alphabetic() {
                i += 1;
            }
            out.push(Tok::Name(c[start..i].iter().collect::<String>().to_ascii_lowercase()));
        } else {
            out.push(match ch {
                '+' | '-' | '*' | '/' | '%' | '^' => Tok::Op(ch),
                '(' => Tok::Open,
                ')' => Tok::Close,
                _ => return None,
            });
            i += 1;
        }
    }
    Some(out)
}

/// Floating-point noise around zero after + and - (0.3-0.1-0.2) becomes a clean 0. The
/// threshold is a few units of f64 rounding, so a real small difference (1e12+1-1e12) stays.
fn snap_sum(a: f64, b: f64, r: f64) -> f64 {
    if r != 0.0 && r.abs() <= 64.0 * f64::EPSILON * a.abs().max(b.abs()) { 0.0 } else { r }
}

/// sin(pi) is 1.2e-16 in floating point; for |x| >= 1 such a result means exactly 0.
fn snap_trig(x: f64, r: f64) -> f64 {
    if x.abs() >= 1.0 && r.abs() < 1e-14 * x.abs() { 0.0 } else { r }
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    /// A binary operator or a function call was used: what makes the inline row appear.
    real_math: bool,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn eat(&mut self, t: &Tok) -> bool {
        let hit = self.peek() == Some(t);
        if hit {
            self.pos += 1;
        }
        hit
    }

    fn expr(&mut self, d: usize) -> Option<f64> {
        if d > MAX_DEPTH {
            return None;
        }
        let mut v = self.term(d)?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(o @ ('+' | '-'))) => *o,
                _ => return Some(v),
            };
            self.pos += 1;
            self.real_math = true;
            let rhs = self.term(d)?;
            let r = if op == '+' { v + rhs } else { v - rhs };
            v = snap_sum(v, rhs, r);
        }
    }

    fn term(&mut self, d: usize) -> Option<f64> {
        let mut v = self.unary(d)?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(o @ ('*' | '/' | '%'))) => *o,
                _ => return Some(v),
            };
            self.pos += 1;
            self.real_math = true;
            let rhs = self.unary(d)?;
            v = match op {
                '*' => v * rhs,
                '/' => v / rhs,
                _ => v % rhs, // Rust's %: the sign of the left side, so -7%3 = -1
            };
        }
    }

    fn unary(&mut self, d: usize) -> Option<f64> {
        if d > MAX_DEPTH {
            return None;
        }
        if self.eat(&Tok::Op('-')) {
            return self.unary(d + 1).map(|v| -v);
        }
        if self.eat(&Tok::Op('+')) {
            return self.unary(d + 1);
        }
        self.power(d)
    }

    fn power(&mut self, d: usize) -> Option<f64> {
        let base = self.primary(d)?;
        if self.eat(&Tok::Op('^')) {
            self.real_math = true;
            let exp = self.unary(d + 1)?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn primary(&mut self, d: usize) -> Option<f64> {
        match self.peek()?.clone() {
            Tok::Num(n) => {
                self.pos += 1;
                Some(n)
            }
            Tok::Open => {
                self.pos += 1;
                let v = self.expr(d + 1)?;
                self.eat(&Tok::Close).then_some(v)
            }
            Tok::Name(name) => {
                self.pos += 1;
                if self.eat(&Tok::Open) {
                    let x = self.expr(d + 1)?;
                    if !self.eat(&Tok::Close) {
                        return None;
                    }
                    self.real_math = true;
                    return apply(&name, x);
                }
                match name.as_str() {
                    "pi" => Some(std::f64::consts::PI),
                    "e" => Some(std::f64::consts::E),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn apply(name: &str, x: f64) -> Option<f64> {
    let (sin, cos) = (snap_trig(x, x.sin()), snap_trig(x, x.cos()));
    Some(match name {
        "sqrt" => x.sqrt(),
        "abs" => x.abs(),
        "round" => x.round(), // half away from zero: round(-2.5) = -3
        "floor" => x.floor(),
        "ceil" => x.ceil(),
        "sin" => sin,
        "cos" => cos,
        "tan" => sin / cos, // cos snapped to 0 at pi/2, so tan is infinite there, not 1.6e16
        "log" => x.log10(),
        "ln" => x.ln(),
        _ => return None,
    })
}

fn parse(s: &str) -> Option<(f64, bool)> {
    if s.chars().count() > MAX_LEN {
        return None;
    }
    let mut p = Parser { toks: tokenize(s)?, pos: 0, real_math: false };
    if p.toks.is_empty() {
        return None;
    }
    let v = p.expr(0)?;
    (p.pos == p.toks.len()).then_some((v, p.real_math))
}

/// The value of a calculation, or None if `s` isn't one. Non-finite values (1/0) are
/// returned as-is; `format` shows them as "Not a number".
pub fn eval(s: &str) -> Option<f64> {
    parse(s).map(|(v, _)| v)
}

/// Whether the Apps route shows an inline answer: the whole text parses, uses a binary
/// operator or a function call, and has a real answer. `2048`, `-5`, `pi` don't qualify.
pub fn is_calculation(s: &str) -> bool {
    matches!(parse(s), Some((v, true)) if v.is_finite())
}

/// Integers below 1e15 exactly, otherwise 12 significant digits; scientific notation for
/// huge or tiny values.
pub fn format(v: f64) -> String {
    if !v.is_finite() {
        return "Not a number".into();
    }
    if v == 0.0 {
        return "0".into(); // also -0
    }
    let a = v.abs();
    if a < 1e15 && v.fract() == 0.0 {
        return format!("{}", v as i64);
    }
    if a >= 1e15 || a < 1e-9 {
        let s = format!("{v:.11e}");
        let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        let exp: i32 = exp.parse().unwrap_or(0);
        return format!("{mantissa}e{}{}", if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    let int_digits = a.log10().floor() as i32 + 1;
    let decimals = (12 - int_digits).clamp(0, 20) as usize;
    let s = format!("{v:.decimals$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Results are compared as displayed, never with float ==.
    fn show(s: &str) -> String {
        eval(s).map(format).unwrap_or_else(|| "invalid".into())
    }

    #[test]
    fn eval_basics() {
        assert_eq!(show("1+2"), "3");
        assert_eq!(show("128*3.5"), "448");
        assert_eq!(show("10 / 4"), "2.5");
        assert_eq!(show(".5*2"), "1");
    }

    #[test]
    fn eval_precedence_and_assoc() {
        assert_eq!(show("2+3*4"), "14");
        assert_eq!(show("-2^2"), "-4");
        assert_eq!(show("2^3^2"), "512");
        assert_eq!(show("2^-1"), "0.5");
        assert_eq!(show("(2+3)*4"), "20");
        assert_eq!(show("--3"), "3");
        assert_eq!(show("+3"), "3");
    }

    #[test]
    fn eval_functions() {
        assert_eq!(show("sqrt(16)"), "4");
        assert_eq!(show("abs(-3)"), "3");
        assert_eq!(show("round(2.5)"), "3");
        assert_eq!(show("round(-2.5)"), "-3");
        assert_eq!(show("floor(-1.5)"), "-2");
        assert_eq!(show("ceil(1.2)"), "2");
        assert_eq!(show("log(1000)"), "3");
        assert_eq!(show("ln(e)"), "1");
        assert_eq!(show("sin(pi/2)"), "1");
        assert_eq!(show("cos(0)"), "1");
        assert_eq!(show("SQRT(4)"), "2");
        assert_eq!(show("sqrt (16)"), "4");
    }

    #[test]
    fn eval_constants_and_e_vs_scientific() {
        assert_eq!(show("2*pi"), "6.28318530718");
        assert_eq!(show("e^2"), "7.38905609893");
        assert_eq!(show("1e3"), "1000");
        assert_eq!(show("2e-1"), "0.2");
        assert_eq!(show("e-1"), "1.71828182846");
        assert_eq!(show("2e"), "invalid");
    }

    #[test]
    fn eval_calls_are_primaries() {
        assert_eq!(show("sqrt(4)^2"), "4");
        assert_eq!(show("-sqrt(4)"), "-2");
    }

    #[test]
    fn eval_modulo_sign() {
        assert_eq!(show("5%3"), "2");
        assert_eq!(show("-7%3"), "-1");
    }

    #[test]
    fn eval_rejects_junk() {
        for s in ["7-Zip", "2+", "()", "1,5+2", "2pi", "pie", "epi", "foo(2)", "sqrt()", "sqrt 16", "inf", "nan", "infinity", "", "5.", "1.5.3", "2 3"] {
            assert_eq!(eval(s), None, "{s:?}");
        }
    }

    #[test]
    fn eval_depth_cap_under_length_cap() {
        let parens = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
        let minus = |n: usize| format!("{}1", "-".repeat(n));
        let pow = |n: usize| format!("{}1", "1^".repeat(n));
        for s in [parens(65), minus(65), pow(65)] {
            assert!(s.len() < 200, "test input must stay under the length cap");
            assert_eq!(eval(&s), None, "{s}");
        }
        assert_eq!(show(&parens(64)), "1");
        assert_eq!(show(&minus(64)), "1");
        assert_eq!(show(&pow(64)), "1");
    }

    #[test]
    fn eval_rejects_long_input() {
        assert_eq!(eval(&"1+".repeat(5000)), None);
        assert_eq!(eval(&"-".repeat(10_000)), None);
        assert_eq!(eval(&"2^".repeat(5000)), None);
    }

    #[test]
    fn snapping() {
        assert_eq!(show("sin(pi)"), "0");
        assert_eq!(show("cos(pi/2)"), "0");
        assert_eq!(show("0.3-0.1-0.2"), "0");
        assert_eq!(show("0.1+0.2"), "0.3");
        assert_eq!(show("tan(pi/4)"), "1");
        assert_eq!(show("tan(pi/2)"), "Not a number");
        assert_eq!(show("sin(1e-20)"), "1e-20");
        // only floating-point noise snaps, never a real small difference
        assert_eq!(show("1000000000000+1-1000000000000"), "1");
        assert_ne!(show("250000000000.05-250000000000"), "0"); // a real difference, not noise
    }

    #[test]
    fn format_exact_integers_and_sig_digits() {
        assert_eq!(show("2^40"), "1099511627776");
        assert_eq!(show("1e15"), "1e+15");
        assert_eq!(show("1e20"), "1e+20");
        assert_eq!(show("10/3"), "3.33333333333");
        assert_eq!(show("sqrt(2)"), "1.41421356237");
        assert_eq!(show("-0"), "0");
        assert_eq!(show("0*-1"), "0");
        assert_eq!(show("1/3e10"), "3.33333333333e-11");
    }

    #[test]
    fn non_finite_is_not_a_number() {
        for s in ["1/0", "log(0)", "ln(-1)", "sqrt(-1)"] {
            assert_eq!(show(s), "Not a number", "{s}");
        }
    }

    #[test]
    fn is_calculation_needs_binary_operator_or_call() {
        assert!(is_calculation("1-2"));
        assert!(is_calculation("sqrt(2)"));
        assert!(is_calculation("2 * pi"));
        for s in ["2048", "-5", "(5)", "pi", "e", "+3", "1/0"] {
            assert!(!is_calculation(s), "{s}");
        }
    }

    // The calculator must never fire on app names (owner requirement, plan §1.9).
    #[test]
    fn app_like_names_are_not_calculations() {
        for s in ["7-Zip", "2048", "1Password", "Notepad++", "C++ Builder", "Paint (classic)", "Log Viewer", "AC/DC", "e-mail", "3d", "pi", "e", "Windows 11", "Office 365", "Win+R"] {
            assert!(!is_calculation(s), "{s}");
        }
    }
}
