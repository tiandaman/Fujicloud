//! Working through photos for an analysis: the next photos are read and
//! decoded on their own thread while the models look at this one, and on a
//! PC with processors to spare several are looked at at once (each lane
//! with its own copy of the models). What's found is kept on the calling
//! thread, in the order it comes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

use parking_lot::Mutex;

/// Reads every id with `read`, looks at what was read with `look` on
/// `lanes` threads, and hands each result to `keep` with how many came
/// before it. Stops at the first error, or when `keep` says to (false).
pub fn work<T: Send, R: Send>(
    ids: &[i64],
    lanes: usize,
    read: impl Fn(i64) -> T + Sync,
    look: impl Fn(i64, T) -> Result<R, String> + Sync,
    mut keep: impl FnMut(usize, i64, R) -> Result<bool, String>,
) -> Result<(), String> {
    let lanes = lanes.clamp(1, 8);
    // Decoding a preview takes a fraction of a model's time.
    let readers = lanes.div_ceil(3);
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        // Read ahead by a photo or two per lane, no more: they're held in
        // memory, decoded.
        let (read_tx, read_rx) = mpsc::sync_channel::<(i64, T)>(lanes + 1);
        let read_rx = Arc::new(Mutex::new(read_rx));
        // And what's been looked at waits only a little for keeping: so
        // stopping part way leaves few read for nothing.
        let (done_tx, done_rx) = mpsc::sync_channel::<Result<(i64, R), String>>(lanes * 2);
        for _ in 0..readers {
            let (tx, next, stop, read) = (read_tx.clone(), &next, &stop, &read);
            scope.spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let Some(&id) = ids.get(next.fetch_add(1, Ordering::AcqRel)) else {
                        break;
                    };
                    if tx.send((id, read(id))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(read_tx);
        for _ in 0..lanes {
            let (rx, tx, stop, look) = (read_rx.clone(), done_tx.clone(), &stop, &look);
            scope.spawn(move || {
                loop {
                    let got = rx.lock().recv();
                    let Ok((id, picture)) = got else { break };
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let looked = look(id, picture).map(|r| (id, r));
                    let failed = looked.is_err();
                    if tx.send(looked).is_err() || failed {
                        break;
                    }
                }
            });
        }
        // Once the lanes are gone the readers find no one to read for, and
        // once the readers are done the lanes find nothing more to look at.
        drop(read_rx);
        drop(done_tx);
        let mut result = Ok(());
        for (n, got) in done_rx.iter().enumerate() {
            match got.and_then(|(id, r)| keep(n, id, r)) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        stop.store(true, Ordering::Release);
        drop(done_rx);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::Duration;

    #[test]
    fn every_photo_is_looked_at_once() {
        for lanes in [1, 2, 3, 8] {
            let ids: Vec<i64> = (0..100).collect();
            let mut seen = HashSet::new();
            let mut counts = Vec::new();
            work(
                &ids,
                lanes,
                |id| id * 10,
                |id, read| {
                    assert_eq!(read, id * 10);
                    Ok(id + 1)
                },
                |n, id, looked| {
                    assert_eq!(looked, id + 1);
                    assert!(seen.insert(id));
                    counts.push(n);
                    Ok(true)
                },
            )
            .unwrap();
            assert_eq!(seen.len(), 100, "{lanes} lanes");
            assert_eq!(counts, (0..100).collect::<Vec<_>>());
        }
    }

    #[test]
    fn several_lanes_look_at_the_same_time() {
        let ids: Vec<i64> = (0..8).collect();
        let busy = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        work(
            &ids,
            4,
            |id| id,
            |_, _| {
                let now = busy.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(30));
                busy.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            },
            |_, _, _| Ok(true),
        )
        .unwrap();
        assert!(most.load(Ordering::SeqCst) > 1);
    }

    #[test]
    fn stopping_part_way_reads_no_further_than_a_few_ahead() {
        let ids: Vec<i64> = (0..1000).collect();
        let read = AtomicUsize::new(0);
        let mut kept = 0;
        work(
            &ids,
            2,
            |id| {
                read.fetch_add(1, Ordering::SeqCst);
                id
            },
            |_, id| Ok(id),
            |n, _, _| {
                // Keeping is the slow part: reading mustn't race ahead.
                std::thread::sleep(Duration::from_millis(3));
                kept += 1;
                Ok(n < 9)
            },
        )
        .unwrap();
        assert_eq!(kept, 10);
        assert!(
            read.load(Ordering::SeqCst) < 30,
            "{}",
            read.load(Ordering::SeqCst)
        );
    }

    #[test]
    fn an_error_stops_the_work() {
        let ids: Vec<i64> = (0..1000).collect();
        let result = work(
            &ids,
            3,
            |id| id,
            |id, _| {
                if id == 5 {
                    Err("no model".into())
                } else {
                    Ok(id)
                }
            },
            |_, _, _| Ok(true),
        );
        assert_eq!(result, Err("no model".into()));
        let result = work(
            &ids,
            1,
            |id| id,
            |_, id| Ok(id),
            |n, _, _| match n {
                3 => Err("the library is gone".to_string()),
                _ => Ok(true),
            },
        );
        assert_eq!(result, Err("the library is gone".into()));
    }
}
