
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ORDINAL: AtomicU64 = AtomicU64::new(0);

fn try_process_nonce() -> std::io::Result<u64> {
    static NONCE: OnceLock<u64> = OnceLock::new();
    if let Some(&cached) = NONCE.get() {
        return Ok(cached);
    }
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes)
        .map_err(|_| std::io::Error::other("unique temporary directory entropy unavailable"))?;
    let generated = u64::from_le_bytes(bytes);
    Ok(*NONCE.get_or_init(|| generated))
}

pub(crate) fn unique_temp_path(label: &str) -> PathBuf {
    try_unique_temp_path(label).expect("unique temporary directory entropy")
}

fn try_unique_temp_path(label: &str) -> std::io::Result<PathBuf> {
    let nonce = try_process_nonce()?;
    let ordinal = NEXT_ORDINAL.fetch_add(1, Ordering::Relaxed);
    Ok(std::env::temp_dir().join(format!(
        "{label}-{}-{nonce:016x}-{ordinal}",
        std::process::id()
    )))
}

#[derive(Debug)]
pub(crate) struct UniqueTempDir {
    path: PathBuf,
}

impl UniqueTempDir {
    pub(crate) fn try_new(label: &str) -> std::io::Result<Self> {
        let path = try_unique_temp_path(label)?;
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self { path })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn new(label: &str) -> Self {
        Self::try_new(label)
            .unwrap_or_else(|error| panic!("temporary directory for {label}: {error}"))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for UniqueTempDir {
    fn drop(&mut self) {
        if self.path.starts_with(std::env::temp_dir()) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
