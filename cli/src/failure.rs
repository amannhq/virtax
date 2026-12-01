use serde_json::{Map, Value};

pub use virtax_client::shape::Class;

pub trait Exit {
    fn exit(self) -> u8;
}

impl Exit for Class {
    fn exit(self) -> u8 {
        match self {
            Self::Invalid => 2,
            Self::Missing => 3,
            Self::Conflict => 4,
            Self::Exhausted => 5,
            Self::Forbidden => 6,
            Self::Unavailable => 7,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub class: Class,
    pub reason: String,
    pub details: Vec<(String, Value)>,
}

impl Failure {
    pub fn new(class: Class, reason: impl Into<String>) -> Self {
        Self {
            class,
            reason: reason.into(),
            details: Vec::new(),
        }
    }

    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::new(Class::Invalid, reason)
    }

    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self::new(Class::Unavailable, reason)
    }

    pub fn unreadable(error: &clap::Error) -> Self {
        let rendered = error.render().to_string();
        let said: Vec<&str> = rendered
            .lines()
            .take_while(|line| !line.trim().is_empty())
            .map(str::trim)
            .collect();
        let said = said.join(" ");
        let reason = said.strip_prefix("error: ").unwrap_or(&said);
        Self::invalid(if reason.is_empty() {
            "the command line cannot be read"
        } else {
            reason
        })
    }

    pub fn unreadable_line(error: &clap::Error, root: clap::Command, words: &[String]) -> Self {
        use clap::error::{ContextKind, ContextValue, ErrorKind};

        let suggested = |kind| match error.get(kind) {
            Some(ContextValue::String(one)) => Some(one.clone()),
            Some(ContextValue::Strings(many)) => many.last().cloned(),
            _ => None,
        };
        let (path, group) = group_of(root, words);
        let commands: Vec<Value> = group
            .get_subcommands()
            .filter(|command| !command.is_hide_set())
            .map(|command| command.get_name().into())
            .collect();
        match error.kind() {
            ErrorKind::InvalidSubcommand if !commands.is_empty() => {
                let word = match error.get(ContextKind::InvalidSubcommand) {
                    Some(ContextValue::String(word)) => word.clone(),
                    _ => String::new(),
                };
                let reason = match suggested(ContextKind::SuggestedSubcommand) {
                    Some(meant) => {
                        format!(
                            "'{word}' is not one of the commands of {path}; did you mean {meant}?"
                        )
                    }
                    None => format!("'{word}' is not one of the commands of {path}"),
                };
                Self::invalid(reason).detail("commands", commands)
            }
            ErrorKind::MissingSubcommand | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                if !commands.is_empty() =>
            {
                Self::invalid(format!("{path} needs one of its commands"))
                    .detail("commands", commands)
            }
            _ => {
                let read = Self::unreadable(error);
                match suggested(ContextKind::SuggestedArg) {
                    Some(meant) => Self::invalid(format!("{}; did you mean {meant}?", read.reason)),
                    None => read,
                }
            }
        }
    }

    pub fn detail(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        self.details.push((name.into(), value.into()));
        self
    }

    pub fn json(&self) -> Value {
        let mut fields = Map::new();
        fields.insert("failure".into(), self.class.name().into());
        fields.insert("reason".into(), self.reason.clone().into());
        for (name, value) in &self.details {
            fields.insert(name.clone(), value.clone());
        }
        Value::Object(fields)
    }
}

fn group_of(root: clap::Command, words: &[String]) -> (String, clap::Command) {
    let mut path = vec![root.get_name().to_owned()];
    let mut group = root;
    for word in words.iter().skip(1) {
        if word == "--" {
            break;
        }
        if word.starts_with('-') {
            continue;
        }
        let Some(inner) = group.find_subcommand(word).cloned() else {
            break;
        };
        path.push(inner.get_name().to_owned());
        group = inner;
    }
    (path.join(" "), group)
}

impl From<tonic::Status> for Failure {
    fn from(status: tonic::Status) -> Self {
        let failed = virtax_client::shape::failure(&status);
        Self {
            class: failed.class,
            reason: failed.reason,
            details: failed.details.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::{Arg, Command};

    use super::*;

    fn read(words: &[&str]) -> Failure {
        let command = Command::new("vx").subcommand(
            Command::new("get").arg(Arg::new("machine").value_name("MACHINE").required(true)),
        );
        let error = command.try_get_matches_from(words).unwrap_err();
        Failure::unreadable(&error)
    }

    #[test]
    fn an_unreadable_command_line_names_the_word() {
        assert_eq!(
            read(&["vx", "get"]).reason,
            "the following required arguments were not provided: <MACHINE>"
        );
        assert_eq!(
            read(&["vx", "get", "m-1", "--bogus"]).reason,
            "unexpected argument '--bogus' found"
        );
        assert_eq!(
            read(&["vx", "nosuch"]).reason,
            "unrecognized subcommand 'nosuch'"
        );
        assert_eq!(read(&["vx", "get"]).class, Class::Invalid);
    }
}
