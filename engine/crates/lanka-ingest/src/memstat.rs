//! Process memory per worker job: the peak and closing resident set size
//! that the `job_succeeded` / `job_failed` / `job_retry` events carry under
//! `data.mem`, so production shows which job costs what.
//!
//! On Linux the figures come from `/proc/self/status` (`VmRSS`, `RssAnon`,
//! `VmHWM`). When a job starts with no other job running, the process
//! high-water mark is reset (`/proc/self/clear_refs`, value 5) and the job's
//! peak is the exact `VmHWM` at its end. Otherwise (overlapping jobs, or the
//! reset is refused) the peak is the larger of a sampled maximum (every
//! [`SAMPLE`]) and the high-water mark if it rose during the job; `overlap`
//! then says how many other jobs shared the process, so the figure is an
//! upper bound for this job. On other systems only the process peak is known.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::json;

/// Sampling interval of the resident set size while a job runs.
pub const SAMPLE: Duration = Duration::from_millis(250);

/// Jobs currently measured in this process.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Jobs measured in this process so far: a job that started after this one
/// and before it finished overlapped it, however short it was.
static STARTED: AtomicUsize = AtomicUsize::new(0);

/// Memory figures of this process, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Resident set size (`VmRSS`).
    pub rss: Option<u64>,
    /// Anonymous part of it (`RssAnon`): the heap, what an allocator holds.
    pub anon: Option<u64>,
    /// Peak resident set size (`VmHWM`, or `ru_maxrss`).
    pub hwm: Option<u64>,
}

/// Parses the `kB` lines of `/proc/<pid>/status` this module reads.
#[must_use]
pub fn parse_status(text: &str) -> Snapshot {
    let mut s = Snapshot::default();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let slot = match key {
            "VmRSS" => &mut s.rss,
            "RssAnon" => &mut s.anon,
            "VmHWM" => &mut s.hwm,
            _ => continue,
        };
        let mut it = rest.split_whitespace();
        if let (Some(n), Some("kB")) = (it.next(), it.next())
            && let Ok(kb) = n.parse::<u64>()
        {
            *slot = Some(kb.saturating_mul(1024));
        }
    }
    s
}

/// The current figures of this process.
#[must_use]
pub fn snapshot() -> Snapshot {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .map(|t| parse_status(&t))
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Snapshot {
            hwm: max_rss(),
            ..Snapshot::default()
        }
    }
}

/// `ru_maxrss` of this process in bytes (macOS reports bytes, Linux KiB).
#[cfg(not(target_os = "linux"))]
fn max_rss() -> Option<u64> {
    let r = nix::sys::resource::getrusage(nix::sys::resource::UsageWho::RUSAGE_SELF).ok()?;
    u64::try_from(r.max_rss()).ok()
}

/// Resets the process high-water mark to the current RSS; false if refused.
fn reset_hwm() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::write("/proc/self/clear_refs", "5").is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Measures one job from [`JobMem::start`] to [`JobMem::finish`].
pub struct JobMem {
    start: Snapshot,
    exact: bool,
    peak: Arc<AtomicU64>,
    /// Jobs running when this one started.
    others: usize,
    /// [`STARTED`] when this job started (itself included).
    started: usize,
    sampler: Option<tokio::task::JoinHandle<()>>,
    done: bool,
}

