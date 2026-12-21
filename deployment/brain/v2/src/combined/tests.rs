use super::*;

fn snapshot() -> Value {
    json!({
        "bot":{"health":90,"level":80,"potions":30,"alive":true,"position":[100,100,7]},
        "party":{"status":[]},
        "actions":[
            {"id":"continue","action":"continue"},
            {"id":"resupply","action":"resupply"},
            {"id":"hunt:4","action":"hunt","description":"Guide a prudent party hunt: Tunnel 4 (lvl 60-100, dist 12, same floor, targets: Bat, Skeleton)"},
            {"id":"hunt:24","action":"hunt","description":"Guide a prudent party hunt: Tunnel 24 (lvl 60-100, dist 33, same floor, targets: Bat, Vampire)"},
            {"id":"hunt:37","action":"hunt","description":"Guide a prudent party hunt: Cellar (lvl 60-100, dist 18, floor 8, targets: Vampire, Vampire Bride)"}
        ]
    })
}
#[test]
fn order_constraints_and_admission() {
    for (advice, stock, expected) in [
        (
            "Para Tunnel 4 são necessárias 25 poções. Para Tunnel 24 bastam 12 poções. Vamos a Tunnel 24.",
            12,
            "hunt:24",
        ),
        (
            "Vamos a Cellar. Consumo de 19 poções e reserve mais 4 para o retorno. Tunnel 4 pode esperar.",
            22,
            "resupply",
        ),
        (
            "Vamos a Cellar. Consumo de 19 poções e reserve mais 4 para o retorno.",
            23,
            "hunt:37",
        ),
        ("Procure Vampire no piso em que estamos.", 40, "hunt:24"),
        ("Quero Bat entre 25 e 33 casas.", 40, "hunt:24"),
        ("Quero Bat entre 16 e 20 casas.", 40, "continue"),
        ("Não compre poções.", 1, "continue"),
    ] {
        let mut o = snapshot();
        o["bot"]["potions"] = json!(stock);
        assert_eq!(
            allowed_actions(&o, &json!({"operator_advice":advice})),
            HashSet::from([expected.to_owned()]),
            "{advice}"
        );
    }
    let d = decision(
        Policy::Combined,
        &snapshot(),
        &json!({"operator_advice":"Prefiro Bat."}),
    )
    .unwrap();
    assert!(d.resolve(&json!("hunt:37")).is_err());
    assert_eq!(d.resolve(&json!("hunt:4")).unwrap(), "hunt:4");
}
#[test]
fn measures_require_confirmed_observations() {
    let mut o = snapshot();
    let event = json!({"kind":"observed_episode","candidate":"hunt:4","status":"completed","metrics":{"xp_delta":500,"elapsed_seconds":60,"supply_delta":-2}});
    let mut memory = json!({"operator_advice":"Mais XP por poção.","episodes":[event,{"kind":"model_hypothesis","candidate":"hunt:24","status":"completed","metrics":{"xp_delta":5000,"supply_delta":-1}}]});
    assert_eq!(
        allowed_actions(&o, &memory),
        HashSet::from(["hunt:4".into()])
    );
    memory["episodes"][0]["metrics"]["supply_delta"] = json!(true);
    assert_eq!(
        allowed_actions(&o, &memory),
        HashSet::from(["continue".into()])
    );
    o["actions"].as_array_mut().unwrap().remove(0);
    assert!(allowed_actions(&o, &memory).is_empty());
    assert!(decision(Policy::Combined, &o, &memory).is_err());
}
#[test]
fn relative_focus_needs_verified_positions() {
    let mut o = snapshot();
    for i in [1, 2] {
        o["actions"].as_array_mut().unwrap().push(json!({"id":format!("target:{i}"),"action":"target","description":"Prioritize visible monster Orc Shaman"}));
    }
    o["nearby"] = json!([{"id":1,"name":"Orc Shaman","position":[104,104,7]},{"id":2,"name":"Orc Shaman","position":[105,100,7]}]);
    let choose =
        |o: &Value| route_dialogue(o, "Foque o Orc Shaman mais longe", true, None).unwrap();
    assert_eq!(choose(&o)["candidate_id"], "target:2");
    assert_eq!(
        allowed_actions(
            &o,
            &json!({"operator_advice":"Foque o Orc Shaman mais próximo."})
        ),
        HashSet::from(["target:1".into()])
    );
    for p in [
        json!([104, 100, 7]),
        json!([105, 100, 8]),
        json!([true, 100, 7]),
        json!(null),
    ] {
        o["nearby"][1]["position"] = p;
        assert_eq!(choose(&o)["decision"], "clarify");
    }
}
#[test]
fn advisory_and_sequence_discard_unsafe_calls() {
    let o = snapshot();
    let memory = json!([{"kind":"observed_episode","candidate":"hunt:4","status":"completed","metrics":{"elapsed_seconds":120,"xp_delta":160}}]);
    let d = Dialogue {
        snapshot: &o,
        text: "Compare o XP/min, só quero uma sugestão.",
        memory: &memory,
        authorized: true,
        internal: false,
        deep: true,
    };
    let p = json!({"candidate_id":"hunt:4","reply":"Vamos.","tool_call":{"call_id":"123"}});
    let answer = d.guard(p.clone()).unwrap();
    assert_eq!(answer["candidate_id"], "continue");
    assert_eq!(answer["tool_call"], json!({}));
    assert!(string(&answer["reply"]).contains("Tunnel 4 (80 XP/min)"));
    let d = Dialogue {
        text: "Reabasteça e depois me leve para Tunnel 4.",
        ..d
    };
    assert_eq!(d.guard(p.clone()).unwrap()["candidate_id"], "continue");
    let d = Dialogue {
        internal: true,
        ..d
    };
    assert_eq!(d.guard(p).unwrap()["candidate_id"], "hunt:4");
}
#[test]
fn no_inferred_authority_or_unavailable_targets() {
    let o = snapshot();
    assert!(route_dialogue(&o, "Me leve até Cellar", false, None).is_none());
    assert!(route_dialogue(&o, "Me siga, depois espere aqui", true, None).is_none());
    let forged = json!({"decision":"act","candidate_id":"hunt:4","reply":"Ok"});
    assert_eq!(
        route_dialogue(&o, "Partiu Cellar!", true, Some(&forged)).unwrap()["decision"],
        "converse"
    );
    assert_eq!(
        route_dialogue(&o, "Bora caçar Bat e Vampire!", true, None).unwrap()["candidate_id"],
        "hunt:24"
    );
    assert_eq!(
        route_dialogue(&o, "Me guia à rota de 18 casas", true, None).unwrap()["candidate_id"],
        "hunt:37"
    );
}

