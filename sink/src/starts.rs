//! Switched off and on five times in a row, each time for less than a minute: a reset, when
//! both the phone and the recovery code are lost and there is nothing else to press. A
//! Raspberry Pi's: the service of the system, on Linux. Only a start of the machine counts
//! (the kernel's own number of it), not one of the service; from the second on it answers
//! by as many notes, so that the count is heard and when to switch off.

use crate::door::Door;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const TIMES: usize = 5;
/// Up longer than this: no count.
const SHORT: Duration = Duration::from_secs(60);

/// The count with this start in it: `kept` — "<the boot's number> <count>".
fn count(kept: &str, boot: &str) -> Option<usize> {
    let mut p = kept.split_whitespace();
    let (last, n) = (
        p.next().unwrap_or(""),
        p.next().and_then(|n| n.parse().ok()),
    );
    (last != boot).then(|| n.unwrap_or(0) + 1)
}

pub fn watch(door: Arc<Door>, dir: &Path) {
    let Ok(boot) = std::fs::read_to_string("/proc/sys/kernel/random/boot_id") else {
        return;
    };
    let (boot, file) = (boot.trim().to_string(), dir.join("starts"));
    let kept = std::fs::read_to_string(&file).unwrap_or_default();
    let Some(n) = count(&kept, &boot) else {
        return;
    };
    let write = move |n: usize| {
        // on the card before the power goes
        let r = crate::keys::put(&file, format!("{boot} {n}\n").as_bytes())
            .and_then(|()| Ok(std::fs::File::open(&file)?.sync_all()?));
        if let Err(e) = r {
            qlog::warn!("счёт включений: {e:#}");
        }
    };
    let reset = n >= TIMES;
    write(if reset { 0 } else { n });
    let spawned = std::thread::Builder::new()
        .name("starts".into())
        .spawn(move || {
            if n > 1 {
                qlog::info!("включение {n} подряд из {TIMES}");
                door.chime(n);
            }
            if reset {
                if let Err(e) = door.reset() {
                    qlog::error!("сброс не удался: {e:#}");
                }
                return;
            }
            std::thread::sleep(SHORT);
            write(0);
        });
    if let Err(e) = spawned {
        qlog::warn!("счёт включений: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::count;

    #[test]
    fn starts_of_the_machine_alone() {
        assert_eq!(count("", "a"), Some(1));
        assert_eq!(count("a 1", "a"), None, "the service started again");
        assert_eq!(count("a 1", "b"), Some(2));
        assert_eq!(count("a 0", "b"), Some(1));
        assert_eq!(count("a x", "b"), Some(1));
        assert_eq!(count("a 4", "b"), Some(5));
    }
}
