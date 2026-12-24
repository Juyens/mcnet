//! Several transfers at once. Each object is its own request, so with many
//! small files nearly all the time goes in waiting for answers.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use super::{Kind, Obtained, Source, obtain, obtain_file};
use crate::model::{Pin, Sha256};
use crate::progress;

/// How many objects of one kind travel at once. Jars are big enough to
/// share the bandwidth between only a few.
fn at_once(kind: Kind) -> usize {
    match kind {
        Kind::Jar => 4,
        Kind::File => 16,
        Kind::World => 1,
    }
}

/// What a transfer shows while it runs, such as `("Fetching", "files")`.
pub(crate) type Label = (&'static str, &'static str);

/// Runs `work` on every item, several at once, and returns the results in
/// the order of `items`. After an error no other item starts: those that
/// never did are `None`.
pub(crate) fn transfer<T: Sync, R: Send, E: Send>(
    kind: Kind,
    (verb, subject): Label,
    items: &[T],
    work: impl Fn(&T) -> Result<R, E> + Sync,
) -> Vec<Option<Result<R, E>>> {
    if items.is_empty() {
        return Vec::new();
    }
    let task = progress::task(verb, subject, Some(items.len()));
    run(at_once(kind), items, |item| {
        let result = work(item);
        task.add(1);
        result
    })
}

fn run<T: Sync, R: Send, E: Send>(
    workers: usize,
    items: &[T],
    work: impl Fn(&T) -> Result<R, E> + Sync,
) -> Vec<Option<Result<R, E>>> {
    let results: Vec<_> = items.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let stopped = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..workers.min(items.len()) {
            scope.spawn(|| {
                while !stopped.load(Ordering::Relaxed) {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(at) else {
                        break;
                    };
                    let result = work(item);
                    if result.is_err() {
                        stopped.store(true, Ordering::Relaxed);
                    }
                    *results[at].lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
                }
            });
        }
    });
    results
        .into_iter()
        .map(|result| result.into_inner().unwrap_or_else(PoisonError::into_inner))
        .collect()
}

/// [`obtain`] for many pins, each hash once. Of the pins that share a hash,
/// one with a url is asked for, since it has one more place to come from.
pub(crate) fn obtain_pins<'a>(
    sources: &[&dyn Source],
    pins: impl IntoIterator<Item = &'a Pin>,
) -> BTreeMap<Sha256, Obtained> {
    let mut unique: BTreeMap<&Sha256, &Pin> = BTreeMap::new();
    for pin in pins {
        let chosen = unique.entry(&pin.sha256).or_insert(pin);
        if chosen.url.is_none() {
            *chosen = pin;
        }
    }
    let unique: Vec<_> = unique.into_values().collect();
    collect(Kind::Jar, ("Fetching", "jars"), &unique, |pin| {
        (pin.sha256.clone(), obtain(sources, pin))
    })
}

/// [`obtain_file`] for many bucket files, each hash once.
pub(crate) fn obtain_files<'a>(
    sources: &[&dyn Source],
    hashes: impl IntoIterator<Item = &'a Sha256>,
) -> BTreeMap<Sha256, Obtained> {
    let unique: BTreeSet<_> = hashes.into_iter().collect();
    let unique: Vec<_> = unique.into_iter().collect();
    collect(Kind::File, ("Fetching", "files"), &unique, |hash| {
        ((*hash).clone(), obtain_file(sources, hash))
    })
}

fn collect<T: Sync>(
    kind: Kind,
    label: Label,
    items: &[T],
    get: impl Fn(&T) -> (Sha256, Obtained) + Sync,
) -> BTreeMap<Sha256, Obtained> {
    transfer(kind, label, items, |item| Ok::<_, Infallible>(get(item)))
        .into_iter()
        .flatten()
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Condvar;
    use std::time::Duration;

    use super::*;
    use crate::jar::sha256;
    use crate::source::SourceError;

    #[test]
    fn results_keep_the_order_of_the_items() {
        let items: Vec<u64> = (0..100).collect();
        let results = run(8, &items, |item| {
            // The first ones finish last.
            std::thread::sleep(Duration::from_micros(500 - item * 5));
            Ok::<_, ()>(item * 2)
        });
        let expected: Vec<_> = items.iter().map(|item| Some(Ok(item * 2))).collect();
        assert_eq!(results, expected);
    }

    #[test]
    fn several_items_run_at_the_same_time() {
        let (running, all) = (Mutex::new(0), Condvar::new());
        let results = run(4, &[(); 4], |()| {
            let mut count = running.lock().unwrap();
            *count += 1;
            all.notify_all();
            // Only ends well when the four are here together.
            let (_count, wait) = all
                .wait_timeout_while(count, Duration::from_secs(20), |count| *count < 4)
                .unwrap();
            if wait.timed_out() { Err(()) } else { Ok(()) }
        });
        assert_eq!(results, [Some(Ok(())); 4]);
    }

    #[test]
    fn nothing_starts_after_an_error() {
        let results = run(1, &[1, 2, 3, 4], |item| {
            if *item == 2 { Err(*item) } else { Ok(*item) }
        });
        assert_eq!(results, [Some(Ok(1)), Some(Err(2)), None, None]);
    }

    /// Has what the pin's url says, and counts how often it is asked.
    struct Web(AtomicUsize);

    impl Source for Web {
        fn name(&self) -> &'static str {
            "the url"
        }

        fn fetch(&self, pin: &Pin) -> Result<Option<Vec<u8>>, SourceError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(pin.url.is_some().then(|| b"jar".to_vec()))
        }
    }

    #[test]
    fn pins_with_the_same_hash_are_obtained_once_from_the_one_with_a_url() {
        let pin = |url: Option<&str>| Pin {
            path: "plugins/A.jar".parse().unwrap(),
            version: None,
            sha256: sha256(b"jar"),
            url: url.map(|url| url.parse().unwrap()),
        };
        let pins = [pin(None), pin(Some("https://example.com/a.jar")), pin(None)];
        let web = Web(AtomicUsize::new(0));
        let obtained = obtain_pins(&[&web], &pins);
        assert_eq!(obtained.len(), 1);
        assert!(obtained[&sha256(b"jar")].found.is_some());
        assert_eq!(web.0.into_inner(), 1);
    }
}
