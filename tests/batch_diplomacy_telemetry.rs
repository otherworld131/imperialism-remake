#[path = "../src/batch/diplomacy_telemetry.rs"]
mod diplomacy_telemetry;

use diplomacy_telemetry::Opening;
use domain::diplomacy::relations::DiplomaticProposal;
use domain::events::{
    DomainEvent, HistoryEvent, IncorporationReason, TreatyAccepted, TreatyRejected, TreatyType,
};
use domain::game_state::new_observer_game;
use domain::turn::{CouncilVoteResult, TurnReport};
use domain::types::{Difficulty, NationId, TurnNumber};
use serde_json::json;

#[test]
fn diplomacy_transitions_keep_evidence_and_net_changes_separate() {
    let mut game = new_observer_game("diplomacy_telemetry", Difficulty::Normal);
    let [a, b, c, d] = [750, 751, 752, 753].map(NationId);
    let turn = TurnNumber(20);
    let proposal = |from, to, proposal_type| DiplomaticProposal {
        from,
        to,
        proposal_type,
        turn_proposed: turn,
        attacker: None,
        cascade_remaining: None,
    };
    let diplomacy = &mut game.world.diplomacy;
    let rel = diplomacy.ensure_relation(b, a);
    rel.score = 10;
    rel.active_treaties.push(TreatyType::Alliance);
    diplomacy.ensure_relation(c, d).at_war = true;
    diplomacy
        .pending_proposals
        .push(proposal(a, c, TreatyType::NonAggressionPact));
    game.archive.history.push((
        turn,
        HistoryEvent::AllianceFormed {
            signer: a,
            partner: b,
        },
    ));
    let opening = Opening::capture(&game);

    let diplomacy = &mut game.world.diplomacy;
    diplomacy.pending_proposals.clear();
    diplomacy
        .pending_proposals
        .push(proposal(d, a, TreatyType::Alliance));
    let rel = diplomacy.ensure_relation(a, b);
    rel.score = -20;
    rel.at_war = true;
    rel.active_treaties.clear();
    diplomacy.ensure_relation(d, c).at_war = false;
    diplomacy
        .ensure_relation(b, c)
        .active_treaties
        .push(TreatyType::NonAggressionPact);
    game.archive.history.extend([
        (
            turn,
            HistoryEvent::WarDeclared {
                attacker: b,
                defender: a,
                protectee: None,
            },
        ),
        (turn, HistoryEvent::MutualPeace { a: c, b: d }),
        (
            turn,
            HistoryEvent::MinorJoinedEmpire {
                minor: c,
                overlord: d,
                reason: IncorporationReason::VoluntarilyJoinedEmpire,
            },
        ),
    ]);
    game.archive.history.extend([
        (
            turn,
            HistoryEvent::ConsulateBuilt {
                player: d,
                target: b,
            },
        ),
        (
            turn,
            HistoryEvent::EmbassyBuilt {
                player: d,
                target: b,
            },
        ),
    ]);
    let mut report = TurnReport::empty();
    report.trade_diplomacy.push((d, b, 2));
    report.events.extend([
        DomainEvent::TreatyAccepted(TreatyAccepted {
            from: c,
            to: b,
            treaty_type: TreatyType::NonAggressionPact,
        }),
        DomainEvent::TreatyRejected(TreatyRejected {
            from: a,
            to: d,
            treaty_type: TreatyType::Alliance,
        }),
    ]);
    let trace = opening.finish(&game, &report);

    assert_eq!(
        trace["report_events"],
        json!([
            {"kind": "proposal_accepted", "from_id": c.0, "to_id": b.0, "treaty": "non_aggression_pact", "report_index": 0},
            {"kind": "proposal_rejected", "from_id": a.0, "to_id": d.0, "treaty": "alliance", "report_index": 1},
        ])
    );
    let history = trace["history_events"].as_array().unwrap();
    assert_eq!(history.len(), 5);
    assert_eq!(history[0]["attacker_id"], b.0);
    assert_eq!(history[0]["defender_id"], a.0);
    assert_eq!(history[1]["kind"], "mutual_peace");
    assert_eq!(history[2]["minor_id"], c.0);
    assert_eq!(history[2]["overlord_id"], d.0);
    assert_eq!(history[2]["reason"], "voluntarily_joined_empire");
    assert_eq!(history[3]["kind"], "consulate_built");
    assert_eq!(history[4]["kind"], "embassy_built");
    assert_eq!(history[4]["builder_id"], d.0);
    assert_eq!(history[4]["target_id"], b.0);
    assert_eq!(
        trace["reported_trade_improvements"],
        json!([
            {"buyer_id": d.0, "seller_id": b.0, "reported_improvement_points": 2}
        ])
    );

    let diff = &trace["state_diff"];
    assert_eq!(
        diff["pending_removed"],
        json!([
            {"from_id": a.0, "to_id": c.0, "treaty": "non_aggression_pact", "offered_turn": 20,
             "attacker_id": null, "cascade_remaining_ids": null, "count": 1}
        ])
    );
    assert_eq!(diff["pending_added"][0]["from_id"], d.0);
    let rows = diff["relation_changes"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0],
        json!({"nation_a_id": a.0, "nation_b_id": b.0,
        "score_before_points": 10, "score_after_points": -20, "score_delta_points": -30,
        "at_war_before": false, "at_war_after": true,
        "treaties_added": [], "treaties_removed": ["alliance"]})
    );
    assert_eq!(rows[1]["treaties_added"], json!(["non_aggression_pact"]));
    assert!(rows[1]["score_before_points"].is_null());
    assert_eq!(rows[2]["at_war_before"], true);
    assert_eq!(rows[2]["at_war_after"], false);
    assert!(trace["council_vote"].is_null());
}

#[test]
fn council_vote_without_winner_is_distinct_from_no_vote() {
    let game = new_observer_game("diplomacy_telemetry_council", Difficulty::Normal);
    let mut report = TurnReport::empty();
    let mut vote = CouncilVoteResult {
        votes: vec![(NationId(9), 2), (NationId(3), 2)],
        total_governors: 4,
        majority_threshold: 3,
        winner: None,
        is_final: false,
        governor_details: vec![],
    };
    report.council_vote = Some(vote.clone());
    let trace = Opening::capture(&game).finish(&game, &report);
    assert_eq!(
        trace["council_vote"],
        json!({"is_final": false, "total_governors": 4,
        "majority_threshold": 3, "winner_id": null, "votes": [
            {"nation_id": 3, "governor_count": 2}, {"nation_id": 9, "governor_count": 2}
        ], "governor_votes": []})
    );
    vote.is_final = true;
    vote.winner = Some(NationId(3));
    report.council_vote = Some(vote);
    let trace = Opening::capture(&game).finish(&game, &report);
    assert_eq!(trace["council_vote"]["is_final"], true);
    assert_eq!(trace["council_vote"]["winner_id"], 3);
}
