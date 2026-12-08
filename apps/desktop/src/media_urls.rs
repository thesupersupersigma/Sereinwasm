//! Image keys to Discord CDN URLs: pure string work, shared with Sereinwasm's web app.
//! URLs are built, never accepted: even malformed service metadata cannot choose a host or path.
use model::Id;
#[cfg(target_os = "windows")]
use ui::Lane;
use ui::{Motion, Rendition, Size};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Cosmetic {
	Decoration { animated: bool },
	Nameplate,
	AnimatedNameplate,
	Effect,
	EffectStill,
	FrameLayer,
}

impl Cosmetic {
	pub(crate) fn parse(key: &str) -> Option<Self> {
		if let Some(asset) = key.strip_prefix("decoration-") {
			return Some(Self::Decoration {
				animated: asset.starts_with("a_"),
			});
		}
		if key.starts_with("nameplate-anim-") {
			return Some(Self::AnimatedNameplate);
		}
		if key.starts_with("nameplate-") {
			return Some(Self::Nameplate);
		}
		if key.starts_with("effect-still-") {
			return Some(Self::EffectStill);
		}
		if key.starts_with("effect-") {
			return Some(Self::Effect);
		}
		key.starts_with("frame-").then_some(Self::FrameLayer)
	}
	pub(crate) fn animated(self) -> bool {
		matches!(
			self,
			Self::Decoration { animated: true } | Self::AnimatedNameplate | Self::Effect
		)
	}
	pub(crate) fn url(key: &str) -> Option<String> {
		const CDN: &str = "https://cdn.discordapp.com";
		match Self::parse(key)? {
			Self::Decoration { animated } => {
				let asset = key.strip_prefix("decoration-")?;
				model::valid_avatar_hash(asset).then(|| {
					format!(
						"{CDN}/avatar-decoration-presets/{asset}.png?size=240&passthrough={animated}"
					)
				})
			}
			Self::AnimatedNameplate => {
				let sku: Id = key.strip_prefix("nameplate-anim-")?.parse().ok()?;
				(sku.0 != 0).then(|| format!("{CDN}/media/v1/collectibles-shop/{sku}/animated"))
			}
			Self::Nameplate => {
				let asset = key.strip_prefix("nameplate-")?;
				if !model::valid_nameplate_asset(asset) {
					return None;
				}
				let mut url = url::Url::parse(&format!("{CDN}/assets/collectibles")).ok()?;
				url.path_segments_mut()
					.ok()?
					.extend(asset.trim_end_matches('/').split('/'))
					.push("static.png");
				Some(url.into())
			}
			Self::Effect | Self::EffectStill => {
				let value = key
					.strip_prefix("effect-still-")
					.or_else(|| key.strip_prefix("effect-"))?;
				let (tag, hash) = value.split_once('-')?;
				let asset = model::EffectAsset {
					shop: tag == "s",
					hash: hash.to_owned(),
				};
				(matches!(tag, "c" | "s") && asset.valid()).then(|| {
					if asset.shop {
						format!("{CDN}/media/v1/collectibles-shop/{hash}")
					} else {
						format!("{CDN}/assets/content/{hash}")
					}
				})
			}
			Self::FrameLayer => {
				let (sku, layer) = key.strip_prefix("frame-")?.split_once('-')?;
				let sku: Id = sku.parse().ok()?;
				let layer: Id = layer.parse().ok()?;
				(sku.0 != 0 && layer.0 != 0)
					.then(|| format!("{CDN}/media/v1/collectibles-shop/{sku}/{layer}/static"))
			}
		}
	}
}

