use godot_game_gateway::{Denied,Handler,Reply,PushBinding,PushConnection,PushError,LatestOutcome,ServeOptions,local_tls,serve_with_push};
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicUsize,Ordering::Relaxed}},time::Duration};
use tokio::{net::TcpListener,time::{interval,timeout,MissedTickBehavior}};

#[derive(Default)]
struct Counts {
  open:AtomicUsize, opened:AtomicUsize, peak:AtomicUsize, full:AtomicUsize,
  offered:AtomicUsize, written:AtomicUsize, replaced:AtomicUsize, other:AtomicUsize,
  outstanding:AtomicUsize,
}
impl Counts {
    fn print(&self) {
        println!("COUNTS open={} opened={} peak={} full={} offered={} written={} superseded={} other={} outstanding={}",
            self.open.load(Relaxed),self.opened.load(Relaxed),self.peak.load(Relaxed),self.full.load(Relaxed),
            self.offered.load(Relaxed),self.written.load(Relaxed),self.replaced.load(Relaxed),self.other.load(Relaxed),
            self.outstanding.load(Relaxed));
    }
}
struct Model {
    name:String, binding:PushBinding, counters:Arc<Counts>,
    active:Option<tokio::task::JoinHandle<()>>, push_interval:Duration,
}
impl Drop for Model {
    fn drop(&mut self) {
        self.binding.revoke();
        if let Some(task)=self.active.take(){task.abort();}
    }
}
impl Handler for Model {
    fn authorize(&self,op:u16)->bool { op==43 || (self.active.is_some() && matches!(op,50|52|55)) }
    async fn handle(&mut self,op:u16,data:Vec<u8>)->Result<Reply,Denied>{
        if op==43 && self.active.is_none() {
            if data!=b"fixture" {return Err(Denied("not_authorized"));}
            let name=self.name.clone();
            let target=self.binding.bind(name.clone(),|op|op==54).map_err(|_|Denied("not_authorized"))?;
            let counters=self.counters.clone();
            let push_interval=self.push_interval;
            self.active=Some(tokio::spawn(async move{
                let mut ticks=interval(push_interval);
                ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
                let mut seq=0u32;
                loop{
                    ticks.tick().await;
                    seq+=1;
                    let mut bytes=vec![42;700];
                    bytes[..4].copy_from_slice(&seq.to_be_bytes());
                    counters.offered.fetch_add(1,Relaxed);
                    match target.try_push_latest(&name,54,bytes){
                        Ok(receipt)=>{
                            counters.peak.fetch_max(target.lab_queue_depth(),Relaxed);
                            counters.outstanding.fetch_add(1,Relaxed);
                            let c=counters.clone();
                            tokio::spawn(async move{
                                match receipt.written().await{
                                    Ok(LatestOutcome::Written)=>{c.written.fetch_add(1,Relaxed);}
                                    Ok(LatestOutcome::Superseded)=>{c.replaced.fetch_add(1,Relaxed);}
                                    Err(_)=>{c.other.fetch_add(1,Relaxed);}
                                }
                                c.outstanding.fetch_sub(1,Relaxed);
                            });
                        }
                        Err(PushError::QueueFull)=>{counters.full.fetch_add(1,Relaxed);}
                        Err(_)=>{counters.other.fetch_add(1,Relaxed);return;}
                    }
                }
            }));
            return Ok(Reply::default());
        }
        if op==43 {return Err(Denied("not_authorized"));}
        let payload=if op==55{vec![1;18]}else{vec![2;700]};
        Ok(Reply{payload,pushes:Vec::new()})
    }
}

#[tokio::main(flavor="multi_thread",worker_threads=2)]
async fn main()->Result<(),Box<dyn std::error::Error>> {
    let mut args=std::env::args_os().skip(1);
    let intent=args.next().ok_or("provide cert or serve")?;
    let bin=PathBuf::from(args.next().ok_or("provide scratch certificate dir")?);
    if intent=="cert"{return local_tls::create_test_identity(&bin);}
    if intent!="serve"{return Err("expected cert or serve".into());}
    let interval_ms:u64=std::env::var("ANT_LAB_PUSH_MS").unwrap_or_else(|_| "100".into()).parse()?;
    if !(50..=500).contains(&interval_ms){return Err("bad fixture interval".into());}
    let push_interval=Duration::from_millis(interval_ms);
    let acceptor=local_tls::acceptor(&bin)?;
    let listener=TcpListener::bind(("127.0.0.1",0)).await?;
    let metrics=Arc::new(Counts::default());
    let gate=Arc::new(tokio::sync::Semaphore::new(80));
    println!("READY {}",listener.local_addr()?.port());
    let snapshot=metrics.clone();
    tokio::spawn(async move{let mut tick=interval(Duration::from_millis(150));loop{tick.tick().await;snapshot.print();}});
    loop{
        let (tcp,_)=listener.accept().await?;
        let Ok(slot)=gate.clone().try_acquire_owned() else {continue;};
        let accept=acceptor.clone();
        let counters=metrics.clone();
        tokio::spawn(async move{
            let _slot=slot;
            let _=tcp.set_nodelay(true);
            if let Ok(Ok(tls))=timeout(Duration::from_secs(5),accept.accept(tcp)).await{
               let n=counters.opened.fetch_add(1,Relaxed)+1;
               counters.open.fetch_add(1,Relaxed);
               let (binding,queue)=PushConnection::channel();
               let _=serve_with_push(tls,Model{name:format!("synthetic-{n}"),binding,counters:counters.clone(),active:None,push_interval},ServeOptions::default(),queue).await;
               counters.open.fetch_sub(1,Relaxed);
            }
        });
    }
}
