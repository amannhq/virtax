//! What an image's config says that no machine could run by: judged by the
//! worker as it makes a disk from the image and by the control node as a
//! request comes in, and never by apply, so that every build applies every
//! change as every other does.

use virtax_machine::proto as model;

use crate::apply::a_signal;

/// What an image's config says that no machine could run by, in words, or
/// nothing: a stop signal the API does not name, an env key that is empty or
/// holds `=`, a line break or NUL, a NUL in an env value, the command, its
/// args, the user or the directory, or a line break in the user or the
/// directory.
pub fn what_cannot_run(says: &model::ImageSays) -> Option<String> {
    let nul = |text: &str| text.contains('\0');
    let line = |text: &str| text.contains(['\n', '\r']);
    if let Some(signal) = says
        .stop_signal
        .as_deref()
        .filter(|signal| !a_signal(signal))
    {
        return Some(format!("its stop signal, {signal:?}, is not a signal"));
    }
    let mut keys: Vec<&String> = says.env.keys().collect();
    keys.sort();
    for key in keys {
        if key.is_empty() || key.contains('=') || nul(key) || line(key) {
            return Some(format!(
                "{key:?} is not an env key: one is not empty and holds no =, line break or NUL"
            ));
        }
        if nul(&says.env[key]) {
            return Some(format!("the value of env {key:?} holds a NUL"));
        }
    }
    if says.command.iter().any(|word| nul(word)) {
        return Some(String::from("its entrypoint holds a NUL"));
    }
    if says.args.iter().any(|word| nul(word)) {
        return Some(String::from("its cmd holds a NUL"));
    }
    for (what, text) in [("user", &says.user), ("working directory", &says.workdir)] {
        if let Some(text) = text.as_deref().filter(|text| nul(text) || line(text)) {
            return Some(format!("its {what}, {text:?}, holds a line break or NUL"));
        }
    }
    None
}

/// The stop signal a machine started from `disk` stops by when `run` names
/// none, as `disk`'s image says it, if that is no signal: what the control
/// node refuses a request for before it proposes anything.
pub fn stop_signal_not_a_signal(
    run: Option<&model::Run>,
    says: Option<&model::ImageSays>,
) -> Option<String> {
    if run.is_some_and(|run| run.stop_signal.is_some()) {
        return None;
    }
    says?.stop_signal.clone().filter(|signal| !a_signal(signal))
}

#[cfg(test)]
mod tests;
