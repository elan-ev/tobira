use std::{ops::Deref, collections::HashSet};
use deadpool_postgres::{Manager, Pool};
use tokio_postgres::{Client, NoTls};

use crate::{prelude::*, db::DbConnection, model::Key, search::IndexItemKind};


pub(crate) mod data;


/// Env variable to set a Postgres URL to be used by tests. The temporary test
/// DBs are created via that connection.
const DB_URL_ENV: &str = "TOBIRA_TEST_DB";

/// Used if `DB_URL_ENV` is not set.
const DEFAULT_DB_URL: &str = "postgres://tobira:tobira@localhost:5432/tobira";


async fn conn(config: &tokio_postgres::Config) -> Result<Client> {
    let (client, connection) = config.connect(NoTls)
        .await
        .context("could not connect to DB in test")?;

    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("PG connection error: {e}");
        }
    });

    Ok(client)
}

/// A temporary DB used for a single unit test. Is removed on drop.
///
/// Derefs to a connection to that DB. More connections can be obtained via
/// `get_conn`. All of them come from a small pool.
pub(crate) struct TestDb {
    pool: Pool,
    client: DbConnection,
    config: tokio_postgres::Config,
    db_name: String,
}

impl TestDb {
    /// Creates a new temporary database on the server configured via
    /// `DB_URL_ENV`.
    pub(crate) async fn new() -> Result<Self> {
        let url = std::env::var(DB_URL_ENV).unwrap_or_else(|_| DEFAULT_DB_URL.into());
        let mut config = url.parse::<tokio_postgres::Config>()
            .with_context(|| format!("invalid Postgres URL in ${DB_URL_ENV}"))?;
        config.application_name("Tobira DB tests");

        // Connect to original database and create a new temporary one.
        let db_name = format!("tobira_test_{}", rand::random::<u64>());
        conn(&config).await?
            .execute(&format!("create database {db_name}"), &[]).await
            .context("failed to create temporary test DB")?;

        // Create pool for the temporary database and connect to it.
        let pool_config = config.clone().dbname(&db_name).clone();
        let pool = Pool::builder(Manager::new(pool_config, NoTls))
            .max_size(4)
            .build()
            .context("failed to create DB pool for test DB")?;
        let client = pool.get().await.context("could not connect to test DB")?;

        Ok(Self { pool, client, config, db_name })
    }

    /// Returns another connection to the temporary DB.
    pub(crate) async fn get_conn(&self) -> Result<DbConnection> {
        self.pool.get().await.context("could not connect to test DB")
    }

    pub(crate) async fn with_migrations() -> Result<Self> {
        let mut out = Self::new().await?;
        crate::db::migrate(&mut out.client).await
            .context("failed to run migrations on test DB")?;

        Ok(out)
    }

    pub(crate) async fn search_queue(&self) -> Result<HashSet<(Key, IndexItemKind)>> {
        self.query_raw("select item_id, kind from search_index_queue", dbargs![])
            .await?
            .map_ok(|row| (row.get(0), row.get(1)))
            .try_collect::<HashSet<_>>()
            .await
            .map_err(Into::into)
    }

    pub(crate) async fn clear_search_queue(&self) -> Result<()> {
        self.execute("truncate search_index_queue", &[]).await?;
        Ok(())
    }
}

impl Deref for TestDb {
    type Target = Client;

    fn deref(&self) -> &Self::Target {
        &self.client
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        // Since there is no "async drop" in Rust yet, this is a bit annoying.
        // We cannot run async code on the test's runtime from in here (with
        // the current thread runtime, nothing else would run while we block).
        // So we connect again from a separate thread with its own runtime.
        // `with (force)` terminates the connections of `self.pool`, which
        // cannot be closed properly from here either.
        let config = self.config.clone();
        let db_name = self.db_name.clone();
        let _ = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to create Tokio runtime");
            let result = rt.block_on(async {
                conn(&config).await?
                    .execute(&format!("drop database {db_name} with (force)"), &[]).await
                    .context("failed to execute 'drop database'")
            });
            if let Err(e) = result {
                eprintln!("WARNING: failed to drop temporary test DB '{db_name}': {e:#}");
            }
        }).join();
    }
}
