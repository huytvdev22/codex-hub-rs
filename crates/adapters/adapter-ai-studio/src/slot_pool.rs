//! Semaphore slot pool giới hạn số lượt tổng hợp giọng nói TTS chạy song song trên AI Studio.

use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[derive(Debug, Clone)]
pub struct SpeechSlotPool {
    max_concurrency: usize,
    semaphore: Arc<Semaphore>,
}

impl SpeechSlotPool {
    pub fn new(max_concurrency: usize) -> Self {
        let cap = max_concurrency.max(1);
        Self {
            max_concurrency: cap,
            semaphore: Arc::new(Semaphore::new(cap)),
        }
    }

    pub fn max_concurrency(&self) -> usize {
        self.max_concurrency
    }

    pub fn available_slots(&self) -> usize {
        self.semaphore.available_permits()
    }

    pub async fn acquire(&self) -> Result<OwnedSemaphorePermit, tokio::sync::AcquireError> {
        self.semaphore.clone().acquire_owned().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn enforces_max_parallel_speech_slots() {
        let pool = SpeechSlotPool::new(3);
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();

        for _ in 0..5 {
            let p = pool.clone();
            let a = active.clone();
            let pk = peak.clone();
            handles.push(tokio::spawn(async move {
                let _permit = p.acquire().await.expect("permit");
                let cur = a.fetch_add(1, Ordering::SeqCst) + 1;
                pk.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(30)).await;
                a.fetch_sub(1, Ordering::SeqCst);
            }));
        }

        for h in handles {
            h.await.expect("join");
        }
        assert!(peak.load(Ordering::SeqCst) <= 3);
        assert_eq!(pool.available_slots(), 3);
    }
}
