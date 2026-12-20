use godot_game_gateway::{
    Denied, Frame, Handler, PUSH, PUSH_CAPACITY, PushConnection, PushError, REQUEST, Reply,
    ServeOptions, read_frame, serve_with_push, write_frame,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncWriteExt, duplex},
    time::timeout,
};

struct Echo;
impl Handler for Echo {
    fn authorize(&self, _: u16) -> bool {
        true
    }
    async fn handle(&mut self, _: u16, payload: Vec<u8>) -> Result<Reply, Denied> {
        Ok(Reply {
            payload,
            pushes: vec![],
        })
    }
}

#[tokio::test]
async fn capacity_and_closed() {
    let (binding, connection) = PushConnection::channel();
    let handle = binding.bind("A", |_| true).unwrap();
    let mut receipts = Vec::new();
    for _ in 0..PUSH_CAPACITY {
        receipts.push(handle.try_push("A", 77, vec![0]).unwrap());
    }
    assert!(matches!(
        handle.try_push("A", 77, vec![0]),
        Err(PushError::QueueFull)
    ));
    drop(connection);
    assert!(matches!(
        handle.try_push("A", 77, vec![]),
        Err(PushError::Closed)
    ));
    for receipt in receipts {
        assert_eq!(receipt.written().await, Err(PushError::Closed));
    }
}

#[tokio::test]
async fn old_generation_and_live_acl_drop_queued_messages() {
    let (binding, connection) = PushConnection::channel();
    let (mut client, server) = duplex(1024);
    let old = binding.bind("A", |_| true).unwrap();
    let stale = old.try_push("A", 70, vec![1]).unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let live = allowed.clone();
    let next = binding
        .bind("A", move |_| live.load(Ordering::SeqCst))
        .unwrap();
    assert!(matches!(
        old.try_push("A", 70, vec![]),
        Err(PushError::Revoked)
    ));
    assert!(matches!(
        next.try_push("B", 70, vec![]),
        Err(PushError::Forbidden)
    ));
    let expiry = next.try_push("A", 71, vec![2]).unwrap();
    allowed.store(false, Ordering::SeqCst);
    let actor = tokio::spawn(serve_with_push(
        server,
        Echo,
        ServeOptions::default(),
        connection,
    ));
    write_frame(&mut client, &Frame::new(REQUEST, 0, 1, []))
        .await
        .unwrap();
    assert_eq!(read_frame(&mut client).await.unwrap().id, 1);
    assert_eq!(
        timeout(Duration::from_secs(1), stale.written())
            .await
            .unwrap(),
        Err(PushError::Revoked)
    );
    assert_eq!(
        timeout(Duration::from_secs(1), expiry.written())
            .await
            .unwrap(),
        Err(PushError::Forbidden)
    );
    assert!(matches!(
        next.try_push("A", 71, vec![]),
        Err(PushError::Forbidden)
    ));
    assert!(
        timeout(Duration::from_millis(40), read_frame(&mut client))
            .await
            .is_err()
    );
    drop(client);
    let _ = timeout(Duration::from_secs(1), actor).await.unwrap();
}

#[tokio::test]
async fn idle_push_does_not_lose_partial_request() {
    let (binding, connection) = PushConnection::channel();
    let (mut client, server) = duplex(1024);
    let handle = binding.bind("A", |opcode| opcode == 70).unwrap();
    let actor = tokio::spawn(serve_with_push(
        server,
        Echo,
        ServeOptions::default(),
        connection,
    ));
    write_frame(&mut client, &Frame::new(REQUEST, 0, 1, []))
        .await
        .unwrap();
    assert_eq!(read_frame(&mut client).await.unwrap().id, 1);
    let sample = Frame::new(REQUEST, 40, 2, [12, 255]).encode().unwrap();
    client.write_all(&sample[..6]).await.unwrap();
    tokio::task::yield_now().await;
    let receipt = handle.try_push("A", 70, vec![6, 90]).unwrap();
    let pushed = timeout(Duration::from_secs(1), read_frame(&mut client))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pushed, Frame::new(PUSH, 70, 0, [6, 90]));
    assert_eq!(receipt.written().await, Ok(()));
    client.write_all(&sample[6..]).await.unwrap();
    let response = timeout(Duration::from_secs(1), read_frame(&mut client))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.id, 2);
    assert_eq!(response.payload, [12, 255]);
    drop(client);
    let _ = timeout(Duration::from_secs(1), actor).await.unwrap();
    assert!(matches!(
        handle.try_push("A", 70, vec![]),
        Err(PushError::Closed)
    ));
    // A later connection with the same principal has a distinct outbound queue.
    let (other, next_connection) = PushConnection::channel();
    let current = other.bind("A", |_| true).unwrap();
    assert!(current.try_push("A", 70, vec![]).is_ok());
    assert!(matches!(
        handle.try_push("A", 70, vec![]),
        Err(PushError::Closed)
    ));
    drop(next_connection);
}

