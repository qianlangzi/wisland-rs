mod queue;
#[cfg(test)]
mod tests;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{env, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Notify;
use uuid::Uuid;
use wisland_knowledge::pipeline::{
    PipelineJob,
    model::{Failure, LlmModel},
};

struct Service {
    database: PathBuf,
    token: String,
    model: LlmModel,
    wake: Notify,
}
type Shared = Arc<Service>;
type Reply = Result<Json<Value>, StatusCode>;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const INTERNAL: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let token = env::var("KNOWLEDGE_TOKEN")
        .unwrap_or_default()
        .trim()
        .to_owned();
    if token.len() < 16 {
        return Err("KNOWLEDGE_TOKEN must be at least 16 bytes".into());
    }
    let service = Arc::new(Service {
        database: env::var_os("KNOWLEDGE_DB")
            .map(PathBuf::from)
            .unwrap_or_else(|| "data/knowledge-api.sqlite3".into()),
        token,
        model: LlmModel::from_env()?,
        wake: Notify::new(),
    });
    let listener = tokio::net::TcpListener::bind(
        env::var("KNOWLEDGE_LISTEN").unwrap_or_else(|_| "127.0.0.1:18768".into()),
    )
    .await?;
    eprintln!(
        "Wisland knowledge API listening on {}",
        listener.local_addr()?
    );
    axum::serve(listener, app(service)?).await?;
    Ok(())
}

fn app(s: Shared) -> Result<Router, Box<dyn std::error::Error>> {
    if let Some(parent) = s.database.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    queue::initialize(&mut Connection::open(&s.database)?)?;
    tokio::spawn(worker(s.clone()));
    Ok(Router::new()
        .route("/health", get(health))
        .route("/v1/tasks/{id}", post(upload).get(poll))
        .route("/v1/tasks/{id}/{action}", post(command))
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(s.clone(), authorize))
        .with_state(s))
}

async fn health(State(s): State<Shared>) -> Reply {
    s.query(|db| {
        db.query_row("SELECT count(*) FROM jobs WHERE state='queued'", [], |_| {
            Ok(())
        })
    })
    .await?;
    Ok(Json(json!({
        "status":"ok", "api_version":4, "source_with_notes":true,
        "default_mode":"index","processing_modes":["index","deep"],"engine":"rust",
        "mineru_enabled": s.model.mineru.is_enabled()
    })))
}

async fn authorize(
    State(s): State<Shared>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    if req
        .headers()
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        != Some(s.token.as_str())
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    // Limit peak memory before axum buffers a large authenticated upload.
    static UPLOAD: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _permit = if req.method() == axum::http::Method::POST
        && req
            .uri()
            .path()
            .strip_prefix("/v1/tasks/")
            .is_some_and(|s| !s.contains('/'))
    {
        Some(
            UPLOAD
                .try_acquire()
                .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?,
        )
    } else {
        None
    };
    Ok(next.run(req).await)
}

