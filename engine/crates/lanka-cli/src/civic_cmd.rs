//! `lanka civic discover | extract | approve | reject | build | show | changes` (13 §2.1, §2.2):
//! ministries and the institutions in their charge, over time; and
//! `lanka civic seed | portraits fetch` (13 §2.3): presidents and prime ministers; and
//! `lanka civic places extract | build | issuers` (13 §2.5): government linked to places;
//! `lanka civic appointments extract | build | review | coverage`, `lanka civic persons suggest`
//! (13 §2.4): who held each ministry.

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use clap::Subcommand;
use lanka_core::civic;
use lanka_core::db::PoolRole;
use lanka_extractd::Sandbox;
use lanka_ingest::civic::appoint_build;
use lanka_ingest::civic::appoint_review;
use lanka_ingest::civic::appoint_run::{self, ExtractOptions};
use lanka_ingest::civic::build::{self, BuildReport};
use lanka_ingest::civic::discover::{self, Candidate};
use lanka_ingest::civic::entity::Aliases;
use lanka_ingest::civic::exceptions::Exceptions;
use lanka_ingest::civic::extract::{self, ExtractError, Extracted};
use lanka_ingest::civic::parliament;
use lanka_ingest::civic::persons::{self, Registry};
use lanka_ingest::civic::place_run;
use lanka_ingest::civic::portraits;
use lanka_ingest::civic::suggest;
use lanka_ingest::civic::validate::Check;

use crate::{Global, find_registry, pool, print_json, store};

