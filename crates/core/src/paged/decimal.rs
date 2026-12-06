use std::cmp::Ordering;

pub(super) struct Decimal {
    sign: i8,
    digits: String,
    position: Position,
}

// Position counts digits before the decimal point in the normalized significand.
// Even an exponent with millions of digits needs space proportional to its spelling.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum Position {
    Negative(std::cmp::Reverse<(usize, String)>),
    Small(i128),
    Positive(usize, String),
}

impl Position {
    fn new(exponent: &str, shift: i64) -> Self {
        let negative = exponent.starts_with('-');
        let magnitude = exponent
            .trim_start_matches(['-', '+'])
            .trim_start_matches('0');
        if magnitude.len() <= 30 {
            let value = magnitude.parse::<i128>().unwrap_or(0);
            return Self::Small(if negative { -value } else { value } + i128::from(shift));
        }
        let mut carry = if negative { -shift } else { shift };
        let mut digits = magnitude.as_bytes().to_vec();
        for digit in digits.iter_mut().rev() {
            if carry == 0 {
                break;
            }
            let number = i64::from(*digit - b'0') + carry;
            *digit = b'0' + number.rem_euclid(10) as u8;
            carry = number.div_euclid(10);
        }
        let adjusted = String::from_utf8(digits).expect("exponent digits are ASCII");
        let adjusted = if carry > 0 {
            format!("{carry}{adjusted}")
        } else {
            adjusted.trim_start_matches('0').to_owned()
        };
        // Keep the representation disjoint after crossing the size threshold.
        if adjusted.len() <= 31 {
            let value = adjusted
                .parse::<i128>()
                .expect("up to 31 decimal digits fit in i128");
            Self::Small(if negative { -value } else { value })
        } else if negative {
            Self::Negative(std::cmp::Reverse((adjusted.len(), adjusted)))
        } else {
            Self::Positive(adjusted.len(), adjusted)
        }
    }
}

impl Decimal {
    pub(super) fn new(token: &str) -> Self {
        let (sign, token) = token
            .strip_prefix('-')
            .map_or((1, token), |rest| (-1, rest));
        let (mantissa, exponent) = token.split_once(['e', 'E']).unwrap_or((token, ""));
        let point = mantissa.find('.').unwrap_or(mantissa.len());
        let mut digits = mantissa.replace('.', "");
        let significant = digits.trim_start_matches('0');
        if significant.is_empty() {
            return Self {
                sign: 0,
                digits: String::new(),
                position: Position::Small(0),
            };
        }
        let zeroes = digits.len() - significant.len();
        let len = significant.trim_end_matches('0').len();
        digits.truncate(zeroes + len);
        digits.drain(..zeroes);
        Self {
            sign,
            digits,
            position: Position::new(exponent, point as i64 - zeroes as i64),
        }
    }

    pub(super) fn cmp(&self, other: &Self) -> Ordering {
        self.sign.cmp(&other.sign).then_with(|| {
            let magnitude = self
                .position
                .cmp(&other.position)
                .then_with(|| self.digits.cmp(&other.digits));
            if self.sign < 0 {
                magnitude.reverse()
            } else {
                magnitude
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_exact_decimals_and_huge_exponents() {
        for (a, b, order) in [
            ("9007199254740993", "9007199254740992", Ordering::Greater),
            ("-0e99", "0.0", Ordering::Equal),
            ("0.00120", "12e-4", Ordering::Equal),
            ("-1.23e26", "-1.2e26", Ordering::Less),
            (
                "10e99999999999999999999999999999999",
                "1e100000000000000000000000000000000",
                Ordering::Equal,
            ),
            (
                "0.1e-99999999999999999999999999999999",
                "1e-100000000000000000000000000000000",
                Ordering::Equal,
            ),
        ] {
            assert_eq!(Decimal::new(a).cmp(&Decimal::new(b)), order, "{a}, {b}");
        }
    }
}
