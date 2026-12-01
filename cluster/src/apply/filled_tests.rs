use super::*;

fn says(stop_signal: Option<&str>) -> model::ImageSays {
    model::ImageSays {
        command: vec![String::from("/sbin/init")],
        stop_signal: stop_signal.map(String::from),
        ..Default::default()
    }
}

fn run(stop_signal: Option<&str>) -> model::Inside {
    model::Inside {
        run: Some(model::Run {
            stop_signal: stop_signal.map(String::from),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn in_force(inside: model::Inside, says: &model::ImageSays) -> Option<String> {
    filled(inside, Some(says)).unwrap().run.unwrap().stop_signal
}

#[test]
fn the_stop_signal_in_force_is_the_caller_s_else_the_image_s() {
    assert_eq!(
        in_force(run(Some("TERM")), &says(Some("RTMIN+3"))).as_deref(),
        Some("TERM")
    );
    assert_eq!(
        in_force(run(None), &says(Some("RTMIN+3"))).as_deref(),
        Some("RTMIN+3")
    );
    assert_eq!(in_force(run(None), &says(None)), None);
}
