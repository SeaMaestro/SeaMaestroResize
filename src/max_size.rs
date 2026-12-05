use anyhow::Result;

pub(crate) fn parse_max_size(raw: &str) -> Result<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
    }

    let unit_start = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_str = &trimmed[..unit_start];
    let rest = trimmed[unit_start..].trim();

    if num_str.is_empty() {
        anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
    }

    let (mult, scale_digits): (u128, usize) = match rest.to_ascii_lowercase().as_str() {
        "" | "mb" | "m" => (1_000_000, 6),
        "kb" | "k" => (1_000, 3),
        _ => anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1)),
    };

    let mut parts = num_str.split('.');
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next();
    if parts.next().is_some()
        || int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
    {
        anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
    }
    if let Some(frac) = frac_part {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
        }
    }

    let int_val: u128 = int_part
        .parse()
        .map_err(|_| anyhow::anyhow!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1)))?;
    let mut total = int_val
        .checked_mul(mult)
        .ok_or_else(|| anyhow::anyhow!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1)))?;

    if let Some(frac) = frac_part {
        let bytes = frac.as_bytes();
        let mut frac_val: u128 = 0;
        for i in 0..scale_digits {
            let digit = if i < bytes.len() { (bytes[i] - b'0') as u128 } else { 0 };
            frac_val = frac_val * 10 + digit;
        }
        let round_up: u128 = if bytes.len() > scale_digits && bytes[scale_digits] >= b'5' {
            1
        } else {
            0
        };
        total = total
            .checked_add(frac_val)
            .and_then(|v| v.checked_add(round_up))
            .ok_or_else(|| anyhow::anyhow!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1)))?;
    }

    if total == 0 || total > u64::MAX as u128 {
        anyhow::bail!("{}", crate::msg().err_max_invalid.replacen("{}", raw, 1));
    }

    Ok(total as u64)
}

pub(crate) fn format_max_token(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("max{}mb", crate::util::fmt_num3(bytes as f64 / 1_000_000.0))
    } else {
        format!("max{}kb", crate::util::fmt_num3(bytes as f64 / 1_000.0))
    }
}

pub(crate) fn format_max_decimal(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{} MB", crate::util::fmt_num3(bytes as f64 / 1_000_000.0))
    } else if bytes >= 1_000 {
        format!("{} KB", crate::util::fmt_num3(bytes as f64 / 1_000.0))
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_max_size_accepts_decimal_units_case_spaces_and_fractions() {
        assert_eq!(parse_max_size("17").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("1.5").unwrap(), 1_500_000);
        assert_eq!(parse_max_size("17MB").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17mb").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17Mb").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17m").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17M").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("17 MB").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("  17   mb  ").unwrap(), 17_000_000);
        assert_eq!(parse_max_size("500kb").unwrap(), 500_000);
        assert_eq!(parse_max_size("500KB").unwrap(), 500_000);
        assert_eq!(parse_max_size("500Kb").unwrap(), 500_000);
        assert_eq!(parse_max_size("500k").unwrap(), 500_000);
        assert_eq!(parse_max_size("500K").unwrap(), 500_000);
        assert_eq!(parse_max_size("500 KB").unwrap(), 500_000);
        assert_eq!(parse_max_size("1.5MB").unwrap(), 1_500_000);
        assert_eq!(parse_max_size("0.5MB").unwrap(), 500_000);
        assert_eq!(parse_max_size("2.5KB").unwrap(), 2_500);
        assert_eq!(parse_max_size("0.0005KB").unwrap(), 1);
        assert_eq!(parse_max_size("1.0004KB").unwrap(), 1_000);
        assert_eq!(parse_max_size("1.0005KB").unwrap(), 1_001);
        assert_eq!(parse_max_size("18446744073709.551615MB").unwrap(), u64::MAX);
    }

    #[test]
    fn parse_max_size_rejects_zero_negative_special_overflow_and_garbage() {
        for bad in [
            "",
            "   ",
            "0",
            "0MB",
            "0kb",
            "0.0",
            "0.0004kb",
            "-1",
            "-5MB",
            "-500kb",
            "+5MB",
            "NaN",
            "nan",
            "inf",
            "-inf",
            "Infinity",
            "1e5",
            "1e5MB",
            ".5MB",
            "5.MB",
            "1.2.3MB",
            "17GB",
            "17B",
            "MB",
            "kb",
            "abc",
            "17 MB extra",
            "18446744073709.551616MB",
            "18446744073710MB",
            "9999999999999999999999999999999999999999MB",
        ] {
            assert!(parse_max_size(bad).is_err(), "must reject {bad:?}");
        }
    }

    #[test]
    fn format_max_token_and_decimal_use_decimal_units() {
        assert_eq!(format_max_token(17_000_000), "max17mb");
        assert_eq!(format_max_token(1_500_000), "max1.5mb");
        assert_eq!(format_max_token(500_000), "max500kb");
        assert_eq!(format_max_token(2_500), "max2.5kb");
        assert_eq!(format_max_token(500), "max0.5kb");

        assert_eq!(format_max_decimal(17_000_000), "17 MB");
        assert_eq!(format_max_decimal(1_500_000), "1.5 MB");
        assert_eq!(format_max_decimal(500_000), "500 KB");
        assert_eq!(format_max_decimal(2_500), "2.5 KB");
        assert_eq!(format_max_decimal(500), "500 B");
    }
}
