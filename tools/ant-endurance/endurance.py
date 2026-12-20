#!/usr/bin/env python3
"""Private Ant endurance test. Only binds/connects to its own loopback server."""
import argparse, asyncio, json, os, socket, ssl, struct, tempfile, time
from collections import defaultdict
from pathlib import Path
from bench import frame, percentiles, rss

OP_INPUT = 52
OP_HEARTBEAT = 55

def monotonic():
    return time.perf_counter()

class Case:
    def __init__(self, out, binary, cert, args, mode, count):
        self.out = out
        self.binary = binary
        self.cert = cert
        self.args, self.mode, self.count = args, mode, count
        self.server, self.origin = {}, None
        self.buckets = defaultdict(lambda: defaultdict(list))
        self.failed = []
        self.ready = asyncio.Queue()
        self.go = asyncio.Event()
        self.windows = []
        self.peak_inflight = 0
        self.peak_inflight_per_connection = 0
        self.inflight = 0
        self.all_rtts = []
        self.start_rss = None
        self.totals = defaultdict(int)

    def mark(self, name, amount=1):
        if self.origin is not None:
            sec = int(monotonic() - self.origin)
            self.buckets[sec][name].append(amount)
        self.totals[name] += amount

    def fail(self, index, where, exc):
        reason = type(exc).__name__
        self.failed.append([index, where, reason])
        self.mark("timeouts" if isinstance(exc, asyncio.TimeoutError) else "errors")

    def emit(self, row):
        payload = {"mode":self.mode,"clients":self.count,**row}
        line = json.dumps(payload, separators=(",",":"))
        self.out.write(line+"\n")
        self.out.flush()
        os.fsync(self.out.fileno())
        if row["event"] != "second":
            print(line, flush=True)

    def sample(self, host, i):
        events = self.buckets.pop(i, {})
        rtts = events.get("rtt_ms", [])
        stage = "warmup" if i < self.args.warmup else "measured"
        observed = max(0., monotonic()-(self.origin+i+1))
        row = {"event":"second","second":i+1,"phase":stage,
               "ok":len(rtts),
               "rtt_ms":rtts,
               "p50_p95_p99_ms":percentiles(rtts),
               "launch_lag_ms_p50_p95_p99":percentiles(events.get("lag_ms",[])),
               "inflight_peak":max(events.get("inflight",[]),default=self.inflight),
               "per_conn_inflight_peak":max(events.get("per_conn_inflight",[]),default=0),
               "rss_kib_server":rss(host.pid),"rss_kib_driver":rss(os.getpid()),
               "sample_late_ms":round(observed*1000,3),
               "server_counters":dict(self.server),
               **{key:sum(events.get(key,[])) for key in
                  ["inputs","heartbeats","bursts","burst_requests","push","push_sequence_gaps","errors","timeouts"]}}
        self.windows.append(row)
        if stage=="measured": self.all_rtts.extend(rtts)
        self.emit(row)

    async def client(self, index, context, port):
        writer, consumer = None, None
        next_id, last_push = 0, 0
        pending = {}
        online = False
        async def rx(reader):
            nonlocal last_push
            try:
                while True:
                    kind, op, key, body = await frame(reader)
                    if kind == 4 and op == 54 and key == 0 and len(body) == 700:
                        seq = struct.unpack_from(">I",body)[0]
                        if seq <= last_push:
                            raise RuntimeError("non-increasing push sequence")
                        if self.origin is not None:
                            self.mark("push")
                            if last_push and seq != last_push+1:
                                self.mark("push_sequence_gaps",seq-last_push-1)
                        last_push = seq
                    else:
                        item = pending.get(key)
                        if item is None or item[0] != op or kind != 2 or item[1].done():
                            raise RuntimeError("unexpected response opcode, correlation or kind")
                        item[1].set_result(monotonic())
            except (EOFError, OSError, AssertionError, ValueError, RuntimeError) as exc:
                if not online: return
                self.fail(index,"read",exc)
                for _, f in pending.values():
                    if not f.done(): f.set_exception(ConnectionError("read stopped"))

        async def batch(entries, measure=False):
            nonlocal next_id
            if len(entries)>4: raise AssertionError("host-side in-flight limit")
            awaited=[]
            sent=monotonic()
            for op, body in entries:
                next_id+=1
                f=asyncio.get_running_loop().create_future()
                pending[next_id]=(op,f)
                awaited.append((next_id,f))
                writer.write(struct.pack(">IBBHI",8+len(body),1,1,op,next_id)+body)
            self.inflight+=len(awaited)
            self.peak_inflight=max(self.peak_inflight,self.inflight)
            self.peak_inflight_per_connection=max(self.peak_inflight_per_connection,len(pending))
            if measure:
                self.mark("inflight",self.inflight)
                self.mark("per_conn_inflight",len(pending))
            try:
                async def sent_then_received():
                    await writer.drain()
                    return await asyncio.gather(*(f for _,f in awaited))
                received=await asyncio.wait_for(sent_then_received(),1.5)
                if measure:
                    for arrival in received:
                        self.mark("rtt_ms",round((arrival-sent)*1000,3))
            finally:
                self.inflight-=len(awaited)
                for key,f in awaited:
                    pending.pop(key,None)
                    if not f.done(): f.cancel()

        started=False
        try:
            reader, writer=await asyncio.wait_for(asyncio.open_connection(
                "127.0.0.1",port,ssl=context,server_hostname="localhost"),5)
            writer.get_extra_info("socket").setsockopt(socket.IPPROTO_TCP,socket.TCP_NODELAY,1)
            consumer=asyncio.create_task(rx(reader))
            await batch([(0,b"")])
            await batch([(43,b"fixture")])
            started=online=True
            await self.ready.put(True)
            await self.go.wait()
            await batch([(50,b"{}")],True)
            # Same 8 gameplay inputs/s and 0.5 heartbeat/s baseline. Pipeline variant
            # adds three extra ordinary inputs every 10s, staggered into eight cohorts.
            payload=b'{"axis":1,"jump":false,"attack":false}'
            duration=self.args.warmup+self.args.seconds
            if self.mode=="closed":
                offset=0.
            else:
                offset=((index%8)+1)*0.01
            for i in range(duration*8):
                due=self.origin+i*0.125+offset
                await asyncio.sleep(max(0.,due-monotonic()))
                self.mark("lag_ms",round(max(0.,monotonic()-due)*1000,3))
                bursting=self.mode=="pipeline" and i%80==((index%8)*10+1)
                n=4 if bursting else 1
                self.mark("inputs",n)
                if bursting:
                    self.mark("bursts")
                    self.mark("burst_requests",n)
                operations=[(OP_INPUT,payload)]*n
                heartbeat=(i+1)%16==0
                if heartbeat: self.mark("heartbeats")
                if heartbeat and self.mode=="pipeline" and not bursting:
                    await batch(operations+[(OP_HEARTBEAT,b"")],True)
                else:
                    await batch(operations,True)
                    if heartbeat: await batch([(OP_HEARTBEAT,b"")],True)
            await asyncio.sleep(max(0.,self.origin+duration+self.args.drain-monotonic()))
        except (OSError, EOFError, AssertionError, RuntimeError, ValueError, asyncio.TimeoutError) as exc:
            self.fail(index,"traffic",exc)
        finally:
            if not started: await self.ready.put(False)
            online=False
            if consumer is not None:
                consumer.cancel()
                await asyncio.gather(consumer,return_exceptions=True)
            if writer is not None:
                writer.close()
                try: await asyncio.wait_for(writer.wait_closed(),1)
                except (OSError,asyncio.TimeoutError): pass

    async def run(self):
        host=await asyncio.create_subprocess_exec(str(self.binary),"serve",str(self.cert),
                                                     stdout=asyncio.subprocess.PIPE)
        tasks=[]
        try:
            ready=(await asyncio.wait_for(host.stdout.readline(),6)).decode().strip()
            assert ready.startswith("READY ")
            self.start_rss=rss(host.pid)
            port=int(ready.split()[1])
            client_ssl=ssl.create_default_context(cafile=str(self.cert/"localhost.pem"))
            async def log_reader():
                async for row in host.stdout:
                    if row.startswith(b"COUNTS "):
                        self.server={k:int(v) for k,v in (pair.split("=") for pair in row.decode().split()[1:])}
            log=asyncio.create_task(log_reader())
            tasks.append(log)
            clients=[asyncio.create_task(self.client(i,client_ssl,port)) for i in range(self.count)]
            tasks.extend(clients)
            statuses=await asyncio.wait_for(asyncio.gather(*(self.ready.get() for _ in clients)),12)
            self.emit({"event":"start","warmup_s":self.args.warmup,"measured_s":self.args.seconds,
                       "push_ms":100,"tls_online":sum(statuses),"server_rss_kib_before_load":self.start_rss})
            self.origin=monotonic()
            self.go.set()
            duration=self.args.warmup+self.args.seconds
            for i in range(duration):
                await asyncio.sleep(max(0.,self.origin+i+1-monotonic()))
                self.sample(host,i)
            await asyncio.wait_for(asyncio.gather(*clients),self.args.drain+6)
            for _ in range(20):
                if self.server.get("open")==0 and self.server.get("outstanding")==0: break
                await asyncio.sleep(0.15)
            final_rss=rss(host.pid)
            active=self.windows[self.args.warmup:]
            rsses=[r["rss_kib_server"] for r in active]
            finite_rows=[r for r in active if r["p50_p95_p99_ms"][1] is not None]
            peak_rss=max(rsses)
            mode_limit=1 if self.mode=="closed" else 4
            passed=(all(statuses) and len(finite_rows)==self.args.seconds
                    and not self.failed and self.server.get("open")==0
                    and self.server.get("outstanding")==0 and self.server.get("full")==0
                    and self.inflight==0 and self.peak_inflight_per_connection==mode_limit
                    and self.totals["inputs"]==duration*8*self.count+3*self.totals["bursts"]
                    and self.totals["heartbeats"]==(duration*8//16)*self.count
                    and (self.mode=="closed" or self.totals["bursts"]>0))
            self.emit({"event":"summary","pass":passed,"errors":self.failed,
                       "measured_ok":len(self.all_rtts),
                       "measured_pushes":sum(r["push"] for r in active),
                       "measured_bursts":sum(r["bursts"] for r in active),
                       "measured_push_sequence_gaps":sum(r["push_sequence_gaps"] for r in active),
                       "rtt_ms_p50_p95_p99":percentiles(self.all_rtts),
                       "max_one_second_p99_ms":max((r["p50_p95_p99_ms"][2] for r in finite_rows),default=None),
                       "peak_inflight":self.peak_inflight,
                       "peak_inflight_per_connection":self.peak_inflight_per_connection,
                       "rss_kib_before_first_peak_last_after":[self.start_rss,rsses[0],peak_rss,rsses[-1],final_rss],
                       "rss_kib_measured_quarters": [round(sum(rsses[a:b])/(b-a),1)
                           for a,b in ((i*len(rsses)//4,(i+1)*len(rsses)//4) for i in range(4))],
                       "after_active_window_s": round(monotonic()-self.origin-duration,3),
                       "pending_after_drain":self.inflight,"server":self.server})
            return passed
        finally:
            for task in tasks: task.cancel()
            if tasks: await asyncio.gather(*tasks,return_exceptions=True)
            if host.returncode is None:
                host.terminate()
                try: await asyncio.wait_for(host.wait(),4)
                except asyncio.TimeoutError: host.kill(); await host.wait()

async def run(args):
    binary=Path(args.binary).resolve()
    with open(args.output,"x",encoding="utf-8") as out, tempfile.TemporaryDirectory(prefix="ant-endurance-") as name:
        cert=Path(name)/"tls"
        proc=await asyncio.create_subprocess_exec(str(binary),"cert",str(cert))
        assert await proc.wait()==0
        for case in args.cases.split(","):
            mode,n=case.split(":")
            if mode not in ("closed","pipeline") or int(n) not in (8,32,64):
                raise ValueError("expected closed/pipeline and 8/32/64")
            if not await Case(out,binary,cert,args,mode,int(n)).run(): return 1
    return 0

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--output",required=True)
    parser.add_argument("--cases",default="closed:64,pipeline:64")
    parser.add_argument("--warmup",type=int,default=20)
    parser.add_argument("--seconds",type=int,default=180)
    parser.add_argument("--drain",type=float,default=2.)
    args=parser.parse_args()
    if args.seconds<4 or args.warmup<1 or args.drain<0.5: parser.error("invalid timing")
    os.environ["ANT_LAB_PUSH_MS"]="100"
    raise SystemExit(asyncio.run(run(args)))
