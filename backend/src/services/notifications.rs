//! In-app notifications: durable history in the database plus live delivery.
//!
//! Events are per-user rows; a bell in the top bar reads them, and a toast
//! pops when one arrives over SSE. Every import-related event goes to the
//! user who started it and to every admin (deduplicated).

use crate::error::ApiResult;
use serde::Serialize;
use sqlx::SqlitePool;
use tokio::sync::broadcast;

/// Rows kept per user; older ones are trimmed on insert so a long-lived
/// instance cannot grow the table without bound.
const HISTORY_LIMIT: i64 = 500;

/// One notification as pushed over SSE. The client drops events addressed to
/// another user (the stream is shared by every session).
#[derive(Debug, Clone, Serialize)]
pub struct NotificationEvent {
    pub id: i64,
    pub user_id: i64,
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub ref_type: Option<String>,
    pub ref_id: Option<String>,
    pub created_at: String,
}

/// Row shape returned by the history endpoint.
#[derive(Debug, Clone, Serialize)]
pub struct NotificationView {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub ref_type: Option<String>,
    pub ref_id: Option<String>,
    pub read: bool,
    pub created_at: String,
}

/// Broadcast bus for live notification events (separate from task progress).
#[derive(Clone)]
pub struct NotificationEvents {
    tx: broadcast::Sender<NotificationEvent>,
}

impl NotificationEvents {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(64);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<NotificationEvent> {
        self.tx.subscribe()
    }

    fn publish(&self, event: NotificationEvent) {
        // No live subscribers is normal (nobody is looking at the site).
        let _ = self.tx.send(event);
    }
}

impl Default for NotificationEvents {
    fn default() -> Self {
        Self::new()
    }
}

/// Notification to create for every recipient.
pub struct NewNotification {
    pub kind: &'static str,
    pub title: String,
    pub body: Option<String>,
    pub ref_type: Option<&'static str>,
    pub ref_id: Option<String>,
}

/// Users an event goes to: the initiator (when known) plus every admin,
/// without duplicates.
pub async fn recipients(pool: &SqlitePool, initiator: Option<i64>) -> ApiResult<Vec<i64>> {
    let admins: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM users WHERE role = 'admin'").fetch_all(pool).await?;
    let mut out: Vec<i64> = Vec::new();
    if let Some(uid) = initiator {
        out.push(uid);
    }
    for admin in admins {
        if !out.contains(&admin) {
            out.push(admin);
        }
    }
    Ok(out)
}

/// Insert one notification for every recipient and publish it live.
///
/// Returns the created row ids (one per recipient).
pub async fn push(
    pool: &SqlitePool,
    events: &NotificationEvents,
    initiator: Option<i64>,
    notification: NewNotification,
) -> ApiResult<Vec<i64>> {
    push_many(pool, events, initiator, vec![notification]).await
}

/// [`push`] for a batch sharing the same recipients (episode fan-out).
pub async fn push_many(
    pool: &SqlitePool,
    events: &NotificationEvents,
    initiator: Option<i64>,
    batch: Vec<NewNotification>,
) -> ApiResult<Vec<i64>> {
    if batch.is_empty() {
        return Ok(Vec::new());
    }
    let to = recipients(pool, initiator).await?;
    let mut created = Vec::new();
    for uid in to {
        for n in &batch {
            let res = sqlx::query(
                "INSERT INTO notifications (user_id, kind, title, body, ref_type, ref_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(uid)
            .bind(n.kind)
            .bind(&n.title)
            .bind(&n.body)
            .bind(n.ref_type)
            .bind(&n.ref_id)
            .execute(pool)
            .await?;
            let id = res.last_insert_rowid();
            // Keep only the newest HISTORY_LIMIT rows for this user.
            sqlx::query(
                "DELETE FROM notifications
                 WHERE user_id = ?1
                   AND id NOT IN (SELECT id FROM notifications WHERE user_id = ?1 ORDER BY id DESC LIMIT ?2)",
            )
            .bind(uid)
            .bind(HISTORY_LIMIT)
            .execute(pool)
            .await?;
            let created_at: String = sqlx::query_scalar(
                "SELECT created_at FROM notifications WHERE id = ?1",
            )
            .bind(id)
            .fetch_one(pool)
            .await?;
            events.publish(NotificationEvent {
                id,
                user_id: uid,
                kind: n.kind.to_string(),
                title: n.title.clone(),
                body: n.body.clone(),
                ref_type: n.ref_type.map(str::to_owned),
                ref_id: n.ref_id.clone(),
                created_at,
            });
            created.push(id);
        }
    }
    Ok(created)
}

/// Row shape as read back from the table.
#[derive(sqlx::FromRow)]
struct NotificationRow {
    id: i64,
    kind: String,
    title: String,
    body: Option<String>,
    ref_type: Option<String>,
    ref_id: Option<String>,
    read_at: Option<String>,
    created_at: String,
}

/// Newest-first page of one user's notifications.
pub async fn list(
    pool: &SqlitePool,
    user_id: i64,
    limit: i64,
) -> ApiResult<Vec<NotificationView>> {
    let rows: Vec<NotificationRow> = sqlx::query_as(
        "SELECT id, kind, title, body, ref_type, ref_id, read_at, created_at
         FROM notifications WHERE user_id = ?1 ORDER BY id DESC LIMIT ?2",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| NotificationView {
            id: r.id,
            kind: r.kind,
            title: r.title,
            body: r.body,
            ref_type: r.ref_type,
            ref_id: r.ref_id,
            read: r.read_at.is_some(),
            created_at: r.created_at,
        })
        .collect())
}

