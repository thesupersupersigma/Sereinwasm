//! `swasm-randomize <dist> [<map dir>]`: run after `trunk build` (brainstorm 1.7, Phase 6).
//!
//! Gives one build its own names, so pages and paths differ between deploys:
//! - the `<canvas>` id (the app finds the page's only canvas, so nothing else needs it);
//! - the `.js` glue, `.wasm` and favicon file names, rewriting every reference to them;
//! - the WebSocket path (`/ws/<random>`), written into the page (`<meta name="swasm-ws">`) and into
//!   `dist/swasm-build.json`, which the bridge reads at startup;
//! - a neutral `<title>` ("swasm").
//!
//! Seeded from `SWASM_BUILD_SEED`; a random seed when it is unset or empty. The same seed and
//! input give the same names. The old → new names go to `<map dir>/build-map-<seed>.json`
//! (default `ignored/`), which is for debugging and must never be shipped.
use std::{
	collections::BTreeMap,
	fs,
	path::{Path, PathBuf},
};

fn main() {
	let mut args = std::env::args().skip(1);
	let (Some(dist), map_dir) = (args.next(), args.next()) else {
		eprintln!("usage: swasm-randomize <dist> [<map dir>]");
		std::process::exit(2);
	};
	let seed = std::env::var("SWASM_BUILD_SEED")
		.ok()
		.filter(|seed| !seed.trim().is_empty())
		.unwrap_or_else(random_seed);
	let map_dir = PathBuf::from(map_dir.unwrap_or_else(|| "ignored".into()));
	match randomize(Path::new(&dist), &seed) {
		Ok(map) => {
			let _ = fs::create_dir_all(&map_dir);
			let path = map_dir.join(format!("build-map-{}.json", file_safe(&seed)));
			let json = serde_json::to_string_pretty(&map).expect("a map of strings");
			if let Err(error) = fs::write(&path, json) {
				eprintln!("warning: could not write {}: {error}", path.display());
			}
			println!("randomized {dist} (map: {})", path.display());
		}
		Err(error) => {
			eprintln!("swasm-randomize: {error}");
			std::process::exit(1);
		}
	}
}

/// Renames one trunk `dist/` in place and returns the name map.
pub fn randomize(dist: &Path, seed: &str) -> Result<BTreeMap<String, String>, String> {
	let mut names = Names::new(seed);
	let index_path = dist.join("index.html");
	let mut index = fs::read_to_string(&index_path)
		.map_err(|error| format!("cannot read {}: {error}", index_path.display()))?;
	let js = only_file(dist, "js")?;
	let wasm = only_file(dist, "wasm")?;
	let icon = only_file(dist, "png").ok();
	let mut map = BTreeMap::new();

	// File names: the glue names the wasm too (its default `new URL(...)` fallback).
	let new_js = format!("{}.js", names.word(12));
	let new_wasm = format!("{}.wasm", names.word(12));
	let mut glue = fs::read_to_string(dist.join(&js))
		.map_err(|error| format!("cannot read {js}: {error}"))?;
	glue = glue.replace(&wasm, &new_wasm);
	// wasm-bindgen's default name for the module, used when no path is passed.
	if let Some(stem) = wasm.strip_suffix(".wasm") {
		let plain = stem.rsplit_once('-').map_or(stem.to_owned(), |(name, rest)| {
			format!("{name}{}", &rest[rest.find('_').unwrap_or(rest.len())..])
		});
		glue = glue.replace(&format!("{plain}.wasm"), &new_wasm);
	}
	fs::write(dist.join(&new_js), glue).map_err(|error| error.to_string())?;
	fs::rename(dist.join(&wasm), dist.join(&new_wasm)).map_err(|error| error.to_string())?;
	if new_js != js {
		fs::remove_file(dist.join(&js)).map_err(|error| error.to_string())?;
	}
	index = index.replace(&js, &new_js).replace(&wasm, &new_wasm);
	map.insert(js, new_js);
	map.insert(wasm, new_wasm);
	if let Some(icon) = icon {
		let new_icon = format!("{}.png", names.word(12));
		fs::rename(dist.join(&icon), dist.join(&new_icon)).map_err(|error| error.to_string())?;
		index = index.replace(&icon, &new_icon);
		map.insert(icon, new_icon);
	}

	// Canvas id, in the element and the page's style.
	let canvas = attribute_after(&index, "<canvas", "id")
		.ok_or("index.html has no <canvas id=...>")?;
	let new_canvas = names.word(10);
	index = index
		.replace(&format!("id=\"{canvas}\""), &format!("id=\"{new_canvas}\""))
		.replace(&format!("#{canvas}"), &format!("#{new_canvas}"));
	map.insert(format!("#{canvas}"), format!("#{new_canvas}"));

	// WebSocket path.
	let ws = attribute_after(&index, "<meta name=\"swasm-ws\"", "content")
		.ok_or("index.html has no <meta name=\"swasm-ws\" content=...>")?;
	// The bridge accepts `/ws/<letters and digits>` (apps/bridge/src/server.rs).
	let new_ws = format!("/ws/{}", names.word(24));
	index = index.replace(
		&format!("<meta name=\"swasm-ws\" content=\"{ws}\""),
		&format!("<meta name=\"swasm-ws\" content=\"{new_ws}\""),
	);
	map.insert(ws, new_ws.clone());

	// The glue's bytes changed; every integrity hash is recomputed from the files as they are now.
	index = refresh_integrity(&index, dist)?;

	// Neutral title.
	if let (Some(start), Some(end)) = (index.find("<title>"), index.find("</title>")) {
		index.replace_range(start + "<title>".len()..end, "swasm");
	}
	fs::write(&index_path, &index).map_err(|error| error.to_string())?;

	let build_id = names.word(16);
	let info = serde_json::json!({ "ws_path": new_ws, "build_id": build_id });
	fs::write(dist.join("swasm-build.json"), info.to_string()).map_err(|error| error.to_string())?;
	map.insert("build_id".into(), build_id);
	map.insert("seed".into(), seed.into());
	Ok(map)
}

