//! Uploads from one browser tab: announced by `UploadBegin`, written to temporary files as
//! `UPLOAD_DATA` frames arrive, then handed to the session as ordinary file sources. Disk, not
//! memory, holds the bytes; every file is deleted when its upload ends or the tab goes away.
use bridge_protocol::{UploadBegin, UploadFile};
use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::atomic::{AtomicU64, Ordering},
};
use tokio::io::AsyncWriteExt as _;

/// Unfinished or unsent uploads one tab may hold at once.
const MAX_PER_TAB: usize = 4;
static NEXT: AtomicU64 = AtomicU64::new(1);

/// A tab's uploads in progress.
pub struct Staging {
	dir: PathBuf,
	uploads: HashMap<u64, Staged>,
}

struct Staged {
	files: Vec<UploadFile>,
	paths: Files,
	total: u64,
	received: u64,
	/// The file being written: its index, handle and bytes written so far.
	writer: Option<(usize, tokio::fs::File, u64)>,
}

/// Received files, ready for the session. Dropping this deletes them.
pub struct Ready {
	pub files: Vec<UploadFile>,
	pub paths: Files,
}

/// Temporary files, each alone in its own directory; both are removed with their owner.
#[derive(Default)]
pub struct Files(pub Vec<PathBuf>);
impl Drop for Files {
	fn drop(&mut self) {
		for path in &self.0 {
			let _ = std::fs::remove_file(path);
			if let Some(dir) = path.parent() {
				let _ = std::fs::remove_dir(dir);
			}
		}
	}
}

/// A browser file name made safe as one path component: no separators, control characters or
/// dot-only names, at most 200 bytes.
pub fn safe_name(name: &str) -> String {
	let mut safe: String = name
		.chars()
		.map(|c| {
			if c.is_control() || matches!(c, '/' | '\\' | ':' | '\0') {
				'_'
			} else {
				c
			}
		})
		.collect();
	while safe.len() > 200 {
		safe.pop();
	}
	if safe.trim_matches('.').trim().is_empty() {
		"file".into()
	} else {
		safe
	}
}

impl Staging {
	pub fn new(dir: &Path) -> Self {
		Self {
			dir: dir.to_owned(),
			uploads: HashMap::new(),
		}
	}

	pub async fn begin(&mut self, begin: UploadBegin) -> Result<(), &'static str> {
		let total = begin.check()?;
		if self.uploads.contains_key(&begin.upload_id) {
			return Err("Upload id already in use");
		}
		if self.uploads.len() >= MAX_PER_TAB {
			return Err("Too many uploads at once; wait for one to finish");
		}
		tokio::fs::create_dir_all(&self.dir)
			.await
			.map_err(|_| "The bridge cannot store uploads")?;
		// Each file gets a directory of the bridge's own naming; inside it, the file keeps a
		// sanitized copy of its browser name, which is the name Discord shows.
		let stem = format!(
			"{}-{}",
			std::process::id(),
			NEXT.fetch_add(1, Ordering::Relaxed)
		);
		let mut paths = Files::default();
		for (index, file) in begin.files.iter().enumerate() {
			let dir = self.dir.join(format!("{stem}-{index}"));
			tokio::fs::create_dir(&dir)
				.await
				.map_err(|_| "The bridge cannot store uploads")?;
			paths.0.push(dir.join(safe_name(&file.name)));
		}
		self.uploads.insert(
			begin.upload_id,
			Staged {
				files: begin.files,
				paths,
				total,
				received: 0,
				writer: None,
			},
		);
		Ok(())
	}

	/// Appends bytes; `Ok(true)` once the upload has all of them.
	pub async fn data(&mut self, upload_id: u64, mut bytes: &[u8]) -> Result<bool, &'static str> {
		let staged = self.uploads.get_mut(&upload_id).ok_or("Unknown upload")?;
		if staged.received + bytes.len() as u64 > staged.total {
			self.uploads.remove(&upload_id);
			return Err("More bytes than announced");
		}
		let result = staged.write(&mut bytes).await;
		if result.is_err() {
			self.uploads.remove(&upload_id);
		}
		result
	}

	/// A completely received upload, for the command that sends it.
	pub fn take(&mut self, upload_id: u64) -> Option<Ready> {
		if self
			.uploads
			.get(&upload_id)
			.is_none_or(|staged| staged.received != staged.total)
		{
			return None;
		}
		let staged = self.uploads.remove(&upload_id)?;
		Some(Ready {
			files: staged.files,
			paths: staged.paths,
		})
	}
}

