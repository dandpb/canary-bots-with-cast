use super::*;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

fn milestones(events: &[Value]) -> Vec<Value> {
    let mut result = Vec::new();
    let mut prior: Option<&Value> = None;
    for event in events {
        let data = &event["data"];
        match event["kind"].as_str() {
            Some("sample") => {
                if let Some(old) = prior {
                    for (field, title) in [
                        ("position", "Andar"),
                        ("xp", "XP"),
                        ("level", "Nível"),
                        ("potions", "Poções"),
                    ] {
                        let (a, b) = if field == "position" {
                            (&old[field][2], &data[field][2])
                        } else {
                            (&old[field], &data[field])
                        };
                        if (a.is_i64() || a.is_u64()) && (b.is_i64() || b.is_u64()) && a != b {
                            result.push(json!({"kind":"milestone","visual_ms":event["visual_ms"],"data":{"label":format!("{title} {a} → {b}")}}));
                        }
                    }
                }
                prior = Some(data);
            }
            kind => {
                if matches!(kind, Some("gap" | "segment")) {
                    prior = None;
                }
                result.push(event.clone());
            }
        }
    }
    result
}

fn stamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3600000,
        ms / 60000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn compact(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn line(kind: &str, data: &Value) -> Result<String> {
    let label = |fields: &[&str], fallback: &str| {
        fields
            .iter()
            .find_map(|&key| match &data[key] {
                Value::String(s) if !s.is_empty() => Some(s.clone()),
                Value::Number(n) if n.as_f64() != Some(0.0) => Some(n.to_string()),
                Value::Bool(true) => Some("True".to_owned()),
                _ => None,
            })
            .unwrap_or_else(|| fallback.to_owned())
    };
    let (heading, body) = match kind {
        "decision" if data["phase"] == "admission" => (
            "Decisão",
            format!(
                "{} · {}",
                label(&["status"], "unknown"),
                label(&["candidate"], "")
            ),
        ),
        "decision" => ("Decisão", label(&["selected", "candidate", "phase"], kind)),
        "proposal" => ("Proposta", label(&["candidate"], kind)),
        "intent" => ("Ação", label(&["action", "phase"], kind)),
        "outcome" => ("Servidor", label(&["status"], kind)),
        "reward" => ("Recompensa", label(&["reward"], kind)),
        "gap" => ("Lacuna", label(&["reason"], "lacuna de telemetria")),
        "segment" => ("Telemetria", "novo segmento de telemetria".to_string()),
        "milestone" => ("Observação", label(&["label"], kind)),
        _ => return Err("unknown timeline event".into()),
    };
    Ok(format!(
        "{heading} — {}",
        compact(&body).replace(['<', '>'], "")
    ))
}

#[derive(Default)]
struct Block {
    seen: HashSet<String>,
    lines: Vec<String>,
}

pub(super) fn build(
    events: &[Value],
    start: u64,
    end: u64,
    speed: f64,
) -> Result<(String, String, usize)> {
    let mut blocks = BTreeMap::<u64, Block>::new();
    let mut chapters = vec![(0, "Início".to_owned())];
    let duration = (end - start) as f64 / speed;
    let chapter_end = (duration.round_ties_even() as u64).max(1);
    for event in milestones(events) {
        let at = unsigned(&event["visual_ms"])?;
        if !(start..end).contains(&at) {
            continue;
        }
        let kind = event["kind"].as_str().ok_or("missing timeline kind")?;
        let data = &event["data"];
        let ms = (at - start) as f64 / speed;
        let block = blocks.entry(ms as u64 / 1000 * 1000).or_default();
        let caption = line(kind, data)?;
        if block.seen.insert(caption.clone()) && block.lines.len() < 3 {
            block.lines.push(caption);
        }
        let t = ms.round_ties_even() as u64;
        if t >= chapter_end || t < chapters.last().unwrap().0 + 1000 {
            continue;
        }
        let title = match kind {
            "decision" if data["phase"] == "selected" => format!(
                "Decisão — {}",
                data["selected"].as_str().unwrap_or_default()
            ),
            "outcome"
                if matches!(
                    data["status"].as_str(),
                    Some("completed" | "failed" | "rejected")
                ) =>
            {
                format!(
                    "Servidor — {}",
                    data["reason"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .or(data["status"].as_str())
                        .unwrap_or_default()
                )
            }
            "milestone" => data["label"].as_str().unwrap_or_default().to_owned(),
            _ => continue,
        };
        let mut escaped = String::new();
        for c in compact(&title).chars() {
            if matches!(c, '\\' | '=' | ';' | '#') {
                escaped.push('\\');
            }
            escaped.push(c);
        }
        chapters.push((t, escaped));
    }
    let mut srt = String::new();
    for (i, (at, block)) in blocks.into_iter().enumerate() {
        if at >= duration as u64 {
            continue;
        }
        if i > 0 {
            srt.push('\n');
        }
        writeln!(
            srt,
            "{}\n{} --> {}\n{}",
            i + 1,
            stamp(at),
            stamp((duration as u64).min(at + 1000)),
            block.lines.join("\n")
        )?;
        if block.seen.len() > 3 {
            writeln!(srt, "+{} eventos na timeline", block.seen.len() - 3)?;
        }
    }
    let mut meta = String::from(";FFMETADATA1\n");
    for (i, (at, title)) in chapters.iter().enumerate() {
        let until = chapters.get(i + 1).map_or(chapter_end, |pair| pair.0);
        writeln!(
            meta,
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={at}\nEND={until}\ntitle={title}"
        )?;
    }
    Ok((srt, meta, chapters.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observed_changes_respect_discontinuities() -> Result<()> {
        let sample = |at: u64, z: u8, xp: u32| json!({"kind":"sample","visual_ms":at,"data":{"position":[1,1,z],"xp":xp}});
        let events = [
            sample(0, 7, 500),
            sample(1500, 6, 510),
            json!({"kind":"gap","visual_ms":2000,"data":{"reason":"missing"}}),
            sample(2500, 5, 1000),
        ];
        let (srt, meta, count) = build(&events, 0, 3000, 1.)?;
        assert!(
            srt.contains("Andar 7 → 6") && srt.contains("XP 500 → 510") && srt.contains("missing")
        );
        assert!(!srt.contains("510 → 1000"));
        assert!(meta.contains("title=Andar 7 → 6"));
        assert_eq!(count, 2);
        Ok(())
    }

    #[test]
    fn grouping_escapes_text_and_deduplicates() -> Result<()> {
        let mut events = vec![
            json!({"visual_ms":100,"kind":"decision","data":{"phase":"admission","status":"vetoed","candidate":"<retreat>"}}),
        ];
        for v in ["A", "B", "C", "C"] {
            events.push(json!({"visual_ms":150,"kind":"intent","data":{"action":v}}));
        }
        events.push(json!({"visual_ms":2450,"kind":"decision","data":{"phase":"selected","selected":"a=b#c;\\d"}}));
        let (srt, meta, count) = build(&events, 0, 4000, 2.)?;
        assert!(srt.contains("vetoed · retreat") && srt.contains("+1 eventos na timeline"));
        assert_eq!(count, 2);
        assert!(meta.contains(r"a\=b\#c\;\\d"));
        Ok(())
    }
}
