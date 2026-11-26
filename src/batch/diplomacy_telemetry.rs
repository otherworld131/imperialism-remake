//! Report events, appended history and net state changes are separate views.
//! They can overlap; none of their indices implies a cross-stream chronology.

use std::collections::{BTreeMap, BTreeSet};

use domain::events::{DomainEvent, HistoryEvent, IncorporationReason, TreatyType};
use domain::game_state::GameState;
use domain::turn::TurnReport;
use serde_json::{Value, json};

pub(crate) struct Opening {
    history_len: usize,
    relations: BTreeMap<(u32, u32), Relation>,
    pending: PendingCounts,
}

#[derive(PartialEq, Eq)]
struct Relation {
    score_points: i32,
    at_war: bool,
    treaties: BTreeSet<&'static str>,
}

// Domain proposals have no unique ID. Count identical records rather than
// treating a mutable position in the queue as an ID.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Proposal {
    from: u32,
    to: u32,
    kind: &'static str,
    offered_turn: u32,
    attacker: Option<u32>,
    cascade_remaining: Option<Vec<u32>>,
}

type PendingCounts = BTreeMap<Proposal, usize>;

impl Opening {
    pub(crate) fn capture(game: &GameState) -> Self {
        let diplomacy = &game.world.diplomacy;
        let relations = diplomacy
            .all_relations()
            .map(|((a, b), rel)| {
                (
                    (a.0, b.0),
                    Relation {
                        score_points: rel.score,
                        at_war: rel.at_war,
                        treaties: rel.active_treaties.iter().copied().map(treaty).collect(),
                    },
                )
            })
            .collect();
        let mut pending = BTreeMap::new();
        for p in &diplomacy.pending_proposals {
            *pending
                .entry(Proposal {
                    from: p.from.0,
                    to: p.to.0,
                    kind: treaty(p.proposal_type),
                    offered_turn: p.turn_proposed.0,
                    attacker: p.attacker.map(|id| id.0),
                    cascade_remaining: p
                        .cascade_remaining
                        .as_ref()
                        .map(|ids| ids.iter().map(|id| id.0).collect()),
                })
                .or_default() += 1;
        }
        Self {
            history_len: game.archive.history.len(),
            relations,
            pending,
        }
    }

    pub(crate) fn finish(self, game: &GameState, report: &TurnReport) -> Value {
        let closing = Self::capture(game);
        let pair_ids: BTreeSet<_> = self
            .relations
            .keys()
            .chain(closing.relations.keys())
            .collect();
        let relation_changes: Vec<_> = pair_ids.into_iter().filter_map(|&(a, b)| {
            let before = self.relations.get(&(a, b));
            let after = closing.relations.get(&(a, b));
            if before == after {
                return None;
            }
            let empty = BTreeSet::new();
            let old_treaties = before.map_or(&empty, |r| &r.treaties);
            let new_treaties = after.map_or(&empty, |r| &r.treaties);
            let old_score = before.map(|r| r.score_points);
            let new_score = after.map(|r| r.score_points);
            Some(json!({
                "nation_a_id": a, "nation_b_id": b,
                "score_before_points": old_score, "score_after_points": new_score,
                "score_delta_points": old_score.zip(new_score).map(|(old, new)| new - old),
                "at_war_before": before.map(|r| r.at_war), "at_war_after": after.map(|r| r.at_war),
                "treaties_added": new_treaties.difference(old_treaties).collect::<Vec<_>>(),
                "treaties_removed": old_treaties.difference(new_treaties).collect::<Vec<_>>(),
            }))
        }).collect();

        let events: Vec<_> = report
            .events
            .iter()
            .enumerate()
            .filter_map(|(i, event)| {
                let mut row = report_event(event)?;
                row["report_index"] = json!(i);
                Some(row)
            })
            .collect();
        let history_events: Vec<_> = game
            .archive
            .history
            .iter()
            .enumerate()
            .skip(self.history_len)
            .filter_map(|(i, (turn, event))| {
                let mut row = history_event(event)?;
                row["history_index"] = json!(i);
                row["turn"] = json!(turn.0);
                Some(row)
            })
            .collect();

        let council_vote =
            report.council_vote.as_ref().map(|v| {
                let mut tally = v.votes.clone();
                tally.sort_by_key(|(id, count)| (std::cmp::Reverse(*count), id.0));
                let votes: Vec<_> = tally
                    .iter()
                    .map(|(id, count)| {
                        json!({
                            "nation_id": id.0, "governor_count": count,
                        })
                    })
                    .collect();
                let governor_votes: Vec<_> = v.governor_details.iter().map(|g| json!({
                "province_name": g.province_name, "province_owner_id": g.province_owner.0,
                "voted_for_id": g.voted_for.0, "reason_text": g.reason,
            })).collect();
                json!({"is_final": v.is_final, "total_governors": v.total_governors,
                "majority_threshold": v.majority_threshold, "winner_id": v.winner.map(|id| id.0),
                "votes": votes, "governor_votes": governor_votes})
            });

        json!({
            "report_events": events,
            "history_events": history_events,
            "reported_trade_improvements": report.trade_diplomacy.iter().map(|(buyer, seller, points)|
                json!({"buyer_id": buyer.0, "seller_id": seller.0, "reported_improvement_points": points})
            ).collect::<Vec<_>>(),
            "state_diff": {
                "relation_changes": relation_changes,
                "pending_added": pending_difference(&closing.pending, &self.pending),
                "pending_removed": pending_difference(&self.pending, &closing.pending),
            },
            "council_vote": council_vote,
        })
    }
}

