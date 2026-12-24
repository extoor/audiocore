//! A controller for checks: plays a local file through a running `serve` the way the
//! page does it — the worklet's messages, the bytes in pieces, no more than a few
//! megabytes ahead of the sound.

use crate::stream::Stream;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::net::{Ipv6Addr, SocketAddrV6, TcpStream};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// Bytes sent at once, and at most ahead of what was decoded.
const PIECE: usize = 1 << 20;
const AHEAD: u64 = 8 << 20;

pub struct Options {
    pub url: String,
    pub file: String,
    pub token: String,
    /// A pause: at this second, for that many.
    pub pause: Option<(f64, f64)>,
    /// The output picked, as a page picks it (`output`).
    pub output: Option<String>,
}

/// A connection to a `serve` at `ws://<host>:<port>`.
fn dial(to: &str) -> Result<WebSocket<TcpStream>> {
    let addr = to
        .strip_prefix("ws://")
        .context("адрес — ws://<хост>:<порт>")?
        .split('/')
        .next()
        .unwrap_or("");
    let (conn, url) = match scoped(addr)? {
        // a link-local IPv6 address with its interface: the zone is for the socket, not
        // for the request's Host
        Some((at, zone)) => (
            TcpStream::connect(at).with_context(|| format!("{addr}: не соединяется"))?,
            to.replacen(&format!("%{zone}"), "", 1),
        ),
        None => (
            TcpStream::connect(addr).with_context(|| format!("{addr}: не соединяется"))?,
            to.to_string(),
        ),
    };
    let _ = conn.set_nodelay(true);
    let (ws, _) = tungstenite::client(url.as_str(), conn).map_err(|e| anyhow!("{to}: {e}"))?;
    Ok(ws)
}

/// One question to the service at `url`, its answer.
fn ask(url: &str, q: &Value) -> Result<Value> {
    let mut ws = dial(url)?;
    ws.get_mut()
        .set_read_timeout(Some(Duration::from_secs(5)))?;
    text(&mut ws, q)?;
    let v = loop {
        match ws.read().context("служба не ответила")? {
            Message::Text(t) => break serde_json::from_str(&t)?,
            Message::Close(_) => bail!("служба закрыла соединение"),
            _ => {}
        }
    };
    let _ = ws.close(None);
    let _ = ws.flush();
    Ok(v)
}

/// Everybody forgotten by the service at `url`, a new key and token.
pub fn reset(url: &str, token: &str) -> Result<()> {
    let v = ask(url, &json!({ "t": "reset", "token": token }))?;
    match (v["t"].as_str(), v["message"].as_str()) {
        (Some("reset"), _) => Ok(()),
        (_, Some(m)) => bail!("{m}"),
        _ => bail!("отказ: не тот токен, или служба старше 0.21.0"),
    }
}

/// Opens the pairing of the service at `url` for one more player: for how many seconds.
pub fn pair(url: &str, token: &str) -> Result<u64> {
    let v = ask(url, &json!({ "t": "pair", "token": token }))?;
    match (v["t"].as_str(), v["why"].as_str()) {
        (Some("pair"), _) => Ok(v["seconds"].as_u64().unwrap_or(0)),
        (_, Some("off")) => bail!("служба сама токен не выдаёт (--no-auto-token)"),
        _ => bail!("отказ: не тот токен, или служба старше 0.20.0"),
    }
}

