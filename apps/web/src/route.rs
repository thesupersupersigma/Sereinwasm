//! Browser deep links: `#/channels/<server id or @me>/<channel id>` opens that channel once the
//! session has it, and the hash follows the open channel so a reload or bookmark returns there.
use client_core::State;
use model::Id;

/// The channel a location hash names, in Discord's own URL shape.
pub fn parse(hash: &str) -> Option<Id> {
	let path = hash.strip_prefix('#').unwrap_or(hash);
	let mut parts = path.trim_matches('/').split('/');
	if parts.next()? != "channels" {
		return None;
	}
	let scope = parts.next()?;
	if scope != "@me" && scope.parse::<u64>().is_err() {
		return None;
	}
	let channel = parts.next()?.parse::<u64>().ok().filter(|id| *id != 0)?;
	parts.next().is_none().then_some(Id(channel))
}

/// The hash for the channel the user has open, if any.
pub fn hash_for(state: &State) -> Option<String> {
	let id = state.selected?;
	let channel = state.channel(id)?;
	let scope = channel
		.guild
		.map_or_else(|| "@me".to_owned(), |guild| guild.0.to_string());
	Some(format!("#/channels/{scope}/{}", id.0))
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
	/// The current `location.hash`, `""` when there is none.
	pub fn current() -> String {
		web_sys::window()
			.and_then(|window| window.location().hash().ok())
			.unwrap_or_default()
	}

	/// Rewrites the hash without adding a history entry or reloading.
	pub fn replace(hash: &str) {
		let Some(window) = web_sys::window() else {
			return;
		};
		if window.location().hash().ok().as_deref() == Some(hash) {
			return;
		}
		if let Ok(history) = window.history() {
			let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(hash));
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_guild_and_dm_links() {
		assert_eq!(parse("#/channels/123/456"), Some(Id(456)));
		assert_eq!(parse("#/channels/@me/789/"), Some(Id(789)));
		assert_eq!(parse("/channels/1/2"), Some(Id(2)));
	}

	#[test]
	fn rejects_other_shapes() {
		for hash in [
			"",
			"#",
			"#/channels/123",
			"#/channels/abc/456",
			"#/channels/1/2/3",
			"#/settings/1/2",
			"#/channels/1/0",
			"#/channels/1/-5",
		] {
			assert_eq!(parse(hash), None, "{hash}");
		}
	}
}
