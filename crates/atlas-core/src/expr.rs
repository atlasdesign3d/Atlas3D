//! Safe math expression evaluator for drivers.
//!
//! Evaluates formulas like `x * 2`, `sin(t * 3) * 0.2`, `clamp(x / 90, 0, 1) * 100`.
//! Only numbers, variables `x` (source value) and `t` (seconds), `pi`, basic operators
//! (`+`, `-`, `*`, `/`, `%`, `^`), parentheses, and a fixed list of math functions.
//! No external code execution or evaluation.

use std::f64::consts::PI;

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num(f64),
    VarX,
    VarT,
    ConstPi,
    Neg(Box<Expr>),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
    Div(Box<Expr>, Box<Expr>),
    Rem(Box<Expr>, Box<Expr>),
    Pow(Box<Expr>, Box<Expr>),
    Sin(Box<Expr>),
    Cos(Box<Expr>),
    Tan(Box<Expr>),
    Abs(Box<Expr>),
    Sqrt(Box<Expr>),
    Floor(Box<Expr>),
    Round(Box<Expr>),
    Rad(Box<Expr>),
    Deg(Box<Expr>),
    Min(Box<Expr>, Box<Expr>),
    Max(Box<Expr>, Box<Expr>),
    PowFn(Box<Expr>, Box<Expr>),
    Clamp(Box<Expr>, Box<Expr>, Box<Expr>),
    Lerp(Box<Expr>, Box<Expr>, Box<Expr>),
}

impl Expr {
    /// Compiles an expression from text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(Expr::VarX);
        }
        if text.chars().count() > 200 {
            return Err("formula too long (max 200 chars)".to_string());
        }
        let mut parser = Parser::new(text);
        let expr = parser.parse_expr()?;
        parser.skip_whitespace();
        if parser.pos < parser.input.len() {
            let rest: String = parser.input[parser.pos..].iter().collect();
            return Err(format!("unexpected input: \"{rest}\""));
        }
        Ok(expr)
    }

    /// Evaluates the expression with source value `x` and time `t` (seconds).
    pub fn eval(&self, x: f64, t: f64) -> f64 {
        match self {
            Expr::Num(n) => *n,
            Expr::VarX => x,
            Expr::VarT => t,
            Expr::ConstPi => PI,
            Expr::Neg(e) => -e.eval(x, t),
            Expr::Add(l, r) => l.eval(x, t) + r.eval(x, t),
            Expr::Sub(l, r) => l.eval(x, t) - r.eval(x, t),
            Expr::Mul(l, r) => l.eval(x, t) * r.eval(x, t),
            Expr::Div(l, r) => {
                let d = r.eval(x, t);
                if d.abs() < 1e-12 {
                    0.0
                } else {
                    l.eval(x, t) / d
                }
            }
            Expr::Rem(l, r) => {
                let d = r.eval(x, t);
                if d.abs() < 1e-12 {
                    0.0
                } else {
                    l.eval(x, t) % d
                }
            }
            Expr::Pow(l, r) => {
                let base = l.eval(x, t);
                let exp = r.eval(x, t);
                let res = base.powf(exp);
                if res.is_finite() {
                    res
                } else {
                    0.0
                }
            }
            Expr::Sin(e) => e.eval(x, t).sin(),
            Expr::Cos(e) => e.eval(x, t).cos(),
            Expr::Tan(e) => e.eval(x, t).tan(),
            Expr::Abs(e) => e.eval(x, t).abs(),
            Expr::Sqrt(e) => e.eval(x, t).max(0.0).sqrt(),
            Expr::Floor(e) => e.eval(x, t).floor(),
            Expr::Round(e) => e.eval(x, t).round(),
            Expr::Rad(e) => e.eval(x, t) * PI / 180.0,
            Expr::Deg(e) => e.eval(x, t) * 180.0 / PI,
            Expr::Min(a, b) => a.eval(x, t).min(b.eval(x, t)),
            Expr::Max(a, b) => a.eval(x, t).max(b.eval(x, t)),
            Expr::PowFn(a, b) => {
                let res = a.eval(x, t).powf(b.eval(x, t));
                if res.is_finite() {
                    res
                } else {
                    0.0
                }
            }
            Expr::Clamp(val, min, max) => {
                let v = val.eval(x, t);
                let mn = min.eval(x, t);
                let mx = max.eval(x, t);
                if mn <= mx {
                    v.clamp(mn, mx)
                } else {
                    v.clamp(mx, mn)
                }
            }
            Expr::Lerp(a, b, factor) => {
                let av = a.eval(x, t);
                let bv = b.eval(x, t);
                let fv = factor.eval(x, t);
                av + (bv - av) * fv
            }
        }
    }

    /// Evaluates using f32 values for convenient integration with 3D transforms.
    pub fn eval_f32(&self, x: f32, t: f32) -> f32 {
        self.eval(x as f64, t as f64) as f32
    }
}

