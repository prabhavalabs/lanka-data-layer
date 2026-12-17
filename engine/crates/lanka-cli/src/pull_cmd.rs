//! `lanka pull` (user, 06 §5): download a release's bulk files and verify
//! every byte against the manifest's sha256. Needs no database.
//!
//! ```text
//! lanka pull                                   every `bulk` dataset of the current release
//! lanka pull --dataset dcs-census-2024-population --dataset …
//! lanka pull --release 20261205.1 --dir ./lanka-data
//! lanka pull --base file:///srv/lanka/store    a store directory (mirrors, tests)
//! ```
//!
//! Files land in `<dir>/<release>/datasets/<id>/<dsv>/…` beside the
//! release's `manifest.json` and `CHANGELOG.md`; `<dir>` defaults to
//! `$XDG_DATA_HOME/lanka` (else `~/.local/share/lanka`). A file already
//! present with the right hash is kept, so a re-run resumes. Without
//! `--dataset` only `bulk`-tier datasets are fetched: `api`-tier datasets
//! are single-dataset downloads (02 §8) and come only when named.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use futures::StreamExt;
use lanka_export::datasets::manifest::safe_segment;
use lanka_export::datasets::{DL_PREFIX, FileEntry, Latest, MANIFEST_VERSION, Manifest, Tier};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

pub const DEFAULT_BASE: &str = "https://lanka-data-layer.prabhavalabs.com";

#[derive(Args, Debug, Clone)]
pub struct PullArgs {
    /// Datasets to fetch (repeatable). Default: every dataset of the release
    /// that may be redistributed in bulk.
    #[arg(long = "dataset")]
    pub datasets: Vec<String>,
    /// The release (`data_version`); default the current one.
    #[arg(long)]
    pub release: Option<String>,
    /// Where to put the files (a `<release>/` directory is made inside).
    #[arg(long, env = "LANKA_DATA_HOME")]
    pub dir: Option<PathBuf>,
    /// Site to download from (`https://…`), or a store directory (`file:///…`).
    #[arg(long, env = "LANKA_DL_BASE", default_value = DEFAULT_BASE)]
    pub base: String,
    /// List what would be fetched; download nothing.
    #[arg(long)]
    pub dry_run: bool,
}

/// Where downloads come from.
enum Base {
    Http {
        client: reqwest::Client,
        origin: String,
    },
    /// A store root: `/dl/<x>` is `<root>/<x>`.
    File(PathBuf),
}

/// `/dl/…` path of a manifest URL, checked: no traversal, no query.
fn dl_rel(url: &str) -> Result<&str> {
    let rel = url
        .strip_prefix(DL_PREFIX)
        .with_context(|| format!("{url:?} is not under {DL_PREFIX}"))?;
    ensure!(
        rel.split('/').all(safe_segment),
        "unsafe download path {url:?}"
    );
    Ok(rel)
}

