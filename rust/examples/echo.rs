//! Independent loopback consumer with two synthetic, nonproduction principals.
use godot_game_gateway::{
    Denied, Handler, PushBinding, PushConnection, PushError, Reply, ServeOptions, local_tls,
    serve_with_push,
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::Semaphore,
    time::{sleep, timeout},
};

struct Echo {
    binding: PushBinding,
}
impl Handler for Echo {
    fn authorize(&self, opcode: u16) -> bool {
        (40..=43).contains(&opcode)
    }
    async fn handle(&mut self, opcode: u16, payload: Vec<u8>) -> Result<Reply, Denied> {
        if opcode == 43 {
            self.binding.revoke();
            // Fixed test credentials only. Resolve the principal on the server.
            let (name, allowed) = match payload.as_slice() {
                b"local-fixture-token-a" => ("echo-a", true),
                b"local-fixture-token-b" => ("echo-b", false),
                _ => return Err(Denied("not_authorized")),
            };
            let expires = Instant::now() + Duration::from_secs(8);
            let target = self
                .binding
                .bind(name, move |tag| {
                    allowed && tag == 44 && Instant::now() < expires
                })
                .map_err(|_| Denied("not_authorized"))?;
            // An independent host task produces the event after both clients can go idle.
            tokio::spawn(async move {
                sleep(Duration::from_millis(900)).await;
                match target.try_push(name, 44, vec![9, 0, 201]) {
                    Ok(receipt) => {
                        if receipt.written().await.is_ok() {
                            println!("ACTIVE_PUSH_WRITTEN");
                        }
                    }
                    Err(PushError::Forbidden) => println!("ACTIVE_PUSH_DENIED"),
                    Err(_) => {}
                }
            });
            return Ok(Reply::default());
        }
        let pushes = if opcode == 41 {
            vec![(42, payload.clone())]
        } else {
            Vec::new()
        };
        Ok(Reply { payload, pushes })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let action = args.next().ok_or("provide cert or serve")?;
    let dir = PathBuf::from(args.next().ok_or("provide test identity directory")?);
    if action == "cert" {
        return local_tls::create_test_identity(&dir);
    }
    if action != "serve" {
        return Err("expected cert or serve".into());
    }
    let acceptor = local_tls::acceptor(&dir)?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let gate = Arc::new(Semaphore::new(4));
    println!("READY {}", listener.local_addr()?.port());
    loop {
        let (tcp, _) = listener.accept().await?;
        let Ok(slot) = gate.clone().try_acquire_owned() else {
            continue;
        };
        let accept = acceptor.clone();
        tokio::spawn(async move {
            let _slot = slot;
            if let Ok(Ok(tls)) = timeout(Duration::from_secs(5), accept.accept(tcp)).await {
                let (binding, channel) = PushConnection::channel();
                let _ =
                    serve_with_push(tls, Echo { binding }, ServeOptions::default(), channel).await;
            }
        });
    }
}
