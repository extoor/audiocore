//! quasar-sink and its players (a phone, a page) know each other by keys, not by one shared
//! token. The first of them gets in by a melody: the device plays a one-time code through
//! its DAC (`tune`), the phone hears it (`ear`), and both prove to each other that they
//! know it (`claim`) — whoever is in the network and not in the room does not. What comes
//! after is signed (`words`).

pub mod claim;
pub mod ear;
pub mod tune;
pub mod words;
