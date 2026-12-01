use std::str::FromStr;

use nix::sys::signal::Signal;
use virtax_init_proto::init::BeginRequest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopSignal(i32);

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0} is not a signal")]
pub struct NoSuchSignal(pub String);

impl StopSignal {
    pub const TERM: Self = Self(libc::SIGTERM);

    pub fn number(self) -> i32 {
        self.0
    }

    pub fn named(name: Option<&str>) -> Result<Self, NoSuchSignal> {
        name.map_or(Ok(Self::TERM), str::parse)
    }

    pub fn of(begun: &BeginRequest) -> Result<Self, NoSuchSignal> {
        Self::named(
            begun
                .run
                .as_ref()
                .and_then(|run| run.stop_signal.as_deref()),
        )
    }
}

fn real_time(offset: &str, from: i32, sign: i32) -> Option<i32> {
    let offset = match offset {
        "" => 0,
        offset => i32::from(offset.parse::<u8>().ok()?),
    };
    Some(from + sign * offset)
}

impl FromStr for StopSignal {
    type Err = NoSuchSignal;

    fn from_str(written: &str) -> Result<Self, Self::Err> {
        let no = || NoSuchSignal(written.to_owned());
        let upper = written.trim().to_ascii_uppercase();
        let name = upper.strip_prefix("SIG").unwrap_or(&upper);
        let number = if let Ok(number) = name.parse::<i32>() {
            number
        } else if let Some(offset) = name.strip_prefix("RTMIN") {
            let offset = offset.strip_prefix('+').unwrap_or(offset);
            real_time(offset, libc::SIGRTMIN(), 1).ok_or_else(no)?
        } else if let Some(offset) = name.strip_prefix("RTMAX") {
            let offset = match offset {
                "" => "",
                offset => offset.strip_prefix('-').ok_or_else(no)?,
            };
            real_time(offset, libc::SIGRTMAX(), -1).ok_or_else(no)?
        } else {
            Signal::from_str(&format!("SIG{name}")).map_err(|_| no())? as i32
        };
        (1..=libc::SIGRTMAX())
            .contains(&number)
            .then_some(Self(number))
            .ok_or_else(no)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(written: &str) -> i32 {
        written.parse::<StopSignal>().unwrap().number()
    }

    #[test]
    fn a_signal_is_named_with_or_without_sig_in_any_case() {
        assert_eq!(number("SIGTERM"), libc::SIGTERM);
        assert_eq!(number("TERM"), libc::SIGTERM);
        assert_eq!(number("term"), libc::SIGTERM);
        assert_eq!(number("SIGINT"), libc::SIGINT);
        assert_eq!(number("QUIT"), libc::SIGQUIT);
        assert_eq!(number("SIGPWR"), libc::SIGPWR);
    }

    #[test]
    fn real_time_signals_count_from_the_c_librarys_first() {
        assert_eq!(number("SIGRTMIN+3"), 37);
        assert_eq!(number("RTMIN+3"), 37);
        assert_eq!(number("RTMIN"), 34);
        assert_eq!(number("SIGRTMAX-2"), 62);
        assert_eq!(number("RTMAX"), 64);
    }

    #[test]
    fn a_signal_may_be_its_number() {
        assert_eq!(number("37"), 37);
        assert_eq!(number("15"), libc::SIGTERM);
        assert_eq!(number("KILL"), libc::SIGKILL);
    }

    #[test]
    fn none_is_term() {
        assert_eq!(StopSignal::named(None), Ok(StopSignal::TERM));
    }

    #[test]
    fn what_is_no_signal_is_refused() {
        for written in [
            "", "SIG", "FOO", "0", "65", "-1", "RTMIN+x", "RTMAX+1", "RTMIN+31", "RTMIN-1",
        ] {
            assert_eq!(
                written.parse::<StopSignal>(),
                Err(NoSuchSignal(written.to_owned())),
                "{written}"
            );
        }
    }
}