impl JobMem {
    /// Starts measuring; needs a Tokio runtime (the sampler is a task).
    #[must_use]
    pub fn start() -> Self {
        let others = RUNNING.fetch_add(1, Ordering::SeqCst);
        let started = STARTED.fetch_add(1, Ordering::SeqCst) + 1;
        let exact = others == 0 && reset_hwm();
        let start = snapshot();
        let peak = Arc::new(AtomicU64::new(start.rss.unwrap_or(0)));
        let sampler = start.rss.is_some().then(|| {
            let peak = Arc::clone(&peak);
            tokio::spawn(async move {
                let mut every = tokio::time::interval(SAMPLE);
                every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    every.tick().await;
                    if let Some(rss) = snapshot().rss {
                        peak.fetch_max(rss, Ordering::Relaxed);
                    }
                }
            })
        });
        Self {
            start,
            exact,
            peak,
            others,
            started,
            sampler,
            done: false,
        }
    }

    /// Stops measuring: `{peak_rss_mb, end_rss_mb, end_anon_mb, start_rss_mb,
    /// process_peak_mb, overlap, exact}` (megabytes, 2^20 bytes), the fields
    /// the system does not report left out.
    #[must_use]
    pub fn finish(mut self) -> serde_json::Value {
        self.stop();
        let end = snapshot();
        // The jobs running when this one started, and every job started
        // since (counted even when it ended between two samples).
        let overlap = self.others + STARTED.load(Ordering::SeqCst).saturating_sub(self.started);
        let sampled = self.peak.load(Ordering::Relaxed).max(end.rss.unwrap_or(0));
        let rose = match (self.start.hwm, end.hwm) {
            (Some(a), Some(b)) if b > a => Some(b),
            _ => None,
        };
        let exact = self.exact && overlap == 0;
        let peak = if exact {
            end.hwm.map(|h| h.max(sampled))
        } else {
            rose.map_or(Some(sampled), |h| Some(h.max(sampled)))
        }
        .filter(|p| *p > 0);
        let mb = |b: Option<u64>| b.map(|b| (b as f64 / 1_048_576.0 * 10.0).round() / 10.0);
        let mut m = serde_json::Map::new();
        for (k, v) in [
            ("peak_rss_mb", mb(peak)),
            ("end_rss_mb", mb(end.rss)),
            ("end_anon_mb", mb(end.anon)),
            ("start_rss_mb", mb(self.start.rss)),
            ("process_peak_mb", mb(end.hwm)),
        ] {
            if let Some(v) = v {
                m.insert(k.to_owned(), json!(v));
            }
        }
        m.insert("overlap".to_owned(), json!(overlap));
        m.insert("exact".to_owned(), json!(exact));
        serde_json::Value::Object(m)
    }

    fn stop(&mut self) {
        if let Some(h) = self.sampler.take() {
            h.abort();
        }
        if !self.done {
            self.done = true;
            RUNNING.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for JobMem {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_status() {
        let t = "Name:\tlanka\nVmPeak:\t 2000 kB\nVmHWM:\t    2048 kB\nVmRSS:\t    1024 kB\n\
                 RssAnon:\t     512 kB\nRssFile:\t 512 kB\nThreads:\t4\n";
        assert_eq!(
            parse_status(t),
            Snapshot {
                rss: Some(1024 * 1024),
                anon: Some(512 * 1024),
                hwm: Some(2048 * 1024),
            }
        );
        assert_eq!(parse_status("garbage\nVmRSS: x kB\n"), Snapshot::default());
    }

    #[tokio::test]
    async fn job_mem_reports_and_balances_the_running_count() {
        let before = RUNNING.load(Ordering::SeqCst);
        let m = JobMem::start();
        let v = m.finish();
        assert!(v.get("overlap").is_some(), "{v}");
        assert!(v.get("exact").is_some(), "{v}");
        if cfg!(target_os = "linux") {
            assert!(v["peak_rss_mb"].as_f64().unwrap_or(0.0) > 0.0, "{v}");
            assert!(v["end_rss_mb"].as_f64().unwrap_or(0.0) > 0.0, "{v}");
        }
        drop(JobMem::start());
        assert_eq!(RUNNING.load(Ordering::SeqCst), before);

        // A job that starts and ends inside another (between two samples)
        // still counts as an overlap of it, and neither peak is exact.
        let long = JobMem::start();
        let short = JobMem::start().finish();
        let long = long.finish();
        assert!(short["overlap"].as_u64().unwrap_or(0) >= 1, "{short}");
        assert!(long["overlap"].as_u64().unwrap_or(0) >= 1, "{long}");
        assert_eq!(long["exact"], json!(false), "{long}");
        assert_eq!(RUNNING.load(Ordering::SeqCst), before);
    }
}
