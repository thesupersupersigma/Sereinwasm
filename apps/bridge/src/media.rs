//! `GET /media?url=<https url>`: the browser's images, fetched by the bridge.
//!
//! The web app builds every URL with desktop's own `media_urls.rs`, so it asks only for Discord
//! CDN/media-proxy URLs and the GIF providers upstream already fetches. This route checks that
//! again (it is not an open proxy), never follows redirects, caps the body size and the number of
//! fetches in flight, and sends no credentials. It sits behind the same Access check as the rest.
//! In fake mode nothing is fetched: every allowed URL gets a generated placeholder image.
use axum::{
	extract::{Query, State},
	http::{HeaderValue, StatusCode, header},
	response::{IntoResponse, Response},
};
use futures_util::StreamExt as _;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

/// Largest body passed through; matches desktop's largest media budget.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_URL: usize = 2048;
const IN_FLIGHT: usize = 16;
const TIMEOUT: Duration = Duration::from_secs(30);
/// Largest attachment saved through `/download`: Discord's largest upload.
pub const MAX_DOWNLOAD: u64 = 500 * 1024 * 1024;
/// Downloads streaming at once; each holds a slot until its body ends.
const DOWNLOADS: usize = 4;
/// A whole download may take this long (500 MB at about 1 MB/s).
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const DISCORD_HOSTS: &[&str] = &[
	"cdn.discordapp.com",
	"media.discordapp.net",
	"images-ext-1.discordapp.net",
	"images-ext-2.discordapp.net",
	// Spotify cover art, which desktop's `media_urls.rs` also builds (`spotify-<id>` keys).
	"i.scdn.co",
];

pub struct Media {
	client: Option<wreq::Client>,
	slots: Semaphore,
	downloads: Arc<Semaphore>,
}

impl Media {
	/// `live == false` (fake mode) never touches the network.
	pub fn new(live: bool) -> Result<Arc<Self>, String> {
		let client = if live {
			Some(
				wreq::Client::builder()
					.timeout(TIMEOUT)
					.redirect(wreq::redirect::Policy::none())
					.build()
					.map_err(|_| "cannot build the media client".to_owned())?,
			)
		} else {
			None
		};
		Ok(Arc::new(Self {
			client,
			slots: Semaphore::new(IN_FLIGHT),
			downloads: Arc::new(Semaphore::new(DOWNLOADS)),
		}))
	}
}

/// The URL if the bridge may fetch it: https on a Discord media host, or a GIF provider URL that
/// upstream's own validators accept. No credentials, ports or fragments.
pub fn allowed(raw: &str) -> Option<url::Url> {
	if raw.len() > MAX_URL || raw.bytes().any(|b| b.is_ascii_control() || b == b'\\') {
		return None;
	}
	let url = url::Url::parse(raw).ok()?;
	if url.scheme() != "https"
		|| !url.username().is_empty()
		|| url.password().is_some()
		|| url.port().is_some()
		|| url.fragment().is_some()
	{
		return None;
	}
	let host = url.host_str()?;
	let provider = model::valid_gif_url(raw)
		|| model::valid_gif_preview(raw)
		|| model::valid_gif_video_source(raw);
	(DISCORD_HOSTS.contains(&host) || provider).then_some(url)
}

#[derive(serde::Deserialize)]
pub struct Params {
	url: String,
}

