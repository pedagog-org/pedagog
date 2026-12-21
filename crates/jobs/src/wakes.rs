//! Wake-ups for the controllers (admission, sessions, registries), from
//! Postgres `NOTIFY`, on one connection of their own outside the pool. A
//! listener holds its connection for good: one per controller, taken from
//! jobs' small pool, left too few for the controllers' ticks and starved them.
//!
//! A wake that arrives while its controller is busy is kept until it waits
//! again; after the listener reconnects, every controller is woken, since
//! notifications in between are lost.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgListener, PgPoolOptions};
use tokio::sync::Notify;

/// How long to wait before connecting the listener again.
const RECONNECT: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct Wakes {
    channels: Arc<HashMap<&'static str, Notify>>,
}

impl Wakes {
    /// Listen on `channels` in the background, connecting with `options`.
    pub fn start(options: PgConnectOptions, channels: &[&'static str]) -> Self {
        let wakes = Wakes {
            channels: Arc::new(channels.iter().map(|c| (*c, Notify::new())).collect()),
        };
        tokio::spawn(wakes.clone().listen(options));
        wakes
    }

    /// Until `channel` is notified (or the listener reconnected).
    pub async fn wait(&self, channel: &str) {
        match self.channels.get(channel) {
            Some(notify) => notify.notified().await,
            None => std::future::pending().await,
        }
    }

    fn wake(&self, channel: &str) {
        if let Some(notify) = self.channels.get(channel) {
            notify.notify_one();
        }
    }

    fn wake_all(&self) {
        for notify in self.channels.values() {
            notify.notify_one();
        }
    }

    async fn listen(self, options: PgConnectOptions) {
        loop {
            match self.listen_once(options.clone()).await {
                Ok(()) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "the controllers' wake-ups failed; reconnecting")
                }
            }
            tokio::time::sleep(RECONNECT).await;
        }
    }

    async fn listen_once(&self, options: PgConnectOptions) -> sqlx::Result<()> {
        // Its own pool of one, so the listener never takes a pooled connection.
        let own = PgPoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options)
            .await?;
        let mut listener = PgListener::connect_with(&own).await?;
        let channels: Vec<&str> = self.channels.keys().copied().collect();
        listener.listen_all(channels).await?;
        self.wake_all();
        loop {
            let notification = listener.recv().await?;
            self.wake(notification.channel());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use pedagog_store::db;
    use sqlx::PgPool;

    async fn woken(wakes: &Wakes, channel: &str) -> bool {
        tokio::time::timeout(Duration::from_secs(2), wakes.wait(channel))
            .await
            .is_ok()
    }

    /// jobs' pool at its real size, which fails fast when it has no room.
    async fn real_pool(pool: &PgPool) -> PgPool {
        PgPoolOptions::new()
            .max_connections(db::MAX_CONNECTIONS)
            .acquire_timeout(Duration::from_secs(2))
            .connect_with((*pool.connect_options()).clone())
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn the_controllers_listen_without_taking_pooled_connections(pool: PgPool) {
        let real = real_pool(&pool).await;
        let channels = [
            db::queue::WAKE_CHANNEL,
            db::sessions::WAKE_CHANNEL,
            db::registries::WAKE_CHANNEL,
        ];
        let wakes = Wakes::start((*real.connect_options()).clone(), &channels);
        for channel in channels {
            assert!(woken(&wakes, channel).await, "woken once it listens");
        }
        // Every pooled connection is still there for the ticks and requests.
        let mut held = Vec::new();
        for _ in 0..db::MAX_CONNECTIONS {
            held.push(real.acquire().await.expect("a pooled connection"));
        }
        let mut one = held.pop().unwrap();
        sqlx::query("SELECT pg_notify($1, '')")
            .bind(db::registries::WAKE_CHANNEL)
            .execute(&mut *one)
            .await
            .unwrap();
        assert!(woken(&wakes, db::registries::WAKE_CHANNEL).await);
        assert!(
            !woken(&wakes, db::sessions::WAKE_CHANNEL).await,
            "only its own controller wakes"
        );
        drop((one, held));
        // What it replaced: a listener per controller, from the pool, each
        // holding a connection for good.
        let mut pooled = Vec::new();
        for channel in channels {
            let mut listener = PgListener::connect_with(&real).await.unwrap();
            listener.listen(channel).await.unwrap();
            pooled.push(listener);
        }
        let left = db::MAX_CONNECTIONS as usize - channels.len();
        let mut held = Vec::new();
        for _ in 0..left {
            held.push(real.acquire().await.unwrap());
        }
        assert!(
            real.acquire().await.is_err(),
            "two ticks each holding one and wanting another would wait forever"
        );
    }

    #[tokio::test]
    async fn a_wake_while_busy_is_kept_for_the_next_wait() {
        let wakes = Wakes {
            channels: Arc::new(HashMap::from([("a", Notify::new())])),
        };
        wakes.wake("a");
        wakes.wake("unknown");
        assert!(woken(&wakes, "a").await);
        assert!(!woken(&wakes, "a").await, "once");
    }
}
