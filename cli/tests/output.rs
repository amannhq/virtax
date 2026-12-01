use std::process::{Command, Output};

fn vx(words: &[&str]) -> Output {
    let home = std::env::temp_dir().join(format!("vx-output-{}", std::process::id()));
    Command::new(env!("CARGO_BIN_EXE_vx"))
        .args(words)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env_remove("VIRTAX_API")
        .env_remove("VIRTAX_API_KEY")
        .output()
        .expect("vx runs")
}

#[test]
fn an_unreadable_command_line_is_a_plain_problem_and_exits_2() {
    let out = vx(&["machine", "--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "error: unexpected argument '--bogus' found\n"
    );
}

#[test]
fn with_json_a_problem_is_its_fields_on_standard_error() {
    let out = vx(&["--json", "nosuch"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let fields: serde_json::Value = serde_json::from_slice(&out.stderr).expect("json");
    assert_eq!(fields["failure"], "invalid");
    assert_eq!(
        fields["reason"],
        "'nosuch' is not one of the commands of vx"
    );
    assert_eq!(fields["commands"][0], "login");
}

fn into_closed_pipe(words: &[&str]) -> Output {
    let (reader, writer) = std::io::pipe().expect("a pipe");
    drop(reader);
    let home = std::env::temp_dir().join(format!("vx-output-{}", std::process::id()));
    Command::new(env!("CARGO_BIN_EXE_vx"))
        .args(words)
        .env("HOME", &home)
        .env_remove("VIRTAX_API")
        .env_remove("VIRTAX_API_KEY")
        .stdout(writer)
        .output()
        .expect("vx runs")
}

#[test]
fn vx_ends_quietly_when_its_output_is_closed() {
    for words in [
        &["--help"][..],
        &[],
        &["machine", "--help"],
        &["completion", "bash"],
    ] {
        let out = into_closed_pipe(words);
        assert_eq!(out.status.code(), Some(0), "{words:?}");
        assert!(
            out.stderr.is_empty(),
            "{words:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn a_group_given_no_command_or_another_word_names_its_commands() {
    for (words, reason) in [
        (
            &["machine", "mch_123"][..],
            "'mch_123' is not one of the commands of vx machine",
        ),
        (&["machine"][..], "vx machine needs one of its commands"),
        (
            &["machine", "creat"][..],
            "'creat' is not one of the commands of vx machine; did you mean create?",
        ),
    ] {
        let out = vx(words);
        assert_eq!(out.status.code(), Some(2), "{words:?}");
        assert!(out.stdout.is_empty());
        let problem = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            problem.starts_with(&format!("error: {reason}\n  commands: create, get, list,")),
            "{problem}"
        );
    }
}

#[test]
fn a_flag_one_letter_off_is_suggested() {
    let out = vx(&["machine", "create", "dsk_1", "--cpu", "2"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "error: unexpected argument '--cpu' found; did you mean --cpus?\n"
    );
}