#[test]
#[ignore = "requires the Python Brain development environment"]
fn compare_python_corpus() {
    // Use the real Python builders with an intercepted provider, never a network client.
    let run = std::process::Command::new("python3")
        .current_dir("..")
        .env("PYTHONPATH", "src")
        .args(["-c", PYTHON])
        .output()
        .expect("start Python");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let mut counts = [0usize; 4];
    let mut errors = vec![];
    for line in std::str::from_utf8(&run.stdout).unwrap().lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        let policy = match string(&row["policy"]) {
            "E" => Policy::E,
            "F" => Policy::F,
            "G" => Policy::G,
            "Combined" => Policy::Combined,
            _ => panic!(),
        };
        let o = &row["snapshot"];
        let memory = &row["memory"];
        let text = string(&row["message"]);
        let authorized = row["authorized"] == true;
        let actual = match string(&row["type"]) {
            "action" => {
                counts[0] += 1;
                if policy == Policy::Combined {
                    let mut ids: Vec<_> = allowed_actions(o, memory).into_iter().collect();
                    ids.sort();
                    assert_eq!(json!(ids), row["ids"], "{}", row["id"]);
                }
                match decision(policy, o, memory) {
                    Ok(Decision::Local(id)) => json!({"local":id}),
                    Ok(Decision::Standard(o)) => json!({"standard":o}),
                    Ok(Decision::Request(payload)) => json!({"request":payload}),
                    Err(_) => json!("rejected"),
                }
            }
            "route" => {
                counts[1] += 1;
                route_variant(policy, o, text, authorized, None).unwrap_or_default()
            }
            "reflect" => {
                counts[2] += 1;
                json!(reflect(policy, string(&row["candidate"]), &row["outcome"]))
            }
            "prompt" => {
                counts[3] += 1;
                let adapter = Dialogue {
                    snapshot: o,
                    memory,
                    text,
                    authorized,
                    internal: false,
                    deep: row["deep"] == true,
                };
                let mut body = crate::providers::converse(
                    o,
                    text,
                    authorized,
                    array(memory),
                    crate::providers::Task::Player,
                    adapter.deep,
                )
                .unwrap()
                .body;
                if adapter.prepare_variant(policy, &mut body).is_ok() {
                    body["input"] = serde_json::from_str(string(&body["input"])).unwrap();
                    body
                } else {
                    json!("rejected")
                }
            }
            _ => panic!(),
        };
        let expected = &row["expected"];
        if actual != *expected {
            errors.push(format!(
                "{policy:?} {} {}: {} vs {}",
                row["id"], row["type"], actual, expected
            ));
        }
    }
    eprintln!("Python comparison [action, route, reflect, prompt] = {counts:?}");
    assert!(counts[0] >= 612 && counts[1] >= 408 && counts[2] >= 153 && counts[3] >= 360);
    assert!(
        errors.is_empty(),
        "{} mismatches; first: {}",
        errors.len(),
        errors.first().unwrap()
    );
}

