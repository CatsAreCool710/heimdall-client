//! Checks a phone runs on itself, to show that what the engine needs from
//! the system works there: the encrypted history (SQLCipher, with its key
//! kept in the app's [`crate::KeySafe`]) and TLS with the system's own
//! certificate checks. For a developer's build and bug reports; each says
//! in a sentence what it found.

use heimdall_core::history::{self, History, ItemKind, NewContent, NewItem};
use heimdall_core::links;

use crate::MobileError;

/// A test person's address, so the check's files never meet a real
/// account's.
const CHECK_ADDRESS: &str = "storage-check@heimdall.test";

fn runtime() -> Result<tokio::runtime::Runtime, MobileError> {
    // Multi-threaded: the history blocks in place for its database.
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(|e| MobileError::Check(e.to_string()))
}

fn failed(what: &str, e: impl std::fmt::Display) -> MobileError {
    MobileError::Check(format!("{what}: {e}"))
}

/// Makes an encrypted history the way the engine does, with a key kept in
/// the app's safe, writes to it, opens it again, reads it back, checks a
/// wrong key does not open it, and deletes it all. Needs [`crate::setup`]
/// first.
#[uniffi::export]
pub fn check_storage() -> Result<String, MobileError> {
    runtime()?.block_on(async {
        if !heimdall_e2ee::cipher_available().await {
            return Err(MobileError::Check(
                "this build's SQLite is not SQLCipher".into(),
            ));
        }
        let store = links::key_store(CHECK_ADDRESS)
            .ok_or_else(|| MobileError::Check("no data folder; call setup first".into()))?;
        if let Some(dir) = store.parent() {
            links::create_private_dir(dir).map_err(|e| failed("the keys folder", e))?;
        }
        let file_key = links::store_key(&store).map_err(|e| failed("the key", e))?;
        let path = history::path_for(&store);
        let open = |file_key: [u8; 32]| {
            let path = path.clone();
            async move { History::open(Some(path), [7; 32], Some(&file_key)).await }
        };

        let mut h = open(*file_key).await.map_err(|e| failed("making", e))?;
        h.add(NewItem {
            room: "check",
            seq: 1,
            at: 0,
            from: CHECK_ADDRESS,
            own: true,
            uid: "check-1",
            reply_to: None,
            content: NewContent::Text("Kim is talking in Lobby"),
        })
        .map_err(|e| failed("writing", e))?;
        h.close().await.map_err(|e| failed("closing", e))?;

        // The key again, from the safe this time.
        let again = links::store_key(&store).map_err(|e| failed("the key again", e))?;
        let mut h = open(*again).await.map_err(|e| failed("opening again", e))?;
        let items = h.items("check", 10).map_err(|e| failed("reading", e))?;
        h.close().await.map_err(|e| failed("closing", e))?;
        let read = matches!(
            items.first().map(|i| &i.kind),
            Some(ItemKind::Text { text }) if text == "Kim is talking in Lobby"
        );
        let wrong_key_refused = open([1; 32]).await.is_err();

        let _ = history::destroy(&store);
        links::forget_store_key(&store);
        let _ = std::fs::remove_file(&store);

        match (read, wrong_key_refused) {
            (true, true) => Ok(
                "The encrypted history works: written, read back with the key from the safe, and refused with a wrong key."
                    .into(),
            ),
            (false, _) => Err(MobileError::Check("what was written did not read back".into())),
            (_, false) => Err(MobileError::Check("a wrong key opened the history".into())),
        }
    })
}

/// Fetches `url` over HTTPS with the engine's own HTTP client, whose
/// certificates Android checks. Says whether TLS was accepted: any answer
/// from the server means it was, whatever the answer.
#[uniffi::export]
pub fn check_tls(url: String) -> String {
    let runtime = match runtime() {
        Ok(r) => r,
        Err(e) => return e.to_string(),
    };
    match runtime.block_on(heimdall_core::engine::discover_at(&url)) {
        Ok(_) => format!("{url}: TLS accepted, and it is a Heimdall server."),
        Err(e) => {
            let text = format!("{e:#}");
            let refused = text.contains("certificate")
                || text.contains("UnknownIssuer")
                || text.contains("invalid peer");
            if refused {
                format!("{url}: TLS refused: {text}")
            } else {
                format!("{url}: {text}")
            }
        }
    }
}