pub fn send(o: &Options) -> Result<()> {
    let kind = Stream::kind_of(&o.file)
        .with_context(|| format!("{}: формат не поддерживается", o.file))?;
    let mut file = File::open(&o.file).with_context(|| format!("{}: не открывается", o.file))?;
    let mut ws = dial(&o.url)?;
    ws.get_mut()
        .set_read_timeout(Some(Duration::from_millis(20)))?;

    let id = 1u32;
    text(&mut ws, &json!({ "t": "hello", "token": o.token }))?;
    // its answer first: a wrong token is told, then the connection is closed
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match ws.read() {
            Ok(Message::Text(t)) => {
                let m: Value = serde_json::from_str(&t)?;
                match m["t"].as_str() {
                    Some("hello") => {
                        println!("{m}");
                        break;
                    }
                    Some("denied") => bail!("отказ: не тот токен"),
                    _ => {}
                }
            }
            Ok(Message::Close(_)) => bail!("сервер закрыл соединение"),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                    && Instant::now() < deadline => {}
            Err(e) => return Err(e.into()),
        }
    }
    if let Some(out) = &o.output {
        text(&mut ws, &json!({ "t": "output", "id": out }))?;
    }
    text(&mut ws, &json!({ "t": "open", "id": id, "kind": kind }))?;
    let mut piece = vec![0u8; PIECE + 4];
    piece[..4].copy_from_slice(&id.to_le_bytes());
    let mut eof = false;
    // bytes sent and not known to be decoded (the last `time`, and what went since)
    let mut ahead = 0u64;
    let mut feed = |ws: &mut WebSocket<TcpStream>,
                    file: &mut File,
                    eof: &mut bool,
                    ahead: &mut u64|
     -> Result<()> {
        while !*eof && *ahead < AHEAD {
            let n = file.read(&mut piece[4..])?;
            if n == 0 {
                *eof = true;
                text(ws, &json!({ "t": "end", "id": id }))?;
                break;
            }
            ws.send(Message::binary(piece[..4 + n].to_vec()))?;
            *ahead += n as u64;
        }
        Ok(())
    };
    feed(&mut ws, &mut file, &mut eof, &mut ahead)?;
    text(&mut ws, &json!({ "t": "play", "id": id }))?;

    let start = Instant::now();
    let mut rate = 0u64;
    let mut printed = Instant::now();
    let mut paused: Option<Instant> = None;
    let mut pause = o.pause;
    loop {
        let msg = match ws.read() {
            Ok(Message::Text(t)) => Some(serde_json::from_str::<Value>(&t)?),
            Ok(Message::Close(_)) => bail!("сервер закрыл соединение"),
            Ok(_) => None,
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                None
            }
            Err(e) => return Err(e.into()),
        };
        if let Some(m) = msg {
            match m["t"].as_str().unwrap_or("") {
                "time" => {
                    ahead = m["pending"].as_u64().unwrap_or(0);
                    let frames = m["frames"].as_u64().unwrap_or(0);
                    let secs = if rate > 0 {
                        frames as f64 / rate as f64
                    } else {
                        0.0
                    };
                    if let Some((at, _)) = pause
                        && paused.is_none()
                        && secs >= at
                    {
                        text(&mut ws, &json!({ "t": "pause" }))?;
                        paused = Some(Instant::now());
                        println!("пауза на {secs:.2} с");
                    }
                    if printed.elapsed() >= Duration::from_secs(1) {
                        printed = Instant::now();
                        println!("{secs:8.2} с, впереди {} КБ", ahead / 1024);
                    }
                }
                "format" => {
                    rate = m["rate"].as_u64().unwrap_or(0);
                    println!("формат: {m}");
                }
                "want" => {
                    let at = m["at"].as_u64().context("want без at")?;
                    file.seek(SeekFrom::Start(at))?;
                    text(&mut ws, &json!({ "t": "jump", "id": id, "at": at }))?;
                    eof = false;
                    ahead = 0;
                }
                "ended" => {
                    println!("конец за {:.2} с", start.elapsed().as_secs_f64());
                    let _ = ws.close(None);
                    return Ok(());
                }
                "error" | "denied" | "unsupported" => {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    bail!("{m}")
                }
                _ => println!("{m}"),
            }
        }
        if let (Some(since), Some((_, len))) = (paused, pause)
            && since.elapsed().as_secs_f64() >= len
        {
            text(&mut ws, &json!({ "t": "resume" }))?;
            println!("дальше");
            pause = None;
        }
        feed(&mut ws, &mut file, &mut eof, &mut ahead)?;
    }
}

fn text(ws: &mut WebSocket<TcpStream>, v: &Value) -> Result<()> {
    ws.send(Message::text(v.to_string()))?;
    Ok(())
}

/// `[fe80::1%wlan0]:7700` (or `%3`): the address with the interface's index as its scope,
/// and the zone as written; None for any other address.
fn scoped(addr: &str) -> Result<Option<(SocketAddrV6, &str)>> {
    let Some((inside, port)) = addr.strip_prefix('[').and_then(|a| a.split_once("]:")) else {
        return Ok(None);
    };
    let Some((ip, zone)) = inside.split_once('%') else {
        return Ok(None);
    };
    let ip: Ipv6Addr = ip
        .parse()
        .with_context(|| format!("{addr}: не адрес IPv6"))?;
    let port: u16 = port.parse().with_context(|| format!("{addr}: не порт"))?;
    let scope = match zone.parse::<u32>() {
        Ok(n) => n,
        Err(_) => {
            #[cfg(unix)]
            let n = crate::net::index_of(zone);
            // Windows: zones are the interfaces' numbers
            #[cfg(windows)]
            let n = None;
            n.with_context(|| format!("{addr}: нет интерфейса {zone}"))?
        }
    };
    Ok(Some((SocketAddrV6::new(ip, port, 0, scope), zone)))
}

#[cfg(test)]
mod tests {
    use super::scoped;

    #[test]
    fn zones() {
        let (a, z) = scoped("[fe80::1%7]:7700").unwrap().unwrap();
        assert_eq!((a.scope_id(), a.port(), z), (7, 7700, "7"));
        assert!(scoped("[::1]:7700").unwrap().is_none());
        assert!(scoped("192.0.2.1:7700").unwrap().is_none());
        assert!(scoped("[fe80::1%nosuchif0]:7700").is_err());
    }
}
