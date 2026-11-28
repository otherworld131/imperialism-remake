use domain::types::TurnNumber;
use frontend_api::{turn, turn_session};
use serde_json::Value;

fn observer_at(year: u32, quarter: u32) -> domain::game_state::GameState {
    let mut game =
        frontend_api::setup::new_observer_game("final_council_boundary", 2, 40, 30, 7, 16, "", "");
    game.turn = TurnNumber::from_year_quarter(year, quarter);
    game
}

fn council_headlines(report: &Value) -> usize {
    report["headlines"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|headline| {
            let text = headline["text"].as_str().unwrap();
            headline["category"] == "Politics"
                && (text.contains("wins the Council of Governors")
                    || text.starts_with("Council of Governors: No nation"))
        })
        .count()
}

#[test]
fn headless_cap_does_not_resolve_or_win_the_final_election() {
    let mut game = observer_at(1914, 4);
    let capped = turn::process_turns(&mut game, 1);
    let reports = capped["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["year"], 1914);
    assert_eq!(reports[0]["quarter"], 4);
    assert_eq!(council_headlines(&reports[0]), 0);
    assert_eq!(game.turn, TurnNumber::from_year_quarter(1915, 1));

    let resumed = turn::process_turns(&mut game, 3);
    let reports = resumed["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 1, "1915 Q1 must resolve exactly once");
    assert_eq!(reports[0]["year"], 1915);
    assert_eq!(reports[0]["quarter"], 1);
    assert_eq!(council_headlines(&reports[0]), 1);
    assert_eq!(resumed["stopped_early"], true);
    assert_eq!(game.turn, TurnNumber::from_year_quarter(1915, 2));
    assert!(game.is_game_over());
    assert_eq!(
        turn::process_turns(&mut game, 1)["reports"],
        serde_json::json!([])
    );
}

#[test]
fn native_gui_session_resolves_final_vote_then_rejects_a_new_turn() {
    let seed = "council-smoke-test";
    let mut session = frontend_api::setup::new_final_council_smoke_observer(seed);
    assert!(session.observer_mode());
    assert_eq!(session.map_key(), seed);
    assert_eq!(session.game().turn, TurnNumber::from_year_quarter(1915, 1));

    turn_session::begin_turn(&mut session).unwrap();
    let final_report = turn_session::finish_turn(&mut session).unwrap();
    assert_eq!(final_report["report"]["year"], 1915);
    assert_eq!(final_report["report"]["quarter"], 1);
    assert_eq!(council_headlines(&final_report["report"]), 1);
    assert_eq!(session.game().turn, TurnNumber::from_year_quarter(1915, 2));
    assert!(turn_session::begin_turn(&mut session).is_err());
    assert!(session.pending_turn().is_none());
}