fn treaty(t: TreatyType) -> &'static str {
    match t {
        TreatyType::NonAggressionPact => "non_aggression_pact",
        TreatyType::Alliance => "alliance",
        TreatyType::RequestToJoinEmpire => "request_to_join_empire",
        TreatyType::PeaceTreaty => "peace_treaty",
        TreatyType::WarDeclaration => "war_declaration",
        TreatyType::PactDefenseRequest => "pact_defense_request",
    }
}

fn pending_difference(a: &PendingCounts, b: &PendingCounts) -> Vec<Value> {
    a.iter()
        .filter_map(|(p, count)| {
            let count = count.saturating_sub(b.get(p).copied().unwrap_or(0));
            (count != 0).then(|| {
                json!({
                    "from_id": p.from, "to_id": p.to, "treaty": p.kind,
                    "offered_turn": p.offered_turn, "attacker_id": p.attacker,
                    "cascade_remaining_ids": p.cascade_remaining, "count": count,
                })
            })
        })
        .collect()
}

fn report_event(event: &DomainEvent) -> Option<Value> {
    let (kind, from, to, t) = match event {
        DomainEvent::TreatyProposed(e) => ("proposal_offered", e.from, e.to, e.treaty_type),
        DomainEvent::TreatyAccepted(e) => ("proposal_accepted", e.from, e.to, e.treaty_type),
        DomainEvent::TreatyRejected(e) => ("proposal_rejected", e.from, e.to, e.treaty_type),
        DomainEvent::WarDeclared(e) => {
            return Some(json!({"kind": "war_declared",
            "attacker_id": e.attacker.0, "defender_id": e.defender.0}));
        }
        DomainEvent::NationIncorporated(e) => {
            return Some(json!({"kind": "nation_incorporated",
            "minor_id": e.minor_nation.0, "overlord_id": e.great_power.0}));
        }
        DomainEvent::MinorRegainedIndependence(e) => {
            return Some(json!({"kind": "minor_regained_independence",
            "minor_id": e.minor.0, "former_overlord_id": e.former_overlord.0}));
        }
        _ => return None,
    };
    Some(json!({"kind": kind, "from_id": from.0, "to_id": to.0, "treaty": treaty(t)}))
}

fn history_event(event: &HistoryEvent) -> Option<Value> {
    Some(match event {
        HistoryEvent::WarDeclared {
            attacker,
            defender,
            protectee,
        } => json!({"kind": "war_declared",
            "attacker_id": attacker.0, "defender_id": defender.0, "protectee_id": protectee.map(|id| id.0)}),
        HistoryEvent::JoinedWar { joiner, target } => json!({"kind": "joined_war",
            "joiner_id": joiner.0, "target_id": target.0}),
        HistoryEvent::PeaceMade { a, b }
        | HistoryEvent::PeaceSigned { a, b }
        | HistoryEvent::MutualPeace { a, b } => {
            let kind = match event {
                HistoryEvent::PeaceMade { .. } => "peace_made",
                HistoryEvent::PeaceSigned { .. } => "peace_signed",
                _ => "mutual_peace",
            };
            json!({"kind": kind, "nation_a_id": a.0, "nation_b_id": b.0})
        }
        HistoryEvent::AllianceFormed { signer, partner }
        | HistoryEvent::NonAggressionPactSigned { signer, partner } => {
            let kind = if matches!(event, HistoryEvent::AllianceFormed { .. }) {
                TreatyType::Alliance
            } else {
                TreatyType::NonAggressionPact
            };
            json!({"kind": "treaty_started", "signer_id": signer.0, "partner_id": partner.0,
                "treaty": treaty(kind)})
        }
        HistoryEvent::TreatyProposalAccepted {
            acceptor,
            proposer,
            treaty_type,
        } => json!({
            "kind": "proposal_accepted", "from_id": proposer.0, "to_id": acceptor.0,
            "treaty": treaty(*treaty_type)}),
        HistoryEvent::MinorJoinedEmpire {
            minor,
            overlord,
            reason,
        } => {
            let reason = match reason {
                IncorporationReason::JoinedEmpire => "joined_empire",
                IncorporationReason::VoluntarilyJoinedEmpire => "voluntarily_joined_empire",
            };
            json!({"kind": "nation_incorporated", "minor_id": minor.0, "overlord_id": overlord.0,
                "reason": reason})
        }
        HistoryEvent::RegainedIndependence {
            minor,
            former_overlord,
        } => json!({"kind": "minor_regained_independence",
            "minor_id": minor.0, "former_overlord_id": former_overlord.0}),
        HistoryEvent::ConsulateBuilt { player, target } => json!({"kind": "consulate_built",
            "builder_id": player.0, "target_id": target.0}),
        HistoryEvent::EmbassyBuilt { player, target } => json!({"kind": "embassy_built",
            "builder_id": player.0, "target_id": target.0}),
        _ => return None,
    })
}
