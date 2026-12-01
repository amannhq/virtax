use super::{Answer, Applied, proto};

pub fn reported(state: &mut proto::State, reported: proto::Reported) -> Applied {
    if reported.by.is_empty() {
        return super::reported(state, reported);
    }
    let told = (reported.incarnation, reported.sequence);
    match state
        .reported
        .iter_mut()
        .find(|known| known.node == reported.by)
    {
        Some(known) if (known.incarnation, known.sequence) >= told => {
            return Ok(Answer::of(&proto::Noted {}));
        }
        Some(known) => (known.incarnation, known.sequence) = told,
        None => state.reported.push(proto::ReportsUpTo {
            node: reported.by.clone(),
            incarnation: reported.incarnation,
            sequence: reported.sequence,
        }),
    }
    super::reported(state, reported)
}
