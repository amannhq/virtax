//! What a program's `check-config` answers: whether a configuration file can
//! be used, said with no value from the file in it.

use std::process::ExitCode;

/// Says `ok` on standard output when the configuration loaded, and otherwise
/// why not on standard error, with each value of the file taken out (see
/// [`without_values`]): a configuration holds keys and the places of
/// secrets, and only its path, its lines and the names of its keys are said.
pub fn config_checked<E: std::error::Error>(loaded: Result<(), E>) -> ExitCode {
    match loaded {
        Ok(()) => {
            println!("ok");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {}", without_values(&chain(&error)));
            ExitCode::FAILURE
        }
    }
}

fn chain(error: &dyn std::error::Error) -> String {
    let mut said = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        said.push_str(": ");
        said.push_str(&cause.to_string());
        source = cause.source();
    }
    said
}

/// `said` with every value a configuration's reader may quote taken out: the
/// value an "invalid type" or "invalid value" names, the name of an unknown
/// variant, and every string in double quotes. The names of keys, which
/// serde puts in backquotes, and line numbers stay.
pub fn without_values(said: &str) -> String {
    let mut out = String::from(said);
    for marker in ["invalid type: ", "invalid value: "] {
        let mut from = 0;
        while let Some(found) = out[from..].find(marker) {
            let start = from + found + marker.len();
            let Some(end) = out[start..].rfind(", expected").map(|at| start + at) else {
                out.replace_range(start - 2.., "");
                break;
            };
            out.replace_range(start - 2..end, "");
            from = start - 2;
        }
    }
    let variant = "unknown variant `";
    while let Some(found) = out.find(variant) {
        let start = found + variant.len() - 2;
        let end = out[start + 2..]
            .find('`')
            .map_or(out.len(), |at| start + 2 + at + 1);
        out.replace_range(start..end, "");
    }
    let mut quiet = String::with_capacity(out.len());
    let mut quoted = false;
    for character in out.chars() {
        match (character, quoted) {
            ('"', false) => {
                quoted = true;
                quiet.push_str("\"…");
            }
            ('"', true) => {
                quoted = false;
                quiet.push('"');
            }
            (_, true) => {}
            (character, false) => quiet.push(character),
        }
    }
    if quoted {
        quiet.push('"');
    }
    quiet
}

#[cfg(test)]
mod tests {
    use super::without_values;

    #[test]
    fn a_wrong_type_says_what_was_expected_and_not_the_value() {
        assert_eq!(
            without_values(
                "cannot parse /n.toml: invalid type: string \"s3cr3t, expected\", expected u64 at line 4"
            ),
            "cannot parse /n.toml: invalid type, expected u64 at line 4"
        );
        assert_eq!(
            without_values("invalid value: integer `7`, expected a port above 1024"),
            "invalid value, expected a port above 1024"
        );
    }

    #[test]
    fn an_unknown_variant_and_quoted_strings_lose_their_text_and_key_names_stay() {
        assert_eq!(
            without_values("unknown variant `hunter2`, expected `grpc` or `http` at line 2"),
            "unknown variant, expected `grpc` or `http` at line 2"
        );
        assert_eq!(
            without_values("invalid telemetry endpoint \"https://u:p@x\": no host"),
            "invalid telemetry endpoint \"…\": no host"
        );
        assert_eq!(
            without_values("unknown field `put_away`, expected one of `name`, `at` at line 9"),
            "unknown field `put_away`, expected one of `name`, `at` at line 9"
        );
    }
}
