//! Shared helpers of the Postgres-backed archive tests: an in-memory GitHub, a
//! throwaway database, document seeding and a bare git remote.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use async_trait::async_trait;
use lanka_ingest::docs::gh::{Asset, Gh, GhError, Release};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Executor, PgConnection, PgPool};

pub const COLLECTION: &str = "lk-gazette-extraordinary";

// ── an in-memory GitHub ────────────────────────────────────────────────────

#[derive(Default)]
pub struct FakeState {
    pub next_id: u64,
    /// Whether `repo_is_private` reports this repository as private (default: false = public).
    pub is_private: bool,
    /// Number of times `repo_is_private` was invoked.
    pub repo_is_private_calls: u64,
    /// If set, once `repo_is_private_calls` exceeds this count, `repo_is_private` returns `false`.
    pub flip_public_after_calls: Option<u64>,
    /// tag -> (release id, assets)
    pub releases: BTreeMap<String, (u64, Vec<Asset>)>,
    /// asset id -> stored bytes (for authenticated `download_asset`).
    pub blobs: BTreeMap<u64, Vec<u8>>,
    /// asset id -> corrupted bytes returned by `download_asset` (for mismatch tests).
    pub download_override: BTreeMap<u64, Vec<u8>>,
    pub uploads: Vec<(String, String)>,
    pub deleted_assets: Vec<String>,
    /// (old name, new name) of every rename.
    pub renamed_assets: Vec<(String, String)>,
    pub deleted_releases: Vec<String>,
    pub created_releases: Vec<String>,
    /// the first upload of these names is reported with a wrong digest
    pub corrupt_once: HashSet<String>,
    /// uploads of these names fail (HTTP 500), every time
    pub fail_uploads: HashSet<String>,
    /// `repo_is_private` fails (HTTP 502) instead of answering
    pub private_check_fails: bool,
    /// the next rename *to* one of these names fails (HTTP 500), once
    pub fail_rename_once: HashSet<String>,
}

#[derive(Default)]
pub struct FakeGh(pub Mutex<FakeState>);

impl FakeGh {
    /// A fake GitHub repository reported as `private: true`.
    pub fn private() -> Self {
        let g = Self::default();
        g.state().is_private = true;
        g
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.0.lock().expect("fake state")
    }

    pub fn preseed(&self, tag: &str, name: &str, digest_hex: &str, size: u64) {
        let mut st = self.state();
        st.next_id += 1;
        let id = st.next_id;
        let rel = st
            .releases
            .entry(tag.to_owned())
            .or_insert((id + 1000, Vec::new()));
        rel.1.push(Asset {
            id,
            name: name.to_owned(),
            size,
            digest: Some(format!("sha256:{digest_hex}")),
            state: "uploaded".to_owned(),
        });
    }

