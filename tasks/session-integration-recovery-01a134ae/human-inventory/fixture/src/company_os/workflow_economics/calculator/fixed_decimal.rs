use super::{CalculatorRefusal, INTERNAL_SCALE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rounding {
    HalfEven,
    Ceiling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FixedDecimal {
    pub(crate) coefficient: i128,
    pub(crate) scale: u32,
}

impl FixedDecimal {
    pub(crate) const ZERO: Self = Self {
        coefficient: 0,
        scale: 0,
    };

    pub(crate) fn parse(value: &str) -> Option<Self> {
        let negative = value.starts_with('-');
        let unsigned = value.strip_prefix('-').unwrap_or(value);
        let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        if integer.is_empty()
            || !integer.bytes().all(|byte| byte.is_ascii_digit())
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
            || fraction.len() > INTERNAL_SCALE as usize
        {
            return None;
        }
        let digits = format!("{integer}{fraction}");
        let coefficient = digits.parse::<i128>().ok()?;
        Some(
            Self {
                coefficient: if negative { -coefficient } else { coefficient },
                scale: fraction.len() as u32,
            }
            .normalized(),
        )
    }

    pub(crate) fn from_u64(value: u64) -> Self {
        Self {
            coefficient: value as i128,
            scale: 0,
        }
    }

    pub(super) fn normalized(mut self) -> Self {
        if self.coefficient == 0 {
            return Self::ZERO;
        }
        while self.scale > 0 && self.coefficient % 10 == 0 {
            self.coefficient /= 10;
            self.scale -= 1;
        }
        self
    }

    pub(crate) fn checked_add(self, other: Self) -> Result<Self, CalculatorRefusal> {
        let scale = self.scale.max(other.scale);
        let left = self
            .coefficient
            .checked_mul(pow10(scale - self.scale)?)
            .ok_or(CalculatorRefusal::ArithmeticOverflow)?;
        let right = other
            .coefficient
            .checked_mul(pow10(scale - other.scale)?)
            .ok_or(CalculatorRefusal::ArithmeticOverflow)?;
        Ok(Self {
            coefficient: left
                .checked_add(right)
                .ok_or(CalculatorRefusal::ArithmeticOverflow)?,
            scale,
        }
        .normalized())
    }

    pub(crate) fn checked_sub(self, other: Self) -> Result<Self, CalculatorRefusal> {
        self.checked_add(Self {
            coefficient: other
                .coefficient
                .checked_neg()
                .ok_or(CalculatorRefusal::ArithmeticOverflow)?,
            scale: other.scale,
        })
    }

    pub(crate) fn checked_mul(self, other: Self) -> Result<Self, CalculatorRefusal> {
        Ok(Self {
            coefficient: self
                .coefficient
                .checked_mul(other.coefficient)
                .ok_or(CalculatorRefusal::ArithmeticOverflow)?,
            scale: self
                .scale
                .checked_add(other.scale)
                .ok_or(CalculatorRefusal::ArithmeticOverflow)?,
        }
        .normalized())
    }

    pub(crate) fn checked_div(
        self,
        other: Self,
        output_scale: u32,
        rounding: Rounding,
    ) -> Result<Self, CalculatorRefusal> {
        if other.coefficient == 0 {
            return Err(CalculatorRefusal::ArithmeticOverflow);
        }
        let numerator = self
            .coefficient
            .checked_mul(pow10(
                other
                    .scale
                    .checked_add(output_scale)
                    .ok_or(CalculatorRefusal::ArithmeticOverflow)?,
            )?)
            .ok_or(CalculatorRefusal::ArithmeticOverflow)?;
        let denominator = other
            .coefficient
            .checked_mul(pow10(self.scale)?)
            .ok_or(CalculatorRefusal::ArithmeticOverflow)?;
        Ok(Self {
            coefficient: rounded_division(numerator, denominator, rounding)?,
            scale: output_scale,
        }
        .normalized())
    }

    pub(crate) fn quantized(
        self,
        output_scale: u32,
        rounding: Rounding,
    ) -> Result<Self, CalculatorRefusal> {
        if self.scale <= output_scale {
            return Ok(self);
        }
        let divisor = pow10(self.scale - output_scale)?;
        Ok(Self {
            coefficient: rounded_division(self.coefficient, divisor, rounding)?,
            scale: output_scale,
        }
        .normalized())
    }

    pub(crate) fn is_negative(self) -> bool {
        self.coefficient < 0
    }

    pub(crate) fn is_zero(self) -> bool {
        self.coefficient == 0
    }

    pub(crate) fn canonical_string(self) -> String {
        let normalized = self.normalized();
        if normalized.scale == 0 {
            return normalized.coefficient.to_string();
        }
        let negative = normalized.coefficient < 0;
        let digits = normalized.coefficient.unsigned_abs().to_string();
        let scale = normalized.scale as usize;
        let padded = if digits.len() <= scale {
            format!("{}{}", "0".repeat(scale + 1 - digits.len()), digits)
        } else {
            digits
        };
        let split = padded.len() - scale;
        format!(
            "{}{}.{}",
            if negative { "-" } else { "" },
            &padded[..split],
            &padded[split..]
        )
    }
}

fn pow10(power: u32) -> Result<i128, CalculatorRefusal> {
    10_i128
        .checked_pow(power)
        .ok_or(CalculatorRefusal::ArithmeticOverflow)
}

fn rounded_division(
    numerator: i128,
    denominator: i128,
    rounding: Rounding,
) -> Result<i128, CalculatorRefusal> {
    if denominator == 0 {
        return Err(CalculatorRefusal::ArithmeticOverflow);
    }
    let (numerator, denominator) = if denominator < 0 {
        (
            numerator
                .checked_neg()
                .ok_or(CalculatorRefusal::ArithmeticOverflow)?,
            denominator
                .checked_neg()
                .ok_or(CalculatorRefusal::ArithmeticOverflow)?,
        )
    } else {
        (numerator, denominator)
    };
    let quotient = numerator / denominator;
    let remainder = numerator % denominator;
    if remainder == 0 {
        return Ok(quotient);
    }
    match rounding {
        Rounding::Ceiling if numerator > 0 => quotient
            .checked_add(1)
            .ok_or(CalculatorRefusal::ArithmeticOverflow),
        Rounding::Ceiling => Ok(quotient),
        Rounding::HalfEven => {
            let doubled = remainder
                .unsigned_abs()
                .checked_mul(2)
                .ok_or(CalculatorRefusal::ArithmeticOverflow)?;
            let denominator_abs = denominator as u128;
            let increment = doubled > denominator_abs
                || (doubled == denominator_abs && quotient.unsigned_abs() % 2 == 1);
            if increment {
                quotient
                    .checked_add(if numerator > 0 { 1 } else { -1 })
                    .ok_or(CalculatorRefusal::ArithmeticOverflow)
            } else {
                Ok(quotient)
            }
        }
    }
}
