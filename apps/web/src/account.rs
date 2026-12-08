//! Per-account data desktop keeps in its local SQLite store (`local_store`, native only), kept in
//! the browser's `localStorage` instead: channel preferences (favourites, pins, collapsed
//! categories, last channel per server) and the GIF favourites fallback. Keys carry the account
//! id, so accounts stay isolated as on desktop. Same bounds as desktop's store.
use model::{ChannelPreferences, Gif, Id};

const CHANNELS: &str = "swasm.channels.v1.";
const GIFS: &str = "swasm.gifs.v1.";

pub fn channels_key(account: Id) -> String {
	format!("{CHANNELS}{}", account.0)
}

pub fn gifs_key(account: Id) -> String {
	format!("{GIFS}{}", account.0)
}

/// A saved value desktop's store would also accept; anything else is ignored.
pub fn parse_channel_preferences(json: &str) -> Option<ChannelPreferences> {
	if json.len() > ChannelPreferences::MAX_JSON_BYTES {
		return None;
	}
	serde_json::from_str::<ChannelPreferences>(json)
		.ok()
		.filter(ChannelPreferences::is_valid)
}

pub fn encode_channel_preferences(value: &ChannelPreferences) -> Option<String> {
	let json = serde_json::to_string(value).ok()?;
	(value.is_valid() && json.len() <= ChannelPreferences::MAX_JSON_BYTES).then_some(json)
}

pub fn parse_gifs(json: &str) -> Option<Vec<Gif>> {
	serde_json::from_str::<Vec<Gif>>(json)
		.ok()
		.filter(|gifs| gifs.len() <= model::MAX_GIF_FAVORITES && gifs.iter().all(Gif::valid))
}

pub fn encode_gifs(gifs: &[Gif]) -> Option<String> {
	(gifs.len() <= model::MAX_GIF_FAVORITES && gifs.iter().all(Gif::valid))
		.then(|| serde_json::to_string(gifs).ok())
		.flatten()
}

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
pub use browser::Account;

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
mod browser {
	use super::*;

	/// Restores once per session snapshot and account, saves whenever the UI marks a change.
	#[derive(Default)]
	pub struct Account {
		restored: Option<(u64, Id)>,
	}

	impl Account {
		pub fn update(
			&mut self,
			snapshot: u64,
			messaging: &mut ui::MessagingUi,
			state: &mut client_core::State,
		) {
			let Some(account) = state.user.as_ref().map(|user| user.id) else {
				return;
			};
			if self.restored.is_some_and(|(_, id)| id != account) {
				// Another account's preferences never leak into this one.
				messaging.channel_preferences = ChannelPreferences::default();
				messaging.channel_preferences_loaded = false;
				messaging.channel_preferences_changed = false;
			}
			if self.restored != Some((snapshot, account)) {
				self.restored = Some((snapshot, account));
				if !messaging.channel_preferences_loaded {
					let saved = read(&channels_key(account))
						.and_then(|json| parse_channel_preferences(&json))
						.unwrap_or_default();
					messaging.restore_channel_preferences(saved);
				}
				// A fresh `State` per snapshot: its Discord sync merges with this fallback.
				if let Some(gifs) = read(&gifs_key(account)).and_then(|json| parse_gifs(&json)) {
					state.restore_gif_favorites(gifs);
				}
			}
			if std::mem::take(&mut messaging.channel_preferences_changed) {
				messaging.channel_preferences_status =
					match encode_channel_preferences(&messaging.channel_preferences) {
						Some(json) if write(&channels_key(account), &json) => "",
						_ => "Could not save channel preferences.",
					};
			}
			if std::mem::take(&mut state.gifs.favorites_changed)
				&& let Some(json) = encode_gifs(&state.gifs.favorites)
			{
				write(&gifs_key(account), &json);
			}
		}
	}

	fn storage() -> Option<web_sys::Storage> {
		web_sys::window()?.local_storage().ok().flatten()
	}

	fn read(key: &str) -> Option<String> {
		storage()?.get_item(key).ok().flatten()
	}

	/// Storage can be full or blocked (private windows); the value still holds for this page.
	fn write(key: &str, value: &str) -> bool {
		storage().is_some_and(|storage| storage.set_item(key, value).is_ok())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn gif(id: &str) -> Gif {
		Gif {
			id: id.into(),
			title: "synthetic".into(),
			url: "https://tenor.com/view/synthetic".into(),
			preview: "https://media.tenor.com/synthetic.gif".into(),
			width: 64,
			height: 48,
		}
	}

	#[test]
	fn channel_preferences_round_trip_and_reject_damage() {
		let mut value = ChannelPreferences::default();
		value.favorites.push(Id(20));
		value.pinned.push(Id(22));
		value.last_channels.push((Id(1), Id(21)));
		let json = encode_channel_preferences(&value).unwrap();
		assert_eq!(parse_channel_preferences(&json), Some(value));
		assert_eq!(parse_channel_preferences("not json"), None);
		let too_many = format!(r#"{{"favorites":{:?}}}"#, (1..=300u64).collect::<Vec<_>>());
		assert_eq!(parse_channel_preferences(&too_many), None);
	}

	#[test]
	fn gifs_round_trip_and_reject_invalid() {
		let gifs = vec![gif("a"), gif("b")];
		assert!(gifs.iter().all(Gif::valid), "fixture must be valid");
		let json = encode_gifs(&gifs).unwrap();
		assert_eq!(parse_gifs(&json), Some(gifs));
		assert_eq!(parse_gifs("{}"), None);
		let mut bad = gif("c");
		bad.url = "javascript:alert(1)".into();
		assert_eq!(parse_gifs(&serde_json::to_string(&vec![bad]).unwrap()), None);
	}

	#[test]
	fn keys_are_per_account() {
		assert_ne!(channels_key(Id(1)), channels_key(Id(2)));
		assert_ne!(gifs_key(Id(1)), channels_key(Id(1)));
	}
}
