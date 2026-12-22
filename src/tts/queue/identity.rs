//! 只用于判断身份，不能改写已冻结的选项、适配器载荷或重放数据。
use serde_json::Value;

// Tagged nodes keep numeric identities distinct from strings/arrays supplied by
// a caller. Object keys are sorted explicitly, independent of serde map features.
pub(crate) fn canonical_options(value: &Value) -> String {
    fn node(value: &Value) -> Value {
        match value {
            Value::Number(n) => serde_json::json!(["number", decimal(&n.to_string())]),
            Value::Array(a) => serde_json::json!(["array", a.iter().map(node).collect::<Vec<_>>()]),
            Value::Object(o) => serde_json::json!([
                "object",
                o.iter()
                    .map(|(k, v)| (k, node(v)))
                    .collect::<std::collections::BTreeMap<_, _>>()
            ]),
            _ => serde_json::json!(["literal", value]),
        }
    }
    node(value).to_string()
}

pub(crate) fn same_options(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => decimal(&a.to_string()) == decimal(&b.to_string()),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_options(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, a)| b.get(k).is_some_and(|b| same_options(a, b)))
        }
        _ => a == b,
    }
}

// JSON numbers are exact decimals. Normalize coefficient and exponent as strings,
// avoiding f64 rounding, overflow/underflow and limits on stored exponent length.
fn decimal(number: &str) -> (bool, String, String) {
    let negative = number.starts_with('-');
    let unsigned = number.strip_prefix('-').unwrap_or(number);
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let fraction = mantissa.split_once('.').map_or(0, |(_, f)| f.len());
    let digits = mantissa.replace('.', "");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return (false, "0".into(), "0".into());
    }
    let coefficient = digits.trim_end_matches('0');
    let offset = (digits.len() - coefficient.len()) as i128 - fraction as i128;
    (
        negative,
        coefficient.into(),
        shift_exponent(exponent, offset),
    )
}

fn magnitude(value: &str) -> (bool, &str) {
    let negative = value.starts_with('-');
    let digits = value.trim_start_matches(['-', '+']).trim_start_matches('0');
    if digits.is_empty() {
        (false, "0")
    } else {
        (negative, digits)
    }
}
fn shift_exponent(exponent: &str, offset: i128) -> String {
    let (an, a) = magnitude(exponent);
    let offset = offset.to_string();
    let (bn, b) = magnitude(&offset);
    let (negative, digits) = if an == bn {
        (an, add(a, b))
    } else {
        match a.len().cmp(&b.len()).then_with(|| a.cmp(b)) {
            std::cmp::Ordering::Greater => (an, subtract(a, b)),
            std::cmp::Ordering::Less => (bn, subtract(b, a)),
            std::cmp::Ordering::Equal => (false, "0".into()),
        }
    };
    if negative && digits != "0" {
        format!("-{digits}")
    } else {
        digits
    }
}
fn add(a: &str, b: &str) -> String {
    let mut digits = Vec::new();
    let mut a = a.bytes().rev();
    let mut b = b.bytes().rev();
    let mut carry = 0;
    loop {
        let (x, y) = (a.next(), b.next());
        if x.is_none() && y.is_none() && carry == 0 {
            break;
        }
        let sum = x.map_or(0, |v| v - b'0') + y.map_or(0, |v| v - b'0') + carry;
        digits.push(b'0' + sum % 10);
        carry = sum / 10;
    }
    digits.into_iter().rev().map(char::from).collect()
}
// a >= b, with no leading zeroes.
fn subtract(a: &str, b: &str) -> String {
    let mut digits = Vec::new();
    let mut b = b.bytes().rev();
    let mut borrow = 0;
    for x in a.bytes().rev() {
        let value = (x - b'0') as i16 - b.next().map_or(0, |v| v - b'0') as i16 - borrow;
        borrow = i16::from(value < 0);
        digits.push(b'0' + value.rem_euclid(10) as u8);
    }
    while digits.len() > 1 && digits.last() == Some(&b'0') {
        digits.pop();
    }
    digits.into_iter().rev().map(char::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn value(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }
    #[test]
    fn exact_numeric_values_ignore_spelling_without_float_rounding() {
        for (a, b) in [
            ("1", "1.0"),
            ("1e0", "100e-2"),
            ("0.10", "1e-1"),
            ("-0.0", "0"),
            ("-12.50", "-125e-1"),
            (
                "10e-99999999999999999999999999999",
                "1e-99999999999999999999999999998",
            ),
            (
                "1.00e99999999999999999999999999999",
                "10e99999999999999999999999999998",
            ),
            ("1e-000000000000000000000000001", "0.1"),
        ] {
            assert!(same_options(&value(a), &value(b)), "{a} != {b}");
            assert_eq!(canonical_options(&value(a)), canonical_options(&value(b)));
        }
        for (a, b) in [
            ("9007199254740992", "9007199254740993"),
            ("18446744073709551616", "18446744073709551617"),
            ("1.00000000000000000001", "1"),
            ("1e-9999", "2e-9999"),
            ("1e9999", "2e9999"),
            ("-1", "1"),
            ("1", "\"1\""),
            ("1", "true"),
            ("0", "false"),
        ] {
            assert!(!same_options(&value(a), &value(b)), "{a} == {b}");
            assert_ne!(canonical_options(&value(a)), canonical_options(&value(b)));
        }
    }
    #[test]
    fn objects_ignore_key_order_but_preserve_types_and_array_order() {
        let a = value(r#"{"b":[true,{"speed":1.0}],"a":"1"}"#);
        assert!(same_options(
            &a,
            &value(r#"{"a":"1","b":[true,{"speed":1e0}]}"#)
        ));
        for b in [
            r#"{"a":1,"b":[true,{"speed":1}]}"#,
            r#"{"a":"1","b":[1,{"speed":1}]}"#,
            r#"{"a":"1","b":[{"speed":1},true]}"#,
            r#"{"a":"1","b":[true,{"speed":1.05}]}"#,
        ] {
            assert!(!same_options(&a, &value(b)), "{b}");
        }
    }
}