impl Staged {
	async fn write(&mut self, bytes: &mut &[u8]) -> Result<bool, &'static str> {
		const FAILED: &str = "The bridge could not store the upload";
		while !bytes.is_empty() {
			if self.writer.is_none() {
				let index = self.next_file();
				let file = tokio::fs::File::create(&self.paths.0[index])
					.await
					.map_err(|_| FAILED)?;
				self.writer = Some((index, file, 0));
			}
			let (index, file, written) = self.writer.as_mut().expect("opened above");
			let room = self.files[*index].size - *written;
			let take = (bytes.len() as u64).min(room) as usize;
			file.write_all(&bytes[..take]).await.map_err(|_| FAILED)?;
			*written += take as u64;
			self.received += take as u64;
			*bytes = &bytes[take..];
			if *written == self.files[*index].size {
				file.flush().await.map_err(|_| FAILED)?;
				self.writer = None;
			}
		}
		Ok(self.received == self.total)
	}

	/// The first file not yet fully written.
	fn next_file(&self) -> usize {
		let mut done = self.received;
		self.files
			.iter()
			.position(|file| {
				if done >= file.size {
					done -= file.size;
					false
				} else {
					true
				}
			})
			.unwrap_or(self.files.len() - 1)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn begin(id: u64, sizes: &[u64]) -> UploadBegin {
		UploadBegin {
			upload_id: id,
			files: sizes
				.iter()
				.enumerate()
				.map(|(index, size)| UploadFile {
					name: format!("file-{index}.bin"),
					size: *size,
					spoiler: false,
				})
				.collect(),
		}
	}

	#[tokio::test]
	async fn splits_a_byte_stream_into_files_and_cleans_up() {
		let dir = std::env::temp_dir().join(format!("swasm-staging-test-{}", std::process::id()));
		let mut staging = Staging::new(&dir);
		staging.begin(begin(1, &[3, 5])).await.unwrap();
		assert!(staging.take(1).is_none(), "not complete yet");
		assert_eq!(staging.data(1, b"abcd").await, Ok(false));
		assert_eq!(staging.data(1, b"efgh").await, Ok(true));
		let ready = staging.take(1).unwrap();
		assert_eq!(std::fs::read(&ready.paths.0[0]).unwrap(), b"abc");
		assert!(ready.paths.0[0].ends_with("file-0.bin"));
		assert_eq!(std::fs::read(&ready.paths.0[1]).unwrap(), b"defgh");
		let paths = ready.paths.0.clone();
		drop(ready);
		assert!(
			paths
				.iter()
				.all(|path| !path.exists() && !path.parent().unwrap().exists())
		);

		staging.begin(begin(2, &[2])).await.unwrap();
		assert!(
			staging.data(2, b"xyz").await.is_err(),
			"more than announced"
		);
		assert!(
			staging.data(2, b"x").await.is_err(),
			"the upload was dropped"
		);
		assert!(staging.data(9, b"x").await.is_err(), "unknown upload");

		for id in 10..14 {
			staging.begin(begin(id, &[1])).await.unwrap();
		}
		assert!(
			staging.begin(begin(14, &[1])).await.is_err(),
			"per-tab limit"
		);
		assert!(staging.begin(begin(10, &[1])).await.is_err(), "id in use");
		staging.data(10, b"z").await.unwrap();
		let pending: Vec<_> = staging.uploads[&10].paths.0.clone();
		assert!(pending[0].exists());
		drop(staging);
		assert!(pending.iter().all(|path| !path.exists()));
		let _ = std::fs::remove_dir_all(dir);
	}
	#[test]
	fn names_stay_one_component() {
		assert_eq!(safe_name("photo.png"), "photo.png");
		assert_eq!(safe_name("../../etc/passwd"), ".._.._etc_passwd");
		assert_eq!(safe_name("a\\b:c\u{0}d\ne"), "a_b_c_d_e");
		assert_eq!(safe_name(".."), "file");
		assert_eq!(safe_name("   "), "file");
		assert!(safe_name(&"é".repeat(300)).len() <= 200);
	}
}