pub(crate) fn is_direct_gif_url(url: &str) -> bool {
	if model::valid_gif_url(url) && url.split('?').next().is_some_and(|p| p.ends_with(".gif")) {
		return true;
	}
	let Ok(parsed) = url::Url::parse(url) else {
		return false;
	};
	if parsed.scheme() != "https"
		|| !parsed.username().is_empty()
		|| parsed.password().is_some()
		|| parsed.port().is_some()
		|| parsed.fragment().is_some()
	{
		return false;
	}
	let Some(host) = parsed.host_str() else {
		return false;
	};
	if !matches!(host, "cdn.discordapp.com" | "media.discordapp.net") {
		return false;
	}
	let path = parsed.path();
	if !path.ends_with(".gif") {
		return false;
	}
	if path.starts_with("/attachments/") {
		let mut parts = path.trim_start_matches('/').split('/');
		parts.next();
		parts.next().is_some_and(|id| id.parse::<Id>().is_ok())
			&& parts.next().is_some_and(|id| id.parse::<Id>().is_ok())
			&& parts.next().is_some_and(|name| !name.is_empty())
			&& parts.next().is_none()
	} else if path.starts_with("/stickers/") || path.starts_with("/emojis/") {
		let mut parts = path.trim_start_matches('/').split('/');
		parts.next();
		parts
			.next()
			.and_then(|file| file.strip_suffix(".gif"))
			.is_some_and(|id| id.parse::<Id>().is_ok())
			&& parts.next().is_none()
	} else {
		let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
		matches!(parts.as_slice(), ["avatars" | "icons" | "banners", id, hash]
			if id.parse::<Id>().is_ok() && hash.strip_suffix(".gif").is_some_and(model::valid_avatar_hash))
			|| matches!(parts.as_slice(), ["guilds", guild, "users", user, "avatars" | "banners", hash]
				if guild.parse::<Id>().is_ok() && user.parse::<Id>().is_ok()
					&& hash.strip_suffix(".gif").is_some_and(model::valid_avatar_hash))
	}
}

