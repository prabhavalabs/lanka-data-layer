//! YAML for the registry, the profile and the civic files: the one YAML
//! reader and writer of the engine.
//!
//! The registry was written against `serde_yaml` (libyaml), whose last
//! forks sit on the unmaintained `unsafe-libyaml` (RUSTSEC-2024-0449). This
//! is `serde-saphyr` (safe Rust), set to read and write the same way:
//!
//! - booleans are the YAML 1.2 core spellings only (`true`, `True`, `TRUE`,
//!   and the same for false): `yes`, `no`, `on`, `off` stay strings;
//! - an integer written with leading zeros (`0755`) or with underscores
//!   (`1_000`) stays a string where the target takes any value;
//! - errors are one line (message, line and column), without a snippet;
//! - written YAML is block style, with list items at their key's indent and
//!   long strings never folded, as `serde_yaml` wrote it.
//!
//! `registry_yaml_parity` (lanka-ingest tests) reads every file under
//! `registry/` with it.

use serde::{Deserialize, Serialize};

pub use serde_saphyr::{Error, SerializeError};

fn options() -> serde_saphyr::Options {
    serde_saphyr::options! {
        strict_booleans: true,
        leading_zero_numbers_as_strings: true,
        allow_numeric_underscores: false,
        lowercase_radix_prefixes_only: true,
        null_as_string: true,
        merge_keys: serde_saphyr::MergeKeyPolicy::AsOrdinary,
        non_finite_float_policy: serde_saphyr::NonFiniteFloatPolicy::PassThrough,
        with_snippet: false,
    }
}

fn ser_options() -> serde_saphyr::SerializerOptions {
    serde_saphyr::ser_options! {
        folded_wrap_chars: usize::MAX,
        yaml_12: true,
        no_lang_directive: true,
    }
}

/// Reads one YAML document.
pub fn from_str<'de, T: Deserialize<'de>>(text: &'de str) -> Result<T, Error> {
    serde_saphyr::from_str_with_options(text, options())
}

/// Reads one YAML document from UTF-8 bytes.
pub fn from_slice<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, Error> {
    serde_saphyr::from_slice_with_options(bytes, options())
}

/// Writes `value` as one YAML document.
pub fn to_string<T: Serialize>(value: &T) -> Result<String, SerializeError> {
    serde_saphyr::to_string_with_options(value, ser_options())
}
