use crate::{
    ERROR, Frame, HELLO, LatestOutcome, PUSH, PushConnection, REQUEST, RESPONSE, invalid,
    read_frame, write_frame,
};
use std::{future::Future, io, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};

#[derive(Clone, Debug)]
pub struct Denied(pub &'static str);
#[derive(Default, Debug)]
pub struct Reply {
    pub payload: Vec<u8>,
    pub pushes: Vec<(u16, Vec<u8>)>,
}

/// Policy and connection state belong to the host; a new handler is created on every connection.
pub trait Handler: Send {
    fn authorize(&self, opcode: u16) -> bool;
    fn handle(
        &mut self,
        opcode: u16,
        payload: Vec<u8>,
    ) -> impl Future<Output = Result<Reply, Denied>> + Send;
}

/// Limits for one connection. Changing them does not alter the wire protocol.
#[derive(Clone, Copy, Debug)]
pub struct ServeOptions {
    pub read_timeout: Duration,
    pub handler_timeout: Duration,
    pub write_timeout: Duration,
}
impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            read_timeout: Duration::from_secs(180),
            handler_timeout: Duration::from_secs(10),
            write_timeout: Duration::from_secs(5),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionEnd {
    Shutdown,
    PeerClosed,
    TimedOut,
    InvalidFrame,
    Io,
}
impl ConnectionEnd {
    /// Safe for diagnostics: never contains host data, payloads or credentials.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Shutdown => "shutdown",
            Self::PeerClosed => "peer_closed",
            Self::TimedOut => "timeout",
            Self::InvalidFrame => "invalid_frame",
            Self::Io => "io",
        }
    }
}

pub async fn serve<S: AsyncRead + AsyncWrite + Unpin, H: Handler>(
    stream: S,
    host: H,
) -> io::Result<()> {
    serve_with(stream, host, ServeOptions::default()).await
}

/// Observe a supervisor shutdown channel. Dropping the sender also requests shutdown.
/// This stops waiting on the socket/handler; it cannot roll back an already executed operation.
pub async fn serve_until<S: AsyncRead + AsyncWrite + Unpin, H: Handler>(
    stream: S,
    host: H,
    options: ServeOptions,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> ConnectionEnd {
    let stopping = async {
        while !*stop.borrow_and_update() {
            if stop.changed().await.is_err() {
                break;
            }
        }
    };
    tokio::select! {
        biased;
        _=stopping=>ConnectionEnd::Shutdown,
        result=serve_with(stream,host,options)=>match result.map_err(|e|e.kind()) {
            Ok(()) | Err(io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe)=>ConnectionEnd::PeerClosed,
            Err(io::ErrorKind::TimedOut)=>ConnectionEnd::TimedOut,
            Err(io::ErrorKind::InvalidData)=>ConnectionEnd::InvalidFrame,
            Err(_)=>ConnectionEnd::Io,
        }
    }
}

pub async fn serve_with<S: AsyncRead + AsyncWrite + Unpin, H: Handler>(
    stream: S,
    host: H,
    options: ServeOptions,
) -> io::Result<()> {
    run(stream, host, options, None).await
}

/// Serve an existing authenticated transport with an optional per-connection push producer.
pub async fn serve_with_push<S: AsyncRead + AsyncWrite + Unpin, H: Handler>(
    stream: S,
    host: H,
    options: ServeOptions,
    pushes: PushConnection,
) -> io::Result<()> {
    run(stream, host, options, Some(pushes.receiver)).await
}

async fn run<S: AsyncRead + AsyncWrite + Unpin, H: Handler>(
    stream: S,
    mut host: H,
    options: ServeOptions,
    mut active: Option<tokio::sync::mpsc::Receiver<crate::push::Entry>>,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut hello = false;
    loop {
        // Keep the same read future even if a push wins. Recreating read_exact here would
        // discard partially consumed framing bytes during an otherwise normal push.
        let req={
            let incoming=timeout(options.read_timeout,read_frame(&mut reader));
            tokio::pin!(incoming);
            loop {
                if hello && let Some(rx)=active.as_mut(){
                    tokio::select! {
                        result=&mut incoming=>break result,
                        next=rx.recv()=>match next{
                            Some(entry)=>{
                                let Some(queued)=entry.take() else { continue; };
                                if let Err(why)=queued.authorize(){
                                    let _=queued.receipt.send(Err(why));
                                    continue;
                                }
                                timeout(options.write_timeout,write_frame(&mut writer,&queued.frame)).await
                                    .map_err(|_|io::Error::new(io::ErrorKind::TimedOut,"push timeout"))??;
                                let _=queued.receipt.send(Ok(LatestOutcome::Written));
                            }
                            None=>active=None,
                        },
                    }
                }else{
                    break incoming.await;
                }
            }
        }.map_err(|_|io::Error::new(io::ErrorKind::TimedOut,"read timeout"))??;
        if req.kind != REQUEST {
            return Err(invalid("expected request"));
        }
        let result = if !hello {
            if req.opcode != HELLO || !req.payload.is_empty() {
                return Err(invalid("expected hello"));
            }
            hello = true;
            Ok(Reply::default())
        } else if req.opcode == HELLO {
            Err(Denied("invalid_message"))
        } else if !host.authorize(req.opcode) {
            Err(Denied("not_authorized"))
        } else {
            timeout(
                options.handler_timeout,
                host.handle(req.opcode, req.payload),
            )
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "handler timeout"))?
        };
        let (response, pushes) = match result {
            Ok(reply) if reply.pushes.len() <= 8 => (
                Frame::new(RESPONSE, req.opcode, req.id, reply.payload),
                reply.pushes,
            ),
            Ok(_) => return Err(invalid("too many pushes")),
            Err(denied) => (
                Frame::new(ERROR, req.opcode, req.id, denied.0.as_bytes()),
                Vec::new(),
            ),
        };
        timeout(options.write_timeout, async {
            write_frame(&mut writer, &response).await?;
            for (kind, payload) in pushes {
                write_frame(&mut writer, &Frame::new(PUSH, kind, 0, payload)).await?;
            }
            Ok::<(), io::Error>(())
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "write timeout"))??;
    }
}
