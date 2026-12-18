//! Read-through for archived PDFs (13 §1.4, ADR 0028).
//!
//! GitHub is the only permanent home of the PDFs; the store holds a copy only
//! until `lanka docs prune-local` removes it. Code that needs the bytes of a
//! gazette (civic extraction, text re-extraction) asks [`pdf`] or
//! [`ensure_local`] instead of reading the store directly: when the blob is
//! gone, it is fetched from the file's stable GitHub URL, its SHA-256 and size
//! are checked against the database, and it is cached in the store again
//! (`docs.files.local = true`), where the next prune will find it.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use futures::StreamExt;
use lanka_store::{BlobRef, BlobStore, Ns};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::AsyncWriteExt;

use super::files::blob_ref;

#[derive(sqlx::FromRow)]
struct Row {
    status: String,
    sha256: Option<String>,
    bytes: Option<i64>,
    mirror_repo: Option<String>,
    mirror_tag: Option<String>,
    mirror_asset: Option<String>,
    mirror_asset_id: Option<i64>,
    mirror_url: Option<String>,
    mirror_verified_at: Option<chrono::DateTime<chrono::Utc>>,
    mirror_sha256: Option<String>,
}

/// Downloads `url` into a scratch file of the store and checks it is exactly
/// `sha256_hex` and `bytes` long (`bytes` = 0: length not checked). Returns the
/// scratch file, which the caller adopts into a namespace or deletes. Retries
/// twice on network errors and 5xx/429 answers; a wrong checksum is final.
pub async fn download_verified(
    store: &dyn BlobStore,
    http: &reqwest::Client,
    url: &str,
    sha256_hex: &str,
    bytes: i64,
) -> Result<(std::path::PathBuf, [u8; 32], u64)> {
    let want = blob_ref(sha256_hex, bytes)?;
    let mut last = anyhow!("no attempt");
    for (i, pause) in [0u64, 5, 30].into_iter().enumerate() {
        if i > 0 {
            tokio::time::sleep(Duration::from_secs(pause)).await;
        }
        match download_once(store, http, url, &want).await {
            Ok(b) => return Ok(b),
            Err(Fetch::Fatal(e)) => return Err(e),
            Err(Fetch::Retry(e)) => {
                tracing::warn!(error = %format!("{e:#}"), url, "read-through failed; retrying");
                last = e;
            }
        }
    }
    Err(last.context(format!("fetching {url}")))
}

/// Downloads `url` into the store as a raw blob and checks it is exactly
/// `sha256_hex` and `bytes` long (the blob is only adopted when it is).
pub async fn fetch_into_store(
    store: &dyn BlobStore,
    http: &reqwest::Client,
    url: &str,
    sha256_hex: &str,
    bytes: i64,
) -> Result<BlobRef> {
    let (tmp, sha, len) = download_verified(store, http, url, sha256_hex, bytes).await?;
    let (blob, _) = store.adopt_tmp(Ns::Raw, &tmp, sha, len).await?;
    Ok(blob)
}

enum Fetch {
    Retry(anyhow::Error),
    Fatal(anyhow::Error),
}

async fn download_once(
    store: &dyn BlobStore,
    http: &reqwest::Client,
    url: &str,
    want: &BlobRef,
) -> Result<(std::path::PathBuf, [u8; 32], u64), Fetch> {
    let resp = http
        .get(url)
        .send()
        .await
        .map_err(|e| Fetch::Retry(anyhow!(e).context("request")))?;
    let status = resp.status();
    if status.as_u16() == 429 || status.is_server_error() {
        return Err(Fetch::Retry(anyhow!("GitHub answered HTTP {status}")));
    }
    if !status.is_success() {
        return Err(Fetch::Fatal(anyhow!(
            "GitHub answered HTTP {status} for {url}"
        )));
    }
    let tmp = store.tmp_file("readthrough").map_err(Fetch::Fatal)?;
    let streamed = async {
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut stream = resp.bytes_stream();
        let mut h = Sha256::new();
        let mut len = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("reading the body")?;
            h.update(&chunk);
            len += chunk.len() as u64;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        anyhow::Ok((<[u8; 32]>::from(h.finalize()), len))
    }
    .await;
    let (sha, len) = match streamed {
        Ok(x) => x,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(Fetch::Retry(e));
        }
    };
    if sha != want.sha256 || (want.bytes != 0 && len != want.bytes) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(Fetch::Fatal(anyhow!(
            "{url} is sha256 {} / {len} bytes, expected {} / {} bytes: not adopted",
            hex::encode(sha),
            want.hex(),
            want.bytes
        )));
    }
    Ok((tmp, sha, len))
}