struct Parser {
    input: Vec<char>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn new(text: &str) -> Self {
        Self {
            input: text.chars().collect(),
            pos: 0,
            depth: 0,
        }
    }

    fn skip_whitespace(&mut self) {
        while self.pos < self.input.len() && self.input[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_whitespace();
        if self.pos < self.input.len() && self.input[self.pos] == c {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_whitespace();
        self.input.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > 40 {
            return Err("formula nested too deeply".to_string());
        }
        let mut a = self.parse_term()?;
        loop {
            if self.eat('+') {
                let r = self.parse_term()?;
                a = Expr::Add(Box::new(a), Box::new(r));
            } else if self.eat('-') {
                let r = self.parse_term()?;
                a = Expr::Sub(Box::new(a), Box::new(r));
            } else {
                break;
            }
        }
        self.depth -= 1;
        Ok(a)
    }

    fn parse_term(&mut self) -> Result<Expr, String> {
        let mut a = self.parse_unary()?;
        loop {
            if self.eat('*') {
                let r = self.parse_unary()?;
                a = Expr::Mul(Box::new(a), Box::new(r));
            } else if self.eat('/') {
                let r = self.parse_unary()?;
                a = Expr::Div(Box::new(a), Box::new(r));
            } else if self.eat('%') {
                let r = self.parse_unary()?;
                a = Expr::Rem(Box::new(a), Box::new(r));
            } else {
                break;
            }
        }
        Ok(a)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.eat('-') {
            let a = self.parse_unary()?;
            return Ok(Expr::Neg(Box::new(a)));
        }
        if self.eat('+') {
            return self.parse_unary();
        }
        self.parse_power()
    }

    fn parse_power(&mut self) -> Result<Expr, String> {
        let a = self.parse_atom()?;
        if self.eat('^') {
            let r = self.parse_unary()?;
            return Ok(Expr::Pow(Box::new(a), Box::new(r)));
        }
        Ok(a)
    }

    fn parse_atom(&mut self) -> Result<Expr, String> {
        self.skip_whitespace();
        let Some(c) = self.peek() else {
            return Err("formula is incomplete".to_string());
        };

        if c == '(' {
            self.pos += 1;
            let e = self.parse_expr()?;
            if !self.eat(')') {
                return Err("missing ')'".to_string());
            }
            return Ok(e);
        }

        if c.is_ascii_digit() || c == '.' {
            let st = self.pos;
            let mut has_digit = false;
            while self.pos < self.input.len() && (self.input[self.pos].is_ascii_digit() || self.input[self.pos] == '.') {
                if self.input[self.pos].is_ascii_digit() {
                    has_digit = true;
                }
                self.pos += 1;
            }
            // Scientific notation (e.g. 1e-3)
            if self.pos < self.input.len() && (self.input[self.pos] == 'e' || self.input[self.pos] == 'E') {
                let backup = self.pos;
                self.pos += 1;
                if self.pos < self.input.len() && (self.input[self.pos] == '+' || self.input[self.pos] == '-') {
                    self.pos += 1;
                }
                let mut exp_digits = false;
                while self.pos < self.input.len() && self.input[self.pos].is_ascii_digit() {
                    exp_digits = true;
                    self.pos += 1;
                }
                if !exp_digits {
                    self.pos = backup;
                }
            }

            if !has_digit {
                return Err("invalid number: lone decimal point".to_string());
            }
            let s: String = self.input[st..self.pos].iter().collect();
            let val: f64 = s.parse().map_err(|_| format!("invalid number: \"{s}\""))?;
            return Ok(Expr::Num(val));
        }

        if c.is_alphabetic() {
            let st = self.pos;
            while self.pos < self.input.len() && (self.input[self.pos].is_alphanumeric() || self.input[self.pos] == '_') {
                self.pos += 1;
            }
            let id: String = self.input[st..self.pos].iter().collect();
            let lower = id.to_lowercase();
            match lower.as_str() {
                "x" => return Ok(Expr::VarX),
                "t" => return Ok(Expr::VarT),
                "pi" => return Ok(Expr::ConstPi),
                _ => {}
            }

            if !self.eat('(') {
                return Err(format!("unknown identifier \"{id}\" (use x, t, pi or a function)"));
            }

            let mut args = Vec::new();
            if !self.eat(')') {
                loop {
                    args.push(self.parse_expr()?);
                    if self.eat(',') {
                        continue;
                    }
                    if self.eat(')') {
                        break;
                    }
                    return Err(format!("missing ')' in function {id}"));
                }
            }
            return Self::build_func(&lower, args);
        }

        Err(format!("unexpected character '{c}'"))
    }

    fn build_func(id: &str, mut args: Vec<Expr>) -> Result<Expr, String> {
        let need = |n: usize, args_len: usize| -> Result<(), String> {
            if args_len != n {
                Err(format!(
                    "function \"{id}\" requires {n} argument{}, got {args_len}",
                    if n > 1 { "s" } else { "" }
                ))
            } else {
                Ok(())
            }
        };

        match id {
            "sin" => {
                need(1, args.len())?;
                Ok(Expr::Sin(Box::new(args.remove(0))))
            }
            "cos" => {
                need(1, args.len())?;
                Ok(Expr::Cos(Box::new(args.remove(0))))
            }
            "tan" => {
                need(1, args.len())?;
                Ok(Expr::Tan(Box::new(args.remove(0))))
            }
            "abs" => {
                need(1, args.len())?;
                Ok(Expr::Abs(Box::new(args.remove(0))))
            }
            "sqrt" => {
                need(1, args.len())?;
                Ok(Expr::Sqrt(Box::new(args.remove(0))))
            }
            "floor" => {
                need(1, args.len())?;
                Ok(Expr::Floor(Box::new(args.remove(0))))
            }
            "round" => {
                need(1, args.len())?;
                Ok(Expr::Round(Box::new(args.remove(0))))
            }
            "rad" => {
                need(1, args.len())?;
                Ok(Expr::Rad(Box::new(args.remove(0))))
            }
            "deg" => {
                need(1, args.len())?;
                Ok(Expr::Deg(Box::new(args.remove(0))))
            }
            "min" => {
                need(2, args.len())?;
                let b = args.pop().unwrap();
                let a = args.pop().unwrap();
                Ok(Expr::Min(Box::new(a), Box::new(b)))
            }
            "max" => {
                need(2, args.len())?;
                let b = args.pop().unwrap();
                let a = args.pop().unwrap();
                Ok(Expr::Max(Box::new(a), Box::new(b)))
            }
            "pow" => {
                need(2, args.len())?;
                let b = args.pop().unwrap();
                let a = args.pop().unwrap();
                Ok(Expr::PowFn(Box::new(a), Box::new(b)))
            }
            "clamp" => {
                need(3, args.len())?;
                let max = args.pop().unwrap();
                let min = args.pop().unwrap();
                let val = args.pop().unwrap();
                Ok(Expr::Clamp(Box::new(val), Box::new(min), Box::new(max)))
            }
            "lerp" => {
                need(3, args.len())?;
                let factor = args.pop().unwrap();
                let b = args.pop().unwrap();
                let a = args.pop().unwrap();
                Ok(Expr::Lerp(Box::new(a), Box::new(b), Box::new(factor)))
            }
            _ => Err(format!("unknown function \"{id}\"")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_arithmetic() {
        let e = Expr::parse("2 + 3 * 4").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 14.0);

        let e = Expr::parse("(2 + 3) * 4").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 20.0);

        let e = Expr::parse("10 - 4 - 2").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 4.0);

        let e = Expr::parse("12 / 3 / 2").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 2.0);

        let e = Expr::parse("7 % 4").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 3.0);
    }

