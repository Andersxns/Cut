//! Running engines side by side, with a per-engine result cache.

use std::any::Any;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use crate::config::CONFIG;
use crate::engines::{Engine, Params};
use crate::net::client::{UpstreamError, debug_log};
use crate::util::cache::{TtlCache, cache_key};

type Cached = Arc<dyn Any + Send + Sync>;

// Per-engine result cache. Keeping results per engine (rather than per merged
// page) means a flaky engine is retried next time instead of being cached as
// "missing" alongside the engines that did answer.
static ENGINE_CACHE: LazyLock<TtlCache<String, Cached>> = LazyLock::new(|| TtlCache::new(3000, CONFIG.result_ttl));

// Once the core engines have answered (or, when none are marked core, half of
// them) and there is something to show, the rest get a short grace period
// instead of their full timeout. Over Tor a stalled minor engine would
// otherwise hold every page for its whole (tripled) timeout. Late engines
// keep running in the background and fill the cache, so a repeat search has
// them.
const GRACE_MIN: f64 = 800.0;
const GRACE_MAX: f64 = 3000.0;

pub fn grace_for(elapsed_ms: u64) -> Duration {
    Duration::from_millis((elapsed_ms as f64 * 0.5).clamp(GRACE_MIN, GRACE_MAX) as u64)
}

/// The future's value, or `fallback` if it isn't ready in time.
pub async fn within<T>(future: impl std::future::Future<Output = T>, wait: Duration, fallback: T) -> T {
    tokio::time::timeout(wait, future).await.unwrap_or(fallback)
}

pub struct Outcome<T: 'static> {
    pub engine: &'static Engine<T>,
    pub ok: bool,
    pub error: &'static str,
    pub results: Arc<Vec<T>>,
    pub ms: u64,
}

impl<T: 'static> Clone for Outcome<T> {
    fn clone(&self) -> Self {
        Outcome { engine: self.engine, ok: self.ok, error: self.error, results: self.results.clone(), ms: self.ms }
    }
}

impl<T: 'static> Outcome<T> {
    pub fn failed(engine: &'static Engine<T>, error: &'static str, ms: u64) -> Self {
        Outcome { engine, ok: false, error, results: Arc::new(vec![]), ms }
    }
}

/// May reject an engine's answer (e.g. unrelated results); a rejected answer
/// counts as a failure and isn't cached.
pub type Validate<T> = Arc<dyn Fn(&[T]) -> Option<String> + Send + Sync>;

pub async fn run_engines<T>(kind: &'static str, engines: &[&'static Engine<T>], params: &Params, validate: Option<Validate<T>>) -> (Vec<Outcome<T>>, u64)
where
    T: Send + Sync + 'static,
{
    let started = Instant::now();
    let extra = params.extra.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
    let signature = [params.query.as_str(), &params.page.to_string(), params.region.code, &params.safe, &params.time, &extra].join("\u{1f}");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(usize, Outcome<T>)>();
    for (i, engine) in engines.iter().copied().enumerate() {
        let tx = tx.clone();
        let mut p = params.clone();
        p.timeout = engine.timeout;
        let key = cache_key(&[kind, engine.id, &signature]);
        let validate = validate.clone();
        tokio::spawn(async move {
            let t0 = Instant::now();
            let produced = ENGINE_CACHE
                .wrap(key, async move {
                    let answer = (engine.search)(p).await?;
                    if let Some(problem) = validate.as_ref().and_then(|v| v(&answer)) {
                        return Err(UpstreamError::new("offtopic", problem));
                    }
                    Ok::<Cached, UpstreamError>(Arc::new(Arc::new(answer)))
                })
                .await;
            let ms = t0.elapsed().as_millis() as u64;
            let outcome = match produced {
                Ok(cached) => match cached.downcast_ref::<Arc<Vec<T>>>() {
                    Some(results) => Outcome { engine, ok: true, error: "", results: results.clone(), ms },
                    None => Outcome::failed(engine, "error", ms),
                },
                Err(err) => {
                    debug_log(|| format!("[{kind}:{}] {} — {}", engine.id, err.code, err.message));
                    Outcome::failed(engine, err.code, ms)
                }
            };
            let _ = tx.send((i, outcome));
        });
    }
    drop(tx);

    let core: Vec<usize> = engines.iter().enumerate().filter(|(_, e)| e.core).map(|(i, _)| i).collect();
    let quorum = engines.len().div_ceil(2);
    let mut outcomes: Vec<Option<Outcome<T>>> = (0..engines.len()).map(|_| None).collect();
    let mut settled = 0;
    let mut deadline: Option<tokio::time::Instant> = None;
    while settled < engines.len() {
        let next = match deadline {
            Some(at) => tokio::select! {
                message = rx.recv() => message,
                _ = tokio::time::sleep_until(at) => break,
            },
            None => rx.recv().await,
        };
        let Some((i, outcome)) = next else { break };
        outcomes[i] = Some(outcome);
        settled += 1;
        if deadline.is_none() && settled < engines.len() {
            let core_settled = if core.is_empty() { settled >= quorum } else { core.iter().all(|i| outcomes[*i].is_some()) };
            let something = outcomes.iter().flatten().any(|o| o.ok && !o.results.is_empty());
            if core_settled && something {
                deadline = Some(tokio::time::Instant::now() + grace_for(started.elapsed().as_millis() as u64));
            }
        }
    }
    let ms = started.elapsed().as_millis() as u64;
    let list = engines
        .iter()
        .zip(outcomes)
        .map(|(engine, outcome)| {
            outcome.unwrap_or_else(|| {
                debug_log(|| format!("[{kind}:{}] late — still running after {ms} ms, not waiting", engine.id));
                Outcome::failed(engine, "late", ms)
            })
        })
        .collect();
    (list, ms)
}

