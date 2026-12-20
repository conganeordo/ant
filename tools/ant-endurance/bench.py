#!/usr/bin/env python3
"""Ant stability evidence: TLS loopback traffic only; no app credentials."""
import argparse, asyncio, json, math, os, socket, ssl, struct, tempfile, time
from pathlib import Path

async def frame(reader):
    n=struct.unpack(">I",await reader.readexactly(4))[0]
    v,k,op,key=struct.unpack(">BBHI",await reader.readexactly(8))
    assert v==1 and 8<=n<=65536
    return k,op,key,await reader.readexactly(n-8)

async def write(writer, op, key, data=b"", v=1):
    writer.write(struct.pack(">IBBHI",8+len(data),v,1,op,key)+data)
    await writer.drain()

def rss(pid):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"): return int(line.split()[1])

def percentiles(values):
    values=sorted(values)
    return [round(values[math.ceil(x*len(values))-1],3) if values else None for x in (0.5,0.95,0.99)]

class Result:
    def __init__(self):
        self.ok=[]; self.failed=0; self.timeout=0; self.push=0; self.connections=0
        self.shape={"inputs":0,"snapshots":0,"heartbeats":0}

async def client(ssl_ctx, port, seconds, report, begin, connected):
    try:
        reader,w=await asyncio.wait_for(asyncio.open_connection("127.0.0.1",port,ssl=ssl_ctx,server_hostname="localhost"),5)
        w.get_extra_info("socket").setsockopt(socket.IPPROTO_TCP,socket.TCP_NODELAY,1)
    except (OSError, asyncio.TimeoutError):
        report.failed+=1; connected.release(); return
    key=0
    async def call(op,data=b"", track=False):
        nonlocal key
        key+=1
        started=time.perf_counter_ns()
        try:
            await write(w,op,key,data)
            async def matching():
                while True:
                    k,tag,rid,body=await frame(reader)
                    if k==4:
                        assert tag==54 and rid==0 and len(body)==700
                        report.push+=1
                    else:
                        return (k,tag,rid,body)
            k,tag,rid,body=await asyncio.wait_for(matching(),1.5)
            if (k,tag,rid)!=(2,op,key):raise ValueError("unexpected response")
            if track:report.ok.append((time.perf_counter_ns()-started)/1e6)
            return True
        except asyncio.TimeoutError:
            report.timeout+=1
            return False
        except (OSError,ValueError,AssertionError,asyncio.IncompleteReadError):
            report.failed+=1
            return False
    try:
        good=await call(0) and await call(43,b"fixture")
        if good: report.connections+=1
        connected.release()
        await begin.wait()
        if not good:return
        origin=time.monotonic()
        report.shape["snapshots"]+=1
        if not await call(50,b"{}",True): return
        for i in range(seconds*8):
            due=origin+(i+1)*0.125
            await asyncio.sleep(max(0,due-time.monotonic()))
            report.shape["inputs"]+=1
            if not await call(52,b'{"axis":1,"jump":false,"attack":false}',True):return
            if (i+1)%16==0:
                report.shape["heartbeats"]+=1
                if not await call(55,b"",True):return
    finally:
        w.close()
        try:await asyncio.wait_for(w.wait_closed(),0.5)
        except (OSError,asyncio.TimeoutError):pass

async def case(binary, cert, count, seconds):
    host=await asyncio.create_subprocess_exec(str(binary),"serve",str(cert),stdout=asyncio.subprocess.PIPE)
    try:
        ready=(await asyncio.wait_for(host.stdout.readline(),6)).decode().strip()
        assert ready.startswith("READY ")
        port=int(ready.split()[1])
        client_ssl=ssl.create_default_context(cafile=str(cert/"localhost.pem"))
        latest={}
        samples=[rss(host.pid)]
        async def log_reader():
            async for row in host.stdout:
                msg=row.decode()
                if not msg.startswith("COUNTS "): continue
                latest.update({k:int(v) for k,v in (pair.split("=") for pair in msg.split()[1:])})
        reader=asyncio.create_task(log_reader())
        async def mem_ticks():
            while True:
                await asyncio.sleep(0.5)
                samples.append(rss(host.pid))
        meter=asyncio.create_task(mem_ticks())
        report=Result()
        event=asyncio.Event()
        connected=asyncio.Semaphore(0)
        tasks=[asyncio.create_task(client(client_ssl,port,seconds,report,event,connected)) for _ in range(count)]
        for _ in tasks:await connected.acquire()
        began=time.monotonic()
        event.set()
        await asyncio.wait_for(asyncio.gather(*tasks),seconds+15)
        measured=round(time.monotonic()-began,3)
        await asyncio.sleep(0.65)
        final=rss(host.pid)
        meter.cancel(); await asyncio.gather(meter,return_exceptions=True)
        response={"clients":count,"seconds":measured,"target_seconds":seconds,"connect_ok":report.connections,
             "request_shape":report.shape,"success":len(report.ok),"failed":report.failed,"timeout":report.timeout,
             "rtt_ms_p50_p95_p99":percentiles(report.ok),"client_pushes":report.push,
             "server_rss_kib_begin_peak_end":[samples[0],max(samples),final],"server":latest}
        print(json.dumps(response),flush=True)
        if report.connections!=count or report.failed or report.timeout or latest.get("open")!=0 or latest.get("outstanding")!=0:
            raise RuntimeError("unexpected failure or un-drained server")
        return response
    finally:
        if host.returncode is None:host.terminate()
        await asyncio.wait_for(host.wait(),4)

async def run(args):
    binary=Path(args.binary).resolve()
    with tempfile.TemporaryDirectory(prefix="ant-bench-") as directory:
        cert=Path(directory)/"tls"
        gen=await asyncio.create_subprocess_exec(str(binary),"cert",str(cert))
        assert await gen.wait()==0
        for run in range(args.repeats):
            for n in [8,32,64]:
                await case(binary,cert,n,args.seconds)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("binary");parser.add_argument("--seconds",type=int,default=10)
    parser.add_argument("--repeats",type=int,default=2)
    asyncio.run(run(parser.parse_args()))
