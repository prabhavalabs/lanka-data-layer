//! Track C1 (13 §2.1): ministries and the institutions in their charge, over
//! time, parsed from the President's Article 44 gazettes.
//!
//! | module | what |
//! |---|---|
//! | [`schedule`] | pure parser: words of a gazette to ministers, columns and items |
//! | [`validate`] | the checks stored with an instrument (`checks`) |
//! | [`entity`] | entity keys, kind guess, the aliases file |
//! | [`instrument`] | baseline vs amendment, effective date, amended gazette, head of state (pure) |
//! | [`discover`] | candidate instruments from document titles, confirmed from the text |
//! | [`extract`] | the pipeline: archive blobs, parse, validate, store |
//! | [`amend`] | pure parser: an amending gazette's words to its changes |
//! | [`apply`] | pure: the structure in force plus an amendment's changes |
//! | [`consolidate`] | the build's first step: every amendment applied in date order |
//! | [`build`] | assignments with continuous intervals; the diff of two dates |
//! | [`persons`] | C3 (§2.3): persons, offices and tenures from the registry; eras |
//! | [`appoint`] | C3 (§2.4): pure parser of appointment, resignation and removal gazettes |
//! | [`appoint_match`] | C3: printed names to persons, printed titles to offices (pure) |
//! | [`appoint_run`] | C3: discover, read, parse and match into `civic.appointment_rows` |
//! | [`appoint_build`] | C3: tenures of the minister offices, portfolio families |
//! | [`appoint_review`] | C3: what a person has to look at |
//! | [`place_offices`] | §2.5: pure parser of the Governor and Chief Secretary gazettes |
//! | [`issuers`] | §2.5: the body a gazette's title opens with (pure) |
//! | [`place_run`] | §2.5: place office rows, place tenures, gazette issuers |
//! | [`portraits`] | C3: pinned portraits as square WebP: Commons files through a licence allow-list, official Parliament photos under their own rights class and switch |
//! | [`parliament`] | C3: the parliament.lk member directory matched to our people, for official portraits |

pub mod amend;
pub mod apply;
pub mod appoint;
pub mod appoint_build;
pub mod appoint_match;
pub mod appoint_review;
pub mod appoint_run;
pub mod build;
pub mod consolidate;
pub mod discover;
pub mod entity;
pub mod exceptions;
pub mod extract;
pub mod instrument;
pub mod issuers;
pub mod parliament;
pub mod persons;
pub mod place_offices;
pub mod place_run;
pub mod portraits;
pub mod schedule;
pub mod schedule_b;
pub mod suggest;
pub mod validate;

/// Parser identifier stored in `civic.instruments.parser`.
pub const PARSER: &str = "schedule/1";
