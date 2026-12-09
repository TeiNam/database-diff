//! blocking 스레드 일을 세마포어 자리와 함께 돌린다
use tokio::sync::Semaphore;
use tokio::task::JoinError;

/// 자리를 얻은 뒤 일을 blocking 스레드에서 돌린다. 자리는 일이 끝날 때 풀린다:
/// 클라이언트가 끊어 이 future 가 버려져도 이미 시작한 일은 끝까지 도므로, 자리를 future 에 두면 한도를 넘는다
pub async fn run_limited<T: Send + 'static>(
    permits: &'static Semaphore,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Box<dyn std::error::Error + Send + Sync>> {
    let permit = permits.acquire().await?;
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    });
    Ok(task.await.map_err(|e: JoinError| e)?)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// 일이 도는 중에 future 를 버려도 자리는 일이 끝나야 돌아온다
    #[tokio::test]
    async fn permit_is_held_until_work_ends_even_if_future_is_dropped() {
        static PERMITS: Semaphore = Semaphore::const_new(1);
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let handle = tokio::spawn(run_limited(&PERMITS, move || {
            started_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        handle.abort();
        let _ = handle.await;
        assert_eq!(PERMITS.available_permits(), 0);
        release_tx.send(()).unwrap();
        // 일이 끝나면 자리가 돌아온다 (기다릴 뿐 sleep 에 기대지 않는다)
        drop(PERMITS.acquire().await.unwrap());
        assert_eq!(PERMITS.available_permits(), 1);
    }
}
