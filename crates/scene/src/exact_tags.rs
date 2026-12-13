//! Preserve numeric Rust field types while forwarding canonical JSON serialization.

use serde::{Serialize, Serializer, ser};
use std::{
    cell::RefCell,
    io::{self, Write},
    rc::Rc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum NumberKind {
    Integer,
    F32,
    F64,
}

struct TagState {
    kinds: Vec<NumberKind>,
    used: usize,
    limit: usize,
}
type Tags = Rc<RefCell<TagState>>;

fn record<E: ser::Error>(tags: &Tags, kind: NumberKind, count: usize) -> Result<(), E> {
    let mut state = tags
        .try_borrow_mut()
        .map_err(|_| E::custom("numeric type tracker busy"))?;
    let needed = state
        .kinds
        .len()
        .checked_add(count)
        .ok_or_else(|| E::custom("numeric type count overflow"))?;
    if needed > state.kinds.capacity() {
        let old = state.kinds.capacity();
        let available = state
            .limit
            .checked_sub(state.used - old)
            .ok_or_else(|| E::custom("numeric type budget overflow"))?;
        if needed > available {
            return Err(E::custom("numeric type count exceeds work budget"));
        }
        let target = needed.max(old.saturating_mul(2)).min(available);
        let additional = target - state.kinds.len();
        state
            .kinds
            .try_reserve_exact(additional)
            .map_err(|_| E::custom("numeric type allocation failed"))?;
        let new = state.kinds.capacity();
        if new > available {
            return Err(E::custom("numeric type capacity exceeds work budget"));
        }
        state.used = state.used - old + new;
    }
    state.kinds.extend(std::iter::repeat_n(kind, count));
    Ok(())
}

struct Tracked<'a, T: ?Sized> {
    value: &'a T,
    tags: Tags,
}

impl<T: Serialize + ?Sized> Serialize for Tracked<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.value.serialize(Tagger {
            inner: serializer,
            tags: self.tags.clone(),
        })
    }
}

struct Tagger<S> {
    inner: S,
    tags: Tags,
}

struct Compound<C> {
    inner: C,
    tags: Tags,
}

macro_rules! scalar {
    ($method:ident, $ty:ty) => {
        fn $method(self, value: $ty) -> Result<Self::Ok, Self::Error> {
            self.inner.$method(value)
        }
    };
}
macro_rules! number {
    ($method:ident, $ty:ty, $kind:expr) => {
        fn $method(self, value: $ty) -> Result<Self::Ok, Self::Error> {
            record::<Self::Error>(&self.tags, $kind, 1)?;
            self.inner.$method(value)
        }
    };
}

impl<S: Serializer> Serializer for Tagger<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Compound<S::SerializeSeq>;
    type SerializeTuple = Compound<S::SerializeTuple>;
    type SerializeTupleStruct = Compound<S::SerializeTupleStruct>;
    type SerializeTupleVariant = Compound<S::SerializeTupleVariant>;
    type SerializeMap = Compound<S::SerializeMap>;
    type SerializeStruct = Compound<S::SerializeStruct>;
    type SerializeStructVariant = Compound<S::SerializeStructVariant>;

    scalar!(serialize_bool, bool);
    number!(serialize_i8, i8, NumberKind::Integer);
    number!(serialize_i16, i16, NumberKind::Integer);
    number!(serialize_i32, i32, NumberKind::Integer);
    number!(serialize_i64, i64, NumberKind::Integer);
    number!(serialize_i128, i128, NumberKind::Integer);
    number!(serialize_u8, u8, NumberKind::Integer);
    number!(serialize_u16, u16, NumberKind::Integer);
    number!(serialize_u32, u32, NumberKind::Integer);
    number!(serialize_u64, u64, NumberKind::Integer);
    number!(serialize_u128, u128, NumberKind::Integer);
    number!(serialize_f32, f32, NumberKind::F32);
    number!(serialize_f64, f64, NumberKind::F64);
    scalar!(serialize_char, char);
    scalar!(serialize_str, &str);
    fn serialize_bytes(self, value: &[u8]) -> Result<Self::Ok, Self::Error> {
        // JSON encodes a byte slice as an array of integer values.
        record::<Self::Error>(&self.tags, NumberKind::Integer, value.len())?;
        self.inner.serialize_bytes(value)
    }
    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_none()
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_some(&Tracked {
            value,
            tags: self.tags,
        })
    }
    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit()
    }
    fn serialize_unit_struct(self, name: &'static str) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit_struct(name)
    }
    fn serialize_unit_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit_variant(name, index, variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_newtype_struct(
            name,
            &Tracked {
                value,
                tags: self.tags,
            },
        )
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_newtype_variant(
            name,
            index,
            variant,
            &Tracked {
                value,
                tags: self.tags,
            },
        )
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Ok(Compound {
            inner: self.inner.serialize_seq(len)?,
            tags: self.tags,
        })
    }
    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Ok(Compound {
            inner: self.inner.serialize_tuple(len)?,
            tags: self.tags,
        })
    }
    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Ok(Compound {
            inner: self.inner.serialize_tuple_struct(name, len)?,
            tags: self.tags,
        })
    }
    fn serialize_tuple_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Ok(Compound {
            inner: self
                .inner
                .serialize_tuple_variant(name, index, variant, len)?,
            tags: self.tags,
        })
    }
    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(Compound {
            inner: self.inner.serialize_map(len)?,
            tags: self.tags,
        })
    }
    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Ok(Compound {
            inner: self.inner.serialize_struct(name, len)?,
            tags: self.tags,
        })
    }
    fn serialize_struct_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Ok(Compound {
            inner: self
                .inner
                .serialize_struct_variant(name, index, variant, len)?,
            tags: self.tags,
        })
    }
    fn collect_str<T: ?Sized + std::fmt::Display>(
        self,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.inner.collect_str(value)
    }
    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
}

