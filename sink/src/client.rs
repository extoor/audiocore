//! A controller for checks: plays a local file through a running `serve` the way the
//! page does it — the worklet's messages, the bytes in pieces, no more than a few
//! megabytes ahead of the sound.

use crate::stream::Stream;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::net::TcpStream;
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
}

pub fn send(o: &Options) -> Result<()> {
    let kind = Stream::kind_of(&o.file)
        .with_context(|| format!("{}: формат не поддерживается", o.file))?;
    let mut file = File::open(&o.file).with_context(|| format!("{}: не открывается", o.file))?;
    let addr = o
        .url
        .strip_prefix("ws://")
        .context("адрес — ws://<хост>:<порт>")?
        .split('/')
        .next()
        .unwrap_or("");
    let conn = TcpStream::connect(addr).with_context(|| format!("{addr}: не соединяется"))?;
    let _ = conn.set_nodelay(true);
    let (mut ws, _) =
        tungstenite::client(o.url.as_str(), conn).map_err(|e| anyhow!("{}: {e}", o.url))?;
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