#[derive(Subcommand)]
pub enum CivicCmd {
    /// List candidate instruments from document titles (subjects and
    /// functions of ministers, in the extraordinary gazettes), confirmed
    /// from the English text where the file is archived.
    Discover {
        #[arg(long)]
        json: bool,
    },
    /// Parse and validate an archived English gazette: a baseline is parsed
    /// into ministers and columns; an amendment is read into its changes
    /// (applied by `build`).
    Extract {
        /// Document id, e.g. `gze-2412-08`.
        doc_id: Option<String>,
        /// Every discovered candidate whose English file is archived and
        /// confirmed (instruments already approved or rejected are kept).
        #[arg(long, conflicts_with = "doc_id")]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Approve an instrument that needs review (it is then served and built).
    Approve {
        doc_id: String,
        #[arg(long)]
        by: String,
    },
    /// Reject an instrument (it is neither served nor built).
    Reject {
        doc_id: String,
        #[arg(long)]
        by: String,
    },
    /// Apply the amendments in date order, then rebuild `civic.assignments`
    /// and `civic.entities` from the validated and approved structures
    /// (idempotent).
    Build {
        #[arg(long)]
        json: bool,
    },
    /// Alias review aids.
    #[command(subcommand)]
    Aliases(AliasCmd),
    /// Print what an amendment changes, and what happened to each change
    /// when it was applied (the review aid for amendments).
    Changes {
        /// Document id, e.g. `gze-2458-65`.
        doc_id: String,
        /// Only the changes that did not apply cleanly.
        #[arg(long)]
        problems: bool,
        #[arg(long)]
        json: bool,
    },
    /// Load persons, offices and tenures (presidents and prime ministers since
    /// 1978) from `registry/civic/{persons,terms-seed}.yaml`, read each
    /// gazette named as evidence from the archive, derive `civic.eras` and
    /// link `civic.instruments.head_of_state` to a person (idempotent).
    Seed {
        #[arg(long)]
        json: bool,
    },
    /// Portraits of the people in the registry.
    #[command(subcommand)]
    Portraits(PortraitsCmd),
    /// Ministers: who held each ministry, from the appointment, resignation
    /// and removal gazettes (13 §2.4).
    #[command(subcommand)]
    Appointments(AppointCmd),
    /// Reviewed names of the people in the gazettes.
    #[command(subcommand)]
    Persons(PersonsCmd),
    /// Government linked to places: Provincial Governors and Chief
    /// Secretaries, and the body that issued each gazette (13 §2.5).
    #[command(subcommand)]
    Places(PlacesCmd),
    /// Print the structure in force on a date.
    Show {
        /// `YYYY-MM-DD` (default: today).
        #[arg(long)]
        at: Option<NaiveDate>,
        /// List the institutions of every ministry.
        #[arg(long, short = 'v')]
        institutions: bool,
    },
}

#[derive(Subcommand)]
pub enum AppointCmd {
    /// Read the Presidential Secretariat's appointment, resignation and
    /// removal gazettes into `civic.appointment_rows`: the person and the
    /// office as printed, the effective date, the words they were read from,
    /// and the person and office they match (or why not).
    Extract {
        /// One gazette, e.g. `gze-2411-10`.
        #[arg(long, conflicts_with = "all")]
        doc: Option<String>,
        /// Every candidate gazette from `--from`.
        #[arg(long)]
        all: bool,
        /// First day read (default 2015-01-01: the first served structure).
        #[arg(long)]
        from: Option<NaiveDate>,
        #[arg(long)]
        json: bool,
    },
    /// Turn the rows into tenures of the minister offices (one holder per
    /// office at a time), end tenures at the next full list, and derive the
    /// ministry families (idempotent).
    Build {
        #[arg(long)]
        json: bool,
    },
    /// Per served structure date: how many Cabinet headings have a holder
    /// with a gazette as evidence (the acceptance numbers of 13 §2.4).
    Coverage {
        /// First structure date shown (default 2015-01-01).
        #[arg(long)]
        from: Option<NaiveDate>,
        #[arg(long)]
        json: bool,
    },
    /// What needs a person: names to decide, titles to map, notices that did
    /// not pair, resignations that close nothing, tenures to check. YAML.
    Review {
        /// Write the YAML here instead of printing it.
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum PlacesCmd {
    /// Read the Presidential Secretariat gazettes that appoint a Provincial
    /// Governor or Chief Secretary, or print a Governor's resignation or
    /// removal, into `civic.place_office_rows` (idempotent).
    Extract {
        /// One gazette, e.g. `gze-2403-50`.
        #[arg(long, conflicts_with = "all")]
        doc: Option<String>,
        /// Every candidate gazette.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Turn the validated rows into `civic.place_tenures`: one holder per
    /// office at a time; what the archive does not print stays unknown
    /// (idempotent).
    Build {
        #[arg(long)]
        json: bool,
    },
    /// Derive `civic.gazette_issuers`: the body each gazette's title opens
    /// with, matched to the ministry in force and to the institutions. Only
    /// gazettes that are new or whose title changed, unless `--all`.
    Issuers {
        /// Derive every gazette again (after `civic build` or
        /// `civic appointments build` changed the ministries).
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum PersonsCmd {
    /// Group the names that matched nobody into proposed people and write
    /// `registry/civic/person-suggestions.yaml` for a person to decide.
    /// Decisions already in the file are kept; nothing is applied.
    Suggest,
}

#[derive(Subcommand)]
pub enum PortraitsCmd {
    /// Fetch the photos pinned in `registry/civic/portraits.yaml`: Commons
    /// files whose licence is on the allow-list (PD, CC0, CC BY, CC BY-SA,
    /// GODL-India, with an artist), and official parliament.lk photos (all
    /// rights reserved) while `official_portraits` is `shown`. Stores the
    /// original and square 96 and 256 px WebP, and records the rights read
    /// today. Applies the `official_portraits` switch first.
    Fetch {
        /// Only this person.
        #[arg(long)]
        only: Option<String>,
        /// Download official photos again even when the original is held.
        #[arg(long)]
        refresh: bool,
        /// Exit 0, with a warning and their count, when the only pins not
        /// stored name a person the database does not hold (`no-person`:
        /// after a restore from a snapshot older than `portraits.yaml`).
        /// Any other failure still fails. Without it `no-person` fails too.
        #[arg(long)]
        allow_partial: bool,
        #[arg(long)]
        json: bool,
    },
    /// Apply `official_portraits` of `portraits.yaml` to the database, with no
    /// download: `withdrawn` hides every official (all rights reserved)
    /// portrait at once (initials instead), `shown` brings them back. Nothing
    /// is deleted either way.
    Switch,
    /// Read the member directory of parliament.lk (robots.txt first, one page
    /// at a time, cached for a day), match each member to a person, and write
    /// `registry/civic/parliament-members.yaml` for review.
    ParliamentReview {
        /// Also pin the confident matches in `portraits.yaml` (never over a
        /// Commons file) and add members we hold no person for to
        /// `person-suggestions.yaml` as `pending`.
        #[arg(long)]
        apply: bool,
        /// Where the directory pages are cached (default: the system temp dir).
        #[arg(long)]
        cache_dir: Option<std::path::PathBuf>,
        /// Read the directory again even when the cache is fresh.
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum AliasCmd {
    /// Compare every pair of entity keys (trigram similarity of the de-slugged
    /// names) and write the candidates to `registry/civic/alias-suggestions.yaml`
    /// for a person to review. Nothing is applied automatically.
    Suggest {
        /// Smallest similarity to list (0..1).
        #[arg(long, default_value_t = 0.85)]
        min: f64,
    },
}

fn aliases(g: &Global) -> Result<Aliases> {
    let dir = find_registry(g.registry.as_deref())?;
    Aliases::load(&dir.join("civic").join("aliases.yaml"))
}

fn exceptions(g: &Global) -> Result<Exceptions> {
    let dir = find_registry(g.registry.as_deref())?;
    Exceptions::load(&dir.join("civic").join("exceptions.yaml"))
}

fn failed(checks: &[Check]) -> String {
    let f: Vec<&str> = checks
        .iter()
        .filter(|c| !c.ok)
        .map(|c| c.check.as_str())
        .collect();
    if f.is_empty() {
        "-".to_owned()
    } else {
        f.join(",")
    }
}

fn print_extracted(x: &Extracted) {
    println!(
        "{:<12} {:<9} {}  {:<12} failed: {:<28} portfolios {:>2}  institutions {:>3}  functions {:>3}  laws {:>3}{}",
        x.doc_id,
        x.kind,
        x.effective_from,
        x.status,
        failed(&x.checks),
        x.portfolios,
        x.institutions,
        x.functions,
        x.laws,
        x.amends
            .as_deref()
            .map(|a| format!("  amends {a}"))
            .unwrap_or_default()
    );
    for c in x.checks.iter().filter(|c| !c.ok) {
        println!("    FAIL {}: {}", c.check, c.detail);
    }
}

fn print_candidate(c: &Candidate) {
    let (kind, eff, conf) = match &c.confirmation {
        Some(k) => (
            k.kind.unwrap_or("?"),
            k.effective_from.to_string(),
            if k.confirmed {
                "Art.43/44".to_owned()
            } else {
                format!("art {:?}: not Cabinet", k.articles)
            },
        ),
        None => ("-", "-".to_owned(), "(file not archived)".to_owned()),
    };
    println!(
        "{:<12} {}  en {:<8}  {:<9} {:<10}  {:<12} {:<20} {}",
        c.doc_id,
        c.issued_on,
        c.en_status.as_deref().unwrap_or("-"),
        kind,
        eff,
        c.extracted.as_deref().unwrap_or("-"),
        conf,
        c.title.chars().take(70).collect::<String>()
    );
}

pub async fn run(g: &Global, cmd: CivicCmd) -> Result<()> {
    match cmd {
        CivicCmd::Discover { json } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Api).await?;
            let cands = discover::discover(&pool, &st).await?;
            if json {
                return print_json(&cands);
            }
            for c in &cands {
                print_candidate(c);
            }
            let ready = cands
                .iter()
                .filter(|c| c.confirmation.as_ref().is_some_and(|k| k.confirmed))
                .count();
            println!(
                "{} candidates, {ready} confirmed from the text, {} waiting for their English file",
                cands.len(),
                cands.iter().filter(|c| c.confirmation.is_none()).count()
            );
            Ok(())
        }
        CivicCmd::Extract { doc_id, all, json } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let al = aliases(g)?;
            let ex = exceptions(g)?;
            let sb = Sandbox::from_env()?;
            let ids: Vec<String> = match (doc_id, all) {
                (Some(d), _) => vec![d],
                (None, true) => {
                    let mut c: Vec<Candidate> = discover::discover(&pool, &st)
                        .await?
                        .into_iter()
                        .filter(|c| {
                            c.confirmation
                                .as_ref()
                                .is_some_and(|k| k.confirmed && k.kind.is_some())
                                && !matches!(c.extracted.as_deref(), Some("approved" | "rejected"))
                        })
                        .collect();
                    // baselines first (an amendment needs its baseline), then by date
                    c.sort_by_key(|c| {
                        (
                            c.confirmation.as_ref().and_then(|k| k.kind) != Some("baseline"),
                            c.issued_on,
                            c.doc_id.clone(),
                        )
                    });
                    c.into_iter().map(|c| c.doc_id).collect()
                }
                (None, false) => bail!("give a doc_id or --all"),
            };
            let mut out: Vec<Extracted> = Vec::new();
            let mut errors = 0;
            for id in &ids {
                match extract::extract(&pool, &st, &sb, &al, &ex, id).await {
                    Ok(x) => {
                        if !json {
                            print_extracted(&x);
                        }
                        out.push(x);
                    }
                    Err(e @ (ExtractError::NotReady(_) | ExtractError::NotInstrument(_)))
                        if ids.len() > 1 =>
                    {
                        eprintln!("skip {id}: {e}");
                    }
                    Err(e) => {
                        eprintln!("error {id}: {e}");
                        errors += 1;
                    }
                }
            }
            if json {
                print_json(&out)?;
            } else {
                let by = |s: &str| out.iter().filter(|x| x.status == s).count();
                println!(
                    "{} extracted: {} validated, {} needs_review",
                    out.len(),
                    by("validated"),
                    by("needs_review")
                );
            }
            if errors > 0 {
                bail!("{errors} instrument(s) failed");
            }
            Ok(())
        }
        CivicCmd::Approve { doc_id, by } => review(g, &doc_id, true, &by).await,
        CivicCmd::Reject { doc_id, by } => review(g, &doc_id, false, &by).await,
        CivicCmd::Build { json } => {
            let pool = pool(g, PoolRole::Ingest).await?;
            let al = aliases(g)?;
            let r: BuildReport = build::build(&pool, &al).await?;
            // the structure in force changed: the eras follow it
            let eras = persons::derive_eras(&pool).await?;
            if json {
                return print_json(&r);
            }
            println!("{eras} era(s) derived");
            let a = &r.amendments;
            println!(
                "{} amendment(s): {} applied and served, {} of {} change(s) applied{}",
                a.amendments,
                a.served,
                a.changes_applied,
                a.changes_total,
                if a.needs_review.is_empty() {
                    String::new()
                } else {
                    format!("; needs review: {}", a.needs_review.join(", "))
                }
            );
            println!(
                "{} served instruments make {} structures -> {} entities, {} assignments ({} in force); {} institutions listed under two ministers in one structure (first listing kept); {} aliases",
                r.instruments,
                r.steps,
                r.entities,
                r.assignments,
                r.open,
                r.shared_listings,
                r.aliases_loaded
            );
            Ok(())
        }
        CivicCmd::Aliases(AliasCmd::Suggest { min }) => {
            let dir = find_registry(g.registry.as_deref())?;
            let pool = pool(g, PoolRole::Api).await?;
            let al = aliases(g)?;
            let found = suggest::suggest(&pool, &al, min).await?;
            let path = dir.join("civic").join("alias-suggestions.yaml");
            std::fs::write(&path, suggest::render(&found, min))
                .with_context(|| format!("writing {}", path.display()))?;
            println!(
                "{} candidate pair(s) at similarity >= {min} written to {}",
                found.len(),
                path.display()
            );
            Ok(())
        }
        CivicCmd::Changes {
            doc_id,
            problems,
            json,
        } => {
            let pool = pool(g, PoolRole::Api).await?;
            let c = civic::amendment_changes(&pool, &doc_id).await?;
            if json {
                return print_json(&c);
            }
            println!(
                "{} ({}), effective {}, amends {}: {}",
                c.number.as_deref().unwrap_or(&c.doc_id),
                c.doc_id,
                c.effective_from,
                c.amends.as_deref().unwrap_or("?"),
                c.status
            );
            for k in &c.checks {
                println!(
                    "  {} {} {}",
                    if k.ok { "ok  " } else { "FAIL" },
                    k.check,
                    k.detail
                );
            }
            for ch in c
                .changes
                .iter()
                .filter(|ch| !problems || ch.ok != Some(true))
            {
                let mark = match (ch.applied, ch.ok) {
                    (Some(true), Some(true)) => "applied ",
                    (Some(true), _) => "REVIEW  ",
                    (Some(false), Some(true)) => "other-language",
                    (Some(false), _) => "SKIPPED ",
                    (None, _) => "not reached",
                };
                let heading = match (ch.heading_no, &ch.heading_title) {
                    (Some(n), Some(t)) => format!("{n:02}. {t}"),
                    (None, Some(t)) => t.clone(),
                    _ => String::new(),
                };
                println!(
                    "{:<10} p{:<3} {mark} {:<17} {}{}",
                    ch.clause,
                    ch.page.unwrap_or(0),
                    ch.op,
                    heading,
                    ch.note
                        .as_deref()
                        .map_or(String::new(), |n| format!("\n           {n}"))
                );
            }
            Ok(())
        }
        CivicCmd::Seed { json } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let reg = Registry::load(&dir)?;
            let r = persons::seed(&pool, &st, &reg).await?;
            if json {
                return print_json(&r);
            }
            println!(
                "{} persons, {} tenures ({} validated against a gazette, {} needs_review), {} gazette quotes found on their pages",
                r.persons, r.tenures, r.validated, r.needs_review, r.evidence_found
            );
            for f in &r.failed {
                println!("  FAIL {f}");
            }
            println!(
                "{} eras; {} instruments linked to a head of state, {} not{}",
                r.eras,
                r.instruments_linked,
                r.instruments_unlinked,
                if r.unmatched_names.is_empty() {
                    String::new()
                } else {
                    format!(" (unmatched names: {})", r.unmatched_names.join(", "))
                }
            );
            for m in &r.head_mismatches {
                println!("  WARN {m}");
            }
            Ok(())
        }
        CivicCmd::Appointments(AppointCmd::Extract {
            doc,
            all,
            from,
            json,
        }) => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            if doc.is_none() && !all {
                bail!("give --doc <doc_id> or --all");
            }
            let opts = ExtractOptions {
                doc,
                from: from
                    .unwrap_or_else(|| appoint_run::DEFAULT_FROM.parse().expect("default from")),
            };
            let r = appoint_run::extract(&pool, &st, &dir, &opts).await?;
            if json {
                return print_json(&r);
            }
            println!(
                "{} gazettes read, {} with notices ({} notices); {} rows: {} validated, {} needs_review, {} rejected",
                r.documents,
                r.with_notices,
                r.notices,
                r.rows,
                r.validated,
                r.needs_review,
                r.rejected
            );
            println!(
                "names: {} unmatched, {} ambiguous; {} cabinet titles matched no heading",
                r.person_unmatched, r.person_ambiguous, r.office_unmatched
            );
            for n in r.incomplete_notices.iter().take(20) {
                println!("  not paired: {n}");
            }
            Ok(())
        }
        CivicCmd::Places(PlacesCmd::Extract { doc, all, json }) => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            if doc.is_none() && !all {
                bail!("give --doc <doc_id> or --all");
            }
            let r = place_run::extract(&pool, &st, &place_run::ExtractOptions { doc, since: None })
                .await?;
            if json {
                return print_json(&r);
            }
            println!(
                "{} gazettes read, {} with notices ({} notices); {} rows: {} validated, {} needs_review; {} names linked to a person",
                r.documents,
                r.with_notices,
                r.notices,
                r.rows,
                r.validated,
                r.needs_review,
                r.persons_linked
            );
            for d in &r.unread {
                println!("  no English text: {d}");
            }
            for n in &r.unpaired {
                println!("  not paired: {n}");
            }
            Ok(())
        }
        CivicCmd::Places(PlacesCmd::Build { json }) => {
            let pool = pool(g, PoolRole::Ingest).await?;
            let r = place_run::build(&pool).await?;
            if json {
                return print_json(&r);
            }
            println!(
                "{} offices, {} tenures ({} in office, {} with no start in the archive, {} with an unknown end); {} rows wait for review",
                r.offices, r.tenures, r.in_office, r.start_unknown, r.end_unknown, r.rows_waiting
            );
            for e in &r.ends_without_start {
                println!("  end without a start: {e}");
            }
            Ok(())
        }
        CivicCmd::Places(PlacesCmd::Issuers { all, json }) => {
            let pool = pool(g, PoolRole::Ingest).await?;
            let r = place_run::issuers(&pool, all).await?;
            if json {
                return print_json(&r);
            }
            println!(
                "{} gazettes derived, {} name a body; {} ministries ({} matched to the structure in force); {} institutions matched",
                r.derived, r.with_issuer, r.ministries, r.ministries_resolved, r.entities_resolved
            );
            for (k, n) in &r.by_kind {
                println!("  {k}: {n}");
            }
            Ok(())
        }
        CivicCmd::Appointments(AppointCmd::Build { json }) => {
            let dir = find_registry(g.registry.as_deref())?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let r = appoint_build::build(&pool, &dir).await?;
            if json {
                return print_json(&r);
            }
            println!(
                "{} rows used -> {} offices, {} tenures ({} validated, {} needs_review, {} contested); {} replaced, {} ended at a new structure, {} carried over a renamed ministry; {} families",
                r.rows_used,
                r.offices,
                r.tenures,
                r.validated,
                r.needs_review,
                r.contested,
                r.replaced,
                r.restructured,
                r.carried,
                r.families
            );
            println!("overlapping Cabinet tenures: {}", r.overlaps);
            for o in &r.overlap_list {
                println!("  overlap: {o}");
            }
            for o in r.orphan_ends.iter().take(30) {
                println!("  orphan end: {o}");
            }
            for o in r.same_day.iter().take(20) {
                println!("  same day: {o}");
            }
            Ok(())
        }
        CivicCmd::Appointments(AppointCmd::Coverage { from, json }) => {
            let pool = pool(g, PoolRole::Api).await?;
            let from: NaiveDate = from.unwrap_or_else(|| "2015-01-01".parse().expect("date"));
            let dates = civic::structure_dates(&pool).await?;
            let mut out = Vec::new();
            for (d, doc) in dates.into_iter().filter(|(d, _)| *d >= from) {
                let s = civic::structure_with_holders(&pool, d).await?;
                let n = s.portfolios.len();
                let mut by = std::collections::BTreeMap::<String, usize>::new();
                let (mut with_evidence, mut verified) = (0usize, 0usize);
                let mut missing: Vec<String> = Vec::new();
                let mut grace = 0usize;
                for p in &s.portfolios {
                    let office = format!("minister:{}", p.portfolio_key);
                    let any: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM civic.tenures WHERE office_key = $1 AND superseded_at IS NULL
                           AND status <> 'rejected' AND valid_from <= $2::date + 30 AND (valid_to IS NULL OR valid_to > $2))",
                    )
                    .bind(&office)
                    .bind(d)
                    .fetch_one(&pool)
                    .await?;
                    if any {
                        grace += 1;
                    }
                }
                for p in &s.portfolios {
                    if let Some(h) = &p.holders {
                        *by.entry(format!("{:?}", h.holder_state)).or_default() += 1;
                        if h.holder.is_none() {
                            missing.push(format!("{} [{:?}]", p.title, h.holder_state));
                        }
                        if let Some(x) = &h.holder {
                            if x.evidence.is_some() {
                                with_evidence += 1;
                            }
                            if x.verified {
                                verified += 1;
                            }
                        }
                    }
                }
                out.push(serde_json::json!({
                    "date": d.to_string(), "structure": doc, "headings": n,
                    "with_holder_and_evidence": with_evidence, "verified": verified,
                    "within_30_days": grace, "missing": missing,
                    "pct": if n == 0 { 0.0 } else { 100.0 * with_evidence as f64 / n as f64 },
                    "states": by,
                }));
            }
            if json {
                return print_json(&out);
            }
            for o in &out {
                println!(
                    "{}  {:<12} headings {:>2}  with holder+evidence {:>2} ({:>5.1}%)  verified {:>2}  +30d {:>2}  {}",
                    o["date"].as_str().unwrap_or(""),
                    o["structure"].as_str().unwrap_or(""),
                    o["headings"],
                    o["with_holder_and_evidence"],
                    o["pct"].as_f64().unwrap_or(0.0),
                    o["verified"],
                    o["within_30_days"],
                    o["states"]
                );
                if let Some(m) = o["missing"].as_array() {
                    for x in m {
                        println!("    no holder: {}", x.as_str().unwrap_or(""));
                    }
                }
            }
            Ok(())
        }
        CivicCmd::Appointments(AppointCmd::Review { out }) => {
            let pool = pool(g, PoolRole::Api).await?;
            let r = appoint_review::review(&pool).await?;
            let yaml = lanka_core::yaml::to_string(&r)?;
            match out {
                Some(p) => {
                    std::fs::write(&p, yaml)?;
                    println!("review written to {}", p.display());
                }
                None => print!("{yaml}"),
            }
            Ok(())
        }
        CivicCmd::Persons(PersonsCmd::Suggest) => {
            let dir = find_registry(g.registry.as_deref())?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let (added, total) = appoint_run::suggest_persons(&pool, &dir).await?;
            println!(
                "{added} new suggestion(s), {total} in {}",
                dir.join("civic")
                    .join(appoint_run::SUGGESTIONS_FILE)
                    .display()
            );
            Ok(())
        }
        CivicCmd::Portraits(PortraitsCmd::Switch) => {
            let dir = find_registry(g.registry.as_deref())?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let reg = Registry::load(&dir)?;
            let shown = portraits::apply_switch(&pool, &reg).await?;
            let held: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM civic.person_media WHERE rights_class = $1",
            )
            .bind(portraits::OFFICIAL)
            .fetch_one(&pool)
            .await?;
            println!(
                "official portraits {} ({held} stored, none deleted)",
                if shown { "shown" } else { "withdrawn" }
            );
            Ok(())
        }
        CivicCmd::Portraits(PortraitsCmd::ParliamentReview {
            apply,
            cache_dir,
            refresh,
            json,
        }) => {
            let dir = find_registry(g.registry.as_deref())?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let cache = cache_dir.unwrap_or_else(parliament::default_cache);
            let members = parliament::fetch_directory(&cache, refresh).await?;
            let held: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT t.person_key, o.kind, coalesce(t.title_printed, o.title)
                   FROM civic.tenures t JOIN civic.offices o USING (office_key)
                  WHERE t.valid_to IS NULL AND t.superseded_at IS NULL AND t.status <> 'rejected'",
            )
            .fetch_all(&pool)
            .await?;
            let held: Vec<parliament::HeldOffice> = held
                .into_iter()
                .map(|(person_key, kind, title)| parliament::HeldOffice {
                    person_key,
                    kind,
                    title,
                })
                .collect();
            let report = parliament::write_review(&dir, &members, &held, apply)?;
            if json {
                return print_json(&report);
            }
            println!(
                "{} members: {} matched, {} to review, {} with no person record",
                report.members, report.matched, report.review, report.no_person
            );
            if apply {
                println!(
                    "pinned {} official portrait(s), kept {} Commons file(s), added {} pending suggestion(s)",
                    report.pinned.len(),
                    report.kept_commons.len(),
                    report.suggested
                );
            }
            println!(
                "wrote {}",
                dir.join("civic").join(parliament::REVIEW_FILE).display()
            );
            Ok(())
        }
        CivicCmd::Portraits(PortraitsCmd::Fetch {
            only,
            refresh,
            allow_partial,
            json,
        }) => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let reg = Registry::load(&dir)?;
            let out = portraits::fetch(&pool, &st, &reg, only.as_deref(), refresh).await?;
            if json {
                print_json(&out)?;
            } else {
                for o in &out {
                    println!("{:<26} {:<9} {}", o.person_key, o.result, o.detail);
                }
            }
            let n = |r: &str| out.iter().filter(|o| o.result == r).count();
            let summary = format!(
                "{} stored, {} rejected, {} skipped, {} withdrawn, {} no person, {} failed",
                n("stored"),
                n("rejected"),
                n("skipped"),
                n("withdrawn"),
                n(portraits::NO_PERSON),
                n("failed")
            );
            if json {
                eprintln!("{summary}");
            } else {
                println!("{summary}");
            }
            portraits_verdict(n("failed"), n(portraits::NO_PERSON), allow_partial)
        }
        CivicCmd::Show { at, institutions } => {
            let pool = pool(g, PoolRole::Api).await?;
            let at = at.unwrap_or_else(|| chrono::Utc::now().date_naive());
            let s = civic::structure(&pool, at)
                .await
                .with_context(|| format!("structure on {at}"))?;
            println!(
                "structure on {at}: gazette {} ({}), in force from {}",
                s.instrument
                    .number
                    .as_deref()
                    .unwrap_or(&s.instrument.doc_id),
                s.instrument.doc_id,
                s.instrument.effective_from
            );
            for a in &s.amendments_since {
                println!(
                    "  amended since: {} from {}  {}",
                    a.doc_id,
                    a.effective_from,
                    a.title.as_deref().unwrap_or("")
                );
            }
            for p in &s.portfolios {
                println!(
                    "{:>2}. {:<70}  p{:<3} functions {:>2}  institutions {:>2}  laws {:>2}",
                    p.seq,
                    p.title,
                    p.page.unwrap_or(0),
                    p.functions.len(),
                    p.institutions.len(),
                    p.laws.len()
                );
                if institutions {
                    for i in &p.institutions {
                        println!(
                            "       {:>2}. {}  [{}]",
                            i.item_no,
                            i.text,
                            i.kind.as_deref().unwrap_or("?")
                        );
                    }
                }
            }
            let (f, i, l) = s.portfolios.iter().fold((0, 0, 0), |a, p| {
                (
                    a.0 + p.functions.len(),
                    a.1 + p.institutions.len(),
                    a.2 + p.laws.len(),
                )
            });
            println!(
                "{} ministers, {f} functions, {i} institutions, {l} laws",
                s.portfolios.len()
            );
            Ok(())
        }
    }
}

