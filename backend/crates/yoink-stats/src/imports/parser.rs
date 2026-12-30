use super::desktop::{Message, normalize};
use crate::Error;
use serde::{
    Deserialize, Deserializer,
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::value::RawValue;
use std::fmt;

type Rows = Vec<Option<Message>>;

pub(super) fn messages(bytes: &[u8], max: usize) -> Result<Rows, Error> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let mut reason = Error::Invalid;
    let messages = Export(max, &mut reason)
        .deserialize(&mut decoder)
        .map_err(|_| reason)?;
    decoder.end().map_err(|_| Error::Invalid)?;
    Ok(messages)
}

#[derive(Deserialize)]
#[serde(field_identifier)]
enum Field {
    #[serde(rename = "messages")]
    Messages,
    #[serde(other)]
    Other,
}

struct Export<'a>(usize, &'a mut Error);
impl<'de> DeserializeSeed<'de> for Export<'_> {
    type Value = Rows;
    fn deserialize<D: Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        decoder.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for Export<'_> {
    type Value = Rows;
    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a Desktop export object")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut messages = None;
        while let Some(field) = map.next_key::<Field>()? {
            match field {
                Field::Messages => {
                    if messages.is_some() {
                        return Err(de::Error::duplicate_field("messages"));
                    }
                    messages = Some(map.next_value_seed(Messages(self.0, self.1))?);
                }
                Field::Other => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        messages.ok_or_else(|| de::Error::missing_field("messages"))
    }
}

struct Messages<'a>(usize, &'a mut Error);
impl<'de> DeserializeSeed<'de> for Messages<'_> {
    type Value = Rows;
    fn deserialize<D: Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        decoder.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for Messages<'_> {
    type Value = Rows;
    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a bounded message array")
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut sequence: S) -> Result<Self::Value, S::Error> {
        let mut messages = Vec::new();
        while messages.len() < self.0 {
            let Some(message) = sequence.next_element::<&RawValue>()? else {
                return Ok(messages);
            };
            // Bound transient JSON expansion even for a single pathological record.
            if message.get().len() > 2 * 1024 * 1024 {
                *self.1 = Error::ExportTooLarge;
                return Err(de::Error::custom("oversized message"));
            }
            let value = serde_json::from_str(message.get()).map_err(de::Error::custom)?;
            messages.push(normalize(&value).map_err(de::Error::custom)?);
        }
        if sequence.next_element::<IgnoredAny>()?.is_some() {
            *self.1 = Error::TooManyMessages;
            return Err(de::Error::custom("message limit exceeded"));
        }
        Ok(messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn document_fields_are_ignored_and_message_retention_is_bounded() {
        let bytes = br#"{"name":{"unused":[1,2,3]},"messages":[{"id":1}],"unused":[{"x":"y"}]}"#;
        assert_eq!(messages(bytes, 1).unwrap().len(), 1);
        assert!(matches!(
            messages(br#"{"messages":[{},{}]}"#, 1),
            Err(Error::TooManyMessages)
        ));
        for bytes in [
            br#"{"messages":[],"messages":[]}"#.as_slice(),
            br#"{"messages":[]}{}"#,
            br#"{"messages":{}}"#,
            br#"{}"#,
        ] {
            assert!(matches!(messages(bytes, 1), Err(Error::Invalid)));
        }
    }
}
