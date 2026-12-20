//! Ant's standalone localhost example. All principals and operations are examples.
use godot_game_gateway::{Denied, Handler, PushBinding, PushConnection, PushError, Reply, ServeOptions, local_tls, serve_with_push};
use std::{future::pending, path::PathBuf, sync::{Arc, atomic::{AtomicU32, Ordering}}, time::Duration};
use tokio::{net::TcpListener, sync::{Notify, Semaphore}, time::{sleep, timeout}};

const LOGIN: u16 = 40;
const ECHO: u16 = 41;
const COUNT: u16 = 42;
const TEST_WRITE: u16 = 43;
const NOTICE: u16 = 44;

struct Host {
    binding: PushBinding,
    principal: Option<&'static str>,
    count: Arc<AtomicU32>,
    test_close: Arc<Notify>,
}
impl Drop for Host {
    fn drop(&mut self) { self.binding.revoke(); }
}
impl Handler for Host {
    fn authorize(&self, opcode: u16) -> bool {
        // The smoke counts arrivals before auth too: a rejected replay is still a replay.
        if opcode == TEST_WRITE { println!("DEMO_WRITE_SEEN"); }
        match opcode {
            LOGIN => self.principal.is_none(),
            ECHO | COUNT => self.principal.is_some(),
            TEST_WRITE => self.principal == Some("demo-a"),
            _ => false,
        }
    }
    async fn handle(&mut self, opcode: u16, payload: Vec<u8>) -> Result<Reply, Denied> {
        let payload = match opcode {
            LOGIN => {
                let principal = match payload.as_slice() {
                    b"demo-a" => "demo-a",
                    b"demo-b" => "demo-b",
                    _ => return Err(Denied("not_authorized")),
                };
                let push = self.binding.bind(principal, move |op| principal == "demo-a" && op == NOTICE)
                    .map_err(|_| Denied("not_authorized"))?;
                self.principal = Some(principal);
                tokio::spawn(async move {
                    sleep(Duration::from_millis(850)).await;
                    match push.try_push(principal, NOTICE, b"notice".to_vec()) {
                        Ok(receipt) if principal == "demo-a" => {
                            if receipt.written().await.is_ok() { println!("DEMO_PUSH_A_WRITTEN"); }
                        }
                        Err(PushError::Forbidden) if principal == "demo-b" => println!("DEMO_PUSH_B_DENIED"),
                        _ => {}
                    }
                });
                Vec::new()
            }
            ECHO => payload,
            COUNT => self.count.load(Ordering::SeqCst).to_string().into_bytes(),
            TEST_WRITE => {
                // Demonstration only: commit first, then deliberately close only this test
                // connection without sending the corresponding application reply.
                let n = self.count.fetch_add(1, Ordering::SeqCst) + 1;
                println!("DEMO_WRITE_COMMITTED {n}");
                self.test_close.notify_one();
                return pending::<Result<Reply, Denied>>().await;
            }
            _ => return Err(Denied("not_authorized")),
        };
        Ok(Reply { payload, pushes: Vec::new() })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let action = args.next().ok_or("usage: ant-echo-host cert DIR | serve DIR [PORT]")?;
    let dir = PathBuf::from(args.next().ok_or("supply a test identity directory")?);
    if action == "cert" { return local_tls::create_test_identity(&dir); }
    if action != "serve" { return Err("expected cert or serve".into()); }
    let port: u16 = args.next().map_or_else(|| Ok(7443), |p| p.to_string_lossy().parse())?;
    let acceptor = local_tls::acceptor(&dir)?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let gate = Arc::new(Semaphore::new(8));
    let count = Arc::new(AtomicU32::new(0));
    println!("READY {}", listener.local_addr()?.port());
    loop {
        let (tcp, _) = listener.accept().await?;
        let Ok(slot) = gate.clone().try_acquire_owned() else { continue; };
        let acceptor = acceptor.clone();
        let count = count.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let Ok(Ok(tls)) = timeout(Duration::from_secs(5), acceptor.accept(tcp)).await else { return; };
            let (binding, queue) = PushConnection::channel();
            let test_close = Arc::new(Notify::new());
            let host = Host { binding, principal: None, count, test_close: test_close.clone() };
            tokio::select! {
                _ = test_close.notified() => {}
                _ = serve_with_push(tls, host, ServeOptions::default(), queue) => {}
            }
        });
    }
}
