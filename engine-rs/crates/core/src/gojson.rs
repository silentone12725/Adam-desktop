//! Helpers that make `serde_json` read and write the way Go's `encoding/json` does with a plain struct.

use serde::{Deserialize, Deserializer};

/// A JSON `null` leaves the Go field at its zero value: `null` and a missing key give `T::default()`.
pub fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// `omitempty` for a value field: the zero value is left out.
pub fn is_zero<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// A slice field: `null` is a nil slice, and a `null` element is the element's zero value.
pub fn opt_vec<'de, D, T>(d: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    let v = Option::<Vec<Option<T>>>::deserialize(d)?;
    Ok(v.map(|v| v.into_iter().map(Option::unwrap_or_default).collect()))
}

/// A map field: `null` is a nil map, and a `null` value is the value's zero value.
pub fn opt_map<'de, D, T>(d: D) -> Result<Option<std::collections::BTreeMap<String, T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    let v = Option::<std::collections::BTreeMap<String, Option<T>>>::deserialize(d)?;
    Ok(v.map(|m| m.into_iter().map(|(k, v)| (k, v.unwrap_or_default())).collect()))
}

/// `json.Marshal`: compact JSON that also escapes `<`, `>`, `&` and the two line separators in strings the way Go's
/// encoder does. Those characters can only be inside a string in compact output, so escaping them everywhere is safe.
pub fn marshal<T: serde::Serialize>(v: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut raw = Vec::new();
    v.serialize(&mut serde_json::Serializer::with_formatter(&mut raw, GoFloats))?;
    // serde_json only writes valid UTF-8
    let text = String::from_utf8(raw).map_err(|e| <serde_json::Error as serde::ser::Error>::custom(e.to_string()))?;
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    Ok(out.into_bytes())
}

/// Writes floats the way Go's `encoding/json` does: the shortest digits that round-trip, a whole number without a fraction
/// (`0`, not `0.0`), and an exponent only below 1e-6 or from 1e21 (`1e-7`, `1e+21`).
struct GoFloats;

impl serde_json::ser::Formatter for GoFloats {
    fn write_f64<W: ?Sized + std::io::Write>(&mut self, w: &mut W, v: f64) -> std::io::Result<()> {
        w.write_all(go_float(v).as_bytes())
    }

    fn write_f32<W: ?Sized + std::io::Write>(&mut self, w: &mut W, v: f32) -> std::io::Result<()> {
        // Go formats a float32 with 32-bit shortest digits
        w.write_all(go_float_str(&format!("{v:e}"), f64::from(v)).as_bytes())
    }
}

/// `strconv.AppendFloat(b, f, 'f' or 'e', -1, 64)` as `encoding/json` chooses between them.
pub fn go_float(v: f64) -> String {
    go_float_str(&format!("{v:e}"), v)
}

fn go_float_str(sci: &str, v: f64) -> String {
    let abs = v.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        // `{:e}` is `d.ddde-7`; Go writes `d.ddde-07` and encoding/json trims the exponent to `e-7`, and keeps `e+21`.
        return match sci.split_once('e') {
            Some((m, e)) if e.starts_with('-') => format!("{m}e{e}"),
            Some((m, e)) => format!("{m}e+{e}"),
            None => sci.to_owned(),
        };
    }
    if v == 0.0 {
        return if v.is_sign_negative() {
            "-0".to_owned()
        } else {
            "0".to_owned()
        };
    }
    let plain = format!("{}", f64_from_sci(sci));
    plain.strip_suffix(".0").map_or(plain.clone(), str::to_owned)
}

/// The plain-decimal text of a value given as shortest scientific text (Display of a float never uses an exponent).
fn f64_from_sci(sci: &str) -> f64 {
    sci.parse().unwrap_or(0.0)
}

#[cfg(test)]
mod float_tests {
    use super::*;

    #[test]
    fn floats_are_written_as_go_does() {
        for (v, want) in [
            (0.0, "0"),
            (1.0, "1"),
            (-3.0, "-3"),
            (1.5, "1.5"),
            (0.1, "0.1"),
            (123456789.0, "123456789"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (1.5e300, "1.5e+300"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (1.25e-9, "1.25e-9"),
            (-0.0, "-0"),
        ] {
            assert_eq!(go_float(v), want, "{v}");
        }
    }

    #[test]
    fn marshal_writes_whole_floats_without_a_fraction() {
        let b = marshal(&serde_json::json!({"a": 0.0, "b": 2.5, "c": 7})).expect("marshal");
        assert_eq!(String::from_utf8(b).expect("utf8"), r#"{"a":0,"b":2.5,"c":7}"#);
    }
}