// Build, rather than accept, URLs. Even malformed service metadata cannot choose a host/path.
pub(crate) fn cdn_url(key: &str) -> Option<String> {
	if key.starts_with("media:") {
		return media_urls(&Rendition::parse(key)?).map(|urls| urls.primary);
	}
	if Cosmetic::parse(key).is_some() {
		return Cosmetic::url(key);
	}
	if let Some(value) = key
		.strip_prefix("anim:sticker-")
		.or_else(|| key.strip_prefix("embed:sticker-"))
	{
		let (id, format) = value.split_once('-')?;
		let id: Id = id.parse().ok()?;
		if id.0 == 0 {
			return None;
		}
		return match format {
			"1" | "2" => Some(format!("https://cdn.discordapp.com/stickers/{id}.png")),
			"4" => Some(format!("https://media.discordapp.net/stickers/{id}.gif")),
			"3" if key.starts_with("embed:") => {
				Some(format!("https://cdn.discordapp.com/stickers/{id}.json"))
			}
			_ => None,
		};
	}
	if let Some(value) = key.strip_prefix("role-icon-") {
		let (role, hash) = value.split_once('-')?;
		let role: Id = role.parse().ok()?;
		return (role.0 != 0 && model::valid_avatar_hash(hash))
			.then(|| format!("https://cdn.discordapp.com/role-icons/{role}/{hash}.png?size=128"));
	}
	if let Some(source) = key.strip_prefix("game:") {
		return model::valid_discord_media_url(source)
			.then(|| {
				proxy_url(
					source,
					Size::Exact {
						width: 256,
						height: 256,
					},
					ProxyFormat::LosslessWebp,
				)
			})
			.flatten();
	}
	if let Some(value) = key.strip_prefix("application-icon-") {
		let (application, hash) = value.split_once('-')?;
		let application: Id = application.parse().ok()?;
		return model::valid_avatar_hash(hash).then(|| {
			format!("https://cdn.discordapp.com/app-icons/{application}/{hash}.png?size=128")
		});
	}
	if let Some(value) = key.strip_prefix("group-icon-") {
		let (channel, hash) = value.split_once('-')?;
		let channel: Id = channel.parse().ok()?;
		return model::valid_avatar_hash(hash).then(|| {
			format!("https://cdn.discordapp.com/channel-icons/{channel}/{hash}.png?size=128")
		});
	}
	if let Some(id) = key.strip_prefix("spotify-") {
		return model::ActivityImage::Spotify(id.into())
			.valid()
			.then(|| format!("https://i.scdn.co/image/{id}"));
	}
	// Application icons need an API lookup first; the web app shows fallback art instead.
	#[cfg(not(target_arch = "wasm32"))]
	if let Some(id) = key.strip_prefix("app-icon-") {
		let id: Id = id.parse().ok()?;
		return Some(format!("{}/applications/{id}/rpc", discord_api::api_base()));
	}
	#[cfg(target_arch = "wasm32")]
	if key.starts_with("app-icon-") {
		return None;
	}
	if let Some(value) = key.strip_prefix("activity-") {
		let (application, asset) = value.split_once('-')?;
		let application: Id = application.parse().ok()?;
		let asset: Id = asset.parse().ok()?;
		return Some(format!(
			"https://cdn.discordapp.com/app-assets/{application}/{asset}.png?size=128"
		));
	}
	if let Some(id) = key.strip_prefix("emoji-") {
		let id: Id = id.parse().ok()?;
		return Some(format!(
			"https://cdn.discordapp.com/emojis/{id}.png?size=64"
		));
	}
	// Animated custom emoji; GIF is a documented custom emoji format in the CDN reference.
	if let Some(id) = key.strip_prefix("anim:emoji-") {
		let id: Id = id.parse().ok()?;
		return (id.0 != 0).then(|| format!("https://cdn.discordapp.com/emojis/{id}.gif?size=64"));
	}
	if let Some(value) = key.strip_prefix("banner-") {
		let (id, hash) = value.split_once('-')?;
		let id: Id = id.parse().ok()?;
		let ext = if hash.starts_with("a_") { "gif" } else { "png" };
		return model::valid_avatar_hash(hash)
			.then(|| format!("https://cdn.discordapp.com/banners/{id}/{hash}.{ext}?size=512"));
	}
	if let Some(value) = key.strip_prefix("member-banner-") {
		let (guild, value) = value.split_once('-')?;
		let (user, hash) = value.split_once('-')?;
		let guild: Id = guild.parse().ok()?;
		let user: Id = user.parse().ok()?;
		let ext = if hash.starts_with("a_") { "gif" } else { "png" };
		return model::valid_avatar_hash(hash).then(|| {
			format!(
				"https://cdn.discordapp.com/guilds/{guild}/users/{user}/banners/{hash}.{ext}?size=512"
			)
		});
	}
	if let Some(value) = key.strip_prefix("member-avatar-") {
		let (guild, value) = value.split_once('-')?;
		let (user, hash) = value.split_once('-')?;
		let guild: Id = guild.parse().ok()?;
		let user: Id = user.parse().ok()?;
		let ext = if hash.starts_with("a_") { "gif" } else { "png" };
		return model::valid_avatar_hash(hash).then(|| {
			format!(
				"https://cdn.discordapp.com/guilds/{guild}/users/{user}/avatars/{hash}.{ext}?size=128"
			)
		});
	}
	if let Some(source) = key.strip_prefix("anim:") {
		return (model::valid_gif_preview(source)
			&& (source.ends_with(".gif") || source.ends_with(".webp")))
		.then(|| source.to_owned());
	}
	if let Some(source) = key.strip_prefix("embed:") {
		return embed_url(source, ui::EMBED_EDGE);
	}
	// Provider previews arrive only inside a service GIF result; the address is used verbatim.
	if let Some(source) = key.strip_prefix("gif:") {
		return model::valid_gif_preview(source).then(|| source.to_owned());
	}
	// Catalog artwork arrives as full Discord CDN addresses inside a requested badge catalog.
	if let Some(url) = key.strip_prefix("badge-art:") {
		return model::badges::valid_badge_url(url).then(|| url.to_owned());
	}
	// Profile badge and server-tag artwork names arrive only inside a requested profile.
	if let Some(icon) = key.strip_prefix("badge-") {
		return model::valid_badge_icon(icon)
			.then(|| format!("https://cdn.discordapp.com/badge-icons/{icon}.png?size=64"));
	}
	if let Some(value) = key.strip_prefix("clan-") {
		let (guild, hash) = value.split_once('-')?;
		let guild: Id = guild.parse().ok()?;
		return model::valid_avatar_hash(hash)
			.then(|| format!("https://cdn.discordapp.com/clan-badges/{guild}/{hash}.png?size=64"));
	}
	if let Some(icon) = key.strip_prefix("guild-") {
		let (id, hash) = icon.split_once('-')?;
		let id: Id = id.parse().ok()?;
		return model::valid_avatar_hash(hash)
			.then(|| format!("https://cdn.discordapp.com/icons/{id}/{hash}.png?size=128"));
	}
	if let Some(index) = key.strip_prefix("default-") {
		return (index.len() == 1 && matches!(index.as_bytes()[0], b'0'..=b'5'))
			.then(|| format!("https://cdn.discordapp.com/embed/avatars/{index}.png"));
	}
	let (id, hash) = key.split_once('-')?;
	let id: Id = id.parse().ok()?;
	let digest = hash.strip_prefix("a_").unwrap_or(hash);
	let ext = if hash.starts_with("a_") { "gif" } else { "png" };
	(digest.len() == 32 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
		.then(|| format!("https://cdn.discordapp.com/avatars/{id}/{hash}.{ext}?size=128"))
}

/// Every value is unofficial proxy behavior.
#[derive(Clone, Copy)]
pub(crate) enum ProxyFormat {
	/// Observed in official client URLs, not documented.
	LosslessWebp,
	/// Unverified for attachments.
	AnimatedWebp,
	Gif,
}

impl ProxyFormat {
	pub(crate) fn query(self) -> &'static [(&'static str, &'static str)] {
		match self {
			Self::LosslessWebp => &[("format", "webp"), ("quality", "lossless")],
			Self::AnimatedWebp => &[("format", "webp"), ("animated", "true")],
			Self::Gif => &[("format", "gif")],
		}
	}
}

