//! A worker answers its storage server's questions about a layer's places
//! from a view that has applied a report of this program of its own: what
//! the cluster agreed before the program started is in it then.

use super::*;

/// A worker's view is caught up only once a report of this program of its
/// own is agreed and applied there, and from then on at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_is_caught_up_once_a_report_of_its_own_is_agreed_and_at_once_after() {
    let pool = Pool::up(15).await;
    let writer = Arc::clone(&pool.workers[1]);
    if tokio::time::timeout(Duration::from_millis(300), writer.caught_up())
        .await
        .is_ok()
    {
        assert!(
            writer.agreed_reports().0 > 0,
            "caught up only once a report of its own is agreed"
        );
    }
    writer.register(Change::Local {
        kept: Vec::new(),
        agreed: writer.agreed_reports(),
    });
    tokio::time::timeout(PATIENCE, writer.caught_up())
        .await
        .expect("caught up once its report is agreed");
    let (incarnation, _) = writer.agreed_reports();
    assert!(incarnation > 0, "the view has a report of this program");
    tokio::time::timeout(Duration::from_millis(50), writer.caught_up())
        .await
        .expect("and at once after");
    pool.down().await;
}
