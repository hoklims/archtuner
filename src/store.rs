//! Journal transactionnel. Aucun état de session implicite du transport MCP.
use crate::{J, R, hash, now};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use std::path::Path;
pub struct Store(pub Connection);
fn db<T>(r: rusqlite::Result<T>) -> R<T> {
    r.map_err(|e| format!("STORE_ERROR: {e}"))
}
impl Store {
    pub fn open(path: &Path) -> R<Self> {
        let conn = db(Connection::open(path.join("architecture.sqlite3")))?;
        db(conn.busy_timeout(std::time::Duration::from_secs(8)))?;
        Ok(Self(conn))
    }
    pub fn initialize(&self, project: &str, root: &Path) -> R<()> {
        db(self.0.execute_batch("PRAGMA journal_mode=WAL;
 CREATE TABLE IF NOT EXISTS objects (kind TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY(kind,id));
 CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, body TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS queue(id TEXT PRIMARY KEY, actor TEXT, host TEXT, body TEXT, status TEXT, owner TEXT, deadline INTEGER);
 CREATE INDEX IF NOT EXISTS work_by_host ON queue(host,actor,status,deadline);"))?;
        self.atomic(|| {
            let key = json!({"project":project,"root":hash("root",&root),"format":1});
            if let Some(old) = self.get("meta", "project")? {
                if old != key {
                    return Err("STATE_PROJECT_MISMATCH".into());
                }
            } else {
                self.put("meta", "project", &key)?
            }
            Ok(())
        })
    }
    pub fn atomic<T>(&self, op: impl FnOnce() -> R<T>) -> R<T> {
        db(self.0.execute_batch("BEGIN IMMEDIATE"))?;
        let res = op();
        if res.is_ok() {
            db(self.0.execute_batch("COMMIT"))?
        } else {
            db(self.0.execute_batch("ROLLBACK"))?
        }
        res
    }
    pub fn get(&self, kind: &str, key: &str) -> R<Option<J>> {
        let val: Option<String> = db(self
            .0
            .query_row(
                "SELECT data FROM objects WHERE kind=? AND id=?",
                params![kind, key],
                |r| r.get(0),
            )
            .optional())?;
        val.map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
            .transpose()
    }
    pub fn require(&self, kind: &str, id: &str) -> R<J> {
        self.get(kind, id)?
            .ok_or_else(|| format!("NOT_FOUND: {kind}"))
    }
    pub fn put(&self, kind: &str, key: &str, v: &J) -> R<()> {
        db(self.0.execute("INSERT INTO objects VALUES(?,?,?) ON CONFLICT(kind,id) DO UPDATE SET data=excluded.data",params![kind,key,v.to_string()]))?;
        Ok(())
    }
    pub fn seq(&self) -> R<u64> {
        db(self
            .0
            .query_row("SELECT COALESCE(MAX(seq),0) FROM events", [], |row| {
                row.get::<_, i64>(0)
            }))
        .map(|x| x as u64)
    }
    pub fn event(
        &self,
        key: &str,
        kind: &str,
        sid: &J,
        pid: &J,
        zone: &str,
        reason: &str,
    ) -> R<()> {
        let id = hash("ev", &json!([key, kind, sid, pid, zone]));
        if self.get("event", &id)?.is_some() {
            return Ok(());
        }
        let body = json!({"event_id":id,"kind":kind,"snapshot_id":sid,"plan_id":pid,"zone":zone,"reason":reason});
        db(self.0.execute(
            "INSERT INTO events(id,body) VALUES(?,?)",
            params![id, body.to_string()],
        ))?;
        self.put("event", &id, &body)
    }
    pub fn events(&self, after: u64, limit: u64) -> R<J> {
        if !(1..=100).contains(&limit) {
            return Err("INVALID_LIMIT".into());
        }
        let mut s = db(self
            .0
            .prepare("SELECT seq,body FROM events WHERE seq>? ORDER BY seq LIMIT ?"))?;
        let mut rows = db(s.query(params![
            i64::try_from(after).map_err(|_| "CURSOR_RANGE")?,
            (limit + 1) as i64
        ]))?;
        let mut list = vec![];
        let mut next = after;
        let mut more = false;
        while let Some(row) = db(rows.next())? {
            if list.len() as u64 == limit {
                more = true;
                break;
            }
            next = db(row.get::<_, i64>(0))? as u64;
            let content: String = db(row.get(1))?;
            let mut v: J = serde_json::from_str(&content).map_err(|e| e.to_string())?;
            v["seq"] = json!(next);
            list.push(v);
        }
        Ok(json!({"events":list,"next":next,"has_more":more}))
    }
    pub fn enqueue(&self, id: &str, actor: &str, host: &str, payload: &J) -> R<()> {
        db(self.0.execute(
            "INSERT INTO queue VALUES(?,?,?,?,'queued','',0)",
            params![id, actor, host, payload.to_string()],
        ))?;
        self.put(
            "job",
            id,
            &json!({"job_id":id,"state":"queued","artifact_uri":null,"error":null}),
        )
    }
    pub fn next(&self, actor: &str, host: &str, owner: &str) -> R<Option<(String, J)>> {
        let row:Option<(String,String)>=db(self.0.query_row("SELECT id,body FROM queue WHERE actor=? AND host=? AND (status='queued' OR (status='running' AND deadline<=?)) ORDER BY rowid LIMIT 1",params![actor,host,now() as i64],|r|Ok((r.get(0)?,r.get(1)?))).optional())?;
        let Some((id, s)) = row else { return Ok(None) };
        let payload: J = serde_json::from_str(&s).map_err(|e| e.to_string())?;
        self.atomic(||{
 if payload["name"]=="arch_verify"{
 let stale:Option<String>=db(self.0.query_row("SELECT owner FROM queue WHERE id=? AND status='running' AND deadline<=?",params![id,now() as i64],|r|r.get(0)).optional())?;
 if let Some(worker)=stale{
 self.finish(&id,&worker,Err(json!({"code":"INTERRUPTED_VERIFICATION","retryable":false,"message":"Vérification expirée. Rapprocher les preuves avant une nouvelle demande."})))?;
 return Ok(None)
 }
 }
 if db(self.0.execute("UPDATE queue SET owner=?,status='running',deadline=? WHERE id=? AND (status='queued' OR (status='running' AND deadline<=?))",params![owner,now() as i64+600,id,now() as i64]))?==0{return Ok(None)}
 self.put("job",&id,&json!({"job_id":id,"state":"running","artifact_uri":null,"error":null}))?;
 Ok(Some((id,payload)))})
    }
    pub fn finish(&self, id: &str, owner: &str, res: Result<&str, J>) -> R<()> {
        let mut status = json!({"job_id":id,"state":"done","artifact_uri":null,"error":null});
        match res {
            Ok(uri) => status["artifact_uri"] = json!(uri),
            Err(err) => {
                status["state"] = json!("failed");
                status["error"] = err
            }
        }
        if db(self.0.execute(
            "DELETE FROM queue WHERE id=? AND owner=?",
            params![id, owner],
        ))? != 1
        {
            return Err("STALE_WORKER".into());
        }
        self.put("job", id, &status)
    }
    pub fn read(&self, uri: &str) -> R<J> {
        let path = uri.strip_prefix("arch://local/").ok_or("INVALID_URI")?;
        let (kind, artifact) = if path == "signals" {
            let n = self.seq()?;
            (
                "signals",
                json!({"latest_seq":n,"oldest_seq":if n==0{0}else{1}}),
            )
        } else {
            let (k, id) = path.split_once('/').ok_or("INVALID_URI")?;
            if !matches!(k, "snapshot" | "verification" | "search") || !crate::model::ident(id) {
                return Err("INVALID_URI".into());
            }
            (k, self.require(k, id)?)
        };
        Ok(json!({"kind":kind,"artifact":artifact}))
    }
}