    pub fn assets(&self, tag: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .state()
            .releases
            .get(tag)
            .map(|r| r.1.iter().map(|a| a.name.clone()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    pub fn asset(&self, tag: &str, name: &str) -> Asset {
        self.state().releases[tag]
            .1
            .iter()
            .find(|a| a.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("{tag}/{name} not on the fake"))
    }
}

#[async_trait]
impl Gh for FakeGh {
    async fn release_by_tag(&self, tag: &str) -> Result<Option<Release>, GhError> {
        Ok(self.state().releases.get(tag).map(|r| Release {
            id: r.0,
            tag_name: tag.to_owned(),
        }))
    }

    async fn create_release(&self, tag: &str, _t: &str, _n: &str) -> Result<Release, GhError> {
        let mut st = self.state();
        st.next_id += 1;
        let id = st.next_id + 1000;
        st.releases.insert(tag.to_owned(), (id, Vec::new()));
        st.created_releases.push(tag.to_owned());
        Ok(Release {
            id,
            tag_name: tag.to_owned(),
        })
    }

    async fn list_assets(&self, release_id: u64) -> Result<Vec<Asset>, GhError> {
        Ok(self
            .state()
            .releases
            .values()
            .find(|r| r.0 == release_id)
            .map(|r| r.1.clone())
            .unwrap_or_default())
    }

    async fn get_asset(&self, asset_id: u64) -> Result<Asset, GhError> {
        self.state()
            .releases
            .values()
            .flat_map(|r| &r.1)
            .find(|a| a.id == asset_id)
            .cloned()
            .ok_or(GhError::NotFound)
    }

    async fn upload_asset(
        &self,
        release_id: u64,
        name: &str,
        path: &Path,
    ) -> Result<Asset, GhError> {
        let data = std::fs::read(path).map_err(|e| GhError::Other(e.into()))?;
        let mut st = self.state();
        if st.fail_uploads.contains(name) {
            return Err(GhError::Http {
                status: 500,
                message: "upload failed".into(),
            });
        }
        st.next_id += 1;
        let id = st.next_id;
        let corrupt = st.corrupt_once.remove(name);
        let digest = if corrupt {
            "0".repeat(64)
        } else {
            hex::encode(Sha256::digest(&data))
        };
        let (tag, rel) = st
            .releases
            .iter_mut()
            .find(|(_, r)| r.0 == release_id)
            .ok_or(GhError::NotFound)?;
        if rel.1.iter().any(|a| a.name == name) {
            return Err(GhError::AlreadyExists);
        }
        let asset = Asset {
            id,
            name: name.to_owned(),
            size: data.len() as u64,
            digest: Some(format!("sha256:{digest}")),
            state: "uploaded".to_owned(),
        };
        rel.1.push(asset.clone());
        let tag = tag.clone();
        st.blobs.insert(id, data);
        st.uploads.push((tag, name.to_owned()));
        Ok(asset)
    }

    async fn delete_asset(&self, asset_id: u64) -> Result<(), GhError> {
        let mut st = self.state();
        let mut gone = Vec::new();
        for r in st.releases.values_mut() {
            r.1.retain(|a| {
                if a.id == asset_id {
                    gone.push(a.name.clone());
                    false
                } else {
                    true
                }
            });
        }
        st.deleted_assets.extend(gone);
        // a deleted asset is gone for downloads too: GitHub answers 404
        st.blobs.remove(&asset_id);
        st.download_override.remove(&asset_id);
        Ok(())
    }

    async fn rename_asset(&self, asset_id: u64, name: &str) -> Result<Asset, GhError> {
        let mut st = self.state();
        if st.fail_rename_once.remove(name) {
            return Err(GhError::Http {
                status: 500,
                message: "rename failed".into(),
            });
        }
        let rel = st
            .releases
            .values_mut()
            .find(|r| r.1.iter().any(|a| a.id == asset_id))
            .ok_or(GhError::NotFound)?;
        if rel.1.iter().any(|a| a.name == name && a.id != asset_id) {
            return Err(GhError::AlreadyExists);
        }
        let a = rel
            .1
            .iter_mut()
            .find(|a| a.id == asset_id)
            .ok_or(GhError::NotFound)?;
        let old = std::mem::replace(&mut a.name, name.to_owned());
        let out = a.clone();
        st.renamed_assets.push((old, name.to_owned()));
        Ok(out)
    }

    async fn delete_release(&self, release_id: u64, tag: &str) -> Result<(), GhError> {
        let mut st = self.state();
        st.releases.retain(|_, r| r.0 != release_id);
        st.deleted_releases.push(tag.to_owned());
        Ok(())
    }

    async fn repo_is_private(&self) -> Result<bool, GhError> {
        let mut st = self.state();
        st.repo_is_private_calls += 1;
        if st.private_check_fails {
            return Err(GhError::Http {
                status: 502,
                message: "bad gateway".into(),
            });
        }
        if let Some(limit) = st.flip_public_after_calls
            && st.repo_is_private_calls > limit
        {
            return Ok(false);
        }
        Ok(st.is_private)
    }

    async fn list_releases(&self) -> Result<Vec<Release>, GhError> {
        Ok(self
            .state()
            .releases
            .iter()
            .rev()
            .map(|(tag, r)| Release {
                id: r.0,
                tag_name: tag.clone(),
            })
            .collect())
    }

    async fn download_asset(&self, asset_id: u64, dest: &Path) -> Result<(), GhError> {
        let bytes = {
            let st = self.state();
            st.download_override
                .get(&asset_id)
                .or_else(|| st.blobs.get(&asset_id))
                .cloned()
                .ok_or(GhError::NotFound)?
        };
        std::fs::write(dest, bytes).map_err(|e| GhError::Other(e.into()))?;
        Ok(())
    }
}

// ── helpers ────────────────────────────────────────────────────────────────

pub async fn with_database<F, Fut>(tag: &str, f: F)
where
    F: FnOnce(String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_it_{tag}_{}", std::process::id());
    let mut admin = PgConnection::connect(&admin_url)
        .await
        .expect("connect admin");
    let drop = format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)");
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop.clone())))
        .await
        .expect("drop");
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE {db}"
        ))))
        .await
        .expect("create");
    let base = admin_url
        .rsplit_once('/')
        .map_or(admin_url.as_str(), |(b, _)| b);
    let result = tokio::spawn(f(format!("{base}/{db}"))).await;
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
        .await
        .expect("drop test database");
    if let Err(e) = result {
        std::panic::resume_unwind(e.into_panic());
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git");
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub async fn seed_doc(pool: &PgPool, doc_id: &str, number: &str, issued: &str) {
    sqlx::query(
        "INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title,
                                    upstream_id, meta_hash, kind)
         VALUES ($1, $2, $3, '01', $4::date, '{\"en\": \"A title\"}', $5, 'h', 'appointments')",
    )
    .bind(doc_id)
    .bind(COLLECTION)
    .bind(number)
    .bind(issued)
    .bind(format!("up-{doc_id}"))
    .execute(pool)
    .await
    .expect("document");
    sqlx::query(
        "INSERT INTO docs.document_revisions (doc_id, seen_at, meta_hash, record)
         VALUES ($1, now(), 'h', '{\"title\": \"A title\"}')",
    )
    .bind(doc_id)
    .execute(pool)
    .await
    .expect("revision");
}

