use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use polar_core::{Feed, Harness, Offer, Version};

const FRESH_FOR: Duration = Duration::from_secs(60 * 60);
const FIRST_RETRY_AFTER: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(10);
const MOST_BYTES: u64 = 1 << 20;

pub struct Releases {
    agent: ureq::Agent,
    known: Mutex<HashMap<Feed, Known>>,
}

#[derive(Debug, Clone, Copy)]
struct Known {
    version: Option<Version>,
    failures: u32,
    asked: Instant,
}

impl Known {
    fn is_fresh(&self, now: Instant) -> bool {
        let lasts = match self.failures {
            0 => FRESH_FOR,
            failures => FIRST_RETRY_AFTER
                .saturating_mul(2_u32.saturating_pow(failures - 1))
                .min(FRESH_FOR),
        };
        now.duration_since(self.asked) < lasts
    }
}

impl Default for Releases {
    fn default() -> Self {
        Self::new(true)
    }
}

impl Releases {
    fn new(https_only: bool) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(https_only)
            .timeout_global(Some(PATIENCE))
            .build();
        Self {
            agent: config.into(),
            known: Mutex::default(),
        }
    }

    pub fn offer_for(&self, harness: &dyn Harness) -> Result<Option<Offer>> {
        let Some(installed) = harness.installed()? else {
            return Ok(None);
        };
        let Some(way) = harness.way_to_update(&installed) else {
            return Ok(None);
        };
        let latest = self.latest(way.feed);
        Ok(latest.and_then(|latest| Offer::of(&installed, &way, latest)))
    }

    pub fn latest(&self, feed: Feed) -> Option<Version> {
        self.latest_at(feed, Instant::now())
    }

    fn latest_at(&self, feed: Feed, now: Instant) -> Option<Version> {
        let before = self.known().get(&feed).copied();
        if let Some(known) = before.filter(|known| known.is_fresh(now)) {
            return known.version;
        }
        let known = match self.ask(feed) {
            Ok(version) => Known {
                version: Some(version),
                failures: 0,
                asked: now,
            },
            Err(_) => Known {
                version: before.and_then(|known| known.version),
                failures: before.map_or(1, |known| known.failures.saturating_add(1)),
                asked: now,
            },
        };
        self.known().insert(feed, known);
        known.version
    }

    fn known(&self) -> MutexGuard<'_, HashMap<Feed, Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self, feed: Feed) -> Result<Version> {
        let mut answer = self.agent.get(feed.url).call()?;
        let body = answer
            .body_mut()
            .with_config()
            .limit(MOST_BYTES)
            .read_to_string()?;
        feed.version_in(&body)
            .with_context(|| format!("{} did not name a version", feed.url))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    use polar_core::{
        Capabilities, Channel, HarnessId, How, Installed, InstalledBy, SessionHandle,
        SessionOptions, Way,
    };

    use super::*;

    fn serve(answers: Vec<(u16, &'static str)>) -> Feed {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest", listener.local_addr().unwrap());
        thread::spawn(move || {
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while request.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let length = body.len();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        Feed::text(url.leak())
    }

    fn after(now: Instant, seconds: u64) -> Instant {
        now + Duration::from_secs(seconds)
    }

    #[test]
    fn a_feed_is_asked_at_most_once_an_hour() {
        let releases = Releases::new(false);
        let feed = serve(vec![(200, "1.0.0"), (200, "1.1.0")]);
        let now = Instant::now();
        let first = Some(Version::new(1, 0, 0));
        assert_eq!(releases.latest_at(feed, now), first);
        assert_eq!(releases.latest_at(feed, after(now, 3599)), first);
        let second = Some(Version::new(1, 1, 0));
        assert_eq!(releases.latest_at(feed, after(now, 3601)), second);
    }

    #[test]
    fn a_failure_keeps_what_was_known_and_is_tried_again_later() {
        let releases = Releases::new(false);
        let feed = serve(vec![
            (200, "1.0.0"),
            (500, ""),
            (200, "<html></html>"),
            (200, "1.1.0"),
        ]);
        let now = Instant::now();
        let first = Some(Version::new(1, 0, 0));
        for seconds in [0, 3601, 3660, 3662, 3781] {
            assert_eq!(releases.latest_at(feed, after(now, seconds)), first);
        }
        let second = Some(Version::new(1, 1, 0));
        assert_eq!(releases.latest_at(feed, after(now, 3783)), second);
    }

    #[test]
    fn nothing_is_asked_without_https() {
        let feed = serve(vec![(200, "1.0.0")]);
        assert_eq!(Releases::default().latest(feed), None);
    }

    struct Old(Feed);

    impl Harness for Old {
        fn id(&self) -> HarnessId {
            HarnessId::new("old")
        }

        fn name(&self) -> &str {
            "Old"
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        fn installed(&self) -> Result<Option<Installed>> {
            Ok(Some(Installed {
                version: Version::new(1, 0, 0),
                by: InstalledBy::Itself,
                channel: Channel::Latest,
            }))
        }

        fn way_to_update(&self, _: &Installed) -> Option<Way> {
            Some(Way {
                feed: self.0,
                how: How::ByTheApp,
            })
        }

        fn start(&self, _: SessionOptions) -> Result<SessionHandle> {
            anyhow::bail!("not in this test")
        }
    }

    #[test]
    fn a_harness_that_is_behind_gets_an_offer() {
        let releases = Releases::new(false);
        let offer = |body| releases.offer_for(&Old(serve(vec![(200, body)]))).unwrap();
        let behind = offer("1.2.0").unwrap();
        assert_eq!(behind.latest, Version::new(1, 2, 0));
        assert_eq!(behind.installed, Version::new(1, 0, 0));
        assert_eq!(offer("1.0.0"), None);
        assert_eq!(offer("0.9.0"), None);
        assert_eq!(offer("no version"), None);
    }

    #[test]
    #[ignore = "asks the real feeds"]
    fn live_the_feeds_name_a_version() {
        let releases = Releases::default();
        let harnesses: [&dyn Harness; 3] = [
            &polar_harness_claude::ClaudeHarness::new(None),
            &polar_harness_codex::CodexHarness::new(None),
            &polar_harness_acp::AcpHarness::opencode(Some("opencode".into())).unwrap(),
        ];
        for harness in harnesses {
            for by in [InstalledBy::Itself, InstalledBy::Npm, InstalledBy::Homebrew] {
                for channel in [Channel::Latest, Channel::Stable] {
                    for major in [0, 1, 2] {
                        let version = Version::new(major, 200, 0);
                        let installed = Installed {
                            version,
                            by,
                            channel,
                        };
                        if let Some(way) = harness.way_to_update(&installed) {
                            assert!(releases.latest(way.feed).is_some(), "{}", way.feed.url);
                        }
                    }
                }
            }
        }
    }
}
