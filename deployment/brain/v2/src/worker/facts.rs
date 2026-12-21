//! Observed episode summaries for dialogue. Keep the Python intent router's
//! wording and precedence so incomplete actions never imply a confirmed result.
use super::text;
use serde_json::Value;

fn metric(value: &Value) -> Option<String> {
    let number = value.as_number()?;
    if number.is_f64() {
        // Python's round uses ties to even and has no negative integer zero.
        let rounded = number.as_f64()?.round_ties_even();
        return Some(format!("{:.0}", rounded + 0.0));
    }
    Some(number.to_string())
}

fn supply_balance(metrics: &Value) -> Option<String> {
    let delta = metric(&metrics["supply_delta"])?;
    Some(if delta.starts_with('-') {
        delta
    } else {
        format!("+{delta}")
    })
}

fn confirmed(value: &Value) -> bool {
    value == true || value.as_f64() == Some(1.0)
}

pub(super) fn summary(episode: &Value) -> String {
    let candidate = text(&episode["candidate"]);
    let status = text(&episode["status"]);
    let reason = text(&episode["reason"]);
    let metrics = &episode["metrics"];

    if matches!(status, "accepted" | "running") {
        return format!(
            "{candidate}: aceito pelo servidor ({status}); ainda em andamento, sem conclusão confirmada."
        );
    }
    match reason {
        "temple_reached" if candidate == "retreat" && status == "completed" => {
            if !confirmed(&metrics["retreat_arrived"]) {
                return "Recuo sem posição final confirmada.".into();
            }
            let zone = if confirmed(&metrics["retreat_protected"]) {
                " em zona de proteção"
            } else {
                ""
            };
            format!("Recuo com chegada confirmada perto do templo{zone}.")
        }
        "supplies_bought" | "supplies_bought_and_party_rejoined" => {
            let mode = if reason == "supplies_bought" {
                "em modo solo, sem retorno de party registrado"
            } else {
                "com retorno à party"
            };
            let balance = supply_balance(metrics)
                .map(|delta| format!(" (saldo de poções: {delta})"))
                .unwrap_or_default();
            format!("{candidate}: compra concluída {mode}{balance}.")
        }
        "return_route_unavailable" => {
            let partial = supply_balance(metrics)
                .filter(|delta| delta != "+0")
                .map(|delta| format!(" Saldo de poções observado: {delta}."))
                .unwrap_or_default();
            format!("{candidate}: {status} ({reason}); o retorno não foi concluído.{partial}")
        }
        "purchase_incomplete_or_insufficient_funds" => {
            format!("{candidate}: falhou ({reason}); compra incompleta ou saldo insuficiente.")
        }
        _ => {
            let mut result = format!("{candidate}: {status}");
            if !reason.is_empty() {
                result.push_str(&format!(" ({reason})"));
            }
            if reason == "hunt_progress" || candidate.starts_with("hunt:") {
                let mut parts = Vec::new();
                if let Some(count) = metric(&metrics["defeats_delta"]) {
                    parts.push(format!("{count} derrotas"));
                }
                if let Some(xp) = metric(&metrics["xp_delta"]) {
                    parts.push(format!("{xp} XP"));
                }
                if !parts.is_empty() {
                    result.push_str(" com ");
                    result.push_str(&parts.join(" e "));
                }
                result.push_str(", sem inventar loot");
            }
            result.push('.');
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn receipt_precedes_reason_and_protection_requires_arrival() {
        let mut episode = json!({"candidate":"retreat","status":"running","reason":"temple_reached","metrics":{"retreat_protected":1}});
        assert_eq!(
            summary(&episode),
            "retreat: aceito pelo servidor (running); ainda em andamento, sem conclusão confirmada."
        );
        episode["status"] = json!("failed");
        assert_eq!(summary(&episode), "retreat: failed (temple_reached).");
        episode["status"] = json!("completed");
        assert_eq!(summary(&episode), "Recuo sem posição final confirmada.");
        episode["metrics"]["retreat_arrived"] = json!(1.0);
        assert_eq!(
            summary(&episode),
            "Recuo com chegada confirmada perto do templo em zona de proteção."
        );
        episode["metrics"]["retreat_protected"] = json!(0);
        assert_eq!(
            summary(&episode),
            "Recuo com chegada confirmada perto do templo."
        );
    }

    #[test]
    fn purchases_distinguish_the_party_and_report_only_observed_changes() {
        let mut episode = json!({"candidate":"resupply","status":"completed","reason":"supplies_bought","metrics":{"supply_delta":17}});
        assert_eq!(
            summary(&episode),
            "resupply: compra concluída em modo solo, sem retorno de party registrado (saldo de poções: +17)."
        );
        episode["reason"] = json!("supplies_bought_and_party_rejoined");
        episode["metrics"]["supply_delta"] = json!(-0.5);
        assert_eq!(
            summary(&episode),
            "resupply: compra concluída com retorno à party (saldo de poções: +0)."
        );
        episode["status"] = json!("failed");
        episode["reason"] = json!("return_route_unavailable");
        assert_eq!(
            summary(&episode),
            "resupply: failed (return_route_unavailable); o retorno não foi concluído."
        );
        episode["metrics"]["supply_delta"] = json!(-3);
        assert_eq!(
            summary(&episode),
            "resupply: failed (return_route_unavailable); o retorno não foi concluído. Saldo de poções observado: -3."
        );
        episode["reason"] = json!("purchase_incomplete_or_insufficient_funds");
        assert_eq!(
            summary(&episode),
            "resupply: falhou (purchase_incomplete_or_insufficient_funds); compra incompleta ou saldo insuficiente."
        );
    }

    #[test]
    fn hunt_counts_are_numeric_and_round_to_even() {
        let mut episode = json!({"candidate":"hunt:7","status":"completed","metrics":{"defeats_delta":true,"xp_delta":"99"}});
        assert_eq!(summary(&episode), "hunt:7: completed, sem inventar loot.");
        episode["candidate"] = json!("continue");
        assert_eq!(summary(&episode), "continue: completed.");
        episode["reason"] = json!("hunt_progress");
        episode["metrics"] = json!({"defeats_delta":2.5,"xp_delta":3.5});
        assert_eq!(
            summary(&episode),
            "continue: completed (hunt_progress) com 2 derrotas e 4 XP, sem inventar loot."
        );
    }
}