    #[test]
    fn variables_and_constants() {
        let e = Expr::parse("x * 2 + t").unwrap();
        assert_eq!(e.eval(5.0, 3.0), 13.0);

        let e = Expr::parse("pi").unwrap();
        assert!((e.eval(0.0, 0.0) - PI).abs() < 1e-10);
    }

    #[test]
    fn unary_and_power() {
        let e = Expr::parse("-x^2").unwrap();
        assert_eq!(e.eval(3.0, 0.0), -9.0);

        let e = Expr::parse("2^-1").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 0.5);

        let e = Expr::parse("+5").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 5.0);
    }

    #[test]
    fn safe_division_by_zero() {
        let e = Expr::parse("x / 0").unwrap();
        assert_eq!(e.eval(10.0, 0.0), 0.0);

        let e = Expr::parse("x % 0").unwrap();
        assert_eq!(e.eval(10.0, 0.0), 0.0);
    }

    #[test]
    fn math_functions() {
        let e = Expr::parse("sin(pi / 2)").unwrap();
        assert!((e.eval(0.0, 0.0) - 1.0).abs() < 1e-10);

        let e = Expr::parse("cos(0)").unwrap();
        assert!((e.eval(0.0, 0.0) - 1.0).abs() < 1e-10);

        let e = Expr::parse("abs(-42)").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 42.0);

        let e = Expr::parse("sqrt(16)").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 4.0);

        let e = Expr::parse("sqrt(-4)").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 0.0);

        let e = Expr::parse("clamp(x, 0, 10)").unwrap();
        assert_eq!(e.eval(-5.0, 0.0), 0.0);
        assert_eq!(e.eval(5.0, 0.0), 5.0);
        assert_eq!(e.eval(15.0, 0.0), 10.0);

        let e = Expr::parse("lerp(10, 20, 0.5)").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 15.0);

        let e = Expr::parse("rad(180)").unwrap();
        assert!((e.eval(0.0, 0.0) - PI).abs() < 1e-10);

        let e = Expr::parse("deg(pi)").unwrap();
        assert!((e.eval(0.0, 0.0) - 180.0).abs() < 1e-10);

        let e = Expr::parse("min(3, 7)").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 3.0);

        let e = Expr::parse("max(3, 7)").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 7.0);

        let e = Expr::parse("pow(2, 3)").unwrap();
        assert_eq!(e.eval(0.0, 0.0), 8.0);
    }

    #[test]
    fn case_insensitivity() {
        let e = Expr::parse("SIN(X) + COS(T) + PI").unwrap();
        assert!(e.eval(0.0, 0.0) > 0.0);
    }

    #[test]
    fn invalid_syntax_errors() {
        assert!(Expr::parse("2 +").is_err());
        assert!(Expr::parse("(2 + 3").is_err());
        assert!(Expr::parse("unknown_func(1)").is_err());
        assert!(Expr::parse("sin()").is_err());
        assert!(Expr::parse("clamp(1, 2)").is_err());
        assert!(Expr::parse("@").is_err());
    }

    #[test]
    fn empty_expression_defaults_to_x() {
        let e = Expr::parse("").unwrap();
        assert_eq!(e.eval(42.0, 0.0), 42.0);
    }
}
