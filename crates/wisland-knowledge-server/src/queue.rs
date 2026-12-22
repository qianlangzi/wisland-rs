use super::{Failure, PipelineJob};
use rusqlite::{Connection, OptionalExtension, Result, TransactionBehavior, params};

pub fn initialize(db: &mut Connection) -> Result<()> {
    db.execute_batch("PRAGMA journal_mode=WAL;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS jobs(id TEXT PRIMARY KEY, digest TEXT, kind TEXT, name TEXT, meta TEXT,
        source BLOB, state TEXT NOT NULL, result TEXT, error TEXT NOT NULL DEFAULT '');")?;
    if tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? == 0 {
        tx.execute_batch(
            "ALTER TABLE jobs ADD COLUMN created INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE jobs ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE jobs ADD COLUMN retry_at INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE jobs ADD COLUMN mode TEXT NOT NULL DEFAULT 'index';
            UPDATE jobs SET created=unixepoch();
            CREATE INDEX IF NOT EXISTS jobs_pending ON jobs(state,retry_at);
            PRAGMA user_version=1;",
        )?;
    }
    tx.execute(
        "UPDATE jobs SET state='queued' WHERE state='processing'",
        [],
    )?;
    tx.commit()
}

pub fn cleanup(db: &Connection) -> Result<usize> {
    // Keep tombstones to prevent late uploads resurrecting cancelled or expired materials.
    db.execute(
        "UPDATE jobs SET state='expired',source=NULL,meta=NULL,name=NULL,result=NULL,
        error='服务保留期已到，原件仍在本机'
        WHERE state!='processing' AND source IS NOT NULL AND created<unixepoch()-30*86400",
        [],
    )
}

pub fn claim(mut db: Connection) -> Result<Option<PipelineJob>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let job = tx
        .query_row(
            "SELECT id,kind,name,meta,source,mode FROM jobs
         WHERE state='queued' AND retry_at<=unixepoch() ORDER BY retry_at,rowid LIMIT 1",
            [],
            |r| {
                Ok(PipelineJob {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    name: r.get(2)?,
                    meta: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                    source: r.get(4)?,
                    deep: r.get::<_, String>(5)? == "deep",
                })
            },
        )
        .optional()?;
    if let Some(ref job) = job {
        tx.execute("UPDATE jobs SET state='processing' WHERE id=?", [&job.id])?;
    }
    tx.commit()?;
    Ok(job)
}

pub fn finish(
    db: &Connection,
    id: &str,
    result: std::result::Result<String, Failure>,
) -> Result<usize> {
    let (value, error, retry) = match result {
        Ok(v) => (Some(v), "", false),
        Err(Failure::Permanent(e)) => (None, e, false),
        Err(Failure::Transient(e)) => (None, e, true),
    };
    db.execute("UPDATE jobs SET
        state=CASE WHEN ?1 IS NOT NULL THEN 'ready' WHEN ?2 AND attempts<3 THEN 'queued' ELSE 'failed' END,
        attempts=attempts+1, retry_at=unixepoch()+(20 << min(attempts,3)), result=?1,error=?3
        WHERE id=?4 AND state='processing'",params![value,retry,error,id])
}
