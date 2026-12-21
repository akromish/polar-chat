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
        preferred: Option<HarnessId>,
        permission_mode: PermissionMode,
    ) -> Self {
        let mut newest_first: Vec<&ThreadMeta> = threads.iter().collect();
        newest_first.sort_by_key(|meta| std::cmp::Reverse(meta.created_at));
        let harness = preferred
            .into_iter()
            .chain(newest_first.into_iter().map(|meta| meta.harness.clone()))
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

    pub fn harnesses(&self) -> impl Iterator<Item = &Arc<dyn Harness>> {
        self.harnesses.iter()
    }

    pub fn select_harness(&mut self, id: &HarnessId) {
        if self.harnesses.get(id).is_some() {
            self.harness = Some(id.clone());
        }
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

    pub fn permission_choices(&self) -> Vec<PermissionMode> {
        self.permission_mode().choices_in(self.supported_modes())
    }

    pub fn select_permission_mode(&mut self, mode: PermissionMode) {
        if self.permission_choices().contains(&mode) {
            self.wanted_mode = mode;
        }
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

    fn select(draft: &mut Draft, id: &str) {
        draft.select_harness(&HarnessId::new(id));
    }

    #[test]
    fn it_starts_on_the_preferred_harness_if_it_is_registered() {
        let preferred = Draft::new(registry(), &[], Some(HarnessId::new("beta")), Ask);
        assert_eq!(harness_id(&preferred), "beta");
        let unknown = Draft::new(registry(), &[], Some(HarnessId::new("missing")), Ask);
        assert_eq!(harness_id(&unknown), "alpha");
        let unset = Draft::new(registry(), &[], None, Ask);
        assert_eq!(harness_id(&unset), "alpha");

        let threads = [chat("gamma", 100)];
        let draft = Draft::new(registry(), &threads, Some(HarnessId::new("beta")), Ask);
        assert_eq!(harness_id(&draft), "beta");
    }

    #[test]
    fn with_no_preference_it_starts_on_the_harness_of_the_newest_chat() {
        let mut older = chat("gamma", 100);
        older.updated_at = 900;
        let threads = [older, chat("beta", 300), chat("alpha", 200)];
        let draft = Draft::new(registry(), &threads, None, Ask);
        assert_eq!(harness_id(&draft), "beta");
    }

    #[test]
    fn a_harness_that_is_gone_is_passed_over() {
        let threads = [chat("missing", 300), chat("gamma", 200), chat("beta", 100)];
        let draft = Draft::new(registry(), &threads, None, Ask);
        assert_eq!(harness_id(&draft), "gamma");

        let threads = [chat("beta", 300)];
        let draft = Draft::new(registry(), &threads, Some(HarnessId::new("missing")), Ask);
        assert_eq!(harness_id(&draft), "beta");
    }

    #[test]
    fn any_registered_harness_can_be_selected() {
        let mut draft = Draft::new(registry(), &[], None, Ask);
        let offered: Vec<String> = draft.harnesses().map(|h| h.id().to_string()).collect();
        assert_eq!(offered, ["alpha", "beta", "gamma"]);
        select(&mut draft, "gamma");
        assert_eq!(harness_id(&draft), "gamma");
        select(&mut draft, "missing");
        assert_eq!(harness_id(&draft), "gamma", "an unknown harness is ignored");
    }

    #[test]
    fn with_no_harness_there_is_nothing_to_start() {
        let mut draft = Draft::new(HarnessRegistry::default(), &[], None, Ask);
        select(&mut draft, "alpha");
        draft.select_permission_mode(Plan);
        assert!(draft.harness().is_none());
        assert!(!draft.offers_permission_modes());
        assert!(draft.permission_choices().is_empty());
        assert!(draft.start("/work".into()).is_none());
    }

    #[test]
    fn the_mode_asked_for_survives_a_harness_that_lacks_it() {
        let mut draft = Draft::new(registry(), &[], None, Plan);
        assert_eq!(draft.permission_mode(), Plan);
        select(&mut draft, "beta");
        assert_eq!(draft.permission_mode(), Ask, "beta has no plan mode");
        select(&mut draft, "gamma");
        assert!(!draft.offers_permission_modes(), "gamma has no modes");
        select(&mut draft, "alpha");
        assert_eq!(draft.permission_mode(), Plan, "back on alpha");
    }

    #[test]
    fn full_access_cannot_be_selected() {
        let mut draft = Draft::new(registry(), &[], None, Ask);
        assert_eq!(draft.permission_choices(), [Ask, AcceptEdits, Plan]);
        draft.select_permission_mode(Plan);
        assert_eq!(draft.permission_mode(), Plan);
        draft.select_permission_mode(FullAccess);
        assert_eq!(draft.permission_mode(), Plan);

        let mut draft = Draft::new(registry(), &[], None, FullAccess);
        assert_eq!(draft.permission_mode(), FullAccess);
        assert!(draft.permission_choices().contains(&FullAccess));
        draft.select_permission_mode(Ask);
        draft.select_permission_mode(FullAccess);
        assert_eq!(draft.permission_mode(), Ask);
    }

    #[test]
    fn starting_produces_a_thread_with_the_choices_made() {
        let mut draft = Draft::new(registry(), &[], None, Ask);
        draft.select_permission_mode(AcceptEdits);
        let meta = draft.start("/work".into()).unwrap();
        assert_eq!(meta.harness, HarnessId::new("alpha"));
        assert_eq!(meta.permission_mode, AcceptEdits);
        assert_eq!(meta.working_dir, PathBuf::from("/work"));
        assert_eq!(meta.title, DEFAULT_TITLE);
        assert_eq!(meta.session, None);

        let mut draft = Draft::new(registry(), &[], None, Plan);
        select(&mut draft, "beta");
        assert_eq!(draft.start("/work".into()).unwrap().permission_mode, Ask);
    }
}
