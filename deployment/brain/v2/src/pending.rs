//! Reconcile lost synthetic receipts. All retries remain inside the replay reply.
use crate::{Intent, session::Result};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending(
        id TEXT PRIMARY KEY, bot TEXT NOT NULL, lease TEXT NOT NULL, generation TEXT NOT NULL,
        candidate TEXT NOT NULL, packet TEXT NOT NULL, at REAL NOT NULL, expires REAL NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 1, proposed INTEGER NOT NULL DEFAULT 1
    ) STRICT",
    )?;
    Ok(())
}
pub fn enqueue(
    db: &Connection,
    intent: &Intent,
    at: f64,
    remaining: u64,
) -> Result<Option<&'static str>> {
    let bot = intent.bot_id.to_string();
    let generation = intent.objective_generation.to_string();
    // Same active limit as a ten-bot awake pilot.
    if db.query_row("SELECT COUNT(*) FROM pending", [], |r| r.get::<_, u32>(0))? >= 40 {
        return Ok(Some("pending_limit"));
    }
    if db.query_row("SELECT EXISTS(SELECT 1 FROM pending WHERE bot=? AND lease=? AND generation=? AND candidate=?)",
        params![bot,intent.lease,generation,intent.candidate_id],|r|r.get::<_,bool>(0))? {
        return Ok(Some("already_pending"));
    }
    db.execute("INSERT INTO pending(id,bot,lease,generation,candidate,packet,at,expires) VALUES(?,?,?,?,?,?,?,?)",
        params![intent.action_id,bot,intent.lease,generation,intent.candidate_id,serde_json::to_string(intent)?,at,at+remaining as f64/1000.])?;
    Ok(None)
}

pub fn receipt(db: &Connection, id: &str, at: f64, terminal: bool) -> Result<()> {
    if terminal {
        db.execute("DELETE FROM pending WHERE id=?", [id])?;
    } else {
        db.execute(
            "UPDATE pending SET proposed=0, at=? WHERE id=?",
            params![at, id],
        )?;
    }
    Ok(())
}

pub fn tick(db: &Connection, at: f64, world: Option<String>) -> Result<Value> {
    let mut stmt = db.prepare(
        "SELECT id, bot, packet, proposed AND attempts<3 AND ?<expires FROM pending
        WHERE ?-at >= CASE WHEN proposed THEN 0.5 ELSE 5 END ORDER BY rowid DESC",
    )?;
    let due = stmt
        .query_map([at, at], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut retry = Vec::<Value>::new();
    for (id, bot, packet, resend) in due {
        retry.push(if resend {
            serde_json::from_str(&packet)?
        } else {
            json!({"version":1,"type":"query","world":world,"action_id":id,"bot_id":bot.parse::<u64>()?})
        });
        db.execute(
            "UPDATE pending SET at=?, proposed=?, attempts=attempts+? WHERE id=?",
            params![at, resend, resend, id],
        )?;
    }
    let heartbeat = world.map(|world| json!({"version":1,"type":"heartbeat","world":world}));
    Ok(json!({"heartbeat":heartbeat,"retry":retry}))
}
