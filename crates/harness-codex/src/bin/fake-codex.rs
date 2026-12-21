use polar_json_rpc::fake::{Dialect, run};
use serde_json::json;

fn main() {
    run(Dialect {
        turn_method: "turn/start",
        interrupt_method: "turn/interrupt",
        end_interrupted: |started, _| {
            vec![json!({
                "method": "turn/completed",
                "params": {
                    "threadId": started["params"]["threadId"],
                    "turn": { "id": started["params"]["turn"]["id"], "status": "interrupted" },
                },
            })]
        },
    });
}