pub(crate) struct MediaUrls {
	pub(crate) primary: String,
	pub(crate) fallback: Option<String>,
}

pub(crate) fn media_urls(rendition: &Rendition) -> Option<MediaUrls> {
	let source = rendition.source.as_str();
	let size = rendition.size;
	let path = source.split(['?', '#']).next().unwrap_or(source);
	let webp = path
		.rsplit_once('.')
		.is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("webp"));
	let provider = (model::valid_gif_url(source) && path.ends_with(".gif"))
		|| (model::valid_gif_preview(source)
			&& (path.ends_with(".gif") || path.ends_with(".webp")));
	let (primary, fallback) = match rendition.motion {
		Motion::Still
			if path.starts_with("https://cdn.discordapp.com/streams/")
				|| path.starts_with("https://media.discordapp.net/streams/") =>
		{
			(proxy_base(source).map(String::from), None)
		}
		// Discord's media proxy serves a clip too, and its still is the clip's first
		// frame rather than a webp of a video the image pipeline cannot read.
		Motion::Still if path.starts_with("https://images-ext-") && ui::is_motion_video(source) => {
			(motion_video_source(source), None)
		}
		// Provider media cannot go through Discord's proxy; a clip's still is its first frame.
		Motion::Still if proxy_base(source).is_none() => (
			motion_video_source(source).or(provider.then(|| source.to_owned())),
			None,
		),
		Motion::Still => (
			proxy_url(source, size, ProxyFormat::LosslessWebp),
			proxy_base(source).and_then(|mut original| {
				if !original.path().starts_with("/attachments/") {
					return None;
				}
				original.set_host(Some("cdn.discordapp.com")).ok()?;
				Some(original.into())
			}),
		),
		Motion::Animated if let Some(video) = motion_video_source(source) => (Some(video), None),
		Motion::Animated if provider => (Some(source.to_owned()), None),
		Motion::Animated if webp => (
			proxy_url(source, size, ProxyFormat::AnimatedWebp),
			proxy_url(source, size, ProxyFormat::Gif),
		),
		Motion::Animated => (
			proxy_url(source, size, ProxyFormat::Gif),
			direct_gif(source, size),
		),
	};
	#[cfg(target_os = "windows")]
	if rendition.lane == Lane::Viewer
		&& let Some(original) = fallback.clone()
	{
		return Some(MediaUrls {
			primary: original,
			fallback: primary,
		});
	}
	match primary {
		Some(primary) => Some(MediaUrls { primary, fallback }),
		None => fallback.map(|primary| MediaUrls {
			primary,
			fallback: None,
		}),
	}
}