macro_rules! sequence {
    ($trait:ident,$method:ident) => {
        impl<C: ser::$trait> ser::$trait for Compound<C> {
            type Ok = C::Ok;
            type Error = C::Error;
            fn $method<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
                self.inner.$method(&Tracked {
                    value,
                    tags: self.tags.clone(),
                })
            }
            fn end(self) -> Result<Self::Ok, Self::Error> {
                self.inner.end()
            }
        }
    };
}
sequence!(SerializeSeq, serialize_element);
sequence!(SerializeTuple, serialize_element);
sequence!(SerializeTupleStruct, serialize_field);
sequence!(SerializeTupleVariant, serialize_field);

impl<C: ser::SerializeMap> ser::SerializeMap for Compound<C> {
    type Ok = C::Ok;
    type Error = C::Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        // JSON object keys are strings even when a source map key is numeric.
        self.inner.serialize_key(key)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.inner.serialize_value(&Tracked {
            value,
            tags: self.tags.clone(),
        })
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}
impl<C: ser::SerializeStruct> ser::SerializeStruct for Compound<C> {
    type Ok = C::Ok;
    type Error = C::Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.inner.serialize_field(
            key,
            &Tracked {
                value,
                tags: self.tags.clone(),
            },
        )
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}
impl<C: ser::SerializeStructVariant> ser::SerializeStructVariant for Compound<C> {
    type Ok = C::Ok;
    type Error = C::Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.inner.serialize_field(
            key,
            &Tracked {
                value,
                tags: self.tags.clone(),
            },
        )
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct BoundedWriter {
    bytes: Vec<u8>,
    budget: Tags,
}
impl Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut budget = self
            .budget
            .try_borrow_mut()
            .map_err(|_| io::Error::other("numeric JSON budget busy"))?;
        let total = self
            .bytes
            .len()
            .checked_add(bytes.len())
            .ok_or_else(|| io::Error::other("numeric JSON size overflow"))?;
        if total > self.bytes.capacity() {
            let old = self.bytes.capacity();
            let available = budget
                .limit
                .checked_sub(budget.used - old)
                .ok_or_else(|| io::Error::other("numeric JSON budget overflow"))?;
            if total > available {
                return Err(io::Error::other("numeric JSON work budget exceeded"));
            }
            let target = total.max(old.saturating_mul(2)).min(available);
            self.bytes
                .try_reserve_exact(target - self.bytes.len())
                .map_err(|_| io::Error::other("numeric JSON allocation failed"))?;
            let new = self.bytes.capacity();
            if new > available {
                return Err(io::Error::other(
                    "numeric JSON capacity exceeds work budget",
                ));
            }
            budget.used = budget.used - old + new;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn encode<T: Serialize>(
    value: &T,
    limit: usize,
) -> Result<(Vec<u8>, Vec<NumberKind>), serde_json::Error> {
    let tags = Rc::new(RefCell::new(TagState {
        kinds: Vec::new(),
        used: 0,
        limit,
    }));
    let mut output = BoundedWriter {
        bytes: Vec::new(),
        budget: tags.clone(),
    };
    serde_json::to_writer(
        &mut output,
        &Tracked {
            value,
            tags: tags.clone(),
        },
    )?;
    let collected = std::mem::take(&mut tags.borrow_mut().kinds);
    Ok((output.bytes, collected))
}

// Validate the final serialized scene without allocating another canonical copy.
struct ComparingWriter<'a> {
    expected: &'a [u8],
    position: usize,
    equal: bool,
}
impl Write for ComparingWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let end = self
            .position
            .checked_add(bytes.len())
            .ok_or_else(|| io::Error::other("numeric JSON comparison overflow"))?;
        if end > self.expected.len() {
            return Err(io::Error::other(
                "numeric JSON comparison exceeds expected bytes",
            ));
        }
        self.equal &= self.expected[self.position..end] == *bytes;
        self.position = end;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn matches<T: Serialize>(value: &T, expected: &[u8]) -> Result<bool, serde_json::Error> {
    let mut output = ComparingWriter {
        expected,
        position: 0,
        equal: true,
    };
    serde_json::to_writer(&mut output, value)?;
    Ok(output.equal && output.position == expected.len())
}
