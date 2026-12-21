use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::recording::{Event, Session};

const STALLED_AFTER: Duration = Duration::from_secs(30);

const CANCEL_CHECK: Duration = Duration::from_millis(50);

const REPORT_EVERY: u64 = 1 << 20;

#[derive(Debug, Clone)]
pub struct ModelFile {
    pub name: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

impl ModelFile {
    pub fn parakeet() -> Self {
        Self {
            name: "parakeet-unified-en-0.6b-Q8_0.gguf".into(),
            url: "https://huggingface.co/handy-computer/parakeet-unified-en-0.6b-gguf/resolve/7e948f21b7bdbac698d3318db9d350f1096f3b6c/parakeet-unified-en-0.6b-Q8_0.gguf".into(),
            bytes: 731_357_568,
            sha256: "4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795".into(),
        }
    }

    pub fn path(&self, folder: &Path) -> PathBuf {
        folder.join(&self.name)
    }

    pub fn is_in(&self, folder: &Path) -> bool {
        self.path(folder)
            .metadata()
            .is_ok_and(|file| file.len() == self.bytes)
    }

    pub fn download(&self, folder: &Path, session: &Session) -> Result<()> {
        let (progress, steps) = mpsc::channel();
        thread::spawn({
            let file = self.clone();
            let folder = folder.to_owned();
            move || {
                let done = file.fetch(&folder, |received| {
                    progress.send(Step::Received(received)).is_ok()
                });
                progress.send(Step::Done(done)).ok();
            }
        });
        loop {
            if session.cancelled() {
                return Ok(());
            }
            match steps.recv_timeout(CANCEL_CHECK) {
                Ok(Step::Received(received)) => session.send(Event::Downloading {
                    received,
                    total: self.bytes,
                }),
                Ok(Step::Done(done)) => return done,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("the download stopped"),
            }
        }
    }

    fn fetch(&self, folder: &Path, mut wanted: impl FnMut(u64) -> bool) -> Result<()> {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("creating {}", folder.display()))?;
        let mut file = NamedTempFile::new_in(folder)?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(STALLED_AFTER))
            .timeout_per_read(Some(STALLED_AFTER))
            .build()
            .into();
        let mut body = agent.get(&self.url).call()?.into_body().into_reader();
        let mut hash = Sha256::new();
        let mut received = 0;
        let mut reported = 0;
        let mut buffer = vec![0; 1 << 16];
        ensure!(wanted(0), "nobody is waiting for the download");
        loop {
            let read = body.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
            file.write_all(&buffer[..read])?;
            received += read as u64;
            ensure!(received <= self.bytes, "the file is larger than expected");
            if received - reported >= REPORT_EVERY {
                reported = received;
                ensure!(wanted(received), "nobody is waiting for the download");
            }
        }
        let sha256: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        ensure!(
            received == self.bytes && sha256 == self.sha256,
            "the file did not arrive whole"
        );
        file.as_file().sync_all()?;
        file.persist(self.path(folder))?;
        Ok(())
    }
}

enum Step {
    Received(u64),
    Done(Result<()>),
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use super::*;
    use crate::recording::recording;

    fn serve(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while request.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).ok();
        });
        format!("http://{address}/model")
    }

    fn file(url: String, body: &[u8]) -> ModelFile {
        ModelFile {
            name: "model.gguf".into(),
            url,
            bytes: body.len() as u64,
            sha256: Sha256::digest(body)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        }
    }

    #[test]
    fn a_model_is_downloaded_once_whole_and_reports_its_progress() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("models");
        let body = vec![7; 3 << 20];
        let model = file(serve(body.clone()), &body);
        let (recording, session) = recording();
        assert!(!model.is_in(&folder));
        model.download(&folder, &session).unwrap();
        assert!(model.is_in(&folder));
        assert_eq!(std::fs::read(model.path(&folder)).unwrap(), body);

        let events = recording.events();
        let mut last = 0;
        while let Ok(Event::Downloading { received, total }) = events.try_recv() {
            assert!(received >= last && total == model.bytes);
            last = received;
        }
        assert!(last > 0);
    }

    #[test]
    fn a_changed_or_cut_off_model_is_not_kept() {
        for served in [vec![8; 4096], vec![7; 1000], vec![7; 9000]] {
            let folder = tempfile::tempdir().unwrap();
            let model = file(serve(served), &[7; 4096]);
            let (_recording, session) = recording();
            assert!(model.download(folder.path(), &session).is_err());
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
        }
    }
}