pub async fn unread_count(pool: &SqlitePool, user_id: i64) -> ApiResult<i64> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notifications WHERE user_id = ?1 AND read_at IS NULL",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(n)
}

/// Mark one row read (only the owner's rows ever match).
pub async fn mark_read(pool: &SqlitePool, user_id: i64, id: i64) -> ApiResult<bool> {
    let res = sqlx::query(
        "UPDATE notifications SET read_at = datetime('now')
         WHERE id = ?1 AND user_id = ?2 AND read_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn mark_all_read(pool: &SqlitePool, user_id: i64) -> ApiResult<u64> {
    let res = sqlx::query(
        "UPDATE notifications SET read_at = datetime('now')
         WHERE user_id = ?1 AND read_at IS NULL",
    )
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

/* ------------------------------------------------------------------ */
/*  Import lifecycle events                                            */
/* ------------------------------------------------------------------ */

/// "Import started" as soon as the job row exists.
pub async fn notify_import_started(
    pool: &SqlitePool,
    events: &NotificationEvents,
    initiator: Option<i64>,
    job_id: i64,
    download_name: &str,
) -> ApiResult<()> {
    push(
        pool,
        events,
        initiator,
        NewNotification {
            kind: "import_started",
            title: "Импорт начат".into(),
            body: Some(download_name.to_string()),
            ref_type: Some("import_job"),
            ref_id: Some(job_id.to_string()),
        },
    )
    .await?;
    Ok(())
}

/// "Import failed" with the error text.
pub async fn notify_import_failed(
    pool: &SqlitePool,
    events: &NotificationEvents,
    initiator: Option<i64>,
    job_id: i64,
    error: &str,
) -> ApiResult<()> {
    push(
        pool,
        events,
        initiator,
        NewNotification {
            kind: "import_failed",
            title: "Импорт завершился ошибкой".into(),
            body: Some(error.to_string()),
            ref_type: Some("import_job"),
            ref_id: Some(job_id.to_string()),
        },
    )
    .await?;
    Ok(())
}

/// "Import finished": one summary per created item, plus — for a series —
/// one notification per episode of every season.
pub async fn notify_import_completed(
    pool: &SqlitePool,
    events: &NotificationEvents,
    initiator: Option<i64>,
    job_id: i64,
    film_ids: &[String],
    series_ids: &[String],
) -> ApiResult<()> {
    let mut batch: Vec<NewNotification> = Vec::new();

    for film_id in film_ids {
        let title: Option<String> =
            sqlx::query_scalar("SELECT title FROM films WHERE id = ?1")
                .bind(film_id)
                .fetch_optional(pool)
                .await?;
        let title = title.unwrap_or_else(|| "Фильм".into());
        batch.push(NewNotification {
            kind: "import_completed",
            title: "Импорт завершён".into(),
            body: Some(format!("Добавлен фильм «{title}»")),
            ref_type: Some("film"),
            ref_id: Some(film_id.clone()),
        });
    }

    for series_id in series_ids {
        let title: Option<String> =
            sqlx::query_scalar("SELECT title FROM series WHERE id = ?1")
                .bind(series_id)
                .fetch_optional(pool)
                .await?;
        let title = title.unwrap_or_else(|| "Сериал".into());

        // Every episode of every season, ordered for a stable listing.
        let episodes: Vec<(i64, i64, Option<String>, String)> = sqlx::query_as(
            "SELECT s.number, e.number, e.title, e.id
             FROM episodes e
             JOIN seasons s ON s.id = e.season_id
             WHERE s.series_id = ?1
             ORDER BY s.number, e.number",
        )
        .bind(series_id)
        .fetch_all(pool)
        .await?;

        let seasons: Vec<i64> = {
            let mut v: Vec<i64> = episodes.iter().map(|(s, ..)| *s).collect();
            v.dedup();
            v
        };
        let season_range = match (seasons.first(), seasons.last()) {
            (Some(a), Some(b)) if a == b => format!("сезон {a}"),
            (Some(a), Some(b)) => format!("сезоны {a}–{b}"),
            (Some(a), _) => format!("сезон {a}"),
            _ => String::new(),
        };
        let summary = if episodes.is_empty() {
            format!("«{title}»")
        } else if season_range.is_empty() {
            format!("«{title}» — {} эп.", episodes.len())
        } else {
            format!("«{title}» — {} эп., {}", episodes.len(), season_range)
        };
        batch.push(NewNotification {
            kind: "import_completed",
            title: "Импорт завершён".into(),
            body: Some(summary),
            ref_type: Some("series"),
            ref_id: Some(series_id.clone()),
        });

        for (season, number, episode_title, _episode_id) in &episodes {
            batch.push(NewNotification {
                kind: "episode_added",
                title: format!("{title} S{season:02}E{number:02}"),
                body: episode_title.clone(),
                ref_type: Some("series"),
                ref_id: Some(series_id.clone()),
            });
        }
    }

    if batch.is_empty() {
        // Nothing parseable into library rows — still report the outcome.
        batch.push(NewNotification {
            kind: "import_completed",
            title: "Импорт завершён".into(),
            body: None,
            ref_type: Some("import_job"),
            ref_id: Some(job_id.to_string()),
        });
    }

    push_many(pool, events, initiator, batch).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite");
        sqlx::migrate!("./migrations").run(&pool).await.expect("migrations");
        pool
    }

    async fn seed_users(pool: &SqlitePool) -> (i64, i64, i64) {
        let admin = sqlx::query("INSERT INTO users (username, password_hash, role) VALUES ('root', 'x', 'admin')")
            .execute(pool).await.unwrap().last_insert_rowid();
        let user = sqlx::query("INSERT INTO users (username, password_hash, role) VALUES ('alice', 'x', 'user')")
            .execute(pool).await.unwrap().last_insert_rowid();
        let other = sqlx::query("INSERT INTO users (username, password_hash, role) VALUES ('bob', 'x', 'user')")
            .execute(pool).await.unwrap().last_insert_rowid();
        (admin, user, other)
    }

    fn note() -> NewNotification {
        NewNotification {
            kind: "import_started",
            title: "Импорт начат".into(),
            body: Some("Show.S01E01.mkv".into()),
            ref_type: Some("import_job"),
            ref_id: Some("1".into()),
        }
    }

    #[tokio::test]
    async fn pushes_to_initiator_and_admins_without_duplicates() {
        let pool = pool().await;
        let (admin, alice, _) = seed_users(&pool).await;
        let events = NotificationEvents::new();

        // Initiator is an ordinary user: both get the row.
        let ids = push(&pool, &events, Some(alice), note()).await.unwrap();
        assert_eq!(ids.len(), 2);

        // Initiator is an admin: exactly one row, no duplicate.
        let ids = push(&pool, &events, Some(admin), note()).await.unwrap();
        assert_eq!(ids.len(), 1);

        // The second push only reached the admin (alice already had hers).
        assert_eq!(unread_count(&pool, alice).await.unwrap(), 1);
        assert_eq!(unread_count(&pool, admin).await.unwrap(), 2);

        // History is per user.
        let list_alice = list(&pool, alice, 50).await.unwrap();
        assert_eq!(list_alice.len(), 1);
        assert!(!list_alice[0].read);
    }

    #[tokio::test]
    async fn read_state_is_per_row_and_per_user() {
        let pool = pool().await;
        let (_, alice, bob) = seed_users(&pool).await;
        let events = NotificationEvents::new();
        // Two notifications for alice (each also goes to the admin).
        push(&pool, &events, Some(alice), note()).await.unwrap();
        push(&pool, &events, Some(alice), note()).await.unwrap();
        assert_eq!(unread_count(&pool, alice).await.unwrap(), 2);

        // History is newest-first: mark the older row read.
        let history = list(&pool, alice, 10).await.unwrap();
        let older = history[1].id;

        assert!(mark_read(&pool, alice, older).await.unwrap());
        // A second mark changes nothing (idempotent for the UI).
        assert!(!mark_read(&pool, alice, older).await.unwrap());
        assert_eq!(unread_count(&pool, alice).await.unwrap(), 1);

        // Another user cannot touch the row.
        assert!(!mark_read(&pool, bob, older).await.unwrap());
        assert_eq!(unread_count(&pool, alice).await.unwrap(), 1);

        assert_eq!(mark_all_read(&pool, alice).await.unwrap(), 1);
        assert_eq!(unread_count(&pool, alice).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn history_is_trimmed_per_user() {
        let pool = pool().await;
        let (_, alice, _) = seed_users(&pool).await;
        let events = NotificationEvents::new();
        for i in 0..(HISTORY_LIMIT + 25) {
            let mut n = note();
            n.title = format!("n{i}");
            push(&pool, &events, Some(alice), n).await.unwrap();
        }
        let kept = list(&pool, alice, HISTORY_LIMIT + 100).await.unwrap();
        assert_eq!(kept.len() as i64, HISTORY_LIMIT);
        // Newest survive: the last pushed title is at the top.
        assert_eq!(kept[0].title, format!("n{}", HISTORY_LIMIT + 24));
    }

    #[tokio::test]
    async fn completed_import_notifies_every_episode_plus_summary() {
        let pool = pool().await;
        let (admin, alice, _) = seed_users(&pool).await;
        let events = NotificationEvents::new();

        // A show with two seasons and three episodes.
        sqlx::query("INSERT INTO series (id, title) VALUES ('s1', 'Show')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO seasons (id, series_id, number) VALUES ('se1', 's1', 1)")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO seasons (id, series_id, number) VALUES ('se2', 's1', 2)")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episodes (id, season_id, number, title, file_path) VALUES ('e1', 'se1', 1, 'Pilot', 's1/01.mkv')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episodes (id, season_id, number, title, file_path) VALUES ('e2', 'se1', 2, 'Second', 's1/02.mkv')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episodes (id, season_id, number, title, file_path) VALUES ('e3', 'se2', 1, 'Return', 's1/03.mkv')")
            .execute(&pool).await.unwrap();

        notify_import_completed(&pool, &events, Some(alice), 7, &[], &["s1".into()])
            .await
            .unwrap();

        // One summary + three episode rows, delivered to alice and the admin.
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT kind, body FROM notifications WHERE user_id = ?1 ORDER BY id",
        ).bind(alice).fetch_all(&pool).await.unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].0, "import_completed");
        let summary = rows[0].1.as_deref().unwrap();
        assert!(summary.contains("3 эп."), "{summary}");
        assert!(summary.contains("сезоны 1–2"), "{summary}");
        assert!(rows[1..].iter().all(|(k, _)| k == "episode_added"));

        // Titles carry the SxxExx coordinates.
        let titles: Vec<String> = sqlx::query_scalar(
            "SELECT title FROM notifications WHERE user_id = ?1 AND kind = 'episode_added' ORDER BY id",
        ).bind(alice).fetch_all(&pool).await.unwrap();
        assert_eq!(titles, vec!["Show S01E01", "Show S01E02", "Show S02E01"]);

        // The admin received the same batch.
        assert_eq!(unread_count(&pool, admin).await.unwrap(), 4);
    }

    #[tokio::test]
    async fn live_events_reach_subscribers() {
        let pool = pool().await;
        let (_, alice, _) = seed_users(&pool).await;
        let events = NotificationEvents::new();
        let mut rx = events.subscribe();

        push(&pool, &events, Some(alice), note()).await.unwrap();
        let ev = rx.recv().await.expect("event");
        assert_eq!(ev.user_id, alice);
        assert_eq!(ev.kind, "import_started");
        assert!(!ev.created_at.is_empty());
    }
}
