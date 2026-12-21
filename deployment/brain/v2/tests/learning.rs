use brain_v2::learning::{Draw, Policy, episode_reward};
use std::collections::HashMap;

#[test]
fn confirmed_experience_changes_choices_but_proposals_do_not() {
    let mut policy = Policy::default();
    let options = ["hunt:a", "hunt:b"];
    let draw = Draw {
        explore: 0.6,
        pick: 0.9,
    };
    for _ in 0..8 {
        policy.learn("hunt:a", 0.9, 1.).unwrap();
        policy.learn("hunt:b", 0.1, 1.).unwrap();
    }
    for _ in 0..4 {
        let s = policy
            .choose(&options, Some("hunt:b"), 0.15, 1000., draw)
            .unwrap();
        assert_eq!(s.candidate_id, "hunt:a");
        assert!((s.probability - 0.925).abs() < 1e-12);
    }
    policy.recent.confirm("hunt:a", 1000.).unwrap();
    let s = policy.choose(&options, None, 0.15, 1119., draw).unwrap();
    assert_eq!(s.candidate_id, "hunt:b");
    assert_eq!(s.probability, 1.);
    assert_eq!(
        policy
            .choose(&options, None, 0.15, 1120., draw)
            .unwrap()
            .candidate_id,
        "hunt:a"
    );
}

#[test]
fn combat_requires_real_yield_and_respects_terminal_status() {
    let mut m = HashMap::from([
        ("elapsed_seconds".to_owned(), 60.),
        ("progress".to_owned(), 1.),
    ]);
    assert_eq!(episode_reward("completed", &m, "hunt:1"), None);
    m.insert("defeats_delta".into(), 1.);
    assert!((episode_reward("completed", &m, "hunt:1").unwrap() - 0.95).abs() < 1e-12);
    m.insert("deaths".into(), 1.);
    assert_eq!(episode_reward("completed", &m, "hunt:1"), Some(0.));
    assert_eq!(episode_reward("cancelled", &m, "hunt:1"), None);
}
