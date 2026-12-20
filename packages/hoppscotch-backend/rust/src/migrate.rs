// Use the existing Prisma ledger so an upgraded installation doesn't reapply DDL.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

const MIGRATIONS: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

pub async fn run(db: &PgPool) -> Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(72707369)")
        .execute(&mut *tx)
        .await?;
    sqlx::query(r#"CREATE TABLE IF NOT EXISTS "_prisma_migrations" (
        id VARCHAR(36) PRIMARY KEY, checksum VARCHAR(64) NOT NULL, finished_at TIMESTAMPTZ,
        migration_name VARCHAR(255) NOT NULL, logs TEXT, rolled_back_at TIMESTAMPTZ,
        started_at TIMESTAMPTZ NOT NULL DEFAULT now(), applied_steps_count INTEGER NOT NULL DEFAULT 0
    )"#).execute(&mut *tx).await?;
    let history: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT migration_name, checksum, finished_at IS NOT NULL FROM _prisma_migrations WHERE rolled_back_at IS NULL"
    ).fetch_all(&mut *tx).await?;
    for (name, checksum, done) in &history {
        ensure!(*done, "Unresolved migration {name}");
        let (_, sql) = MIGRATIONS
            .iter()
            .find(|(n, _)| n == name)
            .with_context(|| format!("Unknown migration {name}"))?;
        let lf = sql.replace("\r\n", "\n");
        ensure!(
            [lf.clone(), lf.replace('\n', "\r\n")]
                .iter()
                .any(|text| hex::encode(Sha256::digest(text.as_bytes())) == *checksum),
            "Migration checksum mismatch: {name}"
        );
    }
    for &(name, sql) in MIGRATIONS {
        if history.iter().any(|(n, _, _)| n == name) {
            continue;
        }
        // pg_trgm can already live in public when upgrading a custom schema.
        let search_index = name == "20240226053141_full_text_search_additions";
        if search_index {
            sqlx::query("SELECT set_config('search_path',current_setting('search_path') || ', public',true)").execute(&mut *tx).await?;
        }
        sqlx::raw_sql(sql)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("Applying {name}"))?;
        if search_index {
            sqlx::query("SELECT set_config('search_path',quote_ident(current_schema()),true)")
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("INSERT INTO _prisma_migrations(id,checksum,migration_name,finished_at,applied_steps_count) VALUES ($1,$2,$3,now(),1)")
            .bind(uuid::Uuid::new_v4().to_string()).bind(hex::encode(Sha256::digest(sql.as_bytes()))).bind(name)
            .execute(&mut *tx).await?;
        eprintln!("Applied {name}");
    }
    tx.commit().await?;
    Ok(())
}
