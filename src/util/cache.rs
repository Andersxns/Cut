//! In-memory caches with per-entry expiry and in-flight request sharing.

use std::future::Future;
use std::hash::Hash;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use base64::Engine;
use sha2::{Digest, Sha256};

// Keys are hashed with a per-process salt, so even a memory dump of the cache
// never contains a readable search query as a key.
static SALT: LazyLock<[u8; 16]> = LazyLock::new(rand::random);

pub fn cache_key(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    hash.update(*SALT);
    hash.update(parts.join("\u{241f}").as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hash.finalize())
}

/// LRU with a time-to-live. `wrap` runs a producer once for concurrent
/// callers of the same key and never caches failures.
pub struct TtlCache<K, V> {
    inner: moka::future::Cache<K, V>,
}

impl<K, V> TtlCache<K, V>
where
    K: Hash + Eq + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    pub fn new(max: u64, ttl: Duration) -> Self {
        TtlCache { inner: moka::future::Cache::builder().max_capacity(max).time_to_live(ttl).build() }
    }

    pub async fn get(&self, key: &K) -> Option<V> {
        self.inner.get(key).await
    }

    pub async fn set(&self, key: K, value: V) {
        self.inner.insert(key, value).await;
    }

    pub async fn wrap<E, F>(&self, key: K, producer: F) -> Result<V, E>
    where
        F: Future<Output = Result<V, E>>,
        E: Clone + Send + Sync + 'static,
    {
        self.inner.try_get_with(key, producer).await.map_err(|err: Arc<E>| (*err).clone())
    }

    pub fn len(&self) -> u64 {
        self.inner.entry_count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
