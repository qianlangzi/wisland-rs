//! Fixed-point input and display shared by the fund ledger and investment plans.
//! Callers own whitespace handling and validation of non-zero amounts.

pub(crate) fn decimal_units(raw: &str, precision: u32) -> Option<u64> {
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if whole.is_empty()
        || whole.len() > 12
        || fraction.len() > precision as usize
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let scale = 10_u64.checked_pow(precision)?;
    let integral = whole.parse::<u64>().ok()?.checked_mul(scale)?;
    let decimals = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()? * 10_u64.pow(precision - fraction.len() as u32)
    };
    integral.checked_add(decimals)
}

pub(crate) fn decimal(value: u64, precision: u32) -> String {
    let factor = 10u64.pow(precision);
    let n = precision as usize;
    format!("{}.{:0n$}", value / factor, value % factor)
}
pub(crate) fn money(cents: i128) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let n = cents.unsigned_abs();
    format!("{sign}{}.{:02}", n / 100, n % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_precision_without_floating_point_rounding() {
        for (text, precision, value) in [
            ("1.", 2, 100),
            ("00.05", 2, 5),
            ("0.15", 4, 1500),
            ("0.000001", 6, 1),
            ("999999999999.999999", 6, 999_999_999_999_999_999),
        ] {
            assert_eq!(decimal_units(text, precision), Some(value));
            assert_eq!(
                decimal_units(&decimal(value, precision), precision),
                Some(value)
            );
        }
        for invalid in ["", ".01", "-1", "1.001", "1e3", " 2", "1000000000000"] {
            assert_eq!(decimal_units(invalid, 2), None);
        }
        assert_eq!(money(-5), "-0.05");
    }
}
