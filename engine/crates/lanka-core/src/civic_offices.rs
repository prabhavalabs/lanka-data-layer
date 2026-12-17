//! The civic record, read side of track C3 (13 §2.3): presidents, prime
//! ministers, eras and portraits.
//!
//! Shared by the REST server (`/v2/civic/presidents`, `/eras`,
//! `/persons/{key}`) and the seed command, which derives `civic.eras` with
//! [`derive_eras`] (pure). Nothing here joins on names: tenures, eras and
//! portraits hang off `person_key`.

use std::collections::BTreeSet;

use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::envelope::{LicenceRef, SourceRef};
use crate::error::{CoreError, CoreResult};

/// The office keys of Phase 1.
pub const PRESIDENT: &str = "president";
pub const PRIME_MINISTER: &str = "prime-minister";

// ───────────────────────────── initials ─────────────────────────────────────

/// Initials for the fallback chip: the first letters of the first and the
/// last word of the name, upper case (`Ranil Wickremesinghe` → `RW`).
#[must_use]
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let letter = |w: &&str| w.chars().find(|c| c.is_alphabetic());
    let first = words.first().and_then(letter);
    let last = if words.len() > 1 {
        words.last().and_then(letter)
    } else {
        None
    };
    first
        .into_iter()
        .chain(last)
        .flat_map(char::to_uppercase)
        .collect()
}

// ───────────────────────────── eras (pure) ──────────────────────────────────

/// A tenure as far as the era spine needs it.
#[derive(Debug, Clone)]
pub struct Span {
    pub office: String,
    pub person: String,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
}

/// One era before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraDraft {
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    pub president: Option<String>,
    pub prime_minister: Option<String>,
    pub structure_doc: Option<String>,
}

fn holder<'a>(spans: &'a [Span], office: &str, at: NaiveDate) -> Option<&'a str> {
    spans
        .iter()
        .filter(|s| s.office == office && s.from <= at && s.to.is_none_or(|t| t > at))
        .max_by_key(|s| s.from)
        .map(|s| s.person.as_str())
}

/// The spine: one era per maximal interval in which the president, the
/// prime minister and the structure in force are all constant. Boundaries are
/// the tenure dates of both offices and the dates the structure changes
/// (`structures`, oldest first); a person re-appointed on the day their
/// tenure ended does not start a new era.
#[must_use]
pub fn derive_eras(spans: &[Span], structures: &[(NaiveDate, String)]) -> Vec<EraDraft> {
    let offices = [PRESIDENT, PRIME_MINISTER];
    let held: Vec<&Span> = spans
        .iter()
        .filter(|s| offices.contains(&s.office.as_str()))
        .collect();
    let Some(first) = held.iter().map(|s| s.from).min() else {
        return Vec::new();
    };
    let mut bounds: BTreeSet<NaiveDate> = BTreeSet::new();
    for s in &held {
        bounds.insert(s.from);
        if let Some(t) = s.to {
            bounds.insert(t);
        }
    }
    for (d, _) in structures {
        if *d > first {
            bounds.insert(*d);
        }
    }
    let starts: Vec<NaiveDate> = bounds.into_iter().collect();
    let mut eras: Vec<EraDraft> = Vec::new();
    for (i, &from) in starts.iter().enumerate() {
        let to = starts.get(i + 1).copied();
        let structure_doc = structures
            .iter()
            .rfind(|(d, _)| *d <= from)
            .map(|(_, doc)| doc.clone());
        let era = EraDraft {
            from,
            to,
            president: holder(spans, PRESIDENT, from).map(str::to_owned),
            prime_minister: holder(spans, PRIME_MINISTER, from).map(str::to_owned),
            structure_doc,
        };
        if era.president.is_none() && era.prime_minister.is_none() {
            continue;
        }
        match eras.last_mut() {
            Some(prev)
                if prev.to == Some(era.from)
                    && prev.president == era.president
                    && prev.prime_minister == era.prime_minister
                    && prev.structure_doc == era.structure_doc =>
            {
                prev.to = era.to;
            }
            _ => eras.push(era),
        }
    }
    eras
}

/// `era-2022-07-22`.
#[must_use]
pub fn era_id(from: NaiveDate) -> String {
    format!("era-{from}")
}

// ───────────────────────────── payloads ─────────────────────────────────────

