use std::process::Command;

fn run_help(args: &[&str], envs: &[(&str, &str)]) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lanka"));
    cmd.args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run lanka --help");
    assert!(
        out.status.success(),
        "lanka {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn help_hides_database_url_value_but_keeps_env_var_name() {
    let envs = [("DATABASE_URL", "postgres://u:SECRETPW@h/db")];
    for args in [
        &["--help"][..],
        &["db", "--help"][..],
        &["db", "migrate", "--help"][..],
        &["serve", "--help"][..],
        &["worker", "--help"][..],
    ] {
        let help = run_help(args, &envs);
        assert!(
            !help.contains("SECRETPW"),
            "lanka {} leaked DATABASE_URL value:\n{help}",
            args.join(" ")
        );
        assert!(
            help.contains("DATABASE_URL"),
            "lanka {} omitted DATABASE_URL name:\n{help}",
            args.join(" ")
        );
    }
}

#[test]
fn help_hides_github_token_value_but_keeps_env_var_name() {
    let envs = [("LANKA_ARCHIVE_GITHUB_TOKEN", "ghp_SECRETTOKEN123")];
    for args in [
        &["docs", "mirror", "--help"][..],
        &["docs", "text-verify", "--help"][..],
        &["sources", "mirror", "--help"][..],
    ] {
        let help = run_help(args, &envs);
        assert!(
            !help.contains("SECRETTOKEN123"),
            "lanka {} leaked LANKA_ARCHIVE_GITHUB_TOKEN value:\n{help}",
            args.join(" ")
        );
        assert!(
            help.contains("LANKA_ARCHIVE_GITHUB_TOKEN"),
            "lanka {} omitted LANKA_ARCHIVE_GITHUB_TOKEN name:\n{help}",
            args.join(" ")
        );
    }
}

#[test]
fn help_without_database_url_never_shows_the_dev_default() {
    for args in [
        &["--help"][..],
        &["db", "migrate", "--help"][..],
        &["serve", "--help"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_lanka"))
            .args(args)
            .env_remove("DATABASE_URL")
            .output()
            .expect("run lanka --help");
        assert!(
            out.status.success(),
            "lanka {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
        let help = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !help.contains("lanka-local-dev"),
            "lanka {} showed the dev database URL:\n{help}",
            args.join(" ")
        );
    }
}
