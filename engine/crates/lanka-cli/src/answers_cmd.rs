//! From a question to data: `lanka compare`, `lanka related`, `lanka guide`.
//! Both modes of [`crate::user_cmd`], the query core of `/v2/series/compare`,
//! `/v2/series/related` and `/v2/guides`.

use std::fmt::Write as _;

use anyhow::Result;
use clap::Args;
use lanka_core::guides::{GUIDES, RULES, guide};
use lanka_core::relate;

use crate::Global;
use crate::api_client::{DEFAULT_API, Problem};
use crate::render;
use crate::user_cmd::{Backend, Remote, core_problem, emit};

#[derive(Args, Debug)]
pub struct CompareArgs {
    /// A series as `lanka search` names it: indicator/dimension:code,…@area.
    pub a: String,
    /// The other series.
    pub b: String,
    /// First period compared, e.g. 2019-01.
    #[arg(long)]
    pub from: Option<String>,
    /// Last period compared.
    #[arg(long)]
    pub to: Option<String>,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub remote: Remote,
}

pub async fn compare(g: &Global, a: CompareArgs) -> Result<()> {
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => {
            c.get(
                "/v2/series/compare",
                &[
                    ("a", a.a.clone()),
                    ("b", a.b.clone()),
                    ("from", a.from.clone().unwrap_or_default()),
                    ("to", a.to.clone().unwrap_or_default()),
                ],
            )
            .await?
        }
        Backend::Db(dbs) => {
            let c = relate::compare(
                &dbs.pool,
                &dbs.cat,
                &a.a,
                &a.b,
                a.from.as_deref(),
                a.to.as_deref(),
            )
            .await
            .map_err(core_problem)?;
            let ds = [c.a.series.dataset.as_str(), c.b.series.dataset.as_str()];
            dbs.doc(&c, dbs.meta(ds))?
        }
    };
    emit(&doc, a.json, |d| render::comparison(&d.data))
}

#[derive(Args, Debug)]
pub struct RelatedArgs {
    /// A monthly series as `lanka search` names it.
    pub series: String,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub remote: Remote,
}

pub async fn related(g: &Global, a: RelatedArgs) -> Result<()> {
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => {
            c.get("/v2/series/related", &[("series", a.series.clone())])
                .await?
        }
        Backend::Db(dbs) => {
            let r = relate::related(&dbs.pool, &dbs.cat, &a.series)
                .await
                .map_err(core_problem)?;
            let ds: Vec<&str> = std::iter::once(r.series.dataset.as_str())
                .chain(r.related.iter().map(|x| x.series.dataset.as_str()))
                .collect();
            dbs.doc(&r, dbs.meta(ds))?
        }
    };
    emit(&doc, a.json, |d| render::related(&d.data))
}

#[derive(Args, Debug)]
pub struct GuideArgs {
    /// Which question; leave out to list them.
    pub topic: Option<String>,
}

/// The guides are part of the program: no request.
pub fn show_guide(a: &GuideArgs) -> Result<()> {
    let mut t = String::new();
    match a.topic.as_deref() {
        None => {
            for g in GUIDES {
                writeln!(t, "{:<21}{}", g.id, g.question)?;
            }
            writeln!(
                t,
                "\nlanka guide <name> shows what to read and how to work it out."
            )?;
        }
        Some(id) => {
            let Some(g) = guide(id) else {
                let ids: Vec<&str> = GUIDES.iter().map(|g| g.id).collect();
                return Err(Problem::new(
                    "not_found",
                    format!("there is no guide \"{id}\" (guides: {})", ids.join(", ")),
                )
                .into());
            };
            writeln!(t, "{}\n\nRead", g.question)?;
            for r in g.read {
                writeln!(t, "  {}\n    lanka series {}", r.why, r.series)?;
            }
            for (title, lines) in [
                ("Work it out", g.work_out),
                ("The data cannot tell", g.cannot_tell),
                ("Rules", RULES),
            ] {
                writeln!(t, "\n{title}")?;
                for l in lines {
                    writeln!(t, "  - {l}")?;
                }
            }
            if let Some(p) = g.page {
                writeln!(t, "\nWith charts: {DEFAULT_API}{p}")?;
            }
        }
    }
    print!("{t}");
    Ok(())
}
