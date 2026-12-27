//! Profile-keyed shared jobs. Dropping a waiter never cancels the owned worker.
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

pub type Outcome = Result<(), String>;
#[derive(Default)]
pub struct Jobs {
    jobs: Mutex<HashMap<String, Arc<Job>>>,
}
pub struct Job {
    result: watch::Sender<Option<Outcome>>,
    abort: Mutex<Option<tokio::task::AbortHandle>>,
    destination: Arc<tokio::sync::Mutex<()>>,
}
impl Job {
    // Cancellation and worker completion can happen on different threads.
    fn finish(&self, outcome: Outcome) -> bool {
        self.result.send_if_modified(|slot| {
            if slot.is_some() {
                return false;
            }
            *slot = Some(outcome);
            true
        })
    }
    pub fn cancel(&self) {
        if self.finish(Err("Installation cancelled. Retry when ready.".into())) {
            if let Some(abort) = self
                .abort
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
            {
                abort.abort();
            }
        }
    }
    pub fn active(&self) -> bool {
        self.result.borrow().is_none()
    }
    pub async fn wait(&self) -> Outcome {
        let mut rx = self.result.subscribe();
        loop {
            if let Some(result) = rx.borrow_and_update().clone() {
                return result;
            }
            if rx.changed().await.is_err() {
                return Err("Preparation stopped unexpectedly. Try Prepare again.".into());
            }
        }
    }
}
struct Completion(Arc<Job>);
impl Drop for Completion {
    fn drop(&mut self) {
        if self.0.active() {
            self.0.finish(Err(
                "Preparation stopped unexpectedly. Try Prepare again.".into()
            ));
        }
    }
}
// Field destruction order is deliberate. On abort, staged/download futures drop their
// cleanup guards before unlocking the destination for a retry.
struct OwnedWork<F, Fut> {
    future: Option<std::pin::Pin<Box<Fut>>>,
    work: Option<F>,
    completion: Completion,
    _guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}
