//! Field-wise overrides (ADR-0091): a component is rebuilt with its own `Deserialize` impl from
//! its current JSON form, except for the fields written in a RON override, which are read from
//! their RON text. Every serde attribute of the component applies (renames, defaults, `with`,
//! flatten), each listed field is typed by the component, and errors point into the file.

use std::fmt;

use ferro_core::{Diagnostic, RonSlice, ron_options};
use ron::error::SpannedError;
use serde::Serialize;
use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, MapAccess, Visitor};
use serde::forward_to_deserialize_any;
use serde_json::{Map, Value};

use crate::error::EcsError;
use crate::reflect;

/// A field written in an override: its name and the RON value written for it.
pub(crate) struct Listed<'a> {
    /// The field name, as written (the serde name).
    pub(crate) name: String,
    /// Its value in the file.
    pub(crate) value: RonSlice<'a>,
}

/// `C` rebuilt from `current` (its JSON form) with the `listed` fields read from their RON
/// text, as JSON; errors are diagnostics about the file of `source`, the whole override.
pub(crate) fn merge<C: DeserializeOwned + Serialize>(
    name: &str,
    current: &Map<String, Value>,
    listed: &[Listed<'_>],
    source: &RonSlice<'_>,
) -> Result<Value, Diagnostic> {
    let deserializer = Merge { current, listed };
    match serde_path_to_error::deserialize::<_, C>(deserializer) {
        Ok(component) => {
            reflect::to_json(&component, name).map_err(|err| source.place(err.to_diagnostic(), ""))
        }
        Err(err) => {
            let path = err.path().to_string();
            Err(match err.into_inner() {
                MergeError::Ron { field, error } => match listed.get(field) {
                    Some(listed) => listed.value.diagnostic(&error),
                    None => source.place(Diagnostic::error(error.to_string()), ""),
                },
                MergeError::Other(message) => {
                    let relative = if path == "." { String::new() } else { path };
                    let error = EcsError::InvalidValue {
                        component: name.to_owned(),
                        field: (!relative.is_empty()).then(|| relative.clone()),
                        message,
                    };
                    source.place(error.to_diagnostic(), &relative)
                }
            })
        }
    }
}

/// Why rebuilding failed.
#[derive(Debug)]
enum MergeError {
    /// A listed field (by index) is not a valid value of its type.
    Ron { field: usize, error: SpannedError },
    /// What the component's own deserializer reported (a current value that no longer fits,
    /// a validation of the whole value).
    Other(String),
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ron { error, .. } => write!(f, "{error}"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for MergeError {}

impl de::Error for MergeError {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::Other(message.to_string())
    }
}

/// The deserializer of the rebuilt component: a map of the listed fields (from RON) and the
/// other current fields (from JSON). `'de` is the lifetime of the RON text.
struct Merge<'m, 'de> {
    current: &'m Map<String, Value>,
    listed: &'m [Listed<'de>],
}

impl<'de> de::Deserializer<'de> for Merge<'_, 'de> {
    type Error = MergeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, MergeError> {
        visitor.visit_map(Fields::new(self.current, self.listed))
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, MergeError> {
        visitor.visit_newtype_struct(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

/// One field of the rebuilt component.
enum Entry<'m, 'a> {
    /// Written in the override (index into the listed fields).
    Listed(usize, &'m Listed<'a>),
    /// Kept from the current value.
    Current(&'m str, &'m Value),
}

/// The fields of the rebuilt component, listed ones first (in written order), then the kept
/// ones (in key order).
struct Fields<'m, 'a> {
    entries: Vec<Entry<'m, 'a>>,
    next: usize,
}

impl<'m, 'a> Fields<'m, 'a> {
    fn new(current: &'m Map<String, Value>, listed: &'m [Listed<'a>]) -> Self {
        let mut entries: Vec<Entry<'m, 'a>> = listed
            .iter()
            .enumerate()
            .map(|(index, field)| Entry::Listed(index, field))
            .collect();
        entries.extend(
            current
                .iter()
                .filter(|(key, _)| !listed.iter().any(|field| &field.name == *key))
                .map(|(key, value)| Entry::Current(key.as_str(), value)),
        );
        Self { entries, next: 0 }
    }
}

impl<'de> MapAccess<'de> for Fields<'_, 'de> {
    type Error = MergeError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, MergeError> {
        let key = match self.entries.get(self.next) {
            None => return Ok(None),
            Some(Entry::Listed(_, field)) => field.name.as_str(),
            Some(Entry::Current(key, _)) => key,
        };
        seed.deserialize(IntoDeserializer::<MergeError>::into_deserializer(key))
            .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, MergeError> {
        let entry = self
            .entries
            .get(self.next)
            .ok_or_else(|| MergeError::Other("a value was read before its key".to_owned()))?;
        self.next += 1;
        match entry {
            Entry::Listed(index, field) => {
                let fail = |error: SpannedError| MergeError::Ron {
                    field: *index,
                    error,
                };
                let mut deserializer =
                    ron::Deserializer::from_str_with_options(field.value.source(), &ron_options())
                        .map_err(fail)?;
                let value = seed
                    .deserialize(&mut deserializer)
                    .map_err(|err| fail(deserializer.span_error(err)))?;
                deserializer
                    .end()
                    .map_err(|err| fail(deserializer.span_error(err)))?;
                Ok(value)
            }
            Entry::Current(_, value) => seed
                .deserialize((*value).clone())
                .map_err(|err| MergeError::Other(err.to_string())),
        }
    }
}
