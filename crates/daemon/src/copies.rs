//! The api's side of workspace copies, with the session's token: a copy is
//! its manifest, then only the contents the api lacks, then the manifest
//! again; restores read manifests and contents back. Blocking: the copies'
//! work runs on its own thread, and files stream from and to disk.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pedagog_core::api::{
    FileEntry, Manifest, OverLimit, RecordSaved, RecordState, RestoreManifest, SnapshotInfo,
    SnapshotKind, SnapshotReply, WorkspaceSubmit, WorkspaceSubmitReply, WorkspaceSubmitted,
};

/// Rounds of manifest, contents, manifest before a copy gives up (a file
/// changing as it's sent costs one).
const ROUNDS: usize = 3;

/// Why a copy wasn't stored.
#[derive(Debug)]
pub enum CopyError {
    /// Over the student's size limit.
    Over(OverLimit),
    /// The api refused it (status, what it said).
    Refused(u16, String),
    /// It couldn't be sent.
    Failed(String),
}

impl std::fmt::Display for CopyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CopyError::Over(o) => f.write_str(&o.error),
            CopyError::Refused(status, said) => write!(f, "{status}: {said}"),
            CopyError::Failed(why) => f.write_str(why),
        }
    }
}

/// A request that didn't work: its status, if the api answered.
#[derive(Debug)]
pub struct Failed {
    pub status: Option<u16>,
    pub why: String,
}

impl From<reqwest::Error> for Failed {
    fn from(e: reqwest::Error) -> Self {
        Failed {
            status: None,
            why: e.to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Api {
    base: String,
    token_file: PathBuf,
    http: reqwest::blocking::Client,
}

fn refused(response: reqwest::blocking::Response) -> Failed {
    let status = response.status().as_u16();
    let said = response.text().unwrap_or_default();
    Failed {
        status: Some(status),
        why: format!("{status}: {}", said.trim()),
    }
}

/// What a refusal says: its `error`, or the text itself.
fn said(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| text.trim().to_owned())
}

/// The JSON a response holds (reqwest's `json` feature isn't on).
fn read<T: serde::de::DeserializeOwned>(r: reqwest::blocking::Response) -> Result<T, Failed> {
    let bytes = r.bytes()?;
    serde_json::from_slice(&bytes).map_err(|e| Failed {
        status: None,
        why: format!("reading the api's answer: {e}"),
    })
}

impl Api {
    /// Make it off any async runtime's threads (a blocking client runs one
    /// of its own).
    pub fn new(base: &str, token_file: &Path) -> Result<Self, String> {
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| format!("an HTTP client: {e}"))?;
        Ok(Api {
            base: base.trim_end_matches('/').to_owned(),
            token_file: token_file.to_owned(),
            http,
        })
    }

    fn token(&self) -> Result<String, Failed> {
        std::fs::read_to_string(&self.token_file)
            .map(|t| t.trim().to_owned())
            .map_err(|e| Failed {
                status: None,
                why: format!("reading {}: {e}", self.token_file.display()),
            })
    }

    fn get(&self, path: &str) -> Result<reqwest::blocking::Response, Failed> {
        let response = self
            .http
            .get(format!("{}/api/session{path}", self.base))
            .bearer_auth(self.token()?)
            .send()?;
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(refused(response))
        }
    }

