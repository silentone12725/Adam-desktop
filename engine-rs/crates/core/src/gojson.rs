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
