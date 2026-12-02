use super::held_still;
use crate::failure;

#[test]
fn a_move_s_own_stillness_is_a_span_of_more_than_nothing() {
    assert_eq!(held_still(None).unwrap(), None);
    assert_eq!(held_still(Some(50)).unwrap(), Some(50));
    for nothing in [0, -1, i64::MIN] {
        let refused = held_still(Some(nothing)).unwrap_err();
        assert_eq!(refused.code(), tonic::Code::InvalidArgument);
        assert_eq!(
            failure::detail_name(&refused).as_deref(),
            Some("virtax.control.machine.NotASpan")
        );
    }
}
