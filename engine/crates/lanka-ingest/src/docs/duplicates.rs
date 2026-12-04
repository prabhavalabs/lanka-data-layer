//! Duplicate files (13 §1.2): the same PDF filed under two different
//! gazettes.
//!
//! The upstream site sometimes publishes one PDF twice (e.g. `gze-1896-28`
//! and `gze-1896-29` link two different paths that hold the same bytes), or
//! reuses a file across a typo'd number or year. Both documents keep their
//! own row and file, since the listing says so and nothing is deleted, but
//! they are not distinct content. This read-only report finds them by SHA-256
//! so a human can decide which listing is the wrong one.
//!
//! Only files of *different* documents count: one gazette whose English and
//! Sinhala files are byte-identical (a bilingual PDF) is not a duplicate.

use anyhow::Result;
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::PgPool;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Member {
    pub doc_id: String,
    pub lang: String,
    pub issued_on: NaiveDate,
    pub title: Option<String>,
    pub upstream_path: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub sha256: String,
    pub bytes: i64,
    /// Distinct gazettes holding this file.
    pub documents: usize,
    pub members: Vec<Member>,
}

#[derive(sqlx::FromRow)]
struct Row {
    sha256: String,
    bytes: Option<i64>,
    doc_id: String,
    lang: String,
    issued_on: NaiveDate,
    title: Option<String>,
    upstream_path: String,
}

/// Groups of archived files, by SHA-256, shared by two or more gazettes of
/// `collection`. Read-only; largest groups first, then by gazette id.
pub async fn find(pool: &PgPool, collection: &str) -> Result<Vec<DuplicateGroup>> {
    let rows: Vec<Row> = sqlx::query_as(
        "WITH shared AS (
            SELECT f.sha256
              FROM docs.files f JOIN docs.documents d USING (doc_id)
             WHERE d.collection = $1 AND f.status = 'ok' AND f.sha256 IS NOT NULL
             GROUP BY f.sha256
            HAVING count(DISTINCT f.doc_id) > 1)
         SELECT f.sha256, f.bytes, f.doc_id, f.lang, d.issued_on, d.title ->> 'en' AS title, f.upstream_path
           FROM docs.files f JOIN docs.documents d USING (doc_id)
           JOIN shared s ON s.sha256 = f.sha256
          WHERE d.collection = $1 AND f.status = 'ok'
          ORDER BY f.sha256, f.doc_id, f.lang",
    )
    .bind(collection)
    .fetch_all(pool)
    .await?;
    Ok(group(rows))
}

fn group(rows: Vec<Row>) -> Vec<DuplicateGroup> {
    let mut out: Vec<DuplicateGroup> = Vec::new();
    for r in rows {
        let m = Member {
            doc_id: r.doc_id,
            lang: r.lang,
            issued_on: r.issued_on,
            title: r.title,
            upstream_path: r.upstream_path,
        };
        match out.last_mut() {
            Some(g) if g.sha256 == r.sha256 => g.members.push(m),
            _ => out.push(DuplicateGroup {
                sha256: r.sha256,
                bytes: r.bytes.unwrap_or(0),
                documents: 0,
                members: vec![m],
            }),
        }
    }
    for g in &mut out {
        let mut ids: Vec<&str> = g.members.iter().map(|m| m.doc_id.as_str()).collect();
        ids.dedup();
        g.documents = ids.len();
    }
    out.sort_by(|a, b| {
        b.documents
            .cmp(&a.documents)
            .then_with(|| a.members[0].doc_id.cmp(&b.members[0].doc_id))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(sha: &str, doc: &str, lang: &str) -> Row {
        Row {
            sha256: sha.into(),
            bytes: Some(10),
            doc_id: doc.into(),
            lang: lang.into(),
            issued_on: NaiveDate::from_ymd_opt(2015, 1, 10).expect("date"),
            title: None,
            upstream_path: format!("p/{doc}_{lang}.pdf"),
        }
    }

    #[test]
    fn rows_group_by_hash_and_count_documents_not_files() {
        let g = group(vec![
            row("aa", "gze-1-01", "en"),
            row("aa", "gze-1-01", "si"),
            row("aa", "gze-1-02", "en"),
            row("bb", "gze-2-01", "en"),
            row("bb", "gze-2-03", "en"),
            row("bb", "gze-2-04", "en"),
        ]);
        assert_eq!(g.len(), 2);
        // the group shared by three gazettes comes first
        assert_eq!(g[0].sha256, "bb");
        assert_eq!(g[0].documents, 3);
        assert_eq!(g[1].sha256, "aa");
        assert_eq!(g[1].documents, 2);
        assert_eq!(g[1].members.len(), 3);
    }
}
