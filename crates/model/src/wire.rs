//! Serde helpers for the Sereinwasm bridge wire format (`serde` feature only).
//!
//! The bridge and the browser run the same code, so these encodings only need to round-trip
//! between two copies of this crate; they are not Discord's JSON shapes.

/// `Patch` keeps absent, null and value apart, including `Value(None)` of an optional value.
pub mod patch {
	use crate::Patch;
	use serde::{Deserialize, Deserializer, Serialize, Serializer};

	#[derive(Serialize)]
	enum Ref<'a, T> {
		Absent,
		Null,
		Value(&'a T),
	}
	#[derive(Deserialize)]
	enum Owned<T> {
		Absent,
		Null,
		Value(T),
	}

	pub fn serialize<T: Serialize, S: Serializer>(
		patch: &Patch<T>,
		s: S,
	) -> Result<S::Ok, S::Error> {
		match patch {
			Patch::Absent => Ref::<T>::Absent,
			Patch::Null => Ref::Null,
			Patch::Value(value) => Ref::Value(value),
		}
		.serialize(s)
	}

	pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
		d: D,
	) -> Result<Patch<T>, D::Error> {
		Ok(match Owned::deserialize(d)? {
			Owned::Absent => Patch::Absent,
			Owned::Null => Patch::Null,
			Owned::Value(value) => Patch::Value(value),
		})
	}
}

/// A zeroizing secret string (a webhook URL handed to the clipboard, for example).
pub mod zeroizing_string {
	use serde::{Deserialize, Deserializer, Serializer};
	use zeroize::Zeroizing;

	pub fn serialize<S: Serializer>(value: &Zeroizing<String>, s: S) -> Result<S::Ok, S::Error> {
		s.serialize_str(value)
	}

	pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Zeroizing<String>, D::Error> {
		String::deserialize(d).map(Zeroizing::new)
	}
}

/// A serde mirror of `Patch`, for patches nested in tuples where `with` cannot reach.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PatchWire<T> {
	Absent,
	Null,
	Value(T),
}
impl<T> From<crate::Patch<T>> for PatchWire<T> {
	fn from(patch: crate::Patch<T>) -> Self {
		match patch {
			crate::Patch::Absent => Self::Absent,
			crate::Patch::Null => Self::Null,
			crate::Patch::Value(value) => Self::Value(value),
		}
	}
}
impl<T> From<PatchWire<T>> for crate::Patch<T> {
	fn from(patch: PatchWire<T>) -> Self {
		match patch {
			PatchWire::Absent => Self::Absent,
			PatchWire::Null => Self::Null,
			PatchWire::Value(value) => Self::Value(value),
		}
	}
}

/// `Vec<(Id, Patch<T>)>`.
pub mod patch_pairs {
	use super::PatchWire;
	use crate::{Id, Patch};
	use serde::{Deserialize, Deserializer, Serialize, Serializer};

	pub fn serialize<T: Serialize + Clone, S: Serializer>(
		pairs: &[(Id, Patch<T>)],
		s: S,
	) -> Result<S::Ok, S::Error> {
		let wire: Vec<(Id, PatchWire<T>)> = pairs
			.iter()
			.map(|(id, patch)| (*id, patch.clone().into()))
			.collect();
		wire.serialize(s)
	}

	pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
		d: D,
	) -> Result<Vec<(Id, Patch<T>)>, D::Error> {
		let wire: Vec<(Id, PatchWire<T>)> = Vec::deserialize(d)?;
		Ok(wire
			.into_iter()
			.map(|(id, patch)| (id, patch.into()))
			.collect())
	}
}

/// `Vec<(Id, Patch<A>, Patch<B>)>`.
pub mod patch_triples {
	use super::PatchWire;
	use crate::{Id, Patch};
	use serde::{Deserialize, Deserializer, Serialize, Serializer};