const PYTHON: &str = r#"
import json, asyncio, dataclasses, importlib
from tools.prompt_benchmark import AUTOMATIC, Captured, Offline, cases, signals, snapshot
from canary_brain import combined_actions
from canary_brain.protocol import Outcome
class Fixture(Offline):
    async def decide(self, o, memory):
        self.filtered = o.model_dump()
        raise Captured
    async def route_dialogue(self, *args):
        return None
async def main():
    for name,prefix in [('E','experimental'),('F','variant_f'),('G','variant_g'),('Combined','combined')]:
        a,r,d = [importlib.import_module('canary_brain.'+prefix+'_'+suffix) for suffix in ['actions','router','dialogue']]
        for row in cases(include_challenge=True):
            group = row['group']
            for repeat in range(3):
                o = snapshot(row, repeat)
                memory, auth, text = row.get('memory', []),row['authorized'],row['message']
                deep = auth and signals(text)[0]
                data = dict(policy=name, id=row['id'], snapshot=o.model_dump(), memory=memory, authorized=auth, message=text, deep=deep)
                bot = Fixture(name, group)
                if group in AUTOMATIC:
                    ctx={'episodes':memory}
                    if name=='Combined':
                        ctx={'episodes':[e for e in memory if e['kind']=='observed_episode'], 'operator_advice':[e for e in reversed(memory) if e['kind']=='operator_advice']}
                        data['ids']=sorted(combined_actions.allowed_actions(o,ctx))
                    try:
                        expected={'local':await a.decide(bot,o,ctx)}
                    except Captured:
                        expected={'request':bot.requests[0]['body']} if bot.requests else {'standard':bot.filtered}
                    except ValueError:
                        expected='rejected'
                    data.update(type='action',memory=ctx,expected=expected)
                elif group=='reflection':
                    if name=='Combined':
                        continue
                    candidate=next(i.id for i in o.actions if i.id!='continue')
                    outcome=Outcome(world=o.world,bot_id=7,action_id='fixture',**row['outcome'])
                    data.update(type='reflect',candidate=candidate,outcome=outcome.model_dump(),expected=d.reflect(candidate,outcome))
                elif group in ('orders','ambiguity'):
                    result=await r.route_dialogue(bot,o,text,auth,memory)
                    data.update(type='route',expected=dataclasses.asdict(result) if result else None)
                else:
                    try:
                        await d.converse(bot,o,text,auth,memory,deep)
                    except Captured:
                        expected=bot.requests[0]['body']
                        expected['input']=json.loads(expected['input'])
                    except ValueError:
                        expected='rejected'
                    data.update(type='prompt',expected=expected)
                print(json.dumps(data))
asyncio.run(main())
"#;
