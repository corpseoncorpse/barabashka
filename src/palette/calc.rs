//! The palette's calculator: "15*340", "2,5^2", "1500+15%", "sqrt(2)", "(3+4)2". Answers only what is
//! a calculation, so a plain word or number never shows up as a result.
//!
//! Signs: `+ - * / ^` (also `× ÷ x х :`), parentheses, a comma or a point before decimals.
//! "a + b%" adds b percent of a, as on a phone's calculator. Functions: sqrt (or √), abs, round,
//! floor, ceil, ln, log, sin, cos, tan (in degrees); constants pi (π) and e.

pub struct Answer {
    pub value: f64,
    /// A comma before decimals, as typed.
    pub comma: bool,
}

pub fn evaluate(text: &str) -> Option<Answer> {
    let mut parser = Parser { chars: text.chars().filter(|c| !c.is_whitespace()).collect(), at: 0, worked: false };
    if parser.chars.is_empty() {
        return None;
    }
    let (value, _) = parser.sum()?;
    (parser.at == parser.chars.len() && parser.worked && value.is_finite())
        .then(|| Answer { value: if value == 0.0 { 0.0 } else { value }, comma: text.contains(',') })
}

impl Answer {
    /// As it is copied: "5100", "2,5".
    pub fn plain(&self) -> String {
        let text = if self.value != 0.0 && (self.value.abs() >= 1e15 || self.value.abs() < 1e-9) {
            format!("{:e}", self.value)
        } else {
            let fixed = format!("{:.10}", self.value);
            let fixed = fixed.trim_end_matches('0').trim_end_matches('.');
            if fixed == "-0" { "0".to_owned() } else { fixed.to_owned() }
        };
        if self.comma { text.replace('.', ",") } else { text }
    }

