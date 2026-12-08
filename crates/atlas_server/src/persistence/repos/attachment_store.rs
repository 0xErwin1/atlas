use async_trait::async_trait;
use atlas_acta::ports::attachment_store::AttachmentStore;
use atlas_core::error::DomainError;
use bytes::Bytes;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;

/// Content-addressed binary store backed by the local filesystem.
///
/// Layout: `{root}/{sha[0..2]}/{sha[2..]}` — the two-character prefix keeps
/// directory width bounded without deep nesting.
///
/// Writes are atomic: bytes land in a uniquely named `.tmp` file first, then
/// renamed into place. Concurrent puts of the same content are idempotent, even
/// across processes sharing one root: each writer owns its temp file, so none
/// can truncate or rename another's, and renaming over an existing object
/// replaces it with identical bytes.
pub struct DiskAttachmentStore {
    root: PathBuf,
}

impl DiskAttachmentStore {
    /// Creates a new store rooted at `root`.
    ///
    /// `root` is created if it does not exist. The function validates that the
    /// directory is writable by creating it (or confirming it already exists).
    pub async fn new(root: impl Into<PathBuf>) -> Result<Self, DomainError> {
        let root = root.into();

        tokio::fs::create_dir_all(&root)
            .await
            .map_err(|e| DomainError::Internal {
                message: format!("cannot create attachment root {}: {e}", root.display()),
            })?;

        Ok(Self { root })
    }

    /// Maps a content digest to its on-disk path.
    ///
    /// The digest must be a lowercase hex SHA-256 (exactly 64 chars in `[0-9a-f]`).
    /// Rejecting anything else prevents path traversal (e.g. a `../` digest) and
    /// guards the slicing below from panicking on short input.
    fn object_path(&self, digest: &str) -> Result<PathBuf, DomainError> {
        let is_valid_digest = digest.len() == 64
            && digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));

        if !is_valid_digest {
            return Err(DomainError::NotFound {
                entity: "attachment",
                id: uuid::Uuid::nil(),
            });
        }

        let prefix = &digest[..2];
        let rest = &digest[2..];
        Ok(self.root.join(prefix).join(rest))
    }
}

#[async_trait]
impl AttachmentStore for DiskAttachmentStore {
    async fn put(&self, data: &[u8]) -> Result<String, DomainError> {
        let digest = hex_sha256(data);
        let dest = self.object_path(&digest)?;

        if dest.exists() {
            return Ok(digest);
        }

        let prefix_dir = dest.parent().ok_or_else(|| DomainError::Internal {
            message: "object path has no parent directory".into(),
        })?;

        tokio::fs::create_dir_all(prefix_dir)
            .await
            .map_err(|e| DomainError::Internal {
                message: format!("create prefix dir: {e}"),
            })?;

        let tmp_path = dest.with_extension(format!("{}.tmp", uuid::Uuid::now_v7().simple()));
        let written = Self::write_then_rename(&tmp_path, &dest, data).await;

        if written.is_err()
            && let Err(e) = tokio::fs::remove_file(&tmp_path).await
        {
            tracing::warn!(path = %tmp_path.display(), error = %e, "remove tmp attachment file");
        }

        written?;
        Ok(digest)
    }

    async fn get(&self, digest: &str) -> Result<Bytes, DomainError> {
        let path = self.object_path(digest)?;
        let bytes = tokio::fs::read(&path).await.map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => DomainError::NotFound {
                entity: "attachment",
                id: uuid::Uuid::nil(),
            },
            _ => DomainError::Internal {
                message: format!("read attachment {digest}: {e}"),
            },
        })?;

        Ok(Bytes::from(bytes))
    }

    async fn exists(&self, digest: &str) -> Result<bool, DomainError> {
        let path = self.object_path(digest)?;
        Ok(path.exists())
    }

    async fn delete(&self, digest: &str) -> Result<(), DomainError> {
        let path = self.object_path(digest)?;

        match tokio::fs::remove_file(path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(DomainError::Internal {
                message: format!("delete attachment {digest}: {e}"),
            }),
        }
    }
}

impl DiskAttachmentStore {
    async fn write_then_rename(
        tmp_path: &std::path::Path,
        dest: &std::path::Path,
        data: &[u8],
    ) -> Result<(), DomainError> {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(tmp_path)
            .await
            .map_err(|e| DomainError::Internal {
                message: format!("open tmp file: {e}"),
            })?;

        file.write_all(data)
            .await
            .map_err(|e| DomainError::Internal {
                message: format!("write tmp file: {e}"),
            })?;

        file.flush().await.map_err(|e| DomainError::Internal {
            message: format!("flush tmp file: {e}"),
        })?;

        drop(file);

        tokio::fs::rename(tmp_path, dest)
            .await
            .map_err(|e| DomainError::Internal {
                message: format!("rename tmp to dest: {e}"),
            })?;

        Ok(())
    }
}

fn hex_sha256(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let result = hasher.finalize();
    format!("{result:x}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn store() -> DiskAttachmentStore {
        DiskAttachmentStore {
            root: std::env::temp_dir().join("atlas-object-path-test"),
        }
    }

    #[test]
    fn object_path_rejects_short_digest() {
        let result = store().object_path("abc");
        assert!(
            matches!(result, Err(DomainError::NotFound { .. })),
            "short digest must be rejected, got: {result:?}"
        );
    }

    #[test]
    fn object_path_rejects_traversal_digest() {
        let traversal = format!("..{}", "/".repeat(62));
        let result = store().object_path(&traversal);
        assert!(
            matches!(result, Err(DomainError::NotFound { .. })),
            "traversal digest must be rejected, got: {result:?}"
        );
    }

    #[test]
    fn object_path_accepts_valid_digest() {
        let digest = "a".repeat(64);
        let result = store().object_path(&digest);
        assert!(result.is_ok(), "valid 64-char hex digest must be accepted");
    }
}