/// Recomputes each `integrity="sha384-..."` from the file its tag's `href` names in `dist`.
fn refresh_integrity(index: &str, dist: &Path) -> Result<String, String> {
	use base64::Engine as _;
	use sha2::Digest as _;
	let mut out = String::with_capacity(index.len());
	let mut rest = index;
	while let Some(at) = rest.find("integrity=\"") {
		let tag_start = rest[..at].rfind('<').ok_or("integrity outside a tag")?;
		let tag_end = at + rest[at..].find('>').ok_or("unclosed tag")?;
		let tag = &rest[tag_start..=tag_end];
		let value_start = at + "integrity=\"".len();
		let value_end = value_start + rest[value_start..].find('"').ok_or("unclosed integrity")?;
		let href = attribute_after(tag, "<", "href").ok_or("integrity without href")?;
		let file = dist.join(href.trim_start_matches('/'));
		let bytes = fs::read(&file).map_err(|error| format!("cannot read {}: {error}", file.display()))?;
		let digest = base64::engine::general_purpose::STANDARD.encode(sha2::Sha384::digest(&bytes));
		out.push_str(&rest[..value_start]);
		out.push_str(&format!("sha384-{digest}"));
		rest = &rest[value_end..];
	}
	out.push_str(rest);
	Ok(out)
}

/// The one file in `dir` (not below it) with this extension.
fn only_file(dir: &Path, extension: &str) -> Result<String, String> {
	let mut found = Vec::new();
	for entry in fs::read_dir(dir).map_err(|error| format!("cannot read {}: {error}", dir.display()))? {
		let entry = entry.map_err(|error| error.to_string())?;
		let path = entry.path();
		if path.is_file() && path.extension().is_some_and(|ext| ext == extension) {
			found.push(entry.file_name().to_string_lossy().into_owned());
		}
	}
	match found.as_slice() {
		[one] => Ok(one.clone()),
		[] => Err(format!("no .{extension} file in {}", dir.display())),
		_ => Err(format!("more than one .{extension} file in {}: {found:?}", dir.display())),
	}
}

/// The value of `name="..."` in the first tag that starts with `tag`.
fn attribute_after(html: &str, tag: &str, name: &str) -> Option<String> {
	let start = html.find(tag)?;
	let end = start + html[start..].find('>')?;
	let element = &html[start..end];
	let key = format!("{name}=\"");
	let value_start = element.find(&key)? + key.len();
	let value_end = value_start + element[value_start..].find('"')?;
	Some(element[value_start..value_end].to_owned())
}

/// Deterministic names from the seed (splitmix64 over an FNV-1a hash of the seed).
struct Names(u64);

impl Names {
	fn new(seed: &str) -> Self {
		Self(seed.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
			(hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
		}))
	}

	fn next(&mut self) -> u64 {
		self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut z = self.0;
		z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		z ^ (z >> 31)
	}

	/// Lowercase letters and digits, starting with a letter (valid as a CSS id).
	fn word(&mut self, len: usize) -> String {
		const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
		const ALL: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
		(0..len)
			.map(|i| {
				let set = if i == 0 { LETTERS } else { ALL };
				set[(self.next() % set.len() as u64) as usize] as char
			})
			.collect()
	}
}