async fn review(g: &Global, doc_id: &str, approve: bool, by: &str) -> Result<()> {
    let pool = pool(g, PoolRole::Ingest).await?;
    extract::review(&pool, doc_id, approve, by).await?;
    println!(
        "{doc_id} {} by {by}; run `lanka civic build` to update the assignments",
        if approve { "approved" } else { "rejected" }
    );
    Ok(())
}

/// The exit of `civic portraits fetch`: any failure fails; a pin whose person
/// the database does not hold fails unless `allow_partial`, which warns.
fn portraits_verdict(failed: usize, no_person: usize, allow_partial: bool) -> Result<()> {
    if failed > 0 {
        bail!("{failed} portrait(s) failed");
    }
    if no_person > 0 {
        if !allow_partial {
            bail!(
                "{no_person} portrait(s) name a person civic.persons does not hold \
                 (--allow-partial stores the others and exits 0)"
            );
        }
        eprintln!(
            "warning: {no_person} portrait(s) not fetched: their person is not in civic.persons \
             (a snapshot older than portraits.yaml); the next fetch after they arrive stores them"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::portraits_verdict;

    #[test]
    fn a_failure_always_fails() {
        assert!(portraits_verdict(1, 0, false).is_err());
        assert!(portraits_verdict(1, 0, true).is_err());
        assert!(portraits_verdict(1, 5, true).is_err());
    }

    #[test]
    fn a_missing_person_fails_unless_partial_is_allowed() {
        let e = portraits_verdict(0, 3, false).expect_err("no-person fails by default");
        assert!(e.to_string().contains("3 portrait(s)"), "{e}");
        assert!(e.to_string().contains("--allow-partial"), "{e}");
        assert!(portraits_verdict(0, 3, true).is_ok());
        assert!(portraits_verdict(0, 0, false).is_ok());
    }
}