    /// Store a copy of the files under `root` that `manifest` lists.
    pub fn send(
        &self,
        kind: SnapshotKind,
        root: &Path,
        manifest: &Manifest,
    ) -> Result<SnapshotInfo, CopyError> {
        let failed = |f: Failed| CopyError::Failed(f.why);
        // `SnapshotUpload`, borrowing the manifest.
        #[derive(serde::Serialize)]
        struct Upload<'a> {
            kind: SnapshotKind,
            manifest: &'a Manifest,
        }
        let body = serde_json::to_vec(&Upload { kind, manifest })
            .map_err(|e| CopyError::Failed(e.to_string()))?;
        let by_hash: HashMap<&str, &FileEntry> = manifest
            .files
            .iter()
            .map(|f| (f.sha256.as_str(), f))
            .collect();
        for _ in 0..ROUNDS {
            let response = self
                .http
                .post(format!("{}/api/session/snapshots", self.base))
                .bearer_auth(self.token().map_err(failed)?)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.clone())
                .send()
                .map_err(|e| CopyError::Failed(e.to_string()))?;
            let status = response.status().as_u16();
            if status == 413 {
                let over: OverLimit = read(response).map_err(failed)?;
                return Err(CopyError::Over(over));
            }
            if !response.status().is_success() {
                return Err(CopyError::Refused(
                    status,
                    response.text().unwrap_or_default().trim().to_owned(),
                ));
            }
            let reply: SnapshotReply = read(response).map_err(failed)?;
            if let Some(info) = reply.snapshot {
                return Ok(info);
            }
            for sha in &reply.missing {
                let Some(file) = by_hash.get(sha.as_str()) else {
                    continue;
                };
                self.put(root, file).map_err(failed)?;
            }
        }
        Err(CopyError::Failed(
            "files kept changing as they were sent".into(),
        ))
    }

    /// Submit: `submission` (its files under `submission_root`) to be
    /// graded, with `snapshot` (the whole workspace under `root`) kept
    /// beside it. Like a copy: the manifests, then only the contents the api
    /// lacks, then the manifests again.
    pub fn submit(
        &self,
        root: &Path,
        snapshot: &Manifest,
        submission_root: &Path,
        submission: &Manifest,
        submitted_at: Option<String>,
    ) -> Result<WorkspaceSubmitted, CopyError> {
        let failed = |f: Failed| CopyError::Failed(f.why);
        let body = serde_json::to_vec(&WorkspaceSubmit {
            snapshot: snapshot.clone(),
            submission: submission.clone(),
            submitted_at,
        })
        .map_err(|e| CopyError::Failed(e.to_string()))?;
        let mut by_hash: HashMap<&str, (&Path, &FileEntry)> = HashMap::new();
        for f in &snapshot.files {
            by_hash.insert(f.sha256.as_str(), (root, f));
        }
        for f in &submission.files {
            by_hash.insert(f.sha256.as_str(), (submission_root, f));
        }
        for _ in 0..ROUNDS {
            let response = self
                .http
                .post(format!("{}/api/session/submissions", self.base))
                .bearer_auth(self.token().map_err(failed)?)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.clone())
                .send()
                .map_err(|e| CopyError::Failed(e.to_string()))?;
            let status = response.status().as_u16();
            if status == 413 {
                let text = response.text().unwrap_or_default();
                return Err(match serde_json::from_str::<OverLimit>(&text) {
                    Ok(over) => CopyError::Over(over),
                    Err(_) => CopyError::Refused(413, said(&text)),
                });
            }
            if !response.status().is_success() {
                let text = response.text().unwrap_or_default();
                return Err(CopyError::Refused(status, said(&text)));
            }
            let reply: WorkspaceSubmitReply = read(response).map_err(failed)?;
            if let Some(done) = reply.submitted {
                return Ok(done);
            }
            for sha in &reply.missing {
                if let Some((from, file)) = by_hash.get(sha.as_str()) {
                    self.put(from, file).map_err(failed)?;
                }
            }
        }
        Err(CopyError::Failed(
            "files kept changing as they were sent".into(),
        ))
    }

    /// Send one file's contents. One that changed since it was hashed is
    /// refused (400): the next round sends it again, or the next copy.
    fn put(&self, root: &Path, file: &FileEntry) -> Result<(), Failed> {
        let opened = std::fs::File::open(root.join(&file.path)).map_err(|e| Failed {
            status: None,
            why: format!("reading {}: {e}", file.path),
        })?;
        let response = self
            .http
            .put(format!("{}/api/session/blobs/{}", self.base, file.sha256))
            .bearer_auth(self.token()?)
            .body(opened)
            .send()?;
        match response.status().as_u16() {
            s if (200..300).contains(&s) => Ok(()),
            400 => Ok(()),
            _ => Err(refused(response)),
        }
    }

    /// The student's copies at this assignment.
    pub fn list(&self) -> Result<Vec<SnapshotInfo>, Failed> {
        read(self.get("/snapshots")?)
    }

    pub fn manifest(&self, id: i64) -> Result<RestoreManifest, Failed> {
        read(self.get(&format!("/snapshots/{id}"))?)
    }

    /// The attempt's latest checkpoint, if it has one.
    pub fn checkpoint(&self) -> Result<Option<RestoreManifest>, Failed> {
        match self.get("/checkpoint") {
            Ok(r) => read(r).map(Some),
            Err(Failed {
                status: Some(404), ..
            }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The attempt's terminal record so far, and the limit.
    pub fn record(&self) -> Result<RecordState, Failed> {
        read(self.get("/record")?)
    }

    /// Save the attempt's terminal record (`record`, as JSON).
    pub fn save_record(&self, record: &[u8], finished: bool) -> Result<RecordSaved, Failed> {
        let mut body = format!(r#"{{"final":{finished},"record":"#).into_bytes();
        body.extend_from_slice(record);
        body.push(b'}');
        let response = self
            .http
            .put(format!("{}/api/session/record", self.base))
            .bearer_auth(self.token()?)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()?;
        if response.status().is_success() {
            read(response)
        } else {
            Err(refused(response))
        }
    }

    /// Copy `id`'s file with this hash into `to`.
    pub fn fetch(&self, id: i64, sha256: &str, to: &Path) -> Result<(), Failed> {
        let mut response = self.get(&format!("/snapshots/{id}/blobs/{sha256}"))?;
        let io = |e: std::io::Error| Failed {
            status: None,
            why: format!("writing {}: {e}", to.display()),
        };
        let mut file = std::fs::File::create(to).map_err(io)?;
        response.copy_to(&mut file)?;
        file.flush().map_err(io)
    }
}
