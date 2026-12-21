use std::path::PathBuf;
use std::sync::Arc;

use crate::event::PermissionMode;
use crate::harness::{Harness, HarnessId, HarnessRegistry};
use crate::thread::{DEFAULT_TITLE, ThreadId, ThreadMeta};

pub struct Draft {
    harnesses: HarnessRegistry,
    harness: Option<HarnessId>,
    wanted_mode: PermissionMode,
}

impl Draft {
    pub fn new(
        harnesses: HarnessRegistry,
        threads: &[ThreadMeta],
        fallback: Option<HarnessId>,
        permission_mode: PermissionMode,
    ) -> Self {
        let mut newest_first: Vec<&ThreadMeta> = threads.iter().collect();
        newest_first.sort_by_key(|meta| std::cmp::Reverse(meta.created_at));
        let harness = newest_first
            .into_iter()
            .map(|meta| meta.harness.clone())
            .chain(fallback)
            .find(|id| harnesses.get(id).is_some())
            .or_else(|| harnesses.iter().next().map(|harness| harness.id()));
        Self {
            harnesses,
            harness,
            wanted_mode: permission_mode,
        }
    }

    pub fn harness(&self) -> Option<Arc<dyn Harness>> {
        self.harnesses.get(self.harness.as_ref()?)
    }

    pub fn can_switch_harness(&self) -> bool {
        self.harnesses.len() > 1
    }

    pub fn switch_harness(&mut self) {
        let ids: Vec<HarnessId> = self.harnesses.iter().map(|harness| harness.id()).collect();
        let current = ids.iter().position(|id| Some(id) == self.harness.as_ref());
        self.harness = match current {
            Some(position) => ids.get((position + 1) % ids.len()).cloned(),
            None => ids.first().cloned(),
        };
    }

