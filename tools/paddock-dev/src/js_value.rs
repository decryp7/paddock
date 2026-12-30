//! How JavaScript reads and prints numbers, for the ports of scripts whose output a test compares byte for byte with the script's
//! (user decision 379): `Number(text)`, `toFixed(2)` and a number in a template string.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// JavaScript's `Number(text)` for the cases a coverage file or a command line holds: surrounding white space is ignored, empty is 0,
/// anything that is not a decimal number is NaN.
pub fn js_number(text: &str) -> f64 {
    let t = text.trim();
    if t.is_empty() {
        return 0.0;
    }
    if t == "Infinity" || t == "+Infinity" {
        return f64::INFINITY;
    }
    if t == "-Infinity" {
        return f64::NEG_INFINITY;
    }
    if !t
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
    {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// `x.toFixed(2)`: the nearest hundredth, an exact tie going to the larger (Rust's own formatting rounds a tie to even).
pub fn to_fixed2(x: f64) -> String {
    let scaled = x * 100.0;
    if scaled.is_finite() && scaled.fract() == 0.5 && scaled / 100.0 == x {
        return format!("{:.2}", (scaled.floor() + 1.0) / 100.0);
    }
    format!("{x:.2}")
}

/// A number the way JavaScript prints it in a template: whole numbers without a decimal point, `-0` as `0`, `NaN` as `NaN`.
pub fn js_show(x: f64) -> String {
    if x.is_nan() {
        "NaN".to_string()
    } else if x == 0.0 {
        "0".to_string()
    } else if x.is_infinite() {
        (if x > 0.0 { "Infinity" } else { "-Infinity" }).to_string()
    } else {
        format!("{x}")
    }
}