pub(crate) fn motion_video_source(source: &str) -> Option<String> {
	if !ui::is_motion_video(source) {
		return None;
	}
	let url = url::Url::parse(source).ok()?;
	if url.scheme() != "https"
		|| !url.username().is_empty()
		|| url.password().is_some()
		|| url.port().is_some()
	{
		return None;
	}
	let host = url.host_str()?;
	let allowed = model::valid_gif_url(source)
		|| model::valid_gif_video_source(source)
		|| matches!(
			host,
			"cdn.discordapp.com"
				| "media.discordapp.net"
				| "images-ext-1.discordapp.net"
				| "images-ext-2.discordapp.net"
		);
	allowed.then(|| source.to_owned())
}

pub(crate) fn direct_gif(source: &str, size: Size) -> Option<String> {
	let mut url = url::Url::parse(source).ok()?;
	if url.host_str() == Some("media.discordapp.net") {
		url.set_host(Some("cdn.discordapp.com")).ok()?;
	}
	if !url.path().starts_with("/attachments/") {
		let side = size.longest().next_power_of_two().clamp(16, 4096);
		url.query_pairs_mut().append_pair("size", &side.to_string());
	}
	let url = String::from(url);
	is_direct_gif_url(&url).then_some(url)
}

pub(crate) fn proxy_url(source: &str, size: Size, format: ProxyFormat) -> Option<String> {
	let url = proxy_base(source)?;
	Some(match size {
		Size::Exact { width, height } => proxy_query(url, format.query(), width, Some(height)),
		Size::Longest(edge) => proxy_query(url, format.query(), edge.get(), None),
	})
}

pub(crate) fn embed_url(source: &str, edge: u32) -> Option<String> {
	let url = proxy_base(source)?;
	let dimension = |name| {
		url.query_pairs()
			.find(|(key, _)| key == name)
			.and_then(|(_, value)| value.parse::<u32>().ok())
			.filter(|value| *value > 0)
	};
	let format = &[("format", "png")];
	Some(
		match dimension("width")
			.zip(dimension("height"))
			.map(|(width, height)| ui::fit_edge(width, height, edge))
		{
			Some((width, height)) => proxy_query(url, format, width, Some(height)),
			None => proxy_query(url, format, edge, None),
		},
	)
}

pub(crate) fn proxy_query(
	mut url: url::Url,
	format: &[(&str, &str)],
	width: u32,
	height: Option<u32>,
) -> String {
	// Profile CDN assets require `size` for the source resolution; width/height alone
	// can upscale the default thumbnail. proxy_base has already validated this path.
	let profile_asset = matches!(
		url.path().split('/').nth(1),
		Some("avatars" | "banners" | "icons" | "guilds")
	);
	let query: Vec<_> = url
		.query_pairs()
		.filter(|(key, _)| {
			!(profile_asset && key == "size")
				&& !matches!(
					key.as_ref(),
					"format" | "width" | "height" | "quality" | "animated" | "fit"
				)
		})
		.map(|(key, value)| (key.into_owned(), value.into_owned()))
		.collect();
	url.set_query(None);
	{
		let mut pairs = url.query_pairs_mut();
		pairs
			.extend_pairs(query)
			.extend_pairs(format.iter().copied())
			.append_pair("width", &width.to_string());
		if profile_asset {
			let side = width
				.max(height.unwrap_or(width))
				.clamp(16, 4096)
				.next_power_of_two();
			pairs.append_pair("size", &side.to_string());
		}
		if let Some(height) = height {
			pairs.append_pair("height", &height.to_string());
		}
	}
	url.into()
}

