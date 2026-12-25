//! Reading a request body the way Go's `json.Decoder` does for the fields that matter here: a `null` for a plain field is
//! "not given" (the field keeps its zero value), where serde would refuse it. Anything after the first JSON value is ignored.

use serde::Deserialize;
use serde_json::Value;

/// Decodes the first JSON value of `body` into `T`, with every `null` object member dropped first so the field takes its
/// default. Arrays keep their elements as they are.
pub fn from_slice<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, serde_json::Error> {
    let mut de = serde_json::Deserializer::from_slice(body);
    let mut v = Value::deserialize(&mut de)?;
    drop_nulls(&mut v);
    serde_json::from_value(v)
}

fn drop_nulls(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|_, x| !x.is_null());
            m.values_mut().for_each(drop_nulls);
        }
        Value::Array(a) => a.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize, Debug, Default, PartialEq)]
    #[serde(default)]
    struct Body {
        storefront: String,
        limit: i64,
        tags: Vec<String>,
        inner: Option<Inner>,
    }

    #[derive(Deserialize, Debug, Default, PartialEq)]
    #[serde(default)]
    struct Inner {
        n: i64,
    }

    #[test]
    fn null_fields_keep_their_zero_value_like_go() {
        let b: Body = from_slice(br#"{"storefront":null,"limit":null,"tags":null,"inner":{"n":null}}"#).unwrap();
        assert_eq!(
            b,
            Body {
                inner: Some(Inner { n: 0 }),
                ..Body::default()
            }
        );
        let b: Body = from_slice(br#"{"storefront":"gb","limit":3} trailing"#).unwrap();
        assert_eq!((b.storefront.as_str(), b.limit), ("gb", 3));
        assert!(from_slice::<Body>(br#"{"limit":"x"}"#).is_err());
        assert!(from_slice::<Body>(b"{").is_err());
    }
}
