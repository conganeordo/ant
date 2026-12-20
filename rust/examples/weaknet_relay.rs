//! Test-only loopback byte relay. Never examines TLS records or payloads.
use std::{io, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::{Instant, sleep_until},
};

struct Chunk {
    bytes: Vec<u8>,
    at: Instant,
}

async fn direction(
    mut rd: impl AsyncRead + Unpin,
    mut wr: impl AsyncWrite + Unpin,
    delay_ms: u64,
    jitter_ms: u64,
    pause: Option<Duration>,
) -> io::Result<()> {
    let (send, mut recv) = mpsc::channel::<Chunk>(32);
    let begin = Instant::now();
    let feed = async {
        let mut cursor = 0usize;
        let mut buf = [0; 4096];
        loop {
            let n = rd.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            let factor = [0i64, 1, -1, 0, -1, 1, 0][cursor % 7];
            cursor = cursor.wrapping_add(1);
            let delay = (delay_ms as i64 + jitter_ms as i64 * factor).max(0) as u64;
            let now = Instant::now();
            let mut at = now + Duration::from_millis(delay);
            if let Some(silent_after) = pause
                && now >= begin + silent_after
            {
                // Hold downstream bytes while keeping both sockets open; preserve order and
                // apply backpressure through the bounded channel. Never drop TLS bytes.
                at = at.max(begin + Duration::from_secs(35));
            }
            if send
                .send(Chunk {
                    bytes: buf[..n].to_vec(),
                    at,
                })
                .await
                .is_err()
            {
                break;
            }
        }
        drop(send);
        Ok::<(), io::Error>(())
    };
    let drain = async {
        while let Some(chunk) = recv.recv().await {
            sleep_until(chunk.at).await;
            wr.write_all(&chunk.bytes).await?;
        }
        wr.shutdown().await
    };
    tokio::try_join!(feed, drain)?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let port = args
        .next()
        .ok_or("need local target port")?
        .parse::<u16>()?;
    let delay = args.next().unwrap_or_default().parse::<u64>()?;
    let jitter = args.next().unwrap_or_default().parse::<u64>()?;
    let hold = args.next().unwrap_or_default().parse::<u64>()?;
    if delay > 1500 || jitter > delay || hold > 15000 {
        return Err("invalid bounded test profile".into());
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    println!("READY {}", listener.local_addr()?.port());
    let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
    loop {
        let (peer, _) = listener.accept().await?;
        let Ok(slot) = gate.clone().try_acquire_owned() else {
            continue;
        };
        tokio::spawn(async move {
            let _slot = slot;
            let _=tokio::time::timeout(Duration::from_secs(45),async{
                let origin=TcpStream::connect(("127.0.0.1",port)).await?;
                peer.set_nodelay(true)?;
                origin.set_nodelay(true)?;
                let (cl_read,cl_write)=peer.into_split();
                let (sv_read,sv_write)=origin.into_split();
                tokio::select!{
                    result=direction(cl_read,sv_write,delay,jitter,None)=>result,
                    result=direction(sv_read,cl_write,delay,jitter,(hold>0).then_some(Duration::from_millis(hold)))=>result,
                }
            }).await;
        });
    }
}