impl Base {
    fn parse(s: &str) -> Result<Self> {
        if let Some(p) = s.strip_prefix("file://") {
            return Ok(Self::File(PathBuf::from(p)));
        }
        if s.starts_with("https://") || s.starts_with("http://") {
            let client = reqwest::Client::builder()
                .tls_backend_rustls()
                .user_agent(concat!("lanka-cli/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(30))
                .read_timeout(Duration::from_secs(120))
                // Bytes exactly as stored: the sha256 is of the file, not of a re-encoding.
                .no_gzip()
                .build()?;
            return Ok(Self::Http {
                client,
                origin: s.trim_end_matches('/').to_owned(),
            });
        }
        let p = PathBuf::from(s);
        ensure!(
            p.is_dir(),
            "--base {s:?}: expected https://…, http://… or file:///…"
        );
        Ok(Self::File(p))
    }

    async fn get(&self, url: &str) -> Result<Vec<u8>> {
        let rel = dl_rel(url)?;
        match self {
            Self::Http { client, origin } => {
                let r = client
                    .get(format!("{origin}{url}"))
                    .send()
                    .await
                    .with_context(|| format!("GET {origin}{url}"))?;
                let status = r.status();
                ensure!(status.is_success(), "GET {origin}{url}: HTTP {status}");
                Ok(r.bytes().await?.to_vec())
            }
            Self::File(root) => {
                let p = root.join(rel);
                tokio::fs::read(&p)
                    .await
                    .with_context(|| format!("reading {}", p.display()))
            }
        }
    }

    /// Streams `url` into `dest`, hashing; returns (sha256 hex, bytes).
    async fn download(&self, url: &str, dest: &Path) -> Result<(String, u64)> {
        let rel = dl_rel(url)?;
        let mut out = tokio::fs::File::create(dest)
            .await
            .with_context(|| format!("creating {}", dest.display()))?;
        let mut h = Sha256::new();
        let mut n = 0u64;
        match self {
            Self::Http { client, origin } => {
                let r = client
                    .get(format!("{origin}{url}"))
                    .send()
                    .await
                    .with_context(|| format!("GET {origin}{url}"))?;
                let status = r.status();
                ensure!(status.is_success(), "GET {origin}{url}: HTTP {status}");
                let mut body = r.bytes_stream();
                while let Some(chunk) = body.next().await {
                    let chunk = chunk.with_context(|| format!("reading {origin}{url}"))?;
                    h.update(&chunk);
                    n += chunk.len() as u64;
                    out.write_all(&chunk).await?;
                }
            }
            Self::File(root) => {
                use tokio::io::AsyncReadExt;
                let src = root.join(rel);
                let mut f = tokio::fs::File::open(&src)
                    .await
                    .with_context(|| format!("opening {}", src.display()))?;
                let mut buf = vec![0u8; 1 << 20];
                loop {
                    let k = f.read(&mut buf).await?;
                    if k == 0 {
                        break;
                    }
                    h.update(&buf[..k]);
                    n += k as u64;
                    out.write_all(&buf[..k]).await?;
                }
            }
        }
        out.sync_all().await?;
        Ok((to_hex(&h.finalize()), n))
    }
}

fn default_dir() -> Result<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        return Ok(PathBuf::from(x).join("lanka"));
    }
    let home = std::env::var_os("HOME").context("HOME is not set; pass --dir")?;
    Ok(PathBuf::from(home).join(".local/share/lanka"))
}

