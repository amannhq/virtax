use super::*;

#[tokio::test]
async fn one_channel_is_kept_for_each_worker_until_it_is_forgotten() {
    let channels = Channels::default();
    channels.to("10.0.0.20", 7404).unwrap();
    channels.to("10.0.0.20", 7404).unwrap();
    assert_eq!(
        channels.kept(),
        1,
        "a second call to a worker uses the same connection"
    );
    channels.to("10.0.0.21", 7404).unwrap();
    assert_eq!(channels.kept(), 2);
    channels.forget("10.0.0.20");
    assert_eq!(
        channels.kept(),
        1,
        "a worker that did not answer gets a new connection next time"
    );
    channels.to("10.0.0.20", 7404).unwrap();
    assert_eq!(channels.kept(), 2);
}
