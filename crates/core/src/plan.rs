use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PLAN_TOOL: &str = "plan_update";

pub const PLAN_FLAG: &str = "--plan";

pub const MOST_PLAN_STEPS: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    pub status: PlanStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    Working,
    Done,
}

pub fn plan_from_call(arguments: &Value) -> Result<Vec<PlanStep>, String> {
    let listed = arguments["steps"]
        .as_array()
        .ok_or("steps must be a list of short phrases")?;
    if listed.is_empty() || listed.len() > MOST_PLAN_STEPS {
        return Err(format!("steps must hold 1 to {MOST_PLAN_STEPS} phrases"));
    }
    let all_done = listed.len() + 1;
    let current = arguments["current"]
        .as_u64()
        .and_then(|current| usize::try_from(current).ok())
        .filter(|current| (1..=all_done).contains(current))
        .ok_or_else(|| {
            format!(
                "current must be the number of a step, from 1 to {}",
                listed.len()
            )
        })?;
    listed
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let words = step.as_str().unwrap_or_default().split_whitespace();
            let text = words.collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                return Err(format!("step {} has no words", index + 1));
            }
            let status = match (index + 1).cmp(&current) {
                std::cmp::Ordering::Less => PlanStatus::Done,
                std::cmp::Ordering::Equal => PlanStatus::Working,
                std::cmp::Ordering::Greater => PlanStatus::Pending,
            };
            Ok(PlanStep { text, status })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::PlanStatus::{Done, Pending, Working};
    use super::*;

    fn statuses(current: u64) -> Vec<PlanStatus> {
        let call = json!({"steps": ["Look", "Fix", "Test"], "current": current});
        let plan = plan_from_call(&call).unwrap();
        plan.into_iter().map(|step| step.status).collect()
    }

    #[test]
    fn the_steps_before_the_current_one_are_done() {
        assert_eq!(statuses(1), [Working, Pending, Pending]);
        assert_eq!(statuses(3), [Done, Done, Working]);
        assert_eq!(statuses(4), [Done, Done, Done]);
    }

    #[test]
    fn a_step_is_one_line() {
        let plan = plan_from_call(&json!({"steps": [" Look\n at it "], "current": 1})).unwrap();
        assert_eq!(plan[0].text, "Look at it");
    }

    #[test]
    fn a_plan_that_makes_no_sense_is_refused() {
        for call in [
            json!({}),
            json!({"steps": [], "current": 1}),
            json!({"steps": ["Look"]}),
            json!({"steps": ["Look"], "current": 0}),
            json!({"steps": ["Look"], "current": 3}),
            json!({"steps": ["Look", " "], "current": 1}),
            json!({"steps": ["Look", 2], "current": 1}),
            json!({"steps": vec!["Look"; MOST_PLAN_STEPS + 1], "current": 1}),
        ] {
            assert!(plan_from_call(&call).is_err(), "{call}");
        }
    }
}