/// The blob of `doc_id`'s `lang` PDF, in the store: already there, or fetched
/// back from its GitHub URL (verified) and cached.
pub async fn ensure_local(
    pool: &PgPool,
    store: &dyn BlobStore,
    doc_id: &str,
    lang: &str,
) -> Result<BlobRef> {
    let row: Row = sqlx::query_as(
        "SELECT status, sha256, bytes, mirror_repo, mirror_tag, mirror_asset, mirror_asset_id,
                mirror_url, mirror_verified_at, mirror_sha256
           FROM docs.files WHERE doc_id = $1 AND lang = $2",
    )
    .bind(doc_id)
    .bind(lang)
    .fetch_optional(pool)
    .await?
    .with_context(|| format!("{doc_id} has no {lang} file"))?;
    ensure!(
        row.status == "ok",
        "{doc_id} {lang}: file is {}, not archived",
        row.status
    );
    let sha = row.sha256.as_deref().context("file has no sha256")?;
    let blob = blob_ref(sha, row.bytes.unwrap_or(0))?;
    if store.exists(Ns::Raw, &blob.key).await? {
        return Ok(blob);
    }
    let (Some(url), Some(_), Some(m)) = (
        row.mirror_url.as_deref(),
        row.mirror_verified_at,
        row.mirror_sha256.as_deref(),
    ) else {
        bail!("{doc_id} {lang}: the PDF is neither in the store nor mirrored on GitHub");
    };
    ensure!(
        m.eq_ignore_ascii_case(sha),
        "{doc_id} {lang}: the mirrored copy is of an older version of the file"
    );
    // a restricted PDF lives only in the private archive: its asset is read
    // through the API with the token, never through the public URL
    if let Some(repo) = row.mirror_repo.as_deref()
        && crate::srcarchive::private::configured_private_repo().as_deref() == Some(repo)
    {
        tracing::info!(
            doc = doc_id,
            lang,
            repo,
            "PDF not in the store: reading it back from the private archive"
        );
        let (tmp, got, len) = crate::srcarchive::private::download_blob_from_env(
            store,
            repo,
            row.mirror_tag.as_deref(),
            row.mirror_asset.as_deref(),
            row.mirror_asset_id.and_then(|i| u64::try_from(i).ok()),
            sha,
            row.bytes.unwrap_or(0),
        )
        .await?;
        let (blob, _) = store.adopt_tmp(Ns::Raw, &tmp, got, len).await?;
        sqlx::query("UPDATE docs.files SET local = true WHERE doc_id = $1 AND lang = $2")
            .bind(doc_id)
            .bind(lang)
            .execute(pool)
            .await?;
        return Ok(blob);
    }
    tracing::info!(
        doc = doc_id,
        lang,
        url,
        "PDF not in the store: reading it back from GitHub"
    );
    let http = super::client(Duration::from_secs(900))?;
    let got = fetch_into_store(store, &http, url, sha, row.bytes.unwrap_or(0)).await?;
    sqlx::query("UPDATE docs.files SET local = true WHERE doc_id = $1 AND lang = $2")
        .bind(doc_id)
        .bind(lang)
        .execute(pool)
        .await?;
    Ok(got)
}

/// The bytes of `doc_id`'s `lang` PDF (see [`ensure_local`]).
pub async fn pdf(pool: &PgPool, store: &dyn BlobStore, doc_id: &str, lang: &str) -> Result<Bytes> {
    let blob = ensure_local(pool, store, doc_id, lang).await?;
    store.get(&blob).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use lanka_store::FsStore;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A one-shot HTTP server: `/a` redirects to `/b`, `/b` serves `body`.
    async fn serve(body: &'static [u8]) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let resp = if req.starts_with("GET /a ") {
                        b"HTTP/1.1 302 Found\r\nLocation: /b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                    } else if req.starts_with("GET /b ") {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(body);
                        r
                    } else {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    };
                    let _ = s.write_all(&resp).await;
                });
            }
        });
        format!("http://{addr}")
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lanka-rt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[tokio::test]
    async fn a_verified_download_is_cached_and_a_wrong_one_is_refused() {
        let body: &'static [u8] = b"%PDF-1.4 read through";
        let base = serve(body).await;
        let root = scratch("ok");
        let store = FsStore::new(&root);
        let http = reqwest::Client::new();
        let sha = hex::encode(Sha256::digest(body));

        let b = fetch_into_store(&store, &http, &format!("{base}/a"), &sha, body.len() as i64)
            .await
            .unwrap();
        assert_eq!(b.hex(), sha);
        assert_eq!(store.get(&b).await.unwrap().as_ref(), body);

        // the right URL but the wrong checksum: refused, nothing adopted
        let bad = "0".repeat(64);
        let err = fetch_into_store(&store, &http, &format!("{base}/a"), &bad, body.len() as i64)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
        assert!(
            !store
                .exists(Ns::Raw, &blob_ref(&bad, 1).unwrap().key)
                .await
                .unwrap()
        );

        // a wrong size is refused too
        let err = fetch_into_store(&store, &http, &format!("{base}/a"), &sha, 3)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("not adopted"), "{err:#}");

        // a missing URL is a hard error, not a retry loop
        assert!(
            fetch_into_store(&store, &http, &format!("{base}/zzz"), &sha, 1)
                .await
                .is_err()
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