impl Service {
    async fn query<T: Send + 'static>(
        &self,
        f: impl FnOnce(Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, StatusCode> {
        let path = self.database.clone();
        tokio::task::spawn_blocking(move || {
            let db = Connection::open(path)?;
            db.busy_timeout(Duration::from_secs(5))?;
            f(db)
        })
        .await
        .map_err(|_| INTERNAL)?
        .map_err(|_| INTERNAL)
    }
}

#[derive(Deserialize)]
struct Upload {
    kind: String,
    name: String,
    digest: String,
    mode: Option<String>,
}

fn valid(id: &str) -> Result<(), StatusCode> {
    if Uuid::parse_str(id).is_ok() {
        Ok(())
    } else {
        Err(BAD)
    }
}

async fn upload(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<Upload>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Reply {
    valid(&id)?;
    if !matches!(
        q.kind.as_str(),
        "text" | "url" | "document" | "image" | "video" | "audio"
    ) || bytes.is_empty()
        || q.name.len() > 1024
        || q.mode
            .as_deref()
            .is_some_and(|m| !matches!(m, "index" | "deep"))
    {
        return Err(BAD);
    }
    let meta = match headers.get("x-capture-metadata") {
        Some(h) if h.len() <= 32000 => {
            serde_json::from_slice::<Value>(&STANDARD.decode(h.as_bytes()).map_err(|_| BAD)?)
                .map_err(|_| BAD)?
        }
        Some(_) => return Err(BAD),
        None => json!({}),
    };
    if !meta.is_object() {
        return Err(BAD);
    }
    let key = id.clone();
    let mode = q.mode.unwrap_or_else(|| "index".to_owned());
    let accepted = s
        .query(move |db| {
            let hash = Sha256::new()
                .chain_update(q.kind.as_bytes())
                .chain_update([0])
                .chain_update(&bytes)
                .finalize();
            if format!("{hash:x}") != q.digest {
                return Ok(false);
            }
            let meta = meta.to_string();
            db.execute(
                "INSERT INTO jobs(id,digest,kind,name,meta,source,state,created,mode)
                 VALUES(?,?,?,?,?,?,'queued',unixepoch(),?)
                 ON CONFLICT(id) DO UPDATE SET meta=excluded.meta, name=excluded.name,
                   source=excluded.source, state='queued', created=excluded.created, mode=excluded.mode,
                   error='',attempts=0,retry_at=0 WHERE jobs.state='expired' AND jobs.digest=excluded.digest",
                params![key, q.digest, q.kind, q.name, meta, bytes.as_ref(), mode],
            )?;
            db.query_row(
                "SELECT digest=? AND meta=? AND mode=? AND state!='cancelled' FROM jobs WHERE id=?",
                params![q.digest, meta, mode, key],
                |r| r.get(0),
            )
        })
        .await?;
    if !accepted {
        return Err(StatusCode::CONFLICT);
    }
    s.wake.notify_one();
    Ok(Json(json!({"id":id})))
}

fn status(db: &Connection, id: &str) -> rusqlite::Result<Value> {
    db.query_row(
        "SELECT state,result,error,attempts FROM jobs WHERE id=?",
        [id],
        |row| {
            let result = row
                .get::<_, Option<String>>(1)?
                .and_then(|v| serde_json::from_str::<Value>(&v).ok());
            let state = row.get::<_, String>(0)?;
            let stage = match state.as_str() {
                "queued" if row.get::<_, u32>(3)? > 0 => "等待模型重试",
                "processing" => "解析材料与生成索引",
                "ready" => "整理完成",
                _ => "",
            };
            Ok(json!({
                "id":id,"state":state,"stage":stage,"result":result,"error":row.get::<_,String>(2)?
            }))
        },
    )
    .optional()
    .map(|v| {
        v.unwrap_or_else(|| {
            json!({
                "id":id,"state":"failed","error":"此服务没有该任务，请核对服务地址，原件已保留"
            })
        })
    })
}

async fn poll(State(s): State<Shared>, Path(id): Path<String>) -> Reply {
    valid(&id)?;
    s.query(move |db| status(&db, &id)).await.map(Json)
}

async fn command(State(s): State<Shared>, Path((id, action)): Path<(String, String)>) -> Reply {
    valid(&id)?;
    let sql = match action.as_str() {
        "cancel" => {
            "INSERT INTO jobs(id,state,created) VALUES(?,'cancelled',unixepoch()) ON CONFLICT(id) DO UPDATE SET state='cancelled',source=NULL,meta=NULL,name=NULL,result=NULL,error=''"
        }
        "ack" => {
            "UPDATE jobs SET state='acknowledged',source=NULL,meta=NULL,name=NULL,result=NULL,error='' WHERE id=? AND state IN ('ready','acknowledged')"
        }
        "retry" => {
            "UPDATE jobs SET state=CASE WHEN state='failed' THEN 'queued' ELSE state END,
             error=CASE WHEN state='failed' THEN '' ELSE error END,
             attempts=CASE WHEN state='failed' THEN 0 ELSE attempts END,
             retry_at=CASE WHEN state='failed' THEN 0 ELSE retry_at END
             WHERE id=? AND state IN ('failed','queued','processing','ready','expired')"
        }
        _ => return Err(StatusCode::NOT_FOUND),
    };
    let reply = s
        .query(move |db| {
            if db.execute(sql, [&id])? == 0 {
                return Ok(None);
            }
            status(&db, &id).map(Some)
        })
        .await?
        .ok_or(StatusCode::CONFLICT)?;
    s.wake.notify_one();
    Ok(Json(reply))
}

async fn worker(s: Shared) {
    let mut maintenance = tokio::time::Instant::now();
    loop {
        if tokio::time::Instant::now() >= maintenance {
            if s.query(|db| queue::cleanup(&db)).await.is_err() {
                eprintln!("Knowledge queue maintenance failed");
            }
            maintenance = tokio::time::Instant::now() + Duration::from_secs(3600);
        }
        let job = s.query(queue::claim).await;
        let Ok(Some(job)) = job else {
            tokio::select! { _=s.wake.notified()=>{}, _=tokio::time::sleep(Duration::from_secs(5))=>{} }
            continue;
        };
        let key = job.id.clone();
        let controller = s.clone();
        let outcome = tokio::spawn(async move {
            let check_id = job.id.clone();
            let svc = controller.clone();
            controller
                .model
                .process(job, move || {
                    let check_id = check_id.clone();
                    let svc = svc.clone();
                    async move {
                        let active: bool = svc
                            .query(move |db| {
                                db.query_row(
                                    "SELECT state='processing' FROM jobs WHERE id=?",
                                    [check_id],
                                    |r| r.get(0),
                                )
                            })
                            .await
                            .map_err(|_| Failure::Transient("无法确认任务状态"))?;
                        if !active {
                            return Err(Failure::Permanent("任务已取消"));
                        }
                        Ok(())
                    }
                })
                .await
        })
        .await
        .unwrap_or(Err(Failure::Permanent("解析异常，请核对原件")));
        let outcome = outcome.map(|v| v.to_string());
        loop {
            let id = key.clone();
            let result = outcome.clone();
            if s.query(move |db| queue::finish(&db, &id, result))
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}