fn random_seed() -> String {
	use std::hash::{BuildHasher as _, Hasher as _};
	// A randomly keyed hasher per process, mixed with the time: enough for unguessable names.
	let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
	hasher.write_u128(
		std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map_or(0, |time| time.as_nanos()),
	);
	format!("{:016x}", hasher.finish())
}

fn file_safe(seed: &str) -> String {
	seed.chars()
		.map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
		.take(64)
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	const INDEX: &str = r#"<!DOCTYPE html><html><head><title>old</title>
<meta name="swasm-ws" content="/ws" />
<link rel="modulepreload" href="/web-111.js" integrity="sha384-x" crossorigin="anonymous"><link rel="preload" href="/web-222_bg.wasm" as="fetch" type="application/wasm">
<link rel="icon" href="/favicon-333.png">
<style>#swasm_canvas { width: 100%; }</style>
<script type="module">import init, * as bindings from '/web-111.js'; await init({ module_or_path: '/web-222_bg.wasm' });</script>
</head><body><canvas id="swasm_canvas"></canvas></body></html>"#;

	fn fixture(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("swasm-randomize-{name}-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).unwrap();
		fs::write(dir.join("index.html"), INDEX).unwrap();
		fs::write(dir.join("web-111.js"), "fetch(new URL('web_bg.wasm', import.meta.url))").unwrap();
		fs::write(dir.join("web-222_bg.wasm"), b"\0asm").unwrap();
		fs::write(dir.join("favicon-333.png"), b"png").unwrap();
		dir
	}

	fn files(dir: &Path) -> Vec<String> {
		let mut names: Vec<_> = fs::read_dir(dir)
			.unwrap()
			.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
			.collect();
		names.sort();
		names
	}

	#[test]
	fn renames_everything_and_keeps_references_consistent() {
		let dir = fixture("refs");
		let map = randomize(&dir, "one").unwrap();
		let index = fs::read_to_string(dir.join("index.html")).unwrap();
		for old in ["web-111.js", "web-222_bg.wasm", "favicon-333.png", "swasm_canvas", "\"/ws\""] {
			assert!(!index.contains(old), "{old} left in index.html");
		}
		let (js, wasm) = (&map["web-111.js"], &map["web-222_bg.wasm"]);
		assert!(index.contains(&format!("'/{js}'")) && index.contains(&format!("'/{wasm}'")));
		assert!(index.contains("<title>swasm</title>"));
		let canvas = map["#swasm_canvas"].trim_start_matches('#');
		assert!(index.contains(&format!("<canvas id=\"{canvas}\">")));
		assert!(index.contains(&format!("#{canvas} {{")));
		let glue = fs::read_to_string(dir.join(js)).unwrap();
		assert!(glue.contains(wasm.as_str()) && !glue.contains("web_bg.wasm"));
		let info: serde_json::Value =
			serde_json::from_slice(&fs::read(dir.join("swasm-build.json")).unwrap()).unwrap();
		assert_eq!(info["ws_path"], map["/ws"].as_str());
		assert!(index.contains(&format!("content=\"{}\"", map["/ws"])));
		assert_eq!(files(&dir).len(), 5, "{:?}", files(&dir));
		use base64::Engine as _;
		use sha2::Digest as _;
		let digest = base64::engine::general_purpose::STANDARD
			.encode(sha2::Sha384::digest(fs::read(dir.join(js)).unwrap()));
		assert!(index.contains(&format!("integrity=\"sha384-{digest}\"")), "{index}");
	}

	#[test]
	fn seeds_decide_the_names() {
		let (a, b, c) = (fixture("a"), fixture("b"), fixture("c"));
		let (one, again, two) = (
			randomize(&a, "seed-1").unwrap(),
			randomize(&b, "seed-1").unwrap(),
			randomize(&c, "seed-2").unwrap(),
		);
		assert_eq!(one, again);
		for key in ["web-111.js", "web-222_bg.wasm", "#swasm_canvas", "/ws", "build_id"] {
			assert_ne!(one[key], two[key], "{key}");
		}
	}

	#[test]
	fn a_randomized_build_can_be_randomized_again() {
		let dir = fixture("twice");
		randomize(&dir, "first").unwrap();
		randomize(&dir, "second").unwrap();
		let index = fs::read_to_string(dir.join("index.html")).unwrap();
		let info: serde_json::Value =
			serde_json::from_slice(&fs::read(dir.join("swasm-build.json")).unwrap()).unwrap();
		let ws = info["ws_path"].as_str().unwrap();
		assert!(index.contains(&format!("content=\"{ws}\"")));
		assert_eq!(files(&dir).len(), 5);
	}
}