#[tokio::test]
async fn repeated_complete_snapshots_use_one_slot_without_reordering_events() {
    use godot_game_gateway::LatestOutcome;
    let (binding, connection) = PushConnection::channel();
    let target = binding.bind("A", |_| true).unwrap();
    let mut old = Vec::new();
    for tick in 0..64u8 {
        old.push(target.try_push_latest("A", 70, vec![tick]).unwrap());
    }
    let newest = old.pop().unwrap();
    for receipt in old {
        assert_eq!(receipt.written().await, Ok(LatestOutcome::Superseded));
    }
    let event = target.try_push("A", 71, vec![9]).unwrap();
    let second_old = target.try_push_latest("A", 70, vec![64]).unwrap();
    let second = target.try_push_latest("A", 70, vec![65]).unwrap();
    assert_eq!(second_old.written().await, Ok(LatestOutcome::Superseded));
    let (mut client, server) = duplex(1024);
    tokio::spawn(serve_with_push(
        server,
        Echo,
        ServeOptions::default(),
        connection,
    ));
    write_frame(&mut client, &Frame::new(REQUEST, 0, 1, []))
        .await
        .unwrap();
    assert_eq!(read_frame(&mut client).await.unwrap().id, 1);
    for (opcode, payload) in [(70, 63), (71, 9), (70, 65)] {
        let frame = timeout(Duration::from_secs(1), read_frame(&mut client))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(frame, Frame::new(PUSH, opcode, 0, [payload]));
    }
    assert_eq!(newest.written().await, Ok(LatestOutcome::Written));
    assert_eq!(event.written().await, Ok(()));
    assert_eq!(second.written().await, Ok(LatestOutcome::Written));
}

#[tokio::test]
async fn queued_replacement_still_checks_live_permission_and_generation() {
    let (binding, connection) = PushConnection::channel();
    let old = binding.bind("A", |_| true).unwrap();
    let stale = old.try_push_latest("A", 70, vec![1]).unwrap();
    let policy = Arc::new(AtomicBool::new(true));
    let view = policy.clone();
    let target = binding
        .bind("A", move |_| view.load(Ordering::SeqCst))
        .unwrap();
    let current = target.try_push_latest("A", 70, vec![2]).unwrap();
    policy.store(false, Ordering::SeqCst);
    assert!(matches!(
        target.try_push_latest("A", 70, vec![]),
        Err(PushError::Forbidden)
    ));
    let (mut client, server) = duplex(1024);
    tokio::spawn(serve_with_push(
        server,
        Echo,
        ServeOptions::default(),
        connection,
    ));
    write_frame(&mut client, &Frame::new(REQUEST, 0, 1, []))
        .await
        .unwrap();
    assert_eq!(read_frame(&mut client).await.unwrap().id, 1);
    assert_eq!(
        timeout(Duration::from_secs(1), stale.written())
            .await
            .unwrap(),
        Err(PushError::Revoked)
    );
    assert_eq!(
        timeout(Duration::from_secs(1), current.written())
            .await
            .unwrap(),
        Err(PushError::Forbidden)
    );
}

#[tokio::test]
async fn compare_reliable_and_latest_producers_while_consumer_is_paused() {
    use godot_game_gateway::LatestOutcome;
    let (fifo, _paused_fifo) = PushConnection::channel();
    let (latest, _paused_latest) = PushConnection::channel();
    let a = fifo.bind("A", |_| true).unwrap();
    let b = latest.bind("A", |_| true).unwrap();
    let mut accepted = 0;
    let mut full = 0;
    let mut snapshots = Vec::new();
    for tick in 0..64u8 {
        match a.try_push("A", 70, vec![tick]) {
            Ok(_) => accepted += 1,
            Err(PushError::QueueFull) => full += 1,
            Err(_) => panic!("unexpected reliable result"),
        }
        snapshots.push(b.try_push_latest("A", 70, vec![tick]).unwrap());
    }
    assert_eq!((accepted, full), (16, 48));
    let newest = snapshots.pop().unwrap();
    for old in snapshots {
        assert_eq!(old.written().await, Ok(LatestOutcome::Superseded));
    }
    drop(_paused_latest);
    assert_eq!(newest.written().await, Err(PushError::Closed));
    println!("64 snapshots; FIFO queued=16 full=48; latest queued=1 superseded=63");
}
