#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use atlas_acta::ports::attachment_store::AttachmentStore;
use atlas_server::persistence::repos::DiskAttachmentStore;
use tempfile::TempDir;

async fn make_store() -> (DiskAttachmentStore, TempDir) {
    let dir = TempDir::new().expect("tempdir");
    let store = DiskAttachmentStore::new(dir.path())
        .await
        .expect("DiskAttachmentStore::new");
    (store, dir)
}

#[tokio::test]
async fn put_then_get_returns_identical_bytes() {
    let (store, _dir) = make_store().await;
    let data = b"hello, attachment store";

    let digest = store.put(data).await.expect("put");
    let retrieved = store.get(&digest).await.expect("get");

    assert_eq!(retrieved.as_ref(), data);
}

#[tokio::test]
async fn exists_false_before_put_true_after() {
    let (store, _dir) = make_store().await;
    let data = b"existence test data";

    let digest = store.put(data).await.expect("put");

    // Construct what an unknown digest would look like to verify the false case.
    // Use the actual digest so we can also verify the true case.
    assert!(
        store.exists(&digest).await.expect("exists after put"),
        "must exist after put"
    );

    // A different digest (wrong data) should return false.
    let unknown = "a".repeat(64);
    assert!(
        !store.exists(&unknown).await.expect("exists unknown"),
        "must not exist before put"
    );
}

#[tokio::test]
async fn concurrent_puts_of_same_content_are_idempotent() {
    let (store, _dir) = make_store().await;
    let data = b"idempotent content";

    let d1 = store.put(data).await.expect("put 1");
    let d2 = store.put(data).await.expect("put 2");
    let d3 = store.put(data).await.expect("put 3");

    assert_eq!(d1, d2, "digest must be stable");
    assert_eq!(d2, d3, "digest must be stable");

    let retrieved = store.get(&d1).await.expect("get after multi-put");
    assert_eq!(retrieved.as_ref(), data);
}

/// Separate server processes share one store root while holding per-database
/// advisory locks, so nothing serialises their writes of identical content.
/// Every writer must still succeed and the stored object must be intact.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn parallel_puts_of_same_content_from_independent_stores_all_succeed() {
    let dir = TempDir::new().expect("tempdir");

    for round in 0..40 {
        let data = vec![round as u8; 256 * 1024];
        let mut tasks = Vec::new();

        for _ in 0..16 {
            let root = dir.path().to_path_buf();
            let data = data.clone();
            tasks.push(tokio::spawn(async move {
                let store = DiskAttachmentStore::new(root).await.expect("store");
                store.put(&data).await
            }));
        }

        let mut digests = Vec::new();
        for task in tasks {
            digests.push(task.await.expect("join").expect("put must succeed"));
        }

        let store = DiskAttachmentStore::new(dir.path()).await.expect("store");
        let stored = store
            .get(digests.first().expect("digest"))
            .await
            .expect("get");
        assert_eq!(stored.as_ref(), data.as_slice(), "stored bytes intact");
    }

    let leftovers: Vec<_> = walkdir_files(dir.path())
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );
}

fn walkdir_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];

    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }

    files
}

#[tokio::test]
async fn get_nonexistent_digest_returns_not_found() {
    let (store, _dir) = make_store().await;
    let unknown = "b".repeat(64);
    let result = store.get(&unknown).await;
    assert!(
        matches!(result, Err(atlas_core::error::DomainError::NotFound { .. })),
        "expected NotFound, got {result:?}"
    );
}

#[tokio::test]
async fn delete_removes_an_object_and_is_idempotent() {
    let (store, _dir) = make_store().await;
    let digest = store.put(b"delete me").await.expect("put");

    store.delete(&digest).await.expect("first delete");
    store.delete(&digest).await.expect("repeated delete");

    assert!(
        !store.exists(&digest).await.expect("exists after delete"),
        "deleted content must not remain in the store"
    );
}