    fn supported_modes(&self) -> &'static [PermissionMode] {
        match self.harness() {
            Some(harness) => harness.capabilities().permission_modes,
            None => &[],
        }
    }

    pub fn offers_permission_modes(&self) -> bool {
        self.supported_modes().len() > 1
    }

    pub fn permission_mode(&self) -> PermissionMode {
        self.wanted_mode.resolve_in(self.supported_modes())
    }

    pub fn cycle_permission_mode(&mut self) {
        self.wanted_mode = self.permission_mode().next_in(self.supported_modes());
    }

    pub fn start(&self, working_dir: PathBuf) -> Option<ThreadMeta> {
        let harness = self.harness.clone()?;
        let mut meta = ThreadMeta::new(ThreadId::generate(), DEFAULT_TITLE, harness, working_dir);
        meta.permission_mode = self.permission_mode();
        Some(meta)
    }
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, bail};

    use super::*;
    use crate::event::PermissionMode::{AcceptEdits, Ask, FullAccess, Plan};
    use crate::harness::{Capabilities, SessionHandle, SessionOptions};

    struct Stub {
        id: &'static str,
        modes: &'static [PermissionMode],
    }

    impl Harness for Stub {
        fn id(&self) -> HarnessId {
            HarnessId::new(self.id)
        }

        fn name(&self) -> &str {
            self.id
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                permission_modes: self.modes,
                ..Capabilities::default()
            }
        }

        fn start(&self, _: SessionOptions) -> Result<SessionHandle> {
            bail!("a stub starts nothing")
        }
    }

    fn registry() -> HarnessRegistry {
        let mut harnesses = HarnessRegistry::default();
        for (id, modes) in [
            ("alpha", &[Ask, AcceptEdits, Plan, FullAccess][..]),
            ("beta", &[Ask, FullAccess][..]),
            ("gamma", &[][..]),
        ] {
            harnesses.register(Arc::new(Stub { id, modes }));
        }
        harnesses
    }

    fn harness_id(draft: &Draft) -> String {
        draft.harness().unwrap().id().to_string()
    }

    fn chat(harness: &str, created_at: u64) -> ThreadMeta {
        let id = ThreadId::generate();
        let mut meta = ThreadMeta::new(id, "A chat", HarnessId::new(harness), "/work".into());
        meta.created_at = created_at;
        meta
    }

    #[test]
    fn with_no_chats_it_starts_on_the_fallback_if_it_is_registered() {
        let preferred = Draft::new(registry(), &[], Some(HarnessId::new("beta")), Ask);
        assert_eq!(harness_id(&preferred), "beta");
        let unknown = Draft::new(registry(), &[], Some(HarnessId::new("missing")), Ask);
        assert_eq!(harness_id(&unknown), "alpha");
        let unset = Draft::new(registry(), &[], None, Ask);
        assert_eq!(harness_id(&unset), "alpha");
    }

    #[test]
    fn it_starts_on_the_harness_of_the_newest_chat() {
        let mut older = chat("gamma", 100);
        older.updated_at = 900;
        let threads = [older, chat("beta", 300), chat("alpha", 200)];
        let draft = Draft::new(registry(), &threads, Some(HarnessId::new("gamma")), Ask);
        assert_eq!(harness_id(&draft), "beta");
    }

    #[test]
    fn a_chat_whose_harness_is_gone_is_passed_over() {
        let threads = [chat("missing", 300), chat("gamma", 200), chat("beta", 100)];
        let draft = Draft::new(registry(), &threads, None, Ask);
        assert_eq!(harness_id(&draft), "gamma");

        let threads = [chat("missing", 300)];
        let draft = Draft::new(registry(), &threads, Some(HarnessId::new("beta")), Ask);
        assert_eq!(harness_id(&draft), "beta");
    }

    #[test]
    fn switching_goes_round_every_harness() {
        let mut draft = Draft::new(registry(), &[], None, Ask);
        assert!(draft.can_switch_harness());
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(harness_id(&draft));
            draft.switch_harness();
        }
        assert_eq!(seen, ["alpha", "beta", "gamma", "alpha"]);
    }

    #[test]
    fn with_no_harness_there_is_nothing_to_start() {
        let mut draft = Draft::new(HarnessRegistry::default(), &[], None, Ask);
        draft.switch_harness();
        draft.cycle_permission_mode();
        assert!(draft.harness().is_none());
        assert!(!draft.can_switch_harness());
        assert!(!draft.offers_permission_modes());
        assert!(draft.start("/work".into()).is_none());
    }

    #[test]
    fn the_mode_asked_for_survives_a_harness_that_lacks_it() {
        let mut draft = Draft::new(registry(), &[], None, Plan);
        assert_eq!(draft.permission_mode(), Plan);
        draft.switch_harness();
        assert_eq!(draft.permission_mode(), Ask, "beta has no plan mode");
        draft.switch_harness();
        assert!(!draft.offers_permission_modes(), "gamma has no modes");
        draft.switch_harness();
        assert_eq!(draft.permission_mode(), Plan, "back on alpha");
    }

    #[test]
    fn clicking_never_reaches_full_access() {
        let mut draft = Draft::new(registry(), &[], None, Ask);
        let mut seen = Vec::new();
        for _ in 0..4 {
            draft.cycle_permission_mode();
            seen.push(draft.permission_mode());
        }
        assert_eq!(seen, [AcceptEdits, Plan, Ask, AcceptEdits]);

        let mut draft = Draft::new(registry(), &[], None, FullAccess);
        assert_eq!(draft.permission_mode(), FullAccess);
        draft.cycle_permission_mode();
        assert_eq!(draft.permission_mode(), Ask);
    }

    #[test]
    fn starting_produces_a_thread_with_the_choices_made() {
        let mut draft = Draft::new(registry(), &[], None, Ask);
        draft.cycle_permission_mode();
        let meta = draft.start("/work".into()).unwrap();
        assert_eq!(meta.harness, HarnessId::new("alpha"));
        assert_eq!(meta.permission_mode, AcceptEdits);
        assert_eq!(meta.working_dir, PathBuf::from("/work"));
        assert_eq!(meta.title, DEFAULT_TITLE);
        assert_eq!(meta.session, None);

        let mut draft = Draft::new(registry(), &[], None, Plan);
        draft.switch_harness();
        assert_eq!(draft.start("/work".into()).unwrap().permission_mode, Ask);
    }
}