pub async fn route(State(media): State<Arc<Media>>, Query(params): Query<Params>) -> Response {
	let Some(url) = allowed(&params.url) else {
		return StatusCode::FORBIDDEN.into_response();
	};
	let Some(client) = &media.client else {
		// Animated sources get an animated placeholder, so animation playback is testable.
		if url.path().ends_with(".gif") {
			return image_response(placeholder_gif(), "image/gif");
		}
		return image_response(placeholder_png(url.as_str()), "image/png");
	};
	let Ok(_slot) = media.slots.acquire().await else {
		return StatusCode::SERVICE_UNAVAILABLE.into_response();
	};
	let Ok(response) = client.get(url.as_str()).send().await else {
		return StatusCode::BAD_GATEWAY.into_response();
	};
	if !response.status().is_success() {
		// Pass "not found" through so the UI settles on its fallback art; hide the rest.
		return if response.status().as_u16() == 404 {
			StatusCode::NOT_FOUND
		} else {
			StatusCode::BAD_GATEWAY
		}
		.into_response();
	}
	let content_type = response
		.headers()
		.get(header::CONTENT_TYPE)
		.and_then(|value| value.to_str().ok())
		.map(|value| {
			value
				.split(';')
				.next()
				.unwrap_or("")
				.trim()
				.to_ascii_lowercase()
		})
		.unwrap_or_default();
	// Images, clips (a still is a clip's first frame) and Lottie sticker JSON.
	let media_type = content_type.starts_with("image/")
		|| content_type.starts_with("video/")
		|| content_type == "application/json"
		|| content_type == "application/octet-stream";
	if !media_type {
		return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
	}
	if response
		.content_length()
		.is_some_and(|length| length > MAX_BYTES as u64)
	{
		return StatusCode::PAYLOAD_TOO_LARGE.into_response();
	}
	let mut body = Vec::new();
	let mut stream = response.bytes_stream();
	while let Some(chunk) = stream.next().await {
		let Ok(chunk) = chunk else {
			return StatusCode::BAD_GATEWAY.into_response();
		};
		if body.len() + chunk.len() > MAX_BYTES {
			return StatusCode::PAYLOAD_TOO_LARGE.into_response();
		}
		body.extend_from_slice(&chunk);
	}
	image_response(body, &content_type)
}

#[derive(serde::Deserialize)]
pub struct DownloadParams {
	url: String,
	name: String,
}

/// `GET /download?url=<https url>&name=<file name>`: an attachment or embedded image saved by
/// the browser ("Save as"). Same hosts as `/media`, any file type, streamed (never held in
/// memory), at most `MAX_DOWNLOAD`, always as an attachment the browser saves, never renders.
pub async fn download(
	State(media): State<Arc<Media>>,
	Query(params): Query<DownloadParams>,
) -> Response {
	let Some(url) = allowed(&params.url) else {
		return StatusCode::FORBIDDEN.into_response();
	};
	let name = safe_filename(&params.name);
	let Some(client) = &media.client else {
		return attachment_response(axum::body::Body::from(placeholder_png(url.as_str())), &name);
	};
	let Ok(slot) = media.downloads.clone().try_acquire_owned() else {
		return StatusCode::TOO_MANY_REQUESTS.into_response();
	};
	let Ok(response) = client
		.get(url.as_str())
		.timeout(DOWNLOAD_TIMEOUT)
		.send()
		.await
	else {
		return StatusCode::BAD_GATEWAY.into_response();
	};
	if !response.status().is_success() {
		return if response.status().as_u16() == 404 {
			StatusCode::NOT_FOUND
		} else {
			StatusCode::BAD_GATEWAY
		}
		.into_response();
	}
	if response
		.content_length()
		.is_some_and(|length| length > MAX_DOWNLOAD)
	{
		return StatusCode::PAYLOAD_TOO_LARGE.into_response();
	}
	let length = response.content_length();
	let mut sent = 0u64;
	let body = response.bytes_stream().map(move |chunk| {
		// The slot is released when the body is dropped, finished or not.
		let _slot = &slot;
		let chunk = chunk.map_err(std::io::Error::other)?;
		sent += chunk.len() as u64;
		if sent > MAX_DOWNLOAD {
			return Err(std::io::Error::other("download too large"));
		}
		Ok(chunk)
	});
	let mut response = attachment_response(axum::body::Body::from_stream(body), &name);
	if let Some(length) = length {
		response
			.headers_mut()
			.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
	}
	response
}

