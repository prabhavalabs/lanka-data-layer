//! Allowlist of source licences whose raw files may be published to the public
//! `archive-sources` repository (ADR 0029).
//!
//! Shared between `lanka-ingest` (which decides what `sources mirror` uploads)
//! and `lanka-core` (which reports staging vs unarchivable bytes in
//! `/v2/status`).

/// The licence of a source as the registry records it (`catalog.licences`).
#[derive(Debug, Clone, Default)]
pub struct Licence {
    pub id: String,
    /// `open`, `attribution`, `permission_unclear` or `restricted`.
    pub status: String,
    /// `bulk`, `api`, `link` or `internal` (08 §2).
    pub redistribution: String,
    pub non_commercial: bool,
}

/// Whether a source's files may be published, and the bucket they count under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allowed(String),
    Denied(String),
}

impl Verdict {
    #[must_use]
    pub fn allowed(&self) -> bool {
        matches!(self, Self::Allowed(_))
    }

    #[must_use]
    pub fn bucket(&self) -> &str {
        match self {
            Self::Allowed(b) | Self::Denied(b) => b,
        }
    }
}

/// The licence id the registry uses to mark Sri Lankan official texts that are
/// excluded from copyright by the Intellectual Property Act No. 36 of 2003,
/// s. 8(b). No source carries it today; `lk-gov-unstated` (permission unclear)
/// does **not** qualify.
pub const LK_OFFICIAL_TEXT: &str = "lk-gov-ip8b";

/// The bucket of one licence-id part, when it is on the allowlist.
fn allowed_part(part: &str) -> Option<&'static str> {
    let p = part.trim();
    if p.contains("-nc") || p.contains("-nd") || p.contains("noncommercial") {
        return None;
    }
    match p {
        "cc0-1.0" | "cc0" | "public-domain" | "pddl" | "pddl-1.0" => {
            Some("public domain / CC0 / PDDL")
        }
        "odbl" | "odbl-1.0" => Some("ODbL"),
        "mit" => Some("MIT"),
        LK_OFFICIAL_TEXT => Some("Sri Lankan official text (IP Act s. 8(b))"),
        _ if p.starts_with("cc-by") => Some("CC BY family"),
        _ if p.starts_with("ogl-") => Some("OGL"),
        _ if p.starts_with("cdla-permissive") => Some("CDLA-Permissive"),
        _ if p.starts_with("pddl") || p.starts_with("cc0") => Some("public domain / CC0 / PDDL"),
        _ => None,
    }
}

/// Classifies a licence against the explicit allowlist (ADR 0029): CC0, PDDL,
/// public domain, ODbL, CC BY and CC BY-SA in any version or jurisdiction
/// (never NC or ND), OGL, CDLA-Permissive, MIT data, and the registry's marker
/// for Sri Lankan official texts. A combined id (`a+b`) needs every part on the
/// list. The registry's own tier must also be `bulk` and the licence not
/// non-commercial. Anything else stays local, with the reason as its bucket.
#[must_use]
pub fn classify(l: &Licence) -> Verdict {
    if l.non_commercial || l.id.contains("-nc") || l.id.contains("-nd") {
        return Verdict::Denied("non-commercial / no-derivatives".to_owned());
    }
    let parts: Vec<&str> = l.id.split('+').collect();
    let buckets: Vec<Option<&'static str>> = parts.iter().map(|p| allowed_part(p)).collect();
    if buckets.iter().all(Option::is_some) && !buckets.is_empty() {
        if l.redistribution != "bulk" {
            return Verdict::Denied(format!(
                "redistribution tier `{}` is not bulk",
                l.redistribution
            ));
        }
        let mut names: Vec<&str> = buckets.into_iter().flatten().collect();
        names.dedup();
        return Verdict::Allowed(names.join(" + "));
    }
    Verdict::Denied(match l.status.as_str() {
        "restricted" => "restricted terms".to_owned(),
        "permission_unclear" => "permission unclear (kept local)".to_owned(),
        _ => "licence not on the allowlist (kept local)".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lic(id: &str, status: &str, redist: &str, nc: bool) -> Licence {
        Licence {
            id: id.to_owned(),
            status: status.to_owned(),
            redistribution: redist.to_owned(),
            non_commercial: nc,
        }
    }

    #[test]
    fn the_allowlist_admits_open_licences_and_nothing_else() {
        for id in [
            "cc0-1.0",
            "public-domain",
            "odbl-1.0",
            "odbl-1.0+cc-by-sa-4.0",
            "cc-by-4.0",
            "cc-by-4.0+odbl",
            "cc-by-igo-3.0",
            "cc-by-sa-3.0-igo",
            "cc-by-sa-4.0",
            "cdla-permissive-2.0+odbl",
            "mit",
            "ogl-uk-3.0",
            "pddl-1.0",
            LK_OFFICIAL_TEXT,
        ] {
            assert!(
                classify(&lic(id, "attribution", "bulk", false)).allowed(),
                "{id}"
            );
        }
        for (id, status, nc) in [
            ("lk-gov-unstated", "permission_unclear", false),
            ("mit-code+lk-gov-unstated", "permission_unclear", false),
            ("cc-by-nc-4.0", "restricted", true),
            ("cc-by-nc-sa-3.0-igo", "restricted", true),
            ("cc-by-nd-4.0", "restricted", false),
            ("gadm-noncommercial", "restricted", false),
            ("copernicus-dem-licence", "attribution", false),
            ("nasa-open-data", "open", false),
            ("eupl-1.2", "attribution", false),
            ("imf-terms", "permission_unclear", false),
            ("gtfs-licence-unstated", "permission_unclear", false),
            ("gbif-cc0-cc-by-cc-by-nc", "attribution", true),
        ] {
            let v = classify(&lic(id, status, "bulk", nc));
            assert!(!v.allowed(), "{id} must stay local, got {v:?}");
        }
        // an allowlisted id whose tier is not bulk still stays local
        assert!(!classify(&lic("cc-by-4.0", "attribution", "link", false)).allowed());
    }

    #[test]
    fn a_non_commercial_flag_wins_over_a_clean_id() {
        assert!(!classify(&lic("cc-by-4.0", "attribution", "bulk", true)).allowed());
    }

    #[test]
    fn buckets_name_the_licence_family() {
        assert_eq!(
            classify(&lic("cc-by-4.0+odbl", "attribution", "bulk", false)).bucket(),
            "CC BY family + ODbL"
        );
        assert_eq!(
            classify(&lic("cc-by-igo-3.0", "attribution", "bulk", false)).bucket(),
            "CC BY family"
        );
        assert_eq!(
            classify(&lic("lk-gov-unstated", "permission_unclear", "api", false)).bucket(),
            "permission unclear (kept local)"
        );
    }
}