/// Compact per-engine status, used to explain an empty results page.
#[derive(Clone, Debug)]
pub struct SourceStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub ok: bool,
    pub error: &'static str,
    pub count: usize,
    pub ms: u64,
}

pub fn summarize<T: 'static>(outcomes: &[Outcome<T>]) -> Vec<SourceStatus> {
    outcomes.iter().map(|o| SourceStatus { id: o.engine.id, name: o.engine.name, ok: o.ok, error: o.error, count: o.results.len(), ms: o.ms }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::{SearchFuture, WebHit};
    use crate::net::client::Upstream;
    use crate::prefs::get_region;

    fn answer(id: &'static str, ms: u64, fail: bool) -> SearchFuture<WebHit> {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            if fail { Err(UpstreamError::new("captcha", "x")) } else { Ok(vec![WebHit { url: format!("https://{id}.example/"), ..Default::default() }]) }
        })
    }

    macro_rules! fake {
        ($name:ident, $id:expr, $ms:expr, $core:expr, $fail:expr) => {
            static $name: Engine<WebHit> = Engine { core: $core, timeout: 60_000, ..Engine::new($id, $id, |_| answer($id, $ms, $fail)) };
        };
    }
    fake!(A, "a", 30, true, false);
    fake!(B, "b", 60, true, true);
    fake!(MINOR, "minor", 90, false, false);
    fake!(STALLED, "stalled", 10_000, false, false);
    fake!(C, "c", 20, true, true);
    fake!(SLOW, "slow", 1200, false, false);
    fake!(D, "d", 20, false, false);
    fake!(E, "e", 40, false, false);
    fake!(F, "f", 10_000, false, false);

    fn params(query: &str) -> Params {
        Params::new(query, 1, get_region("wt-wt"), "moderate", "", Upstream::default())
    }

    fn status<T>(outcomes: &[Outcome<T>]) -> Vec<&'static str> {
        outcomes.iter().map(|o| if o.ok { "ok" } else { o.error }).collect()
    }

    #[tokio::test]
    async fn a_stalled_minor_engine_does_not_hold_up_the_page() {
        let (first, second, third) = ([&A, &B, &MINOR, &STALLED], [&C, &SLOW], [&D, &E, &F]);
        let (p1, p2, p3) = (params("q1"), params("q2"), params("q3"));
        let (main, empty, none) = tokio::join!(
            run_engines("test", &first, &p1, None),
            // With nothing to show yet, every engine is waited for.
            run_engines("test", &second, &p2, None),
            // Without core engines, half of them must answer first.
            run_engines("test", &third, &p3, None),
        );
        assert!(main.1 < 1500, "returned after {} ms", main.1);
        assert_eq!(status(&main.0), vec!["ok", "captcha", "ok", "late"]);
        assert!(empty.1 >= 1100, "returned after {} ms", empty.1);
        assert_eq!(status(&empty.0), vec!["captcha", "ok"]);
        assert_eq!(status(&none.0), vec!["ok", "ok", "late"]);
    }
}
