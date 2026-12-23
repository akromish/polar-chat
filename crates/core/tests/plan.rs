use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use polar_core::{
    Capabilities, DEFAULT_TITLE, Harness, HarnessId, PLAN_FLAG, SessionHandle, SessionOptions,
    ThreadId, ThreadMeta, ThreadRuntime, ThreadStore, ToolServer,
};

struct Listener {
    plan: bool,
    offered: Mutex<Vec<String>>,
}

impl Harness for Listener {
    fn id(&self) -> HarnessId {
        HarnessId::new("listener")
    }

    fn name(&self) -> &str {
        "Listener"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            app_tools: true,
            plan: self.plan,
            ..Capabilities::default()
        }
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        *self.offered.lock().unwrap() = options.tools.unwrap().args;
        bail!("it only listens")
    }
}

#[test]
fn only_a_harness_that_shows_plans_is_offered_the_tool_for_them() {
    for (plan, args) in [(true, vec!["mcp", PLAN_FLAG]), (false, vec!["mcp"])] {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        let listener = Arc::new(Listener {
            plan,
            offered: Mutex::default(),
        });
        let meta = ThreadMeta::new(
            ThreadId::generate(),
            DEFAULT_TITLE,
            listener.id(),
            dir.path().join("work"),
        );
        let mut runtime = ThreadRuntime::open(meta, store, Some(listener.clone())).unwrap();
        runtime.offer_tools(ToolServer {
            name: "polar".into(),
            command: "polar-code".into(),
            args: vec!["mcp".into()],
        });
        for _ in 0..2 {
            assert!(runtime.send("Hello").is_err());
            assert_eq!(*listener.offered.lock().unwrap(), args);
        }
    }
}