	pub fn serialize<A: Serialize + Clone, B: Serialize + Clone, S: Serializer>(
		items: &[(Id, Patch<A>, Patch<B>)],
		s: S,
	) -> Result<S::Ok, S::Error> {
		let wire: Vec<(Id, PatchWire<A>, PatchWire<B>)> = items
			.iter()
			.map(|(id, a, b)| (*id, a.clone().into(), b.clone().into()))
			.collect();
		wire.serialize(s)
	}

	pub fn deserialize<'de, A: Deserialize<'de>, B: Deserialize<'de>, D: Deserializer<'de>>(
		d: D,
	) -> Result<Vec<(Id, Patch<A>, Patch<B>)>, D::Error> {
		let wire: Vec<(Id, PatchWire<A>, PatchWire<B>)> = Vec::deserialize(d)?;
		Ok(wire
			.into_iter()
			.map(|(id, a, b)| (id, a.into(), b.into()))
			.collect())
	}
}

/// A zeroizing optional secret string.
pub mod zeroizing_option_string {
	use serde::{Deserialize, Deserializer, Serialize, Serializer};
	use zeroize::Zeroizing;

	pub fn serialize<S: Serializer>(
		value: &Zeroizing<Option<String>>,
		s: S,
	) -> Result<S::Ok, S::Error> {
		value.as_deref().serialize(s)
	}

	pub fn deserialize<'de, D: Deserializer<'de>>(
		d: D,
	) -> Result<Zeroizing<Option<String>>, D::Error> {
		Option::<String>::deserialize(d).map(Zeroizing::new)
	}
}

/// A monotonic deadline, sent as the milliseconds left until it; the two processes' clocks
/// are unrelated, so only the remaining time can cross.
pub mod instant {
	use serde::{Deserialize, Deserializer, Serialize, Serializer};
	use web_time::{Duration, Instant};

	pub fn serialize<S: Serializer>(value: &Instant, s: S) -> Result<S::Ok, S::Error> {
		let now = Instant::now();
		let left = value.saturating_duration_since(now).as_millis() as i64;
		let past = now.saturating_duration_since(*value).as_millis() as i64;
		(left - past).serialize(s)
	}

	pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Instant, D::Error> {
		let millis = i64::deserialize(d)?;
		let now = Instant::now();
		let offset = Duration::from_millis(millis.unsigned_abs());
		Ok(if millis >= 0 {
			now + offset
		} else {
			now.checked_sub(offset).unwrap_or(now)
		})
	}
}

/// A `&'static str` diagnostic label. Labels are a small fixed set compiled into both
/// processes, so each distinct label is leaked once; past the cap, labels collapse into one.
pub mod static_str {
	use serde::{Deserialize, Deserializer, Serializer};
	use std::{collections::HashSet, sync::Mutex};

	const MAX_LABELS: usize = 512;
	const MAX_LABEL_BYTES: usize = 256;
	static LABELS: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);

	pub fn serialize<S: Serializer>(value: &&'static str, s: S) -> Result<S::Ok, S::Error> {
		s.serialize_str(value)
	}

	pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
		let value = String::deserialize(d)?;
		Ok(intern(value))
	}

	pub(super) fn intern(value: String) -> &'static str {
		const OVERFLOW: &str = "Unrecognized bridge failure";
		if value.len() > MAX_LABEL_BYTES {
			return OVERFLOW;
		}
		let mut labels = LABELS.lock().unwrap_or_else(|poison| poison.into_inner());
		let labels = labels.get_or_insert_with(HashSet::new);
		if let Some(existing) = labels.get(value.as_str()) {
			return existing;
		}
		if labels.len() >= MAX_LABELS {
			return OVERFLOW;
		}
		let leaked: &'static str = Box::leak(value.into_boxed_str());
		labels.insert(leaked);
		leaked
	}
}

/// An optional `&'static str` label; see `static_str`.
pub mod static_str_option {
	use serde::{Deserialize, Deserializer, Serialize, Serializer};

	pub fn serialize<S: Serializer>(value: &Option<&'static str>, s: S) -> Result<S::Ok, S::Error> {
		value.serialize(s)
	}

	pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<&'static str>, D::Error> {
		Option::<String>::deserialize(d).map(|value| value.map(super::static_str::intern))
	}
}
