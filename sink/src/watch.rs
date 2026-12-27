//! What plays, for the players that do not play it: each may look (`watch`) and say what to do
//! with it (`remote`) — a pause, another place in the track, the end — without a track of its
//! own taking the device over.
//!
//! The queue, the links and the seeks of a file are the controller's: it alone can go on from
//! another place. So a pause and a stop are done here at once, the rest is handed to it, and
//! it says back what it does as if its own listener had asked. A controller that never said
//! `about` (an older one) knows none of this: it is paused and let go on here.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use tungstenite::Message;

/// Players looking at once.
pub const MAX_WATCHERS: usize = 16;
/// One that says nothing for this long is gone (each says a word, or pings, far more often).
pub const SILENT: Duration = Duration::from_secs(75);
/// The place in the track is said again this often; in between it goes by the clock.
const AGAIN: Duration = Duration::from_secs(5);
/// Another place than the clock says: a seek, a stall.
const JUMP: f64 = 0.7;
/// Between two tracks nothing plays for a moment: not said until it lasts.
const QUIET: Duration = Duration::from_millis(1500);
/// The longest word about a track passed on.
const MAX_TEXT: usize = 200;

/// Who a controller is, and a player that looks.
#[derive(Default, Clone)]
pub struct Caller {
    /// The site its extension let it on (`fetch` only from there).
    pub site: Option<String>,
    /// As it is called in the list of players; none: by the token.
    pub name: Option<String>,
    /// The number it gave itself: the same player plays and looks by two connections.
    pub me: Option<String>,
}

/// What a track is called, as its own player shows it: passed on as it comes, so that another
/// one shows it the same.
#[derive(Deserialize, Serialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Names {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub date: String,
    pub format: String,
    pub file: String,
    /// Its picture: a path of the site.
    pub cover: String,
    /// Its lasting number at the site.
    pub item: String,
    /// Its place in the list, from 0, and how many there are (0: not said).
    pub index: u32,
    pub count: u32,
}

/// What the controller says a stream is.
#[derive(Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct About {
    #[serde(flatten)]
    pub names: Names,
    /// Seconds; 0: not known.
    pub length: f64,
    /// Where in the track the stream starts, seconds.
    pub at: f64,
    pub live: bool,
    /// What it can do when asked.
    pub seek: bool,
    pub next: bool,
    pub prev: bool,
}

impl About {
    /// As it may be shown and counted with.
    pub fn clean(mut self) -> Self {
        let n = &mut self.names;
        for s in [
            &mut n.title,
            &mut n.artist,
            &mut n.album,
            &mut n.date,
            &mut n.format,
            &mut n.file,
            &mut n.cover,
            &mut n.item,
        ] {
            *s = s
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_TEXT)
                .collect();
        }
        for x in [&mut self.length, &mut self.at] {
            if !x.is_finite() || *x < 0.0 {
                *x = 0.0;
            }
        }
        self.seek &= !self.live;
        self
    }
}

/// What a player that looks may ask for.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Do {
    Pause,
    Resume,
    Stop,
    Seek,
    Next,
    Prev,
}

