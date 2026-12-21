use polar_json_rpc::fake::{Dialect, run};
use serde_json::json;

fn main() {
    run(Dialect {
        turn_method: "session/prompt",
        interrupt_method: "session/cancel",
        end_interrupted: |_, prompt_id| {
            vec![json!({ "id": prompt_id, "result": { "stopReason": "cancelled" } })]
        },
    });
}