pub(crate) fn proxy_base(source: &str) -> Option<url::Url> {
	if source.len() > 2048 || source.bytes().any(|b| b.is_ascii_control() || b == b'\\') {
		return None;
	}
	let mut url = url::Url::parse(source).ok()?;
	if url.scheme() != "https"
		|| !url.username().is_empty()
		|| url.password().is_some()
		|| url.port().is_some()
		|| url.fragment().is_some()
	{
		return None;
	}
	let host = url.host_str()?;
	let path = url.path();
	let valid_path = if path.starts_with("/attachments/") {
		let mut parts = path.trim_start_matches('/').split('/');
		parts.next();
		parts.next()?.parse::<Id>().is_ok()
			&& parts.next()?.parse::<Id>().is_ok()
			&& parts.next().is_some_and(|name| !name.is_empty())
			&& parts.next().is_none()
	} else if path.starts_with("/external/") {
		let mut parts = path.trim_start_matches('/').split('/');
		parts.next();
		let hash = parts.next().is_some_and(|hash| {
			(16..=256).contains(&hash.len())
				&& hash
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
		});
		let mut scheme = parts.next();
		if scheme.is_some_and(|part| {
			part.get(..3)
				.is_some_and(|part| part.eq_ignore_ascii_case("%3f"))
		}) {
			scheme = parts.next();
		}
		hash && matches!(scheme, Some("https" | "http"))
			&& parts.next().is_some_and(|domain| !domain.is_empty())
	} else {
		let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
		matches!(parts.as_slice(), ["avatars" | "icons" | "banners", id, hash]
            if id.parse::<Id>().is_ok() && hash.rsplit_once('.').is_some_and(|(hash, _)| model::valid_avatar_hash(hash)))
			|| matches!(parts.as_slice(), ["guilds", guild, "users", user, "avatars" | "banners", hash]
                if guild.parse::<Id>().is_ok() && user.parse::<Id>().is_ok()
                    && hash.rsplit_once('.').is_some_and(|(hash, _)| model::valid_avatar_hash(hash)))
			|| matches!(parts.as_slice(), ["embed", "avatars", index]
                if matches!(*index, "0.png" | "1.png" | "2.png" | "3.png" | "4.png" | "5.png"))
			|| matches!(parts.as_slice(), ["streams", key, hash]
				if valid_stream_key(key)
					&& hash.strip_suffix(".png").unwrap_or(hash).len() >= 16
					&& hash.strip_suffix(".png").unwrap_or(hash).len() <= 128
					&& hash.strip_suffix(".png").unwrap_or(hash).bytes().all(|byte| byte.is_ascii_hexdigit()))
	};
	if !valid_path
		|| !matches!(
			host,
			"cdn.discordapp.com"
				| "media.discordapp.net"
				| "images-ext-1.discordapp.net"
				| "images-ext-2.discordapp.net"
		) {
		return None;
	}
	if host == "cdn.discordapp.com" && !path.starts_with("/streams/") {
		url.set_host(Some("media.discordapp.net")).ok()?;
	}
	Some(url)
}

/// An audio link's proxied file: only Discord's media proxy (`/external/`) or attachment paths
/// on Discord hosts, never the third-party origin itself.
pub(crate) fn embed_audio_url(source: &str) -> Option<url::Url> {
	proxy_base(source).filter(|url| {
		url.path().starts_with("/external/") || url.path().starts_with("/attachments/")
	})
}

pub(crate) fn valid_stream_key(key: &str) -> bool {
	let mut parts = key.split(':');
	parts.next() == Some("guild")
		&& parts.next().is_some_and(|id| id.parse::<Id>().is_ok())
		&& parts.next().is_some_and(|id| id.parse::<Id>().is_ok())
		&& parts.next().is_some_and(|id| id.parse::<Id>().is_ok())
		&& parts.next().is_none()
}

pub(crate) fn job_urls(key: &str) -> Option<MediaUrls> {
	match Rendition::parse(key) {
		Some(rendition) => media_urls(&rendition),
		None => cdn_url(key).map(|primary| MediaUrls {
			primary,
			fallback: None,
		}),
	}
}
