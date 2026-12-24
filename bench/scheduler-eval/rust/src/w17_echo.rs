//! w17: request and reply over loopback TCP. One task per connection serves, one per connection asks:
//! send 64 bytes, read them back, `rounds` times. `mix` puts one hog per thread beside 16 connections, which
//! pause for 1 ms before each request.

use crate::common::{fold, mix, now_ns, pct, spin, Region, Tally, Took};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

const BYTES: usize = 64;
const REQUESTS: u64 = 200_000;
const MIX_CONNS: u64 = 16;
const MIX_ROUNDS: u64 = 100;
const MIX_PAUSE: Duration = Duration::from_millis(1);
const HOG_STEPS: u64 = 150_000_000;

#[derive(Default)]
struct Out {
    tally: Tally,
    lags: Vec<u64>,
    end: u64,
}

impl Out {
    fn note(&mut self, lag: u64, back: &[u8; BYTES]) {
        self.lags.push(lag);
        let v = back
            .chunks_exact(8)
            .fold(0, |v, w| fold(v, u64::from_le_bytes(w.try_into().unwrap())));
        self.tally.add(v);
    }
}

fn request(i: u64, r: u64) -> [u8; BYTES] {
    let mut out = [0; BYTES];
    for (k, w) in out.chunks_exact_mut(8).enumerate() {
        w.copy_from_slice(&mix(i << 32 | r << 3 | k as u64).to_le_bytes());
    }
    out
}

/// What the clients saw, what the hogs computed, and the region they ran in.
type Joined = (Vec<Out>, Vec<u64>, Took);

#[cfg(feature = "rt")]
fn tokio_run(threads: usize, conns: u64, rounds: u64, pause: Duration, hogs: u64) -> Joined {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn serve(mut c: TcpStream) {
        let mut buf = [0; 4096];
        loop {
            match c.read(&mut buf).await {
                Ok(n) if n > 0 && c.write_all(&buf[..n]).await.is_ok() => {}
                _ => return,
            }
        }
    }
    async fn ask(i: u64, addr: SocketAddr, rounds: u64, pause: Duration, o: &mut Out) -> std::io::Result<()> {
        let mut c = TcpStream::connect(addr).await?;
        c.set_nodelay(true)?;
        let mut back = [0; BYTES];
        for r in 0..rounds {
            let out = request(i, r);
            if !pause.is_zero() {
                tokio::time::sleep(pause).await;
            }
            let at = now_ns();
            c.write_all(&out).await?;
            c.read_exact(&mut back).await?;
            o.note(now_ns() - at, &back);
        }
        o.end = now_ns();
        Ok(())
    }

    let mut region = Region::begin();
    let rt = crate::common::tokio_runtime(threads);
    region.built();
    rt.block_on(async {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = l.local_addr().unwrap();
        let hog_jobs: Vec<_> = (0..hogs)
            .map(|h| tokio::spawn(async move { spin(1000 + h, HOG_STEPS) }))
            .collect();
        let acceptor = tokio::spawn(async move {
            let mut jobs = Vec::with_capacity(conns as usize);
            for _ in 0..conns {
                let Ok((c, _)) = l.accept().await else { break };
                let _ = c.set_nodelay(true);
                jobs.push(tokio::spawn(serve(c)));
            }
            drop(l);
            for j in jobs {
                j.await.unwrap();
            }
        });
        let asks: Vec<_> = (0..conns)
            .map(|i| {
                tokio::spawn(async move {
                    let mut o = Out::default();
                    let _ = ask(i, addr, rounds, pause, &mut o).await;
                    o
                })
            })
            .collect();
        let mut outs = Vec::with_capacity(conns as usize);
        for j in asks {
            outs.push(j.await.unwrap());
        }
        acceptor.await.unwrap();
        let mut values = Vec::with_capacity(hogs as usize);
        for j in hog_jobs {
            values.push(j.await.unwrap());
        }
        (outs, values, region.end())
    })
}

fn serve(mut c: TcpStream) {
    let mut buf = [0; 4096];
    loop {
        match c.read(&mut buf) {
            Ok(n) if n > 0 && c.write_all(&buf[..n]).is_ok() => {}
            _ => return,
        }
    }
}

fn ask(i: u64, addr: SocketAddr, rounds: u64, pause: Duration, o: &mut Out) -> std::io::Result<()> {
    let mut c = TcpStream::connect(addr)?;
    c.set_nodelay(true)?;
    let mut back = [0; BYTES];
    for r in 0..rounds {
        let out = request(i, r);
        if !pause.is_zero() {
            thread::sleep(pause);
        }
        let at = now_ns();
        c.write_all(&out)?;
        c.read_exact(&mut back)?;
        o.note(now_ns() - at, &back);
    }
    o.end = now_ns();
    Ok(())
}

fn std_run(conns: u64, rounds: u64, pause: Duration, hogs: u64) -> Joined {
    let mut region = Region::begin();
    region.built();
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = l.local_addr().unwrap();
    let hog_jobs: Vec<_> = (0..hogs)
        .map(|h| thread::spawn(move || spin(1000 + h, HOG_STEPS)))
        .collect();
    let acceptor = thread::spawn(move || {
        let mut jobs = Vec::with_capacity(conns as usize);
        for _ in 0..conns {
            let Ok((c, _)) = l.accept() else { break };
            let _ = c.set_nodelay(true);
            jobs.push(thread::spawn(move || serve(c)));
        }
        drop(l);
        for j in jobs {
            j.join().unwrap();
        }
    });
    let asks: Vec<_> = (0..conns)
        .map(|i| {
            thread::spawn(move || {
                let mut o = Out::default();
                let _ = ask(i, addr, rounds, pause, &mut o);
                o
            })
        })
        .collect();
    let outs = asks.into_iter().map(|j| j.join().unwrap()).collect();
    acceptor.join().unwrap();
    let values = hog_jobs.into_iter().map(|j| j.join().unwrap()).collect();
    (outs, values, region.end())
}

pub fn run(rt: bool, threads: usize, arg: &str) -> String {
    let (conns, rounds, pause, hogs) = if arg == "mix" {
        (MIX_CONNS, MIX_ROUNDS, MIX_PAUSE, threads as u64)
    } else {
        let conns = arg.parse().ok().filter(|&v| v > 0).unwrap_or(256);
        (conns, (REQUESTS / conns).max(1), Duration::ZERO, 0)
    };
    let begin = now_ns();
    #[cfg(feature = "rt")]
    let (outs, values, took) = if rt {
        tokio_run(threads, conns, rounds, pause, hogs)
    } else {
        std_run(conns, rounds, pause, hogs)
    };
    #[cfg(not(feature = "rt"))]
    let (outs, values, took) = {
        let _ = rt;
        std_run(conns, rounds, pause, hogs)
    };
    let mut tally = Tally::default();
    let mut lags = Vec::with_capacity((conns * rounds) as usize);
    let mut end = begin;
    for o in outs {
        tally.merge(o.tally);
        lags.extend(o.lags);
        end = end.max(o.end);
    }
    for v in values {
        tally.add(v);
    }
    if tally.count != conns * rounds + hogs {
        let (n, took) = (tally.count, took.fields());
        return format!("status=ERROR conns={conns} answered={n} {took} checksum=0");
    }
    lags.sort_unstable();
    format!(
        "status=OK conns={conns} requests={} hogs={hogs} served_ns={} p50_ns={} p99_ns={} max_ns={} {} checksum={}",
        conns * rounds,
        end - begin,
        pct(&lags, 50),
        pct(&lags, 99),
        pct(&lags, 100),
        took.fields(),
        tally.checksum()
    )
}