/// The last path part of a name, without control characters, at most 200 bytes; never empty.
pub fn safe_filename(name: &str) -> String {
	let base = name.rsplit(['/', '\\']).next().unwrap_or("");
	let mut clean = String::new();
	for c in base.chars().filter(|c| !c.is_control() && *c != '"') {
		if clean.len() + c.len_utf8() > 200 {
			break;
		}
		clean.push(c);
	}
	let clean = clean.trim().trim_start_matches('.').to_owned();
	if clean.is_empty() { "download".into() } else { clean }
}

fn attachment_response(body: axum::body::Body, name: &str) -> Response {
	let mut response = body.into_response();
	let headers = response.headers_mut();
	headers.insert(
		header::CONTENT_TYPE,
		HeaderValue::from_static("application/octet-stream"),
	);
	// RFC 6266: an ASCII fallback plus the exact UTF-8 name.
	let ascii: String = name
		.chars()
		.map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '_' })
		.collect();
	let encoded = url::form_urlencoded::byte_serialize(name.as_bytes())
		.collect::<String>()
		.replace('+', "%20");
	if let Ok(value) = HeaderValue::from_str(&format!(
		"attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}"
	)) {
		headers.insert(header::CONTENT_DISPOSITION, value);
	}
	headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
	headers.insert(
		header::X_CONTENT_TYPE_OPTIONS,
		HeaderValue::from_static("nosniff"),
	);
	headers.insert(
		header::CONTENT_SECURITY_POLICY,
		HeaderValue::from_static("default-src 'none'; sandbox"),
	);
	response
}

fn image_response(body: Vec<u8>, content_type: &str) -> Response {
	let mut response = body.into_response();
	let headers = response.headers_mut();
	if let Ok(value) = HeaderValue::from_str(content_type) {
		headers.insert(header::CONTENT_TYPE, value);
	}
	headers.insert(
		header::CACHE_CONTROL,
		HeaderValue::from_static("private, max-age=86400"),
	);
	headers.insert(
		header::X_CONTENT_TYPE_OPTIONS,
		HeaderValue::from_static("nosniff"),
	);
	headers.insert(
		header::CONTENT_SECURITY_POLICY,
		HeaderValue::from_static("default-src 'none'; sandbox"),
	);
	response
}

/// A 64×64 GIF alternating red and blue every 200 ms (fake mode).
pub fn placeholder_gif() -> Vec<u8> {
	let mut gif = Vec::new();
	{
		let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
		let _ = encoder.set_repeat(image::codecs::gif::Repeat::Infinite);
		for colour in [[220, 40, 40, 255], [40, 80, 220, 255]] {
			let pixels = image::RgbaImage::from_pixel(64, 64, image::Rgba(colour));
			let delay = image::Delay::from_numer_denom_ms(200, 1);
			let _ = encoder.encode_frame(image::Frame::from_parts(pixels, 0, 0, delay));
		}
	}
	gif
}

/// A 64×64 PNG coloured from the URL, so fake-mode avatars differ from one another.
pub fn placeholder_png(seed: &str) -> Vec<u8> {
	const EDGE: u32 = 64;
	let hash = seed.bytes().fold(0x811c_9dc5_u32, |h, b| {
		(h ^ u32::from(b)).wrapping_mul(0x0100_0193)
	});
	let [r, g, b, _] = hash.to_le_bytes();
	let (r, g, b) = (r / 2 + 96, g / 2 + 96, b / 2 + 96);
	let mut raw = Vec::with_capacity(((EDGE * 3 + 1) * EDGE) as usize);
	for y in 0..EDGE {
		raw.push(0);
		for x in 0..EDGE {
			// A lighter disc in the middle makes the placeholder recognisable as a picture.
			let (dx, dy) = (x as i32 - 32, y as i32 - 26);
			let inner = dx * dx + dy * dy < 14 * 14 || (y > 44 && (x as i32 - 32).abs() < 24);
			let lift = if inner { 60 } else { 0 };
			raw.extend([
				r.saturating_add(lift),
				g.saturating_add(lift),
				b.saturating_add(lift),
			]);
		}
	}
	let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
	let mut ihdr = Vec::new();
	ihdr.extend(EDGE.to_be_bytes());
	ihdr.extend(EDGE.to_be_bytes());
	ihdr.extend([8, 2, 0, 0, 0]);
	chunk(&mut png, b"IHDR", &ihdr);
	chunk(&mut png, b"IDAT", &zlib_stored(&raw));
	chunk(&mut png, b"IEND", &[]);
	png
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
	png.extend((data.len() as u32).to_be_bytes());
	let start = png.len();
	png.extend(kind);
	png.extend(data);
	let crc = crc32(&png[start..]);
	png.extend(crc.to_be_bytes());
}