    /// As it is shown: thousands apart, "5 100".
    pub fn shown(&self) -> String {
        let plain = self.plain();
        if plain.contains('e') {
            return plain;
        }
        let (sign, rest) = plain.strip_prefix('-').map_or(("", plain.as_str()), |r| ("-", r));
        let split = rest.find([',', '.']).unwrap_or(rest.len());
        let (whole, fraction) = rest.split_at(split);
        let mut grouped = String::new();
        for (i, digit) in whole.chars().enumerate() {
            if i > 0 && (whole.len() - i) % 3 == 0 {
                grouped.push('\u{A0}');
            }
            grouped.push(digit);
        }
        format!("{sign}{grouped}{fraction}")
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    /// Something was actually computed: an operator, a function or a constant.
    worked: bool,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn eat(&mut self, wanted: &[char]) -> Option<char> {
        let c = self.peek().filter(|c| wanted.contains(c))?;
        self.at += 1;
        Some(c)
    }

    /// A sum; also says whether it was a lone percentage ("15%"), for "a + 15%".
    fn sum(&mut self) -> Option<(f64, bool)> {
        let (mut value, mut percent) = self.product()?;
        while let Some(sign) = self.eat(&['+', '-', '−', '–']) {
            let (right, right_percent) = self.product()?;
            let right = if right_percent { value * right } else { right };
            value = if sign == '+' { value + right } else { value - right };
            self.worked = true;
            percent = false;
        }
        Some((value, percent))
    }

    fn product(&mut self) -> Option<(f64, bool)> {
        let (mut value, mut percent) = self.power()?;
        loop {
            let operator = match self.eat(&['*', '×', '·', 'x', 'х', '/', '÷', ':']) {
                Some(op) => op,
                // "2(3+4)", "2pi": multiplication without a sign.
                None if self.peek().is_some_and(|c| c == '(' || c == 'π' || c == '√' || c.is_alphabetic()) => '*',
                None => break,
            };
            let (right, _) = self.power()?;
            value = if matches!(operator, '/' | '÷' | ':') { value / right } else { value * right };
            self.worked = true;
            percent = false;
        }
        Some((value, percent))
    }

    fn power(&mut self) -> Option<(f64, bool)> {
        if self.eat(&['-', '−', '–']).is_some() {
            let (value, percent) = self.power()?;
            return Some((-value, percent));
        }
        if self.eat(&['+']).is_some() {
            return self.power();
        }
        let mut value = self.atom()?;
        let mut percent = false;
        if self.eat(&['%']).is_some() {
            value /= 100.0;
            percent = true;
            self.worked = true;
        }
        if self.eat(&['^']).is_some() {
            let (exponent, _) = self.power()?;
            value = value.powf(exponent);
            percent = false;
            self.worked = true;
        }
        Some((value, percent))
    }

    fn atom(&mut self) -> Option<f64> {
        let c = self.peek()?;
        if self.eat(&['(']).is_some() {
            let (value, _) = self.sum()?;
            self.eat(&[')'])?;
            return Some(value);
        }
        if c.is_ascii_digit() || c == '.' || c == ',' {
            return self.number();
        }
        if self.eat(&['√']).is_some() {
            self.worked = true;
            return Some(self.power()?.0.sqrt());
        }
        if self.eat(&['π']).is_some() {
            return Some(std::f64::consts::PI);
        }
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.at += 1;
        }
        let name: String = self.chars[start..self.at].iter().collect::<String>().to_lowercase();
        // A constant alone ("e") is not a calculation; a function is.
        let function: fn(f64) -> f64 = match name.as_str() {
            "pi" => return Some(std::f64::consts::PI),
            "e" => return Some(std::f64::consts::E),
            "sqrt" => f64::sqrt,
            "abs" => f64::abs,
            "round" => f64::round,
            "floor" => f64::floor,
            "ceil" => f64::ceil,
            "ln" => f64::ln,
            "log" => f64::log10,
            "sin" => |d: f64| d.to_radians().sin(),
            "cos" => |d: f64| d.to_radians().cos(),
            "tan" => |d: f64| d.to_radians().tan(),
            _ => return None,
        };
        self.worked = true;
        Some(function(self.power()?.0))
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.at;
        let mut separator = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.at += 1;
            } else if (c == '.' || c == ',') && !separator {
                separator = true;
                self.at += 1;
            } else {
                break;
            }
        }
        let text: String = self.chars[start..self.at].iter().map(|&c| if c == ',' { '.' } else { c }).collect();
        text.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> Option<String> {
        evaluate(text).map(|a| a.shown())
    }

    #[test]
    fn calculates() {
        assert_eq!(shown("15*340").as_deref(), Some("5\u{A0}100"));
        assert_eq!(shown("2 + 2 * 2").as_deref(), Some("6"));
        assert_eq!(shown("(2+2)*2").as_deref(), Some("8"));
        assert_eq!(shown("2,5*3").as_deref(), Some("7,5"));
        assert_eq!(shown("10/4").as_deref(), Some("2.5"));
        assert_eq!(shown("2^10").as_deref(), Some("1\u{A0}024"));
        assert_eq!(shown("-2^2").as_deref(), Some("-4"));
        assert_eq!(shown("1500+15%").as_deref(), Some("1\u{A0}725"));
        assert_eq!(shown("200-10%").as_deref(), Some("180"));
        assert_eq!(shown("200*15%").as_deref(), Some("30"));
        assert_eq!(shown("sqrt(16)+1").as_deref(), Some("5"));
        assert_eq!(shown("√9").as_deref(), Some("3"));
        assert_eq!(shown("2(3+4)").as_deref(), Some("14"));
        assert_eq!(shown("2pi").as_deref(), Some("6.2831853072"));
        assert_eq!(shown("sin(30)").as_deref(), Some("0.5"));
        assert_eq!(shown("0.1+0.2").as_deref(), Some("0.3"));
        assert_eq!(shown("10 : 4").as_deref(), Some("2.5"));
        assert_eq!(shown("3х4").as_deref(), Some("12"));
        assert_eq!(evaluate("10^20*10^5").map(|a| a.plain()).as_deref(), Some("1e25"));
        assert_eq!(evaluate("-1234567.5*1").map(|a| a.shown()).as_deref(), Some("-1\u{A0}234\u{A0}567.5"));
    }

    #[test]
    fn ignores_what_is_not_a_calculation() {
        for text in ["", "steam", "42", "-5", "2+", "(2+3", "1/0", "e", "telegram 2", "x", "sqrt", "2..3"] {
            assert!(evaluate(text).is_none(), "{text:?} gave an answer");
        }
    }
}
