use serde::Serialize;

/// Diagnostic observations collected only for explicitly traced turns.
#[derive(Clone, Default, Serialize)]
pub struct DecisionTrace {
    pub infrastructure: Vec<InfrastructureDecision>,
    pub meals: Vec<MealDecision>,
}

#[derive(Clone, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum InfrastructureDecision {
    AiInfrastructurePlan {
        stage: &'static str,
        nation_id: u32,
        candidate: (i32, i32),
        port: bool,
        expected_fruit: u32,
        dispatchable: bool,
    },
    AiInfrastructureDispatch {
        nation_id: u32,
        candidate: (i32, i32),
        engineer_id: u32,
        position: (i32, i32),
        task: String,
        rail_to: Option<(i32, i32)>,
        moved: bool,
    },
}

#[derive(Clone, Serialize)]
pub struct MealDecision {
    pub phase: &'static str,
    pub nation_id: u32,
    pub population: u32,
    pub grain_needed: u32,
    pub fruit_needed: u32,
    pub meat_needed: u32,
    pub grain_held: u32,
    pub fruit_held: u32,
    pub livestock_held: u32,
    pub fish_held: u32,
    pub canned_held: u32,
    pub grain_consumed: u32,
    pub fruit_consumed: u32,
    pub livestock_consumed: u32,
    pub fish_consumed: u32,
    pub canned_consumed: u32,
    pub unsated: u32,
    pub workers_lost: u32,
}
