//! The registry's YAML through `lanka_core::yaml` (serde-saphyr): every file
//! under `registry/` reads, scalars resolve as the registry was written for
//! (the `serde_yaml` rules), and a file the engine writes reads back to the
//! same bytes.
//!
//! When the reader changed from `serde_yaml_ng` to serde-saphyr, every YAML
//! file in the repository was read with both and compared (the same JSON
//! values for all of them); these checks keep that behaviour.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lanka_core::yaml;
use serde_json::{Value, json};

fn registry() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../registry")
}

fn yaml_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).expect("read dir") {
        let p = e.expect("entry").path();
        if p.is_dir() {
            yaml_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "yaml" || x == "yml") {
            out.push(p);
        }
    }
}

#[test]
fn every_registry_file_reads() {
    let mut files = Vec::new();
    yaml_files(&registry(), &mut files);
    assert!(files.len() > 800, "found {} files", files.len());
    let errors: Vec<String> = files
        .iter()
        .filter_map(|f| {
            let bytes = std::fs::read(f).expect("read");
            yaml::from_slice::<Value>(&bytes)
                .err()
                .map(|e| format!("{}: {e}", f.display()))
        })
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
}

fn any(scalar: &str) -> Value {
    let v: Value = yaml::from_str(&format!("v: {scalar}\n")).expect(scalar);
    v["v"].clone()
}

#[test]
fn scalars_resolve_as_the_registry_was_written_for() {
    // Booleans: the YAML 1.2 core spellings only.
    for s in ["true", "True", "TRUE"] {
        assert_eq!(any(s), json!(true), "{s}");
    }
    for s in ["false", "False", "FALSE"] {
        assert_eq!(any(s), json!(false), "{s}");
    }
    for s in ["yes", "no", "on", "off", "y", "n", "Yes", "NO"] {
        assert_eq!(any(s), json!(s), "{s}");
    }
    // Null.
    for s in ["~", "null", "Null", "NULL", ""] {
        assert_eq!(any(s), Value::Null, "{s:?}");
    }
    // Integers: leading zeros and underscores stay text; lowercase radix prefixes only.
    for s in ["0755", "007", "-007", "+00", "079", "1_000", "0X1F", "0O17"] {
        assert_eq!(any(s), json!(s), "{s}");
    }
    assert_eq!(any("0x1F"), json!(31));
    assert_eq!(any("0o17"), json!(15));
    assert_eq!(any("0b101"), json!(5));
    assert_eq!(any("-12"), json!(-12));
    assert_eq!(
        any("18446744073709551615"),
        json!(18_446_744_073_709_551_615_u64)
    );
    // Floats keep their kind (1.0 is not 1); non-finite values have no JSON form.
    assert_eq!(any("1.0").to_string(), "1.0");
    assert_eq!(any("1e3").to_string(), "1000.0");
    assert_eq!(any("6.9271"), json!(6.9271));
    for s in [".inf", "-.inf", ".nan"] {
        assert_eq!(any(s), Value::Null, "{s}");
    }
    // Dates and times are text.
    assert_eq!(any("2026-12-18"), json!("2026-12-18"));
    assert_eq!(any("12:30"), json!("12:30"));
    // `<<` is an ordinary key, not a merge.
    let v: Value = yaml::from_str("a: &x {k: 1}\nb:\n  <<: *x\n").expect("merge");
    assert_eq!(v["b"], json!({"<<": {"k": 1}}));
    // A null-like scalar read as a string is its text.
    let m: BTreeMap<String, String> = yaml::from_str("a: null\nb: ~\nc:\n").expect("strings");
    assert_eq!(m["a"], "null");
    assert_eq!(m["b"], "~");
    assert_eq!(m["c"], "");
    // Duplicate keys are an error.
    assert!(yaml::from_str::<Value>("a: 1\na: 2\n").is_err());
}

#[test]
fn written_yaml_keeps_the_registry_style() {
    #[derive(serde::Serialize)]
    struct Doc<'a> {
        read_on: &'a str,
        answer: &'a str,
        number_text: &'a str,
        list: Vec<&'a str>,
        long: String,
        multi: &'a str,
        empty: Vec<u8>,
    }
    let doc = Doc {
        read_on: "2026-12-09",
        answer: "yes",
        number_text: "12",
        list: vec!["a", "b: c"],
        long: "word ".repeat(30).trim_end().to_owned(),
        multi: "one\ntwo",
        empty: Vec::new(),
    };
    let out = yaml::to_string(&doc).expect("yaml");
    assert_eq!(
        out,
        format!(
            "read_on: 2026-12-09\nanswer: yes\nnumber_text: \"12\"\nlist:\n- a\n- \"b: c\"\nlong: {}\nmulti: |-\n  one\n  two\nempty: []\n",
            doc.long
        )
    );
    let back: Value = yaml::from_str(&out).expect("read back");
    assert_eq!(back["answer"], json!("yes"));
    assert_eq!(back["number_text"], json!("12"));
    assert_eq!(back["multi"], json!("one\ntwo"));
}

#[test]
fn person_suggestions_read_back_to_the_same_bytes() {
    let reg = registry();
    let text =
        std::fs::read_to_string(reg.join("civic/person-suggestions.yaml")).expect("suggestions");
    let body: String = text
        .split_inclusive('\n')
        .skip_while(|l| l.starts_with('#'))
        .collect();
    let s = lanka_ingest::civic::appoint_run::Suggestions::load(&reg).expect("load");
    assert_eq!(yaml::to_string(&s.0).expect("write"), body);
}
