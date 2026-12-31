use super::*;

fn window() -> Window {
    Window::new(1000, 3600).unwrap()
}

#[test]
fn fixed_deadline_and_gap_resume() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = window();
    assert_eq!(w.slot(999), None);
    assert_eq!(w.slot(1059), Some(1000));
    assert_eq!(w.slot(4600), None);
    assert_eq!(w.slot(4612), Some(4600));
    assert_eq!(w.slot(4700), None);
    let mut run = Run::open(dir.path(), w, false)?;
    assert!(Run::open(dir.path(), w, false).is_err());
    let mut first = sample(1000, true);
    first["snapshot"] = json!({});
    run.save(1000, first, None)?;
    drop(run);
    assert!(Run::open(dir.path(), w, true).is_err());
    assert!(Run::open(dir.path(), Window::new(1000, 3599)?, false).is_err());
    let mut run = Run::open(dir.path(), w, false)?;
    assert_eq!(run.due(1000)?, None);
    assert_eq!(run.due(1060)?, Some(false));
    assert_eq!(run.due(1120)?, Some(true));
    assert!(run.save(1000, sample(1010, true), None).is_err());
    assert!(!run.save(
        1120,
        sample(1120, true),
        Some((Path::new("missing.db"), Path::new("missing.db")))
    )?);
    assert_eq!(run.due(1180)?, Some(true));
    assert_eq!(
        run.db
            .query_row("SELECT count(*) FROM samples", [], |r| r.get::<_, i64>(0))?,
        2
    );
    Ok(())
}
#[test]
fn existing_directory_and_deployment_changes_fail_closed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("metrics.db"), "other collector")?;
    assert!(Run::open(dir.path(), window(), false).is_err());
    assert_eq!(
        fs::read_to_string(dir.path().join("metrics.db"))?,
        "other collector"
    );
    for field in ["image", "boot", "id", "restarts", "revision"] {
        let mut row = sample(1000, true);
        row["saved"] = json!({"xp":43});
        row["services"] = json!({"brain":{"boot":"before"}});
        let mut after = row["services"].clone();
        assert!(sources::stable(&mut row, &after));
        after["brain"][field] = json!("other");
        assert!(!sources::stable(&mut row, &after));
        assert!(row.get("saved").is_none());
        assert!(row["errors"]["services"].is_string());
    }
    Ok(())
}