pub async fn seed_file(pool: &PgPool, doc_id: &str, lang: &str, status: &str) {
    sqlx::query(
        "INSERT INTO docs.files (doc_id, lang, upstream_path, status) VALUES ($1, $2, $3, $4)",
    )
    .bind(doc_id)
    .bind(lang)
    .bind(format!("extra-gazette-content/{doc_id} ({lang}).pdf"))
    .bind(status)
    .execute(pool)
    .await
    .expect("file");
}

pub fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// A bare remote and a working clone with one commit.
pub fn make_repo(root: &Path) -> (PathBuf, PathBuf) {
    let bare = root.join("remote.git");
    let work = root.join("archive");
    std::fs::create_dir_all(&work).expect("work dir");
    let o = Command::new("git")
        .args(["init", "--bare", "-b", "main"])
        .arg(&bare)
        .output()
        .expect("git init --bare");
    assert!(o.status.success());
    git(&work, &["init", "-b", "main"]);
    git(&work, &["config", "user.email", "archive@example.org"]);
    git(&work, &["config", "user.name", "Archive Test"]);
    git(&work, &["config", "commit.gpgsign", "false"]);
    git(
        &work,
        &["remote", "add", "origin", bare.to_str().expect("path")],
    );
    std::fs::write(work.join("NOTICE.md"), "licence\n").expect("notice");
    git(&work, &["add", "NOTICE.md"]);
    git(&work, &["commit", "-m", "docs: notice"]);
    git(&work, &["push", "-u", "origin", "main"]);
    (bare, work)
}

pub fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
