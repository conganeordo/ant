use godot_game_gateway::{
    ConnectionEnd, Denied, Frame, Handler, REQUEST, Reply, ServeOptions, read_frame, serve_until,
    write_frame,
};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, duplex},
    sync::watch,
    time::timeout,
};

struct Example(Option<std::sync::Arc<tokio::sync::Notify>>);
impl Handler for Example {
    fn authorize(&self, _: u16) -> bool {
        true
    }
    async fn handle(&mut self, _: u16, _: Vec<u8>) -> Result<Reply, Denied> {
        if let Some(ref entered) = self.0 {
            entered.notify_one();
        }
        std::future::pending().await
    }
}

#[tokio::test]
async fn supervisor_closes_while_waiting_for_host() {
    let (mut client, server) = duplex(1024);
    let (signal, stop) = watch::channel(false);
    let entered = std::sync::Arc::new(tokio::sync::Notify::new());
    let actor = tokio::spawn(serve_until(
        server,
        Example(Some(entered.clone())),
        ServeOptions::default(),
        stop,
    ));
    write_frame(&mut client, &Frame::new(REQUEST, 0, 1, []))
        .await
        .unwrap();
    assert_eq!(read_frame(&mut client).await.unwrap().id, 1);
    write_frame(&mut client, &Frame::new(REQUEST, 50, 2, []))
        .await
        .unwrap();
    timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    signal.send(true).unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), actor)
            .await
            .unwrap()
            .unwrap(),
        ConnectionEnd::Shutdown
    );
    assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
}

#[tokio::test]
async fn partial_frame_has_a_deadline() {
    let (mut client, server) = duplex(1024);
    let (_signal, stop) = watch::channel(false);
    let opts = ServeOptions {
        read_timeout: Duration::from_millis(40),
        ..ServeOptions::default()
    };
    let actor = tokio::spawn(serve_until(server, Example(None), opts, stop));
    client.write_all(&[0, 0]).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), actor)
            .await
            .unwrap()
            .unwrap(),
        ConnectionEnd::TimedOut
    );
}

#[tokio::test]
async fn handler_deadline_does_not_synthesize_success() {
    let (mut client, server) = duplex(1024);
    let (_signal, stop) = watch::channel(false);
    let opts = ServeOptions {
        handler_timeout: Duration::from_millis(40),
        ..ServeOptions::default()
    };
    let actor = tokio::spawn(serve_until(server, Example(None), opts, stop));
    write_frame(&mut client, &Frame::new(REQUEST, 0, 1, []))
        .await
        .unwrap();
    assert_eq!(read_frame(&mut client).await.unwrap().id, 1);
    write_frame(&mut client, &Frame::new(REQUEST, 50, 2, []))
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), actor)
            .await
            .unwrap()
            .unwrap(),
        ConnectionEnd::TimedOut
    );
    assert!(read_frame(&mut client).await.is_err());
}

#[tokio::test]
async fn dropping_supervisor_closes_session() {
    let (_client, server) = duplex(1024);
    let (signal, stop) = watch::channel(false);
    drop(signal);
    assert_eq!(
        serve_until(server, Example(None), ServeOptions::default(), stop).await,
        ConnectionEnd::Shutdown
    );
}
