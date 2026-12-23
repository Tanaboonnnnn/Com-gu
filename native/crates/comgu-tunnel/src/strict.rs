use std::{collections::BTreeMap, fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};

/// Conservative map-entry bound shared by every strict JSON observation.
pub(crate) const MAX_MAP_ENTRIES: usize = 256;

/// Serde's common map types would otherwise silently overwrite prior keys.
/// This applies the limit and checks uniqueness after JSON string decoding.
pub(crate) struct UniqueMap<T>(pub(crate) BTreeMap<String, T>);

impl<T> Default for UniqueMap<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for UniqueMap<T> {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct MapVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapVisitor<T> {
            type Value = UniqueMap<T>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("an object with unique keys within budget")
            }

            fn visit_map<M: MapAccess<'de>>(
                self,
                mut incoming: M,
            ) -> Result<Self::Value, M::Error> {
                let mut values = BTreeMap::new();
                while let Some(key) = incoming.next_key::<String>()? {
                    if values.len() >= MAX_MAP_ENTRIES || values.contains_key(&key) {
                        return Err(M::Error::custom("ambiguous or oversized map"));
                    }
                    values.insert(key, incoming.next_value()?);
                }
                Ok(UniqueMap(values))
            }
        }
        decoder.deserialize_map(MapVisitor(PhantomData))
    }
}

/// Serde struct derives can accept positional sequences. Require a JSON
/// object at every structural boundary before invoking derived validation.
#[derive(Default)]
pub(crate) struct Object<T>(pub(crate) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a strict configuration object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        decoder.deserialize_map(ObjectVisitor(PhantomData))
    }
}