#[test]
fn resampling_settles_once_and_retains_handover_and_rotated_rows() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("closed.db");
    let mut run = Run::open(&dir.path().join("run"), window(), false)?;
    Connection::open(&path)?.execute_batch(
        r#"
 CREATE TABLE records(kind,key,data);
 CREATE TABLE requests(id,created,endpoint,month,reserved,spent);
 CREATE TABLE brain_monthly(month,spent,reserved);
 INSERT INTO records VALUES ('status','65001','{"last_observation":999}'),
 ('episode','carry','{"bot":65001,"started":900,"candidate":"go"}'),
 ('episode','old','{"bot":65001,"started":900,"terminal":true}'),
 ('episode','end','{"bot":65001,"started":4600}'),
 ('episode','other','{"bot":7,"started":1002}'),
 ('policy','65001:x','{"actions":{"go":{"count":1,"mean":2,"updated":999}}}');
 INSERT INTO requests VALUES ('a',1000,'x','m',5,NULL),('b',999,'x','m',4,2),('c',4600,'x','m',4,1);
 INSERT INTO brain_monthly VALUES ('m',3,5);"#,
    )?;
    let bytes = fs::read(&path)?;
    run.save(1000, sample(1001, true), Some((&path, &path)))?;
    assert_eq!(bytes, fs::read(&path)?);
    let summary = |run: &Run| -> Result<Value> {
        let raw: String = run.db.query_row(
            "select data from samples order by slot desc limit 1",
            [],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str::<Value>(&raw)?["snapshot"].clone())
    };
    assert_eq!(summary(&run)?["pending"], 1);
    assert_eq!(summary(&run)?["ledger_ok"], true);
    Connection::open(&path)?.execute_batch(r#"
 UPDATE requests SET spent=3 WHERE id='a';
 UPDATE records SET data=json_set(data,'$.terminal',json('true')) WHERE key='carry';
 INSERT INTO records VALUES ('request','a','{"error":"timeout","elapsed_ms":14,"usage":{"input_tokens":6}}');
 INSERT INTO records VALUES ('episode','late','{"bot":65001,"started":999}');
 "#)?;
    for slot in [1180, 1360] {
        assert!(run.save(slot, sample(slot, true), Some((&path, &path)))?);
    }
    assert_eq!(summary(&run)?["spent"], 3);
    assert_eq!(summary(&run)?["ledger_ok"], false);
    assert_eq!(
        run.db
            .query_row("select count(*)=1 and min(done)=1 from episodes", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    assert_eq!(
        run.db.query_row(
            "select count(*)=1 and sum(spent)=3 and sum(tin)=6 and sum(timed)=1 from calls",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    Connection::open(&path)?
        .execute_batch("DELETE FROM requests;DELETE FROM records WHERE kind='episode'")?;
    run.save(1540, sample(1540, true), Some((&path, &path)))?;
    assert_eq!(summary(&run)?["matches"], false);
    assert_eq!(
        run.db
            .query_row("select count(*) from episodes", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Connection::open(&path)?.execute_batch("INSERT INTO requests VALUES ('d',1500,'x','m',7,6); INSERT INTO records VALUES ('episode','broken','{');")?;
    assert!(!run.save(1720, sample(1720, true), Some((&path, &path)))?);
    assert_eq!(
        run.db
            .query_row("select count(*) from calls", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn separate_ledger_supplies_calls_while_state_supplies_gameplay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("state.sqlite3");
    let ledger = dir.path().join("ledger.sqlite3");
    let mut run = Run::open(&dir.path().join("run"), window(), false)?;
    for db in [&state, &ledger] {
        Connection::open(db)?.execute_batch(
            "CREATE TABLE records(kind,key,data);
             CREATE TABLE requests(id,created,endpoint,month,reserved,spent);
             CREATE TABLE brain_monthly(month,spent,reserved);",
        )?;
    }
    Connection::open(&state)?.execute_batch(
        r#"
        INSERT INTO records VALUES ('status','65001','{"last_observation":995}'),
          ('episode','game','{"bot":65001,"started":1002,"candidate":"hunt:12"}'),
          ('policy','65001:home','{"actions":{"hunt:12":{"count":2,"mean":0.8,"updated":1002}}}');
        INSERT INTO requests VALUES ('wrong',1001,'x','m',120,110);
        INSERT INTO brain_monthly VALUES ('m',110,0);"#,
    )?;
    Connection::open(&ledger)?.execute_batch(r#"
        INSERT INTO records VALUES ('request','paid','{"elapsed_ms":22,"usage":{"input_tokens":6}}');
        INSERT INTO requests VALUES ('paid',1001,'x','m',10,7),('pending',1002,'x','m',8,NULL);
        INSERT INTO brain_monthly VALUES ('m',7,8);"#)?;
    let state_before = fs::read(&state)?;
    let ledger_before = fs::read(&ledger)?;
    let broken = dir.path().join("broken.db");
    assert!(!run.save(1000, sample(1000, true), Some((&state, &broken)))?);
    fs::write(&broken, b"not sqlite")?;
    assert!(!run.save(1060, sample(1060, true), Some((&state, &broken)))?);
    assert_eq!(
        run.db
            .query_row("SELECT count(*) FROM calls", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert!(run.save(1360, sample(1360, true), Some((&state, &ledger)))?);
    assert_eq!(fs::read(&state)?, state_before);
    assert_eq!(fs::read(&ledger)?, ledger_before);
    let raw: String = run
        .db
        .query_row("SELECT data FROM samples WHERE slot=1360", [], |r| r.get(0))?;
    let data = &serde_json::from_str::<Value>(&raw)?["snapshot"];
    assert_eq!(data["spent"], 7);
    assert_eq!(data["pending"], 1);
    assert_eq!(data["old_pending"], 1);
    assert_eq!(data["monthly"], json!([["m", 7, 8]]));
    assert_eq!(data["matches"], true);
    assert_eq!(data["ledger_ok"], true);
    assert_eq!(data["age"], 365.);
    assert!(run.db.query_row(
        "SELECT count(*)=2 AND sum(tin)=6 AND sum(ms)=22 FROM calls",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    assert!(
        run.db
            .query_row("SELECT count(*)=1 FROM episodes WHERE id='game'", [], |r| r
                .get::<_, bool>(0))?
    );
    assert!(run.db.query_row(
        "SELECT count(*)=1 FROM policies WHERE ctx='home'",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    Ok(())
}