impl Do {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Stop => "stop",
            Self::Seek => "seek",
            Self::Next => "next",
            Self::Prev => "prev",
        }
    }

    /// In the log.
    pub fn words(self) -> &'static str {
        match self {
            Self::Pause => "пауза",
            Self::Resume => "продолжить",
            Self::Stop => "стоп",
            Self::Seek => "перемотка",
            Self::Next => "следующий",
            Self::Prev => "предыдущий",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pace {
    Playing,
    Paused,
    /// Waits for bytes.
    Waiting,
}

/// What is on the device now. Without `about`: an older controller, no words for it.
#[derive(Clone, PartialEq, Debug)]
pub struct Now {
    pub about: Option<About>,
    pub at: f64,
    pub pace: Pace,
    /// The file as decoded: `{ kind, rate, bits, kbps }`; null: not yet.
    pub sound: Value,
    /// How the device is open: the last `out`.
    pub out: Value,
    /// Seconds there, not played yet.
    pub ahead: f64,
}

pub struct Watcher {
    pub n: u64,
    pub tx: Sender<Message>,
    pub who: Caller,
    fresh: bool,
}

/// The players looking, and what they were told last.
#[derive(Default)]
pub struct Watch {
    list: Vec<Watcher>,
    now: Option<Now>,
    /// Goes up with each other track: a word about the one before is not meant for it.
    track: u64,
    said: Option<Instant>,
    /// Nothing plays since.
    quiet: Option<Instant>,
}

impl Watch {
    /// False: too many already.
    pub fn add(&mut self, n: u64, tx: Sender<Message>, who: Caller) -> bool {
        if self.list.len() >= MAX_WATCHERS {
            return false;
        }
        self.list.push(Watcher {
            n,
            tx,
            who,
            fresh: true,
        });
        true
    }

    pub fn get(&self, n: u64) -> Option<&Watcher> {
        self.list.iter().find(|w| w.n == n)
    }

    pub fn gone(&mut self, n: u64) {
        self.list.retain(|w| w.n != n);
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The track the players see; a word of another is late.
    pub fn track(&self) -> u64 {
        self.track
    }

    /// What plays at `t`, by the controller `ctl` (none: nobody has the device); said to those
    /// who look if it is news to them.
    pub fn tell(&mut self, now: Option<Now>, ctl: Option<&Caller>, t: Instant) {
        if now.is_none() && ctl.is_some() && self.now.is_some() {
            // the next track is on its way
            if t - *self.quiet.get_or_insert(t) < QUIET {
                return;
            }
        } else {
            self.quiet = None;
        }
        let same =
            |a: &About, b: &About| (&a.names, a.length, a.live) == (&b.names, b.length, b.live);
        let other = match (&self.now, &now) {
            (Some(a), Some(b)) => match (&a.about, &b.about) {
                (Some(a), Some(b)) => !same(a, b),
                (None, None) => false,
                _ => true,
            },
            (None, None) => false,
            _ => true,
        };
        if other {
            self.track += 1;
        }
        let news = other
            || match (&self.now, &now, self.said) {
                (Some(a), Some(b), Some(said)) => {
                    let past = (t - said).as_secs_f64();
                    let by_clock = a.at + if a.pace == Pace::Playing { past } else { 0.0 };
                    let can = |n: &Now| n.about.as_ref().map(|a| (a.seek, a.next, a.prev));
                    a.pace != b.pace
                        || can(a) != can(b)
                        || (&a.sound, &a.out) != (&b.sound, &b.out)
                        || (b.at - by_clock).abs() > JUMP
                        || (b.pace == Pace::Playing && t - said >= AGAIN)
                }
                _ => false,
            };
        if !news && !self.list.iter().any(|w| w.fresh) {
            return;
        }
        if news || self.said.is_none() {
            self.said = Some(t);
            self.now = now;
        } else if let (Some(a), Some(b)) = (&mut self.now, &now) {
            // told to a new one alone: the others go on by their clocks, from here too
            a.at = b.at;
            a.ahead = b.ahead;
            self.said = Some(t);
        }
        for w in &mut self.list {
            if news || w.fresh {
                w.fresh = false;
                let v = say(self.now.as_ref(), self.track, ctl, w);
                // gone: its own thread says so
                let _ = w.tx.send(Message::text(v.to_string()));
            }
        }
    }
}

/// `{ t: "state", … }`; with no `state`: nothing plays.
fn say(now: Option<&Now>, track: u64, ctl: Option<&Caller>, w: &Watcher) -> Value {
    let Some(n) = now else {
        return json!({ "t": "state", "state": null });
    };
    let mine = ctl.is_some_and(|c| c.me.is_some() && c.me == w.who.me);
    let mut v = n
        .about
        .as_ref()
        .and_then(|a| serde_json::to_value(&a.names).ok())
        .unwrap_or_else(|| json!({}));
    for (k, x) in [
        ("sound", n.sound.clone()),
        ("out", n.out.clone()),
        ("ahead", json!(n.ahead)),
    ] {
        v[k] = x;
    }
    let head = json!({
        "t": "state",
        "state": match n.pace {
            Pace::Playing => "playing",
            Pace::Paused => "paused",
            Pace::Waiting => "waiting",
        },
        "track": track,
        "at": n.at,
        "mine": mine,
    });
    if let (Some(v), Value::Object(head)) = (v.as_object_mut(), head) {
        v.extend(head);
    }
    if let Some(a) = &n.about {
        v["length"] = json!(a.length);
        v["live"] = json!(a.live);
        v["seek"] = json!(a.seek);
        v["next"] = json!(a.next);
        v["prev"] = json!(a.prev);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn now(title: &str, at: f64, pace: Pace) -> Option<Now> {
        Some(Now {
            about: Some(About {
                names: Names {
                    title: title.into(),
                    ..Names::default()
                },
                length: 200.0,
                seek: true,
                ..About::default()
            }),
            at,
            pace,
            sound: Value::Null,
            out: Value::Null,
            ahead: 0.0,
        })
    }

    #[test]
    fn told_of_news_only() {
        let mut w = Watch::default();
        let ctl = Caller {
            name: Some("Pixel".into()),
            me: Some("a".into()),
            ..Caller::default()
        };
        let (own, own_rx) = mpsc::channel();
        let (guest, guest_rx) = mpsc::channel();
        assert!(w.add(1, own, ctl.clone()));
        assert!(w.add(2, guest, Caller::default()));
        let heard = |rx: &mpsc::Receiver<Message>| -> Vec<Value> {
            rx.try_iter()
                .map(|m| serde_json::from_str(m.to_text().unwrap()).unwrap())
                .collect()
        };
        let t0 = Instant::now();
        let t = |ms: u64| t0 + Duration::from_millis(ms);
        w.tell(None, None, t(0));
        assert_eq!(heard(&own_rx), [json!({ "t": "state", "state": null })]);
        assert_eq!(heard(&guest_rx).len(), 1);
        w.tell(None, None, t(100));
        assert!(heard(&own_rx).is_empty());

        w.tell(now("One", 0.0, Pace::Playing), Some(&ctl), t(200));
        let v = heard(&own_rx).remove(0);
        assert_eq!(
            (&v["title"], &v["mine"], &v["track"]),
            (&json!("One"), &json!(true), &json!(1))
        );
        let v = heard(&guest_rx).remove(0);
        assert_eq!(v["mine"], json!(false));

        // by the clock: nothing to say; now and then the place again
        w.tell(now("One", 1.0, Pace::Playing), Some(&ctl), t(1200));
        assert!(heard(&own_rx).is_empty());
        w.tell(now("One", 5.0, Pace::Playing), Some(&ctl), t(5200));
        assert_eq!(heard(&own_rx).len(), 1);
        // a seek, a pause; a pause has no clock
        w.tell(now("One", 90.0, Pace::Playing), Some(&ctl), t(5300));
        assert_eq!(heard(&own_rx)[0]["at"], json!(90.0));
        w.tell(now("One", 90.1, Pace::Paused), Some(&ctl), t(5400));
        assert_eq!(heard(&own_rx)[0]["state"], json!("paused"));
        w.tell(now("One", 90.1, Pace::Paused), Some(&ctl), t(60_000));
        assert!(heard(&own_rx).is_empty());

        // between two tracks: not a word of silence
        w.tell(None, Some(&ctl), t(60_100));
        w.tell(None, Some(&ctl), t(61_000));
        assert!(heard(&own_rx).is_empty());
        w.tell(now("Two", 0.0, Pace::Playing), Some(&ctl), t(61_100));
        assert_eq!(heard(&own_rx)[0]["track"], json!(2));
        // one that lasts, and a controller gone
        w.tell(None, Some(&ctl), t(61_200));
        w.tell(None, Some(&ctl), t(63_000));
        assert_eq!(heard(&own_rx)[0]["state"], Value::Null);
        w.tell(now("Two", 0.0, Pace::Playing), Some(&ctl), t(63_100));
        w.tell(None, None, t(63_200));
        assert_eq!(heard(&own_rx).len(), 2);
    }

    #[test]
    fn no_more_than_there_may_be() {
        let mut w = Watch::default();
        let (tx, _rx) = mpsc::channel();
        for n in 0..MAX_WATCHERS as u64 {
            assert!(w.add(n, tx.clone(), Caller::default()));
        }
        assert!(!w.add(99, tx.clone(), Caller::default()));
        w.gone(3);
        assert!(w.add(99, tx, Caller::default()));
    }

    #[test]
    fn a_name_as_it_may_be_shown() {
        let a = About {
            names: Names {
                title: format!("a\n\u{7}{}", "б".repeat(500)),
                ..Names::default()
            },
            length: f64::NAN,
            at: -1.0,
            live: true,
            seek: true,
            ..About::default()
        }
        .clean();
        assert_eq!(a.names.title.chars().count(), MAX_TEXT);
        assert!(a.names.title.starts_with("aб"));
        assert_eq!((a.length, a.at, a.seek), (0.0, 0.0, false));
    }
}
