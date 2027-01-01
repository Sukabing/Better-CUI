//! 仅识别十进制、圆括号和五种算术运算。解析过程中直接计算，不依赖脚本引擎。
//! 大种子的整数运算始终保留低位，只有小数或除不尽时才切换到浮点路径。

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Value {
    Int(i128),
    Real(f64),
}

impl Value {
    pub(super) fn float(self) -> Option<f64> {
        match self {
            Self::Int(n) if n.unsigned_abs() < (1 << 53) => Some(n as f64),
            Self::Real(v) => Some(v),
            _ => None,
        }
    }

    fn apply(self, op: u8, rhs: Self) -> Option<Self> {
        if let (Self::Int(a), Self::Int(b)) = (self, rhs) {
            let exact = match op {
                b'+' => a.checked_add(b)?,
                b'-' => a.checked_sub(b)?,
                b'*' => a.checked_mul(b)?,
                b'%' => a.checked_rem(b)?,
                b'/' if a.checked_rem(b)? == 0 => a.checked_div(b)?,
                b'/' => return Some(Self::Real(self.float()? / rhs.float()?)),
                _ => return None,
            };
            return Some(Self::Int(exact));
        }
        let (a, b) = (self.float()?, rhs.float()?);
        let result = match op {
            b'+' => a + b,
            b'-' => a - b,
            b'*' => a * b,
            b'/' => a / b,
            b'%' => a % b,
            _ => return None,
        };
        result.is_finite().then_some(Self::Real(result))
    }
}

struct Reader<'a>(&'a str);

impl Reader<'_> {
    fn peek(&mut self) -> Option<u8> {
        self.0 = self.0.trim_start();
        self.0.as_bytes().first().copied()
    }

    // 仅在识别出 ASCII 运算符后消费单个字节，非法 UTF-8 边界不会参与切片。
    fn term(&mut self, depth: usize) -> Option<Value> {
        let mut negative = false;
        while let Some(sign @ (b'+' | b'-')) = self.peek() {
            negative ^= sign == b'-';
            self.0 = &self.0[1..];
        }
        let value = if self.peek()? == b'(' {
            if depth >= 200 {
                return None;
            }
            self.0 = &self.0[1..];
            let value = self.expr(1, depth + 1)?;
            if self.peek()? != b')' {
                return None;
            }
            self.0 = &self.0[1..];
            value
        } else {
            let n = self
                .0
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            let token = &self.0[..n];
            self.0 = &self.0[n..];
            if token.contains('.') {
                let v = token.parse::<f64>().ok()?;
                v.is_finite().then_some(Value::Real(v))?
            } else {
                Value::Int(token.parse().ok()?)
            }
        };
        if negative {
            Value::Int(0).apply(b'-', value)
        } else {
            Some(value)
        }
    }

    /// 同优先级左结合。仅为更高优先级和嵌套括号递归，连续正负号不会消耗栈。
    fn expr(&mut self, min_rank: u8, depth: usize) -> Option<Value> {
        let mut value = self.term(depth)?;
        while let Some(op) = self.peek() {
            let rank = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' | b'%' => 2,
                _ => break,
            };
            if rank < min_rank {
                break;
            }
            self.0 = &self.0[1..];
            value = value.apply(op, self.expr(rank + 1, depth)?)?;
        }
        Some(value)
    }
}

pub(super) fn calculate(raw: &str) -> Option<Value> {
    if raw.len() > 4096 {
        return None;
    }
    let mut reader = Reader(raw);
    let value = reader.expr(1, 0)?;
    reader.peek().is_none().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::{Value::*, calculate};

    #[test]
    fn numeric_expression_precedence_and_fraction() {
        assert_eq!(calculate("(1024 + 512) / 2"), Some(Int(768)));
        assert_eq!(calculate("64 / 4 / 2 + 2*3%5"), Some(Int(9)));
        assert_eq!(calculate("-9 % 4"), Some(Int(-1)));
        assert_eq!(calculate("1--(+2)"), Some(Int(3)));
        assert_eq!(calculate(" 1. + .25 * -2 "), Some(Real(0.5)));
        assert_eq!(calculate("3/2 + (5 - 2) * .5"), Some(Real(3.)));
    }

    #[test]
    fn numeric_expression_preserves_u64_and_rejects_unsafe_conversion() {
        assert_eq!(
            calculate("18446744073709551615-1"),
            Some(Int(i128::from(u64::MAX) - 1))
        );
        assert_eq!(
            calculate("(18446744073709551615*2)/2"),
            Some(Int(i128::from(u64::MAX)))
        );
        assert_eq!(calculate("18446744073709551615%2"), Some(Int(1)));
        assert_eq!(calculate("18446744073709551615/2"), None);
        assert_eq!(calculate("18446744073709551615+0.5"), None);
        assert_eq!(calculate(&format!("{}+1", i128::MAX)), None);
    }

    #[test]
    fn numeric_expression_invalid_syntax_and_limits() {
        for bad in [
            "", " ", "(", ")", "1 +", "2 3", "()", "2(.5)", "2**3", "1/0", "1%.0", "0/0", "(2+3))",
            "((2)+3", "1e2+1", "1..2", ".", "2;3", "sqrt(4)", "1+输入",
        ] {
            assert_eq!(calculate(bad), None, "{bad:?}");
        }
        let nested = |n| format!("{}1{}", "(".repeat(n), ")".repeat(n));
        assert_eq!(calculate(&nested(200)), Some(Int(1)));
        assert_eq!(calculate(&nested(201)), None);
        assert_eq!(calculate(&format!("{}1", "-".repeat(4095))), Some(Int(-1)));
        assert_eq!(calculate(&format!("{}1", "-".repeat(4096))), None);
    }
}