/// zlib with uncompressed deflate blocks: tiny images, no compression library needed.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
	let mut out = vec![0x78, 0x01];
	let blocks: Vec<&[u8]> = data.chunks(65_535).collect();
	for (index, block) in blocks.iter().enumerate() {
		out.push(u8::from(index + 1 == blocks.len()));
		let len = block.len() as u16;
		out.extend(len.to_le_bytes());
		out.extend((!len).to_le_bytes());
		out.extend(*block);
	}
	let (mut a, mut b) = (1u32, 0u32);
	for byte in data {
		a = (a + u32::from(*byte)) % 65_521;
		b = (b + a) % 65_521;
	}
	out.extend(((b << 16) | a).to_be_bytes());
	out
}

fn crc32(data: &[u8]) -> u32 {
	let mut crc = !0u32;
	for byte in data {
		crc ^= u32::from(*byte);
		for _ in 0..8 {
			crc = if crc & 1 == 1 {
				(crc >> 1) ^ 0xEDB8_8320
			} else {
				crc >> 1
			};
		}
	}
	!crc
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_animated_placeholder_is_a_gif() {
		assert!(placeholder_gif().starts_with(b"GIF89a"));
	}

	#[test]
	fn download_names_are_one_plain_file_name() {
		assert_eq!(safe_filename("report.pdf"), "report.pdf");
		assert_eq!(safe_filename("../../etc/passwd"), "passwd");
		assert_eq!(safe_filename("a\\b\"c\n.txt"), "bc.txt");
		assert_eq!(safe_filename(".."), "download");
		assert_eq!(safe_filename(""), "download");
		assert_eq!(safe_filename(&"é".repeat(300)).len(), 200);
	}

	#[test]
	fn only_discord_media_and_known_gif_providers_pass() {
		for ok in [
			"https://cdn.discordapp.com/avatars/1/a.png?size=128",
			"https://media.discordapp.net/attachments/1/2/x.png?format=webp&width=400",
			"https://images-ext-1.discordapp.net/external/abc/https/example.com/x.png",
		] {
			assert!(allowed(ok).is_some(), "{ok}");
		}
		for bad in [
			"http://cdn.discordapp.com/avatars/1/a.png",
			"https://example.com/x.png",
			"https://cdn.discordapp.com.evil.test/x.png",
			"https://user@cdn.discordapp.com/x.png",
			"https://cdn.discordapp.com:8443/x.png",
			"https://cdn.discordapp.com/x.png#frag",
			"https://discord.com/api/v10/users/@me",
			"https://127.0.0.1/x.png",
			"file:///etc/passwd",
			"",
		] {
			assert!(allowed(bad).is_none(), "{bad}");
		}
		let long = format!("https://cdn.discordapp.com/{}", "a".repeat(MAX_URL));
		assert!(allowed(&long).is_none());
	}

	#[test]
	fn placeholder_is_a_valid_png() {
		let png = placeholder_png("https://cdn.discordapp.com/embed/avatars/0.png");
		assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
		// Every chunk's CRC checks out.
		let mut at = 8;
		while at < png.len() {
			let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
			let crc = u32::from_be_bytes(png[at + 8 + len..at + 12 + len].try_into().unwrap());
			assert_eq!(crc32(&png[at + 4..at + 8 + len]), crc);
			at += 12 + len;
		}
		assert_eq!(at, png.len());
		assert_ne!(png, placeholder_png("other"));
	}
}