fn to_hex(b: &[u8]) -> String {
    use std::fmt::Write as _;
    b.iter().fold(String::with_capacity(64), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

fn sha_hex(b: &[u8]) -> String {
    to_hex(&Sha256::digest(b))
}

async fn file_sha(p: &Path) -> Option<(String, u64)> {
    lanka_export::datasets::file_sha256(p).await.ok()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PullReport {
    pub release: String,
    pub root: PathBuf,
    pub datasets: Vec<String>,
    pub fetched: usize,
    pub kept: usize,
    pub bytes: u64,
}

/// Fetches one file into `dest`, verified; keeps a correct existing copy.
async fn fetch(base: &Base, f: &FileEntry, dest: &Path, r: &mut PullReport) -> Result<()> {
    if let Some((sha, n)) = file_sha(dest).await
        && sha == f.sha256
        && n == f.bytes
    {
        r.kept += 1;
        return Ok(());
    }
    let dir = dest.parent().context("no parent")?;
    tokio::fs::create_dir_all(dir).await?;
    let part = dir.join(format!(".{}.part", f.name));
    let res = base.download(&f.url, &part).await;
    let (sha, n) = match res {
        Ok(x) => x,
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
    };
    if sha != f.sha256 || n != f.bytes {
        let _ = tokio::fs::remove_file(&part).await;
        bail!(
            "{}: checksum mismatch (got {n} bytes sha256 {sha}, manifest says {} bytes sha256 {})",
            f.url,
            f.bytes,
            f.sha256
        );
    }
    tokio::fs::rename(&part, dest).await?;
    r.fetched += 1;
    r.bytes += n;
    Ok(())
}

pub async fn pull(a: &PullArgs) -> Result<PullReport> {
    let base = Base::parse(&a.base)?;
    let (manifest_bytes, release) = match &a.release {
        Some(v) => {
            ensure!(safe_segment(v), "invalid release {v:?}");
            let url = format!("{DL_PREFIX}releases/{v}/manifest.json");
            (base.get(&url).await?, v.clone())
        }
        None => {
            let latest: Latest = serde_json::from_slice(
                &base
                    .get(&format!("{DL_PREFIX}releases/latest.json"))
                    .await
                    .context("no current release published (latest.json)")?,
            )
            .context("latest.json is not a release pointer")?;
            let bytes = base.get(&latest.manifest).await?;
            ensure!(
                sha_hex(&bytes) == latest.manifest_sha256,
                "{}: checksum mismatch against latest.json",
                latest.manifest
            );
            (bytes, latest.release)
        }
    };
    let m: Manifest = serde_json::from_slice(&manifest_bytes)
        .context("manifest.json is not a release manifest")?;
    ensure!(
        m.manifest_version <= MANIFEST_VERSION,
        "manifest version {} is newer than this lanka ({MANIFEST_VERSION}); upgrade the CLI",
        m.manifest_version
    );
    ensure!(
        m.release == release && safe_segment(&m.release),
        "manifest is for release {:?}, not {release:?}",
        m.release
    );

    let chosen: Vec<_> = if a.datasets.is_empty() {
        m.datasets
            .iter()
            .filter(|d| d.in_aggregate && !d.files.is_empty())
            .collect()
    } else {
        let mut v = Vec::new();
        for id in &a.datasets {
            let Some(d) = m.datasets.iter().find(|d| &d.id == id) else {
                bail!("dataset {id:?} is not in release {release}");
            };
            if d.files.is_empty() {
                bail!(
                    "dataset {id:?} has no files in release {release} ({}): {}",
                    d.redistribution.as_str(),
                    d.note.as_deref().unwrap_or("no files")
                );
            }
            v.push(d);
        }
        v
    };

    let root = a.dir.clone().map_or_else(default_dir, Ok)?.join(&release);
    let mut r = PullReport {
        release: release.clone(),
        root: root.clone(),
        datasets: chosen.iter().map(|d| d.id.clone()).collect(),
        ..PullReport::default()
    };
    if a.dry_run {
        for d in &chosen {
            for f in &d.files {
                println!("{}\t{}\t{}", d.id, f.bytes, f.url);
            }
        }
        return Ok(r);
    }
    for d in &chosen {
        ensure!(
            safe_segment(&d.id) && safe_segment(&d.dsv),
            "unsafe dataset id or dsv in the manifest: {:?} {:?}",
            d.id,
            d.dsv
        );
        let dir = root.join("datasets").join(&d.id).join(&d.dsv);
        for f in &d.files {
            ensure!(safe_segment(&f.name), "unsafe file name {:?}", f.name);
            fetch(&base, f, &dir.join(&f.name), &mut r)
                .await
                .with_context(|| format!("dataset {}", d.id))?;
        }
        if d.redistribution == Tier::Api {
            eprintln!(
                "note: {} may not be redistributed in aggregate; see its README.md",
                d.id
            );
        }
    }
    for f in &m.files {
        ensure!(safe_segment(&f.name), "unsafe file name {:?}", f.name);
        fetch(&base, f, &root.join(&f.name), &mut r).await?;
    }
    tokio::fs::create_dir_all(&root).await?;
    tokio::fs::write(root.join("manifest.json"), &manifest_bytes).await?;
    Ok(r)
}

pub async fn run(a: PullArgs) -> Result<()> {
    let r = pull(&a).await?;
    if !a.dry_run {
        println!(
            "release {}: {} dataset(s), {} file(s) fetched ({} bytes), {} already present, all sha256-verified\n{}",
            r.release,
            r.datasets.len(),
            r.fetched,
            r.bytes,
            r.kept,
            r.root.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use axum::extract::{Path as AxPath, State};
    use axum::http::StatusCode;
    use axum::routing::get;
    use lanka_export::datasets::DatasetEntry;

    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lanka-pull-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap_or_else(|e| panic!("{e}"));
        d
    }

    fn put(store: &Path, rel: &str, body: &[u8]) -> FileEntry {
        let p = store.join(rel);
        std::fs::create_dir_all(p.parent().unwrap_or(store)).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(&p, body).unwrap_or_else(|e| panic!("{e}"));
        FileEntry {
            name: rel.rsplit('/').next().unwrap_or(rel).to_owned(),
            url: format!("/dl/{rel}"),
            bytes: body.len() as u64,
            sha256: sha_hex(body),
            media_type: "application/octet-stream".into(),
            compression: None,
        }
    }

    fn entry(id: &str, tier: Tier, files: Vec<FileEntry>) -> DatasetEntry {
        DatasetEntry {
            id: id.into(),
            title: id.into(),
            kind: "indicators".into(),
            dsv: "dsv_1".into(),
            vintage: None,
            first_release: "20261205.1".into(),
            rows: 1,
            redistribution: tier,
            in_aggregate: tier.in_aggregate(),
            licences: Vec::new(),
            sources: Vec::new(),
            attribution: Vec::new(),
            path: None,
            files,
            note: None,
        }
    }

    /// A store with a bulk dataset, an api dataset, a link dataset, a
    /// manifest, a changelog and latest.json.
    fn store(name: &str) -> (PathBuf, BTreeMap<String, Vec<u8>>) {
        let s = tmp(name);
        let mut bodies = BTreeMap::new();
        let a = b"dataset,indicator\r\nbulk-a,x\r\n".to_vec();
        let b = b"api data".to_vec();
        let fa = put(&s, "datasets/bulk-a/dsv_1/data.csv.gz", &a);
        let fr = put(&s, "datasets/bulk-a/dsv_1/README.md", b"# A\n");
        let fb = put(&s, "datasets/api-b/dsv_1/data.csv.gz", &b);
        let ch = put(&s, "releases/20261205.1/CHANGELOG.md", b"# changes\n");
        bodies.insert("bulk-a".into(), a);
        bodies.insert("api-b".into(), b);
        let m = Manifest {
            manifest_version: MANIFEST_VERSION,
            release: "20261205.1".into(),
            created_at: "2026-12-05T06:00:00Z".into(),
            previous_release: None,
            notes: None,
            files: vec![ch],
            datasets: vec![
                entry("bulk-a", Tier::Bulk, vec![fa, fr]),
                entry("api-b", Tier::Api, vec![fb]),
                entry("link-c", Tier::Link, Vec::new()),
            ],
        };
        let mb = serde_json::to_vec_pretty(&m).unwrap_or_default();
        let mf = put(&s, "releases/20261205.1/manifest.json", &mb);
        let latest = Latest {
            release: "20261205.1".into(),
            created_at: m.created_at.clone(),
            manifest: mf.url,
            manifest_sha256: mf.sha256,
            manifest_bytes: mf.bytes,
            changelog: "/dl/releases/20261205.1/CHANGELOG.md".into(),
        };
        put(
            &s,
            "releases/latest.json",
            &serde_json::to_vec(&latest).unwrap_or_default(),
        );
        (s, bodies)
    }

    async fn serve(root: PathBuf) -> String {
        async fn file(
            State(root): State<PathBuf>,
            AxPath(rest): AxPath<String>,
        ) -> Result<Vec<u8>, StatusCode> {
            if rest.split('/').any(|s| s == "..") {
                return Err(StatusCode::BAD_REQUEST);
            }
            tokio::fs::read(root.join(rest))
                .await
                .map_err(|_| StatusCode::NOT_FOUND)
        }
        let app = axum::Router::new()
            .route("/dl/{*rest}", get(file))
            .with_state(root);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let addr = l.local_addr().unwrap_or_else(|e| panic!("{e}"));
        tokio::spawn(async move {
            let _ = axum::serve(l, app).await;
        });
        format!("http://{addr}")
    }

    fn args(base: &str, dir: &Path, datasets: &[&str]) -> PullArgs {
        PullArgs {
            datasets: datasets.iter().map(|s| (*s).to_owned()).collect(),
            release: None,
            dir: Some(dir.to_path_buf()),
            base: base.to_owned(),
            dry_run: false,
        }
    }

    #[tokio::test]
    async fn pulls_over_http_verifies_and_resumes() {
        let (s, bodies) = store("store-http");
        let base = serve(s.clone()).await;
        let out = tmp("out-http");
        let r = pull(&args(&base, &out, &[]))
            .await
            .unwrap_or_else(|e| panic!("{e:#}"));
        // Only the bulk dataset without --dataset.
        assert_eq!(r.datasets, vec!["bulk-a".to_owned()]);
        assert_eq!((r.fetched, r.kept), (3, 0));
        let root = out.join("20261205.1");
        assert_eq!(
            std::fs::read(root.join("datasets/bulk-a/dsv_1/data.csv.gz")).unwrap_or_default(),
            bodies["bulk-a"]
        );
        assert!(root.join("manifest.json").is_file());
        assert!(root.join("CHANGELOG.md").is_file());
        assert!(!root.join("datasets/api-b").exists());

        // A re-run keeps what is there; the api dataset comes when named.
        let r = pull(&args(&base, &out, &["bulk-a", "api-b"]))
            .await
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!((r.fetched, r.kept), (1, 3));
        assert!(root.join("datasets/api-b/dsv_1/data.csv.gz").is_file());

        // A link-tier dataset has no files; an unknown one is an error.
        let e = pull(&args(&base, &out, &["link-c"])).await.err();
        assert!(format!("{e:?}").contains("has no files"), "{e:?}");
        let e = pull(&args(&base, &out, &["nope"])).await.err();
        assert!(format!("{e:?}").contains("not in release"), "{e:?}");

        // A corrupted file on the server is refused and not kept.
        std::fs::write(s.join("datasets/api-b/dsv_1/data.csv.gz"), b"api dat4").unwrap_or_default();
        let out2 = tmp("out-bad");
        let e = pull(&args(&base, &out2, &["api-b"])).await.err();
        assert!(format!("{e:?}").contains("checksum mismatch"), "{e:?}");
        assert!(
            !out2
                .join("20261205.1/datasets/api-b/dsv_1/data.csv.gz")
                .exists()
        );
        let _ = std::fs::remove_dir_all(&s);
        let _ = std::fs::remove_dir_all(&out);
        let _ = std::fs::remove_dir_all(&out2);
    }

    #[tokio::test]
    async fn pulls_a_pinned_release_from_a_store_directory() {
        let (s, bodies) = store("store-file");
        let out = tmp("out-file");
        let mut a = args(&format!("file://{}", s.display()), &out, &["api-b"]);
        a.release = Some("20261205.1".into());
        let r = pull(&a).await.unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(r.fetched, 2);
        assert_eq!(
            std::fs::read(out.join("20261205.1/datasets/api-b/dsv_1/data.csv.gz"))
                .unwrap_or_default(),
            bodies["api-b"]
        );
        a.release = Some("../etc".into());
        assert!(pull(&a).await.is_err());
        let _ = std::fs::remove_dir_all(&s);
        let _ = std::fs::remove_dir_all(&out);
    }

    #[test]
    fn manifest_urls_are_confined_to_dl() {
        assert_eq!(
            dl_rel("/dl/datasets/a/dsv_1/data.parquet").ok(),
            Some("datasets/a/dsv_1/data.parquet")
        );
        for bad in [
            "/v2/x",
            "/dl/../etc/passwd",
            "/dl/datasets//x",
            "/dl/datasets/a?b=c",
            "https://evil/dl/x",
        ] {
            assert!(dl_rel(bad).is_err(), "{bad}");
        }
    }
}