impl<F, Fut> OwnedWork<F, Fut>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Outcome>,
{
    async fn run(mut self) {
        self.future = Some(Box::pin(self.work.take().expect("owned work")()));
        let outcome = self.future.as_mut().expect("owned future").as_mut().await;
        self.future.take();
        self.completion.0.finish(outcome);
    }
}
impl Jobs {
    pub fn existing(&self, id: &str) -> Option<Arc<Job>> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
    }
    pub fn alias(&self, old: &str, new: &str) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = jobs.get(old).cloned() {
            jobs.insert(new.to_owned(), job);
        }
    }
    pub fn active(&self, id: &str) -> bool {
        // Cancellation can publish its result before a synchronous file copy
        // returns. Do not let recovery or removal move the folder in that gap.
        self.existing(id)
            .is_some_and(|j| j.active() || j.destination.try_lock().is_err())
    }
    pub fn forget_finished(&self, id: &str) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.get(id).is_some_and(|job| !job.active()) {
            jobs.remove(id);
        }
    }
    pub fn cancel_all(&self) {
        for job in self.jobs.lock().unwrap_or_else(|e| e.into_inner()).values() {
            job.cancel();
        }
    }
    pub fn start<F, Fut>(&self, id: &str, work: F) -> Arc<Job>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Outcome> + Send + 'static,
    {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = jobs.get(id).filter(|j| j.active()) {
            return job.clone();
        }
        // Share the lock through every retry. Waiting on just the previous task
        // loses the original worker if a queued retry is itself cancelled.
        let destination = jobs
            .get(id)
            .map(|job| job.destination.clone())
            .unwrap_or_default();
        let (result, _) = watch::channel(None);
        let job = Arc::new(Job {
            result,
            abort: Mutex::new(None),
            destination: destination.clone(),
        });
        jobs.insert(id.to_owned(), job.clone());
        let owned = job.clone();
        // Construct the guard before spawn, so even cancellation before first poll resolves waiters.
        let mut owned = OwnedWork {
            _guard: None,
            future: None,
            work: Some(work),
            completion: Completion(owned),
        };
        let task = tokio::spawn(async move {
            owned._guard = Some(destination.lock_owned().await);
            owned.run().await;
        });
        *job.abort.lock().unwrap_or_else(|e| e.into_inner()) = Some(task.abort_handle());
        job
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn repeated_cancellation_waits_for_the_original_copy() {
        let jobs = Jobs::default();
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, copying) = std::sync::mpsc::channel();
        let first = jobs.start("pack", move || async move {
            entered.send(()).unwrap();
            // A synchronous copy cannot observe task cancellation until it returns.
            let _ = copying.recv_timeout(std::time::Duration::from_secs(5));
            Ok(())
        });
        started.await.unwrap();
        first.cancel();
        assert!(jobs.active("pack"), "cancelled copy still owns the folder");
        jobs.start("pack", || async { Ok(()) }).cancel();
        let retry = jobs.start("pack", || async { Ok(()) });
        let early = tokio::time::timeout(std::time::Duration::from_millis(100), retry.wait()).await;
        release.send(()).unwrap();
        assert!(
            early.is_err(),
            "retry started before original copy returned"
        );
        retry.wait().await.unwrap();
        assert!(first.wait().await.is_err());
    }

    #[tokio::test]
    async fn alias_retains_one_job_and_retry_waits_for_owned_cleanup() {
        struct Cleanup(Arc<AtomicUsize>);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let jobs = Jobs::default();
        let cleaned = Arc::new(AtomicUsize::new(0));
        let c = cleaned.clone();
        let original = jobs.start("pending", move || async move {
            let _guard = Cleanup(c);
            std::future::pending::<Outcome>().await
        });
        tokio::task::yield_now().await;
        jobs.alias("pending", "real-pack");
        let joined = jobs.start("real-pack", || async {
            panic!("duplicate download");
        });
        assert!(Arc::ptr_eq(&original, &joined));
        joined.cancel();
        assert!(original.wait().await.is_err());
        let c = cleaned.clone();
        jobs.start("real-pack", move || async move {
            assert_eq!(
                c.load(Ordering::SeqCst),
                1,
                "retry raced staged-folder cleanup"
            );
            Ok(())
        })
        .wait()
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn concurrent_waiters_share_one_worker_and_error_can_retry() {
        let jobs = Jobs::default();
        let count = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let c = count.clone();
        let g = gate.clone();
        let first = jobs.start("pack", move || async move {
            c.fetch_add(1, Ordering::SeqCst);
            g.notified().await;
            Err("fixture failure".into())
        });
        let second = jobs.start("pack", || async { panic!("duplicate worker") });
        assert!(Arc::ptr_eq(&first, &second));
        tokio::task::yield_now().await;
        gate.notify_one();
        let (a, b) = tokio::join!(first.wait(), second.wait());
        assert_eq!(a, Err("fixture failure".into()));
        assert_eq!(a, b);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(jobs.start("pack", || async { Ok(()) }).wait().await, Ok(()));
    }
    #[tokio::test]
    async fn cancellation_only_stops_owned_profile_and_retry_is_clean() {
        let jobs = Jobs::default();
        let one = jobs.start("one", || async { std::future::pending().await });
        let two = jobs.start("two", || async { std::future::pending().await });
        one.cancel();
        assert!(one.wait().await.unwrap_err().contains("cancelled"));
        assert!(two.active());
        assert_eq!(jobs.start("one", || async { Ok(()) }).wait().await, Ok(()));
        two.cancel();
    }
    #[tokio::test]
    async fn panic_resolves_waiters_and_dropped_waiter_does_not_cancel() {
        let jobs = Jobs::default();
        let job = jobs.start("panic", || async { panic!("fixture panic") });
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), job.wait())
                .await
                .unwrap()
                .is_err()
        );
        let gate = Arc::new(tokio::sync::Notify::new());
        let g = gate.clone();
        let job = jobs.start("kept", move || async move {
            g.notified().await;
            Ok(())
        });
        drop(job);
        gate.notify_one();
        assert_eq!(jobs.existing("kept").unwrap().wait().await, Ok(()));
    }
}