/// The gazette that prints a term, with its number.
#[derive(Debug, Clone, Serialize, ToSchema, PartialEq, Eq)]
pub struct Evidence {
    pub doc_id: String,
    /// `2289/39`
    pub number: Option<String>,
    pub page: Option<i32>,
    /// The words printed on that page.
    pub quote: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Portrait {
    /// Square WebP, 96 px; the query string changes when the photo does.
    pub src_96: String,
    pub src_256: String,
    pub width: i32,
    pub height: i32,
    pub alt: String,
    pub artist: String,
    /// `PD`, `CC0`, `CC-BY-4.0`, `CC-BY-SA-2.0`, `GODL-India`, … for a
    /// Commons file; `All-rights-reserved` for an official photo.
    pub licence: String,
    /// Null for an official photo: it has no licence.
    pub licence_url: Option<String>,
    /// The Commons file page, or the member's page on parliament.lk.
    pub source_url: String,
    pub credit: Option<String>,
    pub taken_on: Option<NaiveDate>,
    /// `free_licence` (a Commons file under a free licence) or
    /// `official_all_rights_reserved` (an official photo with no reuse
    /// licence, used by the project owner's decision).
    pub rights_class: String,
    /// `Wikimedia Commons`, or `Parliament of Sri Lanka (parliament.lk)`.
    pub publisher: String,
    /// For an official photo: `© Parliament of Sri Lanka, all rights reserved; no reuse licence stated`.
    pub rights_statement: Option<String>,
    /// For an official photo: why the project uses it.
    pub rights_basis: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PresidentRow {
    pub person_key: String,
    pub name: String,
    /// `G. Rajapaksa`: tells namesakes apart.
    pub short_name: String,
    pub from: NaiveDate,
    /// Null while in office.
    pub to: Option<NaiveDate>,
    /// `elected` | `appointed` | `acting` | `elected_by_parliament` | `succession`
    pub basis: String,
    /// `term_end` | `resigned` | `removed` | `dissolved` | `died` | `replaced` | `annulled`
    pub ended_by: Option<String>,
    pub party: Option<String>,
    /// The election that began the term (`pres-2019`).
    pub election: Option<String>,
    /// Shown as contested, not as fact (2018).
    pub contested: bool,
    pub evidence: Option<Evidence>,
    pub end_evidence: Option<Evidence>,
    /// An official non-gazette source (a court judgment).
    pub evidence_url: Option<String>,
    /// True when a gazette confirms the term; false for the hand-reviewed
    /// seed (shown as "not yet verified against a gazette").
    pub verified: bool,
    pub note: Option<String>,
    pub portrait: Option<Portrait>,
    /// For the chip when `portrait` is null.
    pub initials: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PersonRef {
    pub person_key: String,
    pub name: String,
    pub short_name: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StructureRef {
    pub doc_id: String,
    pub number: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EraRow {
    pub era_id: String,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    pub president: Option<PersonRef>,
    pub prime_minister: Option<PersonRef>,
    /// Null until the parliaments are loaded.
    pub parliament_no: Option<i32>,
    /// The Article 44 structure in force at the start of the era.
    pub structure: Option<StructureRef>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TenureOut {
    pub office_key: String,
    pub title: String,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    pub basis: String,
    pub ended_by: Option<String>,
    pub party: Option<String>,
    pub election: Option<String>,
    pub contested: bool,
    pub evidence: Option<Evidence>,
    pub end_evidence: Option<Evidence>,
    pub evidence_url: Option<String>,
    /// Gazettes that bear on the term without being its evidence.
    pub see_also: Vec<String>,
    pub verified: bool,
    pub note: Option<String>,
    /// `head_of_state` | `head_of_government` | `cabinet_minister` | `non_cabinet_minister` |
    /// `state_minister` | `deputy_minister` (13 §2.4).
    pub office_kind: Option<String>,
    /// The ministry the office is, for a Cabinet office.
    pub portfolio_key: Option<String>,
    /// The ministry over renames, for "who was minister of X".
    pub family_key: Option<String>,
    /// The office as the gazette prints it.
    pub title_printed: Option<String>,
    /// `Finance` for `Minister of Finance`.
    pub short_title: Option<String>,
    /// `validated` | `needs_review` | `approved`
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PersonDetail {
    pub person_key: String,
    pub name: String,
    pub short_name: String,
    pub aliases: Vec<String>,
    pub wikidata: Option<String>,
    pub wikidata_url: Option<String>,
    pub initials: String,
    pub portrait: Option<Portrait>,
    pub tenures: Vec<TenureOut>,
    /// The offices held today (ministers only; the other tenures are above).
    pub current: Vec<crate::civic_ministers::Holder>,
    /// The date of the first gazette that names this person in an office.
    pub first_gazetted: Option<NaiveDate>,
    /// Election results by person arrive with the elections phase.
    pub elections: Vec<serde_json::Value>,
    /// The offices of a place this person held (Provincial Governor, Chief
    /// Secretary), from the Presidential Secretariat gazettes (13 §2.5).
    pub place_offices: Vec<crate::civic_places::PersonPlaceOffice>,
}

// ───────────────────────────── queries ──────────────────────────────────────

#[derive(FromRow)]
pub(crate) struct MediaRow {
    pub(crate) person_key: String,
    sha256: String,
    derivatives: serde_json::Value,
    source_url: String,
    licence: String,
    licence_url: Option<String>,
    artist: String,
    credit: Option<String>,
    taken_on: Option<NaiveDate>,
    rights_class: String,
    publisher: Option<String>,
    rights_statement: Option<String>,
    rights_basis: Option<String>,
}

/// `rights_class` of an official photo with no reuse licence.
pub const OFFICIAL_RIGHTS: &str = "official_all_rights_reserved";

/// The rows of `civic.person_media` that may be served: a rights class whose
/// switch is off (`civic.media_switches`) is hidden, and an official photo is
/// hidden unless its switch is explicitly on. Nothing is deleted.
macro_rules! served {
    () => {
        "coalesce((SELECT s.shown FROM civic.media_switches s WHERE s.rights_class = m.rights_class),
                  m.rights_class = 'free_licence')"
    };
}

pub(crate) fn portrait_of(m: &MediaRow, name: &str) -> Portrait {
    let v = &m.sha256[..m.sha256.len().min(8)];
    let src = |px: u16| {
        format!(
            "/v2/civic/persons/{}/portrait/{px}.webp?v={}",
            m.person_key,
            m.derivatives
                .get(px.to_string())
                .and_then(|x| x.as_str())
                .map_or(v, |h| &h[..h.len().min(8)])
        )
    };
    Portrait {
        src_96: src(96),
        src_256: src(256),
        width: 256,
        height: 256,
        alt: format!("Portrait of {name}"),
        artist: m.artist.clone(),
        licence: m.licence.clone(),
        licence_url: m.licence_url.clone(),
        source_url: m.source_url.clone(),
        credit: m.credit.clone(),
        taken_on: m.taken_on,
        rights_class: m.rights_class.clone(),
        publisher: m
            .publisher
            .clone()
            .unwrap_or_else(|| "Wikimedia Commons".to_owned()),
        rights_statement: m.rights_statement.clone(),
        rights_basis: m.rights_basis.clone(),
    }
}

pub(crate) async fn media(pool: &PgPool, keys: &[String]) -> CoreResult<Vec<MediaRow>> {
    Ok(sqlx::query_as::<_, MediaRow>(concat!(
        "SELECT person_key, sha256, derivatives, source_url, licence, licence_url,
                artist, credit, taken_on, rights_class, publisher, rights_statement, rights_basis
         FROM civic.person_media m
         WHERE role = 'portrait' AND person_key = ANY($1) AND ",
        served!()
    ))
    .bind(keys)
    .fetch_all(pool)
    .await?)
}

#[derive(FromRow)]
struct TenureRow {
    office_key: String,
    title: String,
    person_key: String,
    name: String,
    short_name: String,
    valid_from: NaiveDate,
    valid_to: Option<NaiveDate>,
    basis: String,
    ended_by: Option<String>,
    party: Option<String>,
    election: Option<String>,
    contested: bool,
    evidence_doc: Option<String>,
    evidence_page: Option<i32>,
    evidence_quote: Option<String>,
    end_evidence_doc: Option<String>,
    end_evidence_page: Option<i32>,
    end_evidence_quote: Option<String>,
    see_also: Vec<String>,
    evidence_url: Option<String>,
    note: Option<String>,
    source: String,
    status: String,
}

macro_rules! tenure_select {
    () => {
        "SELECT t.office_key, o.title, t.person_key, p.name, p.short_name,
        t.valid_from, t.valid_to, t.basis, t.ended_by, t.party, t.election, t.contested,
        t.evidence_doc, t.evidence_page, t.evidence_quote,
        t.end_evidence_doc, t.end_evidence_page, t.end_evidence_quote,
        t.see_also, t.evidence_url, t.note, t.source, t.status
     FROM civic.tenures t
     JOIN civic.offices o ON o.office_key = t.office_key
     JOIN civic.persons p ON p.person_key = t.person_key"
    };
}

impl TenureRow {
    fn verified(&self) -> bool {
        self.source == "gazette" && matches!(self.status.as_str(), "validated" | "approved")
    }
}

async fn evidence(
    pool: &PgPool,
    doc: Option<&String>,
    page: Option<i32>,
    quote: Option<&String>,
) -> CoreResult<Option<Evidence>> {
    let Some(doc) = doc else { return Ok(None) };
    Ok(Some(Evidence {
        number: crate::civic::number_of(pool, doc).await?,
        doc_id: doc.clone(),
        page,
        quote: quote.cloned(),
    }))
}

/// The presidents since 1978, oldest first (acting periods included, with
/// `basis = "acting"`).
pub async fn presidents(pool: &PgPool) -> CoreResult<Vec<PresidentRow>> {
    let rows = sqlx::query_as::<_, TenureRow>(concat!(
        tenure_select!(),
        " WHERE t.office_key = $1 AND t.superseded_at IS NULL AND t.status <> 'rejected'
         ORDER BY t.valid_from, t.person_key"
    ))
    .bind(PRESIDENT)
    .fetch_all(pool)
    .await?;
    let keys: Vec<String> = rows.iter().map(|r| r.person_key.clone()).collect();
    let media = media(pool, &keys).await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let portrait = media
            .iter()
            .find(|m| m.person_key == r.person_key)
            .map(|m| portrait_of(m, &r.name));
        out.push(PresidentRow {
            evidence: evidence(
                pool,
                r.evidence_doc.as_ref(),
                r.evidence_page,
                r.evidence_quote.as_ref(),
            )
            .await?,
            end_evidence: evidence(
                pool,
                r.end_evidence_doc.as_ref(),
                r.end_evidence_page,
                r.end_evidence_quote.as_ref(),
            )
            .await?,
            verified: r.verified(),
            initials: initials(&r.name),
            portrait,
            person_key: r.person_key,
            name: r.name,
            short_name: r.short_name,
            from: r.valid_from,
            to: r.valid_to,
            basis: r.basis,
            ended_by: r.ended_by,
            party: r.party,
            election: r.election,
            contested: r.contested,
            evidence_url: r.evidence_url,
            note: r.note,
        });
    }
    Ok(out)
}

#[derive(FromRow)]
struct EraDb {
    era_id: String,
    valid_from: NaiveDate,
    valid_to: Option<NaiveDate>,
    president: Option<String>,
    pres_name: Option<String>,
    pres_short: Option<String>,
    prime_minister: Option<String>,
    pm_name: Option<String>,
    pm_short: Option<String>,
    parliament_no: Option<i32>,
    structure_doc: Option<String>,
}

/// The eras overlapping `[from, to]` (both optional, inclusive), oldest first.
pub async fn eras(
    pool: &PgPool,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> CoreResult<Vec<EraRow>> {
    if let (Some(f), Some(t)) = (from, to)
        && f > t
    {
        return Err(CoreError::bad_request("from must not be after to"));
    }
    let rows = sqlx::query_as::<_, EraDb>(
        "SELECT e.era_id, e.valid_from, e.valid_to,
                e.president, p.name AS pres_name, p.short_name AS pres_short,
                e.prime_minister, m.name AS pm_name, m.short_name AS pm_short,
                e.parliament_no, e.structure_doc
         FROM civic.eras e
         LEFT JOIN civic.persons p ON p.person_key = e.president
         LEFT JOIN civic.persons m ON m.person_key = e.prime_minister
         WHERE ($1::date IS NULL OR e.valid_to IS NULL OR e.valid_to > $1)
           AND ($2::date IS NULL OR e.valid_from <= $2)
         ORDER BY e.valid_from",
    )
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await?;
    let person = |k: Option<String>, n: Option<String>, s: Option<String>| match (k, n, s) {
        (Some(person_key), Some(name), Some(short_name)) => Some(PersonRef {
            person_key,
            name,
            short_name,
        }),
        _ => None,
    };
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let structure = match &r.structure_doc {
            Some(d) => Some(StructureRef {
                number: crate::civic::number_of(pool, d).await?,
                doc_id: d.clone(),
            }),
            None => None,
        };
        out.push(EraRow {
            era_id: r.era_id,
            from: r.valid_from,
            to: r.valid_to,
            president: person(r.president, r.pres_name, r.pres_short),
            prime_minister: person(r.prime_minister, r.pm_name, r.pm_short),
            parliament_no: r.parliament_no,
            structure,
        });
    }
    Ok(out)
}

/// One person with their portrait and every tenure, oldest first.
pub async fn person(pool: &PgPool, key: &str) -> CoreResult<PersonDetail> {
    let (person_key, name, short_name, aliases, qid) =
        sqlx::query_as::<_, (String, String, String, Vec<String>, Option<String>)>(
            "SELECT person_key, name, short_name, aliases, wikidata_qid FROM civic.persons WHERE person_key = $1",
        )
        .bind(key)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::not_found(format!("no person {key}")))?;
    let rows = sqlx::query_as::<_, TenureRow>(concat!(
        tenure_select!(),
        " WHERE t.person_key = $1 AND t.superseded_at IS NULL AND t.status <> 'rejected'
         ORDER BY t.valid_from, t.office_key"
    ))
    .bind(key)
    .fetch_all(pool)
    .await?;
    // only people who hold or held a public office have a record
    if rows.is_empty() {
        return Err(CoreError::not_found(format!("no person {key}")));
    }
    let portrait = media(pool, std::slice::from_ref(&person_key))
        .await?
        .first()
        .map(|m| portrait_of(m, &name));
    let mut tenures = Vec::with_capacity(rows.len());
    for r in rows {
        tenures.push(TenureOut {
            evidence: evidence(
                pool,
                r.evidence_doc.as_ref(),
                r.evidence_page,
                r.evidence_quote.as_ref(),
            )
            .await?,
            end_evidence: evidence(
                pool,
                r.end_evidence_doc.as_ref(),
                r.end_evidence_page,
                r.end_evidence_quote.as_ref(),
            )
            .await?,
            verified: r.verified(),
            office_key: r.office_key,
            title: r.title,
            from: r.valid_from,
            to: r.valid_to,
            basis: r.basis,
            ended_by: r.ended_by,
            party: r.party,
            election: r.election,
            contested: r.contested,
            evidence_url: r.evidence_url,
            see_also: r.see_also,
            note: r.note,
            office_kind: None,
            portfolio_key: None,
            family_key: None,
            title_printed: None,
            short_title: None,
            status: Some(r.status),
        });
    }
    // ministers: the kind, the ministry and its family, the printed title
    let ministers =
        crate::civic_ministers::tenures(pool, crate::civic_ministers::TenureQuery::Person(key))
            .await
            .unwrap_or_default();
    for t in &mut tenures {
        if let Some(m) = ministers
            .iter()
            .find(|m| m.holder.office_key == t.office_key && m.holder.from == t.from)
        {
            t.office_kind = Some(m.holder.office_kind.clone());
            t.portfolio_key = m.portfolio_key.clone();
            t.family_key = m.family_key.clone();
            t.title_printed = m.holder.title_printed.clone();
            t.short_title = Some(crate::civic_timeline::short_title(
                m.holder.title_printed.as_deref().unwrap_or(&m.office_title),
            ));
        } else if t.office_key == PRESIDENT {
            t.office_kind = Some("head_of_state".to_owned());
        } else if t.office_key == PRIME_MINISTER {
            t.office_kind = Some("head_of_government".to_owned());
        }
    }
    let today = chrono::Utc::now().date_naive();
    let current: Vec<crate::civic_ministers::Holder> = ministers
        .iter()
        .filter(|m| m.holder.from <= today && m.holder.to.is_none_or(|e| today < e))
        .map(|m| m.holder.clone())
        .collect();
    let first_gazetted = tenures
        .iter()
        .filter_map(|t| t.evidence.as_ref().map(|_| t.from))
        .min();
    // tolerant like the ministers above: the person is served even when the
    // place tables are not there yet
    let place_offices = crate::civic_places::person_places(pool, &person_key)
        .await
        .unwrap_or_default();
    Ok(PersonDetail {
        initials: initials(&name),
        wikidata_url: qid
            .as_ref()
            .map(|q| format!("https://www.wikidata.org/wiki/{q}")),
        wikidata: qid,
        person_key,
        name,
        short_name,
        aliases,
        portrait,
        tenures,
        current,
        first_gazetted,
        elections: Vec::new(),
        place_offices,
    })
}

/// A stored portrait derivative.
#[derive(Debug, Clone)]
pub struct PortraitFile {
    pub sha256: String,
    pub source_url: String,
    pub licence: String,
    pub licence_url: Option<String>,
    pub artist: String,
    pub rights_class: String,
    pub rights_statement: Option<String>,
}

/// The `size` (96 or 256) derivative of a person's portrait. A missing person
/// or portrait is `NotFound`: the web then shows the initials.
pub async fn portrait_file(pool: &PgPool, key: &str, size: u16) -> CoreResult<PortraitFile> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        serde_json::Value,
        String,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
    )> = sqlx::query_as(concat!(
        "SELECT derivatives, source_url, licence, licence_url, artist, rights_class, rights_statement
         FROM civic.person_media m WHERE person_key = $1 AND role = 'portrait' AND ",
        served!()
    ))
    .bind(key)
    .fetch_optional(pool)
    .await?;
    let (d, source_url, licence, licence_url, artist, rights_class, rights_statement) =
        row.ok_or_else(|| CoreError::not_found(format!("no portrait for {key}")))?;
    let sha256 = d
        .get(size.to_string())
        .and_then(|v| v.as_str())
        .ok_or_else(|| CoreError::not_found(format!("no {size} px portrait for {key}")))?
        .to_owned();
    Ok(PortraitFile {
        sha256,
        source_url,
        licence,
        licence_url,
        artist,
        rights_class,
        rights_statement,
    })
}

// ───────────────────────────── attribution ──────────────────────────────────

/// Adds the sources of the offices layer to a response: the hand-reviewed
/// seed when a seed term is in it, and each portrait's Commons file with its
/// licence and artist, or the official Parliament photo with its rights
/// statement (licence `All-rights-reserved`, status `restricted`).
pub fn offices_meta(meta: &mut crate::Meta, seed_used: bool, portraits: &[&Portrait]) {
    const SEED_ATTRIBUTION: &str = "Lanka Data Layer contributors (hand-reviewed seed, drafted from Wikidata, CC0); terms before 2010 are not yet verified against a gazette";
    if seed_used {
        meta.sources.push(SourceRef {
            id: "civic-seed".to_owned(),
            publisher: "Lanka Data Layer".to_owned(),
            title: "Presidents and prime ministers since 1978 (registry/civic/terms-seed.yaml)"
                .to_owned(),
            url: "https://github.com/prabhavalabs/lanka-data-layer/blob/main/registry/civic/terms-seed.yaml"
                .to_owned(),
            licence: "CC-BY-4.0".to_owned(),
            attribution: SEED_ATTRIBUTION.to_owned(),
        });
        if !meta.licences.iter().any(|l| l.id == "CC-BY-4.0") {
            meta.licences.push(LicenceRef {
                id: "CC-BY-4.0".to_owned(),
                status: "attribution".to_owned(),
                url: Some("https://creativecommons.org/licenses/by/4.0/".to_owned()),
                attribution: Some(SEED_ATTRIBUTION.to_owned()),
            });
        }
    }
    for p in portraits {
        if meta.sources.iter().any(|s| s.url == p.source_url) {
            continue;
        }
        if p.rights_class == OFFICIAL_RIGHTS {
            let statement = p.rights_statement.clone().unwrap_or_default();
            meta.sources.push(SourceRef {
                id: format!(
                    "parliament:member-{}",
                    p.source_url.rsplit('/').next().unwrap_or("member")
                ),
                publisher: p.publisher.clone(),
                title: p.alt.clone(),
                url: p.source_url.clone(),
                licence: p.licence.clone(),
                attribution: statement.clone(),
            });
            if !meta.licences.iter().any(|l| l.id == p.licence) {
                meta.licences.push(LicenceRef {
                    id: p.licence.clone(),
                    status: "restricted".to_owned(),
                    url: None,
                    attribution: Some(format!(
                        "{statement}. {}",
                        p.rights_basis.clone().unwrap_or_default()
                    )),
                });
            }
            continue;
        }
        let attribution = format!("{}, {}", p.artist, p.licence);
        meta.sources.push(SourceRef {
            id: format!(
                "commons:{}",
                p.source_url.rsplit('/').next().unwrap_or("file")
            ),
            publisher: "Wikimedia Commons".to_owned(),
            title: p.alt.clone(),
            url: p.source_url.clone(),
            licence: p.licence.clone(),
            attribution: attribution.clone(),
        });
        match meta.licences.iter_mut().find(|l| l.id == p.licence) {
            Some(l) => {
                l.attribution = Some(match l.attribution.take() {
                    Some(a) => format!("{a}; {attribution}"),
                    None => attribution,
                });
            }
            None => meta.licences.push(LicenceRef {
                id: p.licence.clone(),
                status: if matches!(p.licence.as_str(), "PD" | "CC0") {
                    "open".to_owned()
                } else {
                    "attribution".to_owned()
                },
                url: p.licence_url.clone(),
                attribution: Some(attribution),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("date")
    }

    fn span(office: &str, person: &str, from: &str, to: Option<&str>) -> Span {
        Span {
            office: office.to_owned(),
            person: person.to_owned(),
            from: d(from),
            to: to.map(d),
        }
    }

    #[test]
    fn initials_use_first_and_last_word() {
        assert_eq!(initials("Ranil Wickremesinghe"), "RW");
        assert_eq!(initials("J. R. Jayewardene"), "JJ");
        assert_eq!(initials("Anura Kumara Dissanayake"), "AD");
        assert_eq!(initials("Madonna"), "M");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn eras_split_on_a_change_and_merge_a_reappointment() {
        let spans = [
            span("president", "a", "2000-01-01", Some("2005-01-01")),
            span("president", "b", "2005-01-01", None),
            span("prime-minister", "x", "2000-01-01", Some("2003-01-01")),
            span("prime-minister", "x", "2003-01-01", Some("2006-01-01")),
            span("prime-minister", "y", "2006-01-01", None),
        ];
        let structures = [
            (d("1999-01-01"), "g-early".to_owned()),
            (d("2004-01-01"), "g-1".to_owned()),
        ];
        let e = derive_eras(&spans, &structures);
        let line = |x: &EraDraft| {
            format!(
                "{} {} {:?} {:?} {:?}",
                x.from,
                x.to.map_or("-".to_owned(), |t| t.to_string()),
                x.president,
                x.prime_minister,
                x.structure_doc
            )
        };
        let got: Vec<String> = e.iter().map(line).collect();
        // x's re-appointment on 2003-01-01 does not split; the structure
        // change on 2004-01-01 does; the structure before the first tenure
        // is the one in force when the spine starts.
        assert_eq!(
            got,
            [
                r#"2000-01-01 2004-01-01 Some("a") Some("x") Some("g-early")"#,
                r#"2004-01-01 2005-01-01 Some("a") Some("x") Some("g-1")"#,
                r#"2005-01-01 2006-01-01 Some("b") Some("x") Some("g-1")"#,
                r#"2006-01-01 - Some("b") Some("y") Some("g-1")"#,
            ]
        );
    }

    #[test]
    fn eras_of_nothing_are_empty() {
        assert!(derive_eras(&[], &[]).is_empty());
    }

    #[test]
    fn a_gap_in_one_office_is_an_era_with_no_holder() {
        let spans = [
            span("president", "p", "2000-01-01", None),
            span("prime-minister", "x", "2000-01-01", Some("2001-01-01")),
            span("prime-minister", "y", "2001-03-01", None),
        ];
        let e = derive_eras(&spans, &[]);
        assert_eq!(e.len(), 3);
        assert_eq!(e[1].prime_minister, None);
        assert_eq!(e[1].president.as_deref(), Some("p"));
    }
}
