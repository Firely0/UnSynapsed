//! Account for the expanded JSON tree before allocating its arrays or maps.
//! The byte limit alone says little about a document with many small values.
//! Use the same depth and total allowance as the installed record reader.
use super::store;
use anyhow::Result;
use serde::de::{DeserializeSeed, Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::{cell::Cell, fmt};

// Fixed 64-bit accounting on every target. A share must not depend on
// the reader's pointer width or a particular serde_json memory layout.
pub(super) const VALUE: usize = 32;
pub(super) const KEY: usize = 24;

#[derive(Debug)]
pub(crate) struct TooLarge;

impl fmt::Display for TooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Profile file is too large")
    }
}
impl std::error::Error for TooLarge {}

pub(crate) struct Budget {
    left: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self { left: store::LIMIT }
    }
}

impl Budget {
    pub(crate) fn charge(&mut self, cost: usize) -> Result<()> {
        self.left = self.left.checked_sub(cost).ok_or(TooLarge)?;
        Ok(())
    }

    /// Installed profiles can inherit an entire object from main.json.
    /// Charge the decoded strings and slots again before each owned copy.
    pub(super) fn inherit(&mut self, name: &str, data: &serde_json::Value) -> Result<()> {
        self.charge(KEY + name.len())?;
        self.copy_value(data)
    }

    fn copy_value(&mut self, data: &serde_json::Value) -> Result<()> {
        use serde_json::Value;
        self.charge(VALUE)?;
        match data {
            Value::String(s) => self.charge(s.len())?,
            Value::Array(rows) => {
                for row in rows {
                    self.copy_value(row)?;
                }
            }
            Value::Object(fields) => {
                for (name, value) in fields {
                    self.inherit(name, value)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Count the source text, one value slot per node and one string slot
    /// per key. This is a work budget, independent of allocator overhead.
    pub(crate) fn check(&mut self, data: &[u8]) -> Result<()> {
        self.charge(data.len())?;
        let left = Cell::new(Some(self.left));
        let mut de = serde_json::Deserializer::from_slice(data);
        let result = Walk {
            left: &left,
            depth: 0,
        }
        .deserialize(&mut de);
        self.left = left.get().ok_or(TooLarge)?;
        result?;
        de.end()?;
        Ok(())
    }
}

// serde_json still validates the grammar, escapes and number syntax. No
// second tree or container-sized temporary is needed to count its values.
#[derive(Clone, Copy)]
struct Walk<'a> {
    left: &'a Cell<Option<usize>>,
    depth: u8,
}

impl Walk<'_> {
    fn spend<E: serde::de::Error>(self, bytes: usize) -> Result<(), E> {
        let next = self.left.get().and_then(|n| n.checked_sub(bytes));
        self.left.set(next);
        next.map(|_| ()).ok_or_else(|| E::custom(TooLarge))
    }
}

impl<'de> DeserializeSeed<'de> for Walk<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(mut self, d: D) -> Result<(), D::Error> {
        if self.depth >= 64 {
            self.left.set(None);
            return Err(D::Error::custom(TooLarge));
        }
        self.depth += 1;
        self.spend(VALUE)?;
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Walk<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        while seq.next_element_seed(self)?.is_some() {}
        Ok(())
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        while map.next_key::<IgnoredAny>()?.is_some() {
            self.spend(KEY)?;
            map.next_value_seed(self)?;
        }
        Ok(())
    }

    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
}

#[test]
fn small_documents_share_a_budget_and_are_counted_before_expansion() -> Result<()> {
    let doc = br#"{"key":[1,-2,3.0,true,null,"word"]}"#;
    let cost = doc.len() + 8 * 32 + 24;
    let mut budget = Budget { left: cost * 2 - 1 };
    budget.check(doc)?;
    assert_eq!(budget.left, cost - 1);
    assert!(budget.check(doc).unwrap_err().is::<TooLarge>());
    let mut budget = Budget::default();
    assert!(
        !budget
            .check(br#"{"broken":}"#)
            .unwrap_err()
            .is::<TooLarge>()
    );
    assert!(budget.check(b"[] []").is_err());
    Ok(())
}
