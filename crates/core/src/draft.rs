use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::event::PermissionMode;
use crate::harness::{Harness, HarnessId, HarnessRegistry};
use crate::model::{Effort, Model, ModelPick, Toggle};
use crate::paths;
use crate::thread::{DEFAULT_TITLE, ThreadId, ThreadMeta};
use crate::worktree::Source;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    #[serde(default)]
    pub harness: Option<HarnessId>,
    #[serde(flatten)]
    pub pick: ModelPick,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    #[serde(default, skip_serializing)]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new_worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brings: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub any_machine: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacks {
    Harness,
    Model,
    PermissionMode,
    Repo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folder {
    Base(PathBuf),
    InBase(PathBuf),
    Elsewhere(PathBuf),
}

impl Folder {
    pub fn path(&self) -> &Path {
        match self {
            Self::Base(path) | Self::InBase(path) | Self::Elsewhere(path) => path,
        }
    }

    pub fn name(&self) -> String {
        paths::file_name(self.path())
    }
}

pub struct Draft {
    harnesses: HarnessRegistry,
    harness: Option<HarnessId>,
    models: BTreeMap<HarnessId, Vec<Model>>,
    pick: ModelPick,
    wanted_mode: PermissionMode,
    folder: Option<PathBuf>,
    known: Vec<PathBuf>,
    source: Option<Source>,
    new_worktree: bool,
}

fn started_in(chat: &ThreadMeta, chats: &[ThreadMeta], base: Option<&Path>) -> Option<PathBuf> {
    let folder = &chat.working_dir;
    let is_a_chats_own = chats
        .iter()
        .any(|other| other.own_folder && folder.starts_with(&other.working_dir));
    if chat.wants_folder || is_a_chats_own {
        return None;
    }
    let worktrees = chats.iter().filter_map(|other| other.worktree.as_ref());
    let original = worktrees
        .filter_map(|worktree| {
            Some(
                worktree
                    .source
                    .join(folder.strip_prefix(&worktree.path).ok()?),
            )
        })
        .next();
    let folder = original.unwrap_or_else(|| folder.clone());
    (chat.repo.is_some() || Some(folder.as_path()) == base).then_some(folder)
}

impl Draft {
    pub fn new(
        harnesses: HarnessRegistry,
        threads: &[ThreadMeta],
        base: Option<&Path>,
        preferred: Option<HarnessId>,
        permission_mode: PermissionMode,
    ) -> Self {
        let mut newest_first: Vec<&ThreadMeta> = threads.iter().collect();
        newest_first.sort_by_key(|meta| std::cmp::Reverse(meta.created_at));
        let harness = preferred
            .into_iter()
            .chain(newest_first.iter().map(|meta| meta.harness.clone()))
            .find(|id| harnesses.get(id).is_some())
            .or_else(|| harnesses.iter().next().map(|harness| harness.id()));
        let folders = newest_first
            .iter()
            .map(|meta| started_in(meta, threads, base));
        let folders: Vec<Option<PathBuf>> = folders.collect();
        let mut known = Vec::new();
        for folder in folders.iter().flatten() {
            if !known.contains(folder) {
                known.push(folder.clone());
            }
        }
        let last_chat = newest_first
            .into_iter()
            .find(|meta| Some(&meta.harness) == harness.as_ref());
        Self {
            harnesses,
            harness,
            models: BTreeMap::new(),
            pick: ModelPick::new(
                last_chat.and_then(|meta| meta.model.clone()),
                last_chat.and_then(|meta| meta.effort),
                [],
            ),
            wanted_mode: permission_mode,
            folder: folders.into_iter().next().flatten(),
            known,
            source: None,
            new_worktree: false,
        }
    }

    pub fn choices(&self) -> Choices {
        Choices {
            harness: self.harness.clone(),
            pick: self.pick.clone(),
            permission_mode: self.wanted_mode,
            folder: self.folder.clone(),
            repo: None,
            new_worktree: self.new_worktree,
            machine: None,
            brings: None,
            any_machine: false,
        }
    }

    pub fn restore(&mut self, choices: Choices, base: Option<&Path>) {
        if let Some(harness) = choices.harness
            && self.harnesses.get(&harness).is_some()
        {
            self.harness = Some(harness);
            self.pick = choices.pick;
            self.wanted_mode = choices.permission_mode;
        }
        let named = choices.repo.and_then(|name| Some(base?.join(name)));
        self.select_folder(choices.folder.or(named));
        self.new_worktree = choices.new_worktree;
    }

    pub fn start_over(&mut self, permission_mode: PermissionMode) {
        self.wanted_mode = permission_mode;
        self.new_worktree = false;
        self.pick.switch_all_off();
    }

    pub fn harness(&self) -> Option<Arc<dyn Harness>> {
        self.harnesses.get(self.harness.as_ref()?)
    }

    pub fn harnesses(&self) -> impl Iterator<Item = &Arc<dyn Harness>> {
        self.harnesses.iter()
    }

    pub fn select_harness(&mut self, id: &HarnessId) {
        self.select_model(id, None);
    }

    pub fn set_models(&mut self, harness: &HarnessId, models: Vec<Model>) {
        self.models.insert(harness.clone(), models);
    }

    pub fn all_models(&self) -> &BTreeMap<HarnessId, Vec<Model>> {
        &self.models
    }

    pub fn models(&self, harness: &HarnessId) -> &[Model] {
        self.models.get(harness).map_or(&[], Vec::as_slice)
    }

    fn current_models(&self) -> &[Model] {
        match &self.harness {
            Some(harness) => self.models(harness),
            None => &[],
        }
    }

    pub fn pick(&self) -> &ModelPick {
        &self.pick
    }

    pub fn model(&self) -> Option<&Model> {
        self.pick.model(self.current_models())
    }

    pub fn select_model(&mut self, harness: &HarnessId, model: Option<&str>) {
        if self.harnesses.get(harness).is_none() {
            return;
        }
        if self.harness.as_ref() != Some(harness) || model.is_some() {
            self.pick.select_model(model);
        }
        self.harness = Some(harness.clone());
    }

    pub fn effort_choices(&self) -> &[Effort] {
        self.pick.effort_choices(self.current_models())
    }

    pub fn effort(&self) -> Option<Effort> {
        self.pick.effort(self.current_models())
    }

    pub fn select_effort(&mut self, effort: Effort) {
        let models = self.current_models().to_vec();
        self.pick.select_effort(&models, effort);
    }

    pub fn leave_effort_to_model(&mut self) {
        self.pick.leave_effort_to_model();
    }

    pub fn toggles(&self) -> &[Toggle] {
        self.pick.toggles(self.current_models())
    }

    pub fn is_on(&self, toggle: &str) -> bool {
        self.pick.is_on(self.current_models(), toggle)
    }

    pub fn set_toggle(&mut self, toggle: &str, on: bool) {
        self.pick.set_toggle(toggle, on);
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
        self.supported_modes().to_vec()
    }

    pub fn select_permission_mode(&mut self, mode: PermissionMode) {
        if self.permission_choices().contains(&mode) {
            self.wanted_mode = mode;
        }
    }

    pub fn reset_permission_mode(&mut self, mode: PermissionMode) {
        self.wanted_mode = mode;
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn repo_in(&self, base: Option<&Path>) -> Option<&str> {
        let folder = self.folder.as_deref()?;
        match folder.parent()? == base? {
            true => folder.file_name()?.to_str(),
            false => None,
        }
    }

    pub fn select_folder(&mut self, folder: Option<PathBuf>) {
        if self.folder != folder {
            self.source = None;
        }
        if let Some(folder) = &folder
            && !self.known.contains(folder)
        {
            self.known.push(folder.clone());
        }
        self.folder = folder;
    }

    pub fn folders(&self, base: Option<&Path>, inside: &[String]) -> Vec<Folder> {
        let in_base = inside.iter().filter_map(|name| Some(base?.join(name)));
        let mut rest: Vec<Folder> = in_base.map(Folder::InBase).collect();
        for folder in &self.known {
            let is_listed = rest.iter().any(|listed| listed.path() == folder);
            if !is_listed && Some(folder.as_path()) != base {
                rest.push(Folder::Elsewhere(folder.clone()));
            }
        }
        rest.sort_by_cached_key(|folder| (folder.name(), folder.path().to_owned()));
        let base = base.map(|base| Folder::Base(base.to_owned()));
        base.into_iter().chain(rest).collect()
    }

    pub fn set_source(&mut self, source: Option<Source>) {
        self.source = source;
    }

    pub fn source(&self) -> Option<&Source> {
        self.source.as_ref()
    }

    pub fn wants_worktree(&self) -> bool {
        self.new_worktree && self.source.is_some()
    }

    pub fn may_want_worktree(&self) -> bool {
        self.new_worktree
    }

    pub fn set_new_worktree(&mut self, wanted: bool) {
        self.new_worktree = wanted;
    }

    pub fn drop_folders_unless(&mut self, is_there: impl Fn(&Path) -> bool) {
        self.known.retain(|folder| is_there(folder));
        if self.folder.take_if(|folder| !is_there(folder)).is_some() {
            self.source = None;
        }
    }

    pub fn drop_folders_not_in(&mut self, base: &Path, inside: &[String]) {
        self.drop_folders_unless(|folder| {
            folder.parent() != Some(base) || inside.iter().any(|name| folder.ends_with(name))
        });
    }

    pub fn start(&self, own_folders: &Path) -> Option<ThreadMeta> {
        let harness = self.harness.clone()?;
        let working_dir = self.folder.as_deref().unwrap_or(own_folders).to_owned();
        let mut meta = ThreadMeta::new(ThreadId::generate(), DEFAULT_TITLE, harness, working_dir);
        meta.repo = self.folder.as_deref().map(paths::file_name);
        meta.wants_folder = self.folder.is_none();
        meta.wants_worktree = self.wants_worktree();
        meta.permission_mode = self.permission_mode();
        let settings = self.pick.settle(self.current_models());
        meta.model = settings.model;
        meta.effort = settings.effort;
        meta.toggles = settings.toggles;
        Some(meta)
    }

    pub fn start_as(
        &self,
        chosen: &ThreadMeta,
        from: Option<&Path>,
        base: Option<&Path>,
        own_folders: &Path,
    ) -> Result<ThreadMeta, Lacks> {
        let harness = self.harnesses.get(&chosen.harness).ok_or(Lacks::Harness)?;
        let models = self.models(&chosen.harness);
        let has_model = |wanted: &String| models.iter().any(|model| model.id == *wanted);
        if !chosen.model.as_ref().is_none_or(has_model) {
            return Err(Lacks::Model);
        }
        let modes = harness.capabilities().permission_modes;
        if chosen.permission_mode.resolve_in(modes) != chosen.permission_mode {
            return Err(Lacks::PermissionMode);
        }
        let pick = ModelPick::new(
            chosen.model.clone(),
            chosen.effort,
            chosen.toggles.iter().cloned(),
        );
        let settings = pick.settle(models);
        let is_in_base = from.is_some() && chosen.working_dir.parent() == from;
        let working_dir = match (chosen.wants_folder, chosen.working_dir.file_name(), base) {
            (true, _, _) => own_folders.to_owned(),
            (false, Some(repo), Some(base)) if is_in_base => base.join(repo),
            (false, _, _) => return Err(Lacks::Repo),
        };
        Ok(ThreadMeta {
            working_dir,
            model: settings.model,
            effort: settings.effort,
            toggles: settings.toggles,
            ..chosen.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, bail};

    use super::*;
    use crate::event::PermissionMode::{AcceptEdits, Ask, FullAccess, Plan};
    use crate::harness::{Capabilities, SessionHandle, SessionOptions};
    use crate::worktree::Worktree;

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
    fn choices_come_back_as_they_were_and_a_new_chat_drops_the_risky_ones() {
        let mut draft = Draft::new(registry(), &[], None, None, Ask);
        draft.select_model(&HarnessId::new("beta"), Some("large"));
        draft.set_toggle("fast", true);
        draft.select_permission_mode(FullAccess);
        draft.select_folder(Some("/work/polar-code".into()));
        draft.set_new_worktree(true);
        let choices = draft.choices();

        draft.start_over(Ask);
        assert_eq!(harness_id(&draft), "beta");
        assert_eq!(draft.folder(), Some(Path::new("/work/polar-code")));
        assert_eq!(draft.permission_mode(), Ask);
        assert!(!draft.may_want_worktree());
        assert_eq!(draft.pick().wanted_model(), Some("large"));
        assert_ne!(draft.choices().pick, choices.pick, "the switch is off");

        select(&mut draft, "alpha");
        draft.select_folder(None);
        draft.restore(choices.clone(), None);
        assert_eq!(draft.choices(), choices);

        let gone = Choices {
            harness: Some(HarnessId::new("missing")),
            ..choices
        };
        select(&mut draft, "alpha");
        draft.restore(gone, None);
        assert_eq!(harness_id(&draft), "alpha");
        assert_eq!(draft.pick().wanted_model(), None);
    }

    #[test]
    fn it_starts_on_the_preferred_harness_if_it_is_registered() {
        let preferred = Draft::new(registry(), &[], None, Some(HarnessId::new("beta")), Ask);
        assert_eq!(harness_id(&preferred), "beta");
        let unknown = Draft::new(registry(), &[], None, Some(HarnessId::new("missing")), Ask);
        assert_eq!(harness_id(&unknown), "alpha");
        let unset = Draft::new(registry(), &[], None, None, Ask);
        assert_eq!(harness_id(&unset), "alpha");

        let threads = [chat("gamma", 100)];
        let draft = Draft::new(
            registry(),
            &threads,
            None,
            Some(HarnessId::new("beta")),
            Ask,
        );
        assert_eq!(harness_id(&draft), "beta");
    }

    #[test]
    fn with_no_preference_it_starts_on_the_harness_of_the_newest_chat() {
        let mut older = chat("gamma", 100);
        older.updated_at = 900;
        let threads = [older, chat("beta", 300), chat("alpha", 200)];
        let draft = Draft::new(registry(), &threads, None, None, Ask);
        assert_eq!(harness_id(&draft), "beta");
    }

    #[test]
    fn a_harness_that_is_gone_is_passed_over() {
        let threads = [chat("missing", 300), chat("gamma", 200), chat("beta", 100)];
        let draft = Draft::new(registry(), &threads, None, None, Ask);
        assert_eq!(harness_id(&draft), "gamma");

        let threads = [chat("beta", 300)];
        let draft = Draft::new(
            registry(),
            &threads,
            None,
            Some(HarnessId::new("missing")),
            Ask,
        );
        assert_eq!(harness_id(&draft), "beta");
    }

    #[test]
    fn any_registered_harness_can_be_selected() {
        let mut draft = Draft::new(registry(), &[], None, None, Ask);
        let offered: Vec<String> = draft.harnesses().map(|h| h.id().to_string()).collect();
        assert_eq!(offered, ["alpha", "beta", "gamma"]);
        select(&mut draft, "gamma");
        assert_eq!(harness_id(&draft), "gamma");
        select(&mut draft, "missing");
        assert_eq!(harness_id(&draft), "gamma", "an unknown harness is ignored");
    }

    fn in_folder(created_at: u64, folder: &str, repo: Option<&str>) -> ThreadMeta {
        let mut meta = chat("alpha", created_at);
        meta.working_dir = folder.into();
        meta.repo = repo.map(str::to_owned);
        meta
    }

    #[test]
    fn a_chat_works_in_the_folder_picked_or_in_one_of_its_own() {
        let own = Path::new("/home/me/polar-code");
        let mut draft = Draft::new(registry(), &[], None, None, Ask);
        assert_eq!(draft.folder(), None);
        let meta = draft.start(own).unwrap();
        assert_eq!((meta.working_dir.as_path(), &meta.repo), (own, &None));
        assert!(meta.wants_folder, "the chat makes its folder in there");

        draft.select_folder(Some("/work/jobradar".into()));
        let meta = draft.start(own).unwrap();
        assert_eq!(meta.working_dir, Path::new("/work/jobradar"));
        assert_eq!(meta.repo.as_deref(), Some("jobradar"));
        assert!(!meta.wants_folder);

        draft.select_folder(None);
        assert!(draft.start(own).unwrap().wants_folder);
    }

    #[test]
    fn it_starts_in_the_folder_of_the_newest_chat_whatever_its_harness() {
        let mut older = in_folder(100, "/work/arc2zen", Some("arc2zen"));
        older.updated_at = 900;
        let newest = in_folder(200, "/work/jobradar", Some("jobradar"));
        let threads = [older.clone(), newest];
        let beta = Some(HarnessId::new("beta"));
        let draft = Draft::new(registry(), &threads, None, beta, Ask);
        assert_eq!(draft.folder(), Some(Path::new("/work/jobradar")));

        let mut own = in_folder(200, "/home/me/polar-code/notes", None);
        own.own_folder = true;
        let draft = Draft::new(registry(), &[older, own], None, None, Ask);
        assert_eq!(draft.folder(), None, "no repo is remembered like any other");
    }

    #[test]
    fn a_chat_from_before_with_no_repo_worked_in_the_base_folder() {
        let base = Path::new("/work");
        let threads = [in_folder(100, "/work", None)];
        let still = Draft::new(registry(), &threads, Some(base), None, Ask);
        assert_eq!(still.folder(), Some(base), "a new chat starts there too");

        let other = Some(Path::new("/code"));
        let moved = Draft::new(registry(), &threads, other, None, Ask);
        assert_eq!(moved.folder(), None, "unless the base is another by now");
        let unset = Draft::new(registry(), &threads, None, None, Ask);
        assert_eq!(unset.folder(), None);
        assert!(unset.folders(None, &[]).is_empty());
    }

    #[test]
    fn a_chats_own_folder_and_a_worktree_are_never_offered() {
        let mut parent = in_folder(100, "/home/me/polar-code/notes", None);
        parent.own_folder = true;
        let subagent = in_folder(200, "/home/me/polar-code/notes", None);
        let draft = Draft::new(registry(), &[parent, subagent], None, None, Ask);
        assert_eq!(draft.folder(), None);
        assert!(draft.folders(None, &[]).is_empty());

        let worktree = "/work/.polar-code/worktrees/jobradar/fix";
        let inside = format!("{worktree}/api");
        let mut parent = in_folder(100, &inside, Some("api"));
        parent.worktree = Some(Worktree {
            path: worktree.into(),
            source: "/work/jobradar".into(),
            branch: "polar/fix".into(),
            base: "abc".into(),
            left_at: None,
        });
        let subagent = in_folder(200, &inside, Some("api"));
        let draft = Draft::new(registry(), &[parent, subagent], None, None, Ask);
        assert_eq!(draft.folder(), Some(Path::new("/work/jobradar/api")));
        assert_eq!(
            draft.folders(None, &[]),
            [Folder::Elsewhere("/work/jobradar/api".into())]
        );
    }

    #[test]
    fn the_base_is_offered_first_and_the_rest_by_name() {
        let base = Path::new("/work");
        let threads = [
            in_folder(100, "/work/jobradar", Some("jobradar")),
            in_folder(200, "/elsewhere/blog", Some("blog")),
            in_folder(300, "/work", Some("work")),
        ];
        let draft = Draft::new(registry(), &threads, Some(base), None, Ask);
        let inside = ["arc2zen".to_owned(), "jobradar".to_owned()];
        assert_eq!(
            draft.folders(Some(base), &inside),
            [
                Folder::Base("/work".into()),
                Folder::InBase("/work/arc2zen".into()),
                Folder::Elsewhere("/elsewhere/blog".into()),
                Folder::InBase("/work/jobradar".into()),
            ]
        );
        assert_eq!(
            draft.folders(None, &[]),
            [
                Folder::Elsewhere("/elsewhere/blog".into()),
                Folder::Elsewhere("/work/jobradar".into()),
                Folder::Elsewhere("/work".into()),
            ]
        );
    }

    #[test]
    fn a_folder_that_is_gone_is_dropped() {
        let last = in_folder(100, "/work/jobradar", Some("jobradar"));
        let mut draft = Draft::new(registry(), &[last], None, None, Ask);
        draft.drop_folders_unless(|_| true);
        assert_eq!(draft.folder(), Some(Path::new("/work/jobradar")));
        draft.drop_folders_unless(|folder| folder != Path::new("/work/jobradar"));
        assert_eq!(draft.folder(), None);
        assert!(draft.folders(None, &[]).is_empty());
    }

    #[test]
    fn on_another_machine_only_what_the_base_lists_can_be_missed() {
        let base = Path::new("/work");
        let threads = [
            in_folder(100, "/elsewhere/blog", Some("blog")),
            in_folder(200, "/work/jobradar", Some("jobradar")),
        ];
        let mut draft = Draft::new(registry(), &threads, Some(base), None, Ask);
        draft.drop_folders_not_in(base, &["jobradar".into()]);
        assert_eq!(draft.folder(), Some(Path::new("/work/jobradar")));
        draft.drop_folders_not_in(base, &["arc2zen".into()]);
        assert_eq!(draft.folder(), None);
        assert_eq!(
            draft.folders(Some(base), &[]),
            [
                Folder::Base("/work".into()),
                Folder::Elsewhere("/elsewhere/blog".into()),
            ],
            "what lies elsewhere cannot be looked up from here"
        );
    }

    #[test]
    fn a_draft_from_before_names_its_repo_inside_the_base() {
        let old = r#"{"harness": "beta", "model": null, "effort": null, "repo": "jobradar"}"#;
        let old: Choices = serde_json::from_str(old).unwrap();
        let mut draft = Draft::new(registry(), &[], None, None, Ask);
        draft.restore(old.clone(), Some(Path::new("/work")));
        assert_eq!(draft.folder(), Some(Path::new("/work/jobradar")));
        let written = serde_json::to_value(draft.choices()).unwrap();
        assert_eq!(written["folder"], "/work/jobradar");
        assert!(written.get("repo").is_none());

        draft.restore(old, None);
        assert_eq!(draft.folder(), None, "with no base it cannot be found");
    }

    #[test]
    fn a_worktree_is_only_wanted_where_one_can_be_made() {
        let repository = tempfile::tempdir().unwrap();
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=A",
                "-c",
                "user.email=a@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "First",
            ],
        ] {
            let mut git = std::process::Command::new("git");
            git.current_dir(repository.path()).args(args);
            assert!(git.status().unwrap().success());
        }
        let source = Source::of(repository.path()).unwrap();

        let mut draft = Draft::new(registry(), &[], None, None, Ask);
        assert!(!draft.wants_worktree());
        draft.set_new_worktree(true);
        assert!(!draft.wants_worktree(), "nothing is known of the folder");
        draft.set_source(Some(source));
        assert!(draft.wants_worktree());
        draft.select_folder(Some("/work/jobradar".into()));
        assert!(!draft.wants_worktree(), "another folder may not have git");
        assert!(draft.may_want_worktree(), "or it may");
    }

    #[test]
    fn with_no_harness_there_is_nothing_to_start() {
        let mut draft = Draft::new(HarnessRegistry::default(), &[], None, None, Ask);
        select(&mut draft, "alpha");
        draft.select_permission_mode(Plan);
        assert!(draft.harness().is_none());
        assert!(!draft.offers_permission_modes());
        assert!(draft.permission_choices().is_empty());
        assert!(draft.start(Path::new("/work")).is_none());
    }

    #[test]
    fn the_mode_asked_for_survives_a_harness_that_lacks_it() {
        let mut draft = Draft::new(registry(), &[], None, None, Plan);
        assert_eq!(draft.permission_mode(), Plan);
        select(&mut draft, "beta");
        assert_eq!(draft.permission_mode(), Ask, "beta has no plan mode");
        select(&mut draft, "gamma");
        assert!(!draft.offers_permission_modes(), "gamma has no modes");
        select(&mut draft, "alpha");
        assert_eq!(draft.permission_mode(), Plan, "back on alpha");
    }

    #[test]
    fn a_reset_mode_applies_even_if_the_harness_in_use_lacks_it() {
        let mut draft = Draft::new(registry(), &[], None, Some(HarnessId::new("beta")), Ask);
        draft.reset_permission_mode(Plan);
        assert_eq!(draft.permission_mode(), Ask, "beta has no plan mode");
        select(&mut draft, "alpha");
        assert_eq!(draft.permission_mode(), Plan);
    }

    #[test]
    fn every_mode_the_harness_has_can_be_selected() {
        let mut draft = Draft::new(registry(), &[], None, None, Ask);
        assert_eq!(
            draft.permission_choices(),
            [Ask, AcceptEdits, Plan, FullAccess]
        );
        draft.select_permission_mode(FullAccess);
        assert_eq!(draft.permission_mode(), FullAccess);
        draft.select_permission_mode(Plan);
        assert_eq!(draft.permission_mode(), Plan);

        select(&mut draft, "beta");
        draft.select_permission_mode(AcceptEdits);
        assert_eq!(draft.permission_mode(), Ask, "beta has no such mode");
    }

    fn model(id: &str, efforts: &[Effort], default_effort: Option<Effort>) -> Model {
        Model {
            id: id.into(),
            name: id.to_uppercase(),
            description: String::new(),
            is_default: false,
            efforts: efforts.to_vec(),
            default_effort,
            toggles: Vec::new(),
        }
    }

    fn toggle(id: &str) -> Toggle {
        Toggle {
            id: id.into(),
            name: id.to_uppercase(),
            description: String::new(),
        }
    }

    fn with_models() -> Draft {
        let mut draft = Draft::new(registry(), &[], None, None, Ask);
        let mut big = model(
            "big",
            &[Effort::Low, Effort::High, Effort::Max],
            Some(Effort::High),
        );
        big.is_default = true;
        big.toggles = vec![toggle("fast"), toggle("swarm")];
        draft.set_models(
            &HarnessId::new("alpha"),
            vec![
                model("light", &[Effort::Low, Effort::High], Some(Effort::Low)),
                big,
                model("plain", &[], None),
            ],
        );
        draft
    }

    fn model_id(draft: &Draft) -> Option<&str> {
        draft.model().map(|model| model.id.as_str())
    }

    #[test]
    fn the_default_model_is_used_until_another_is_selected() {
        let mut draft = with_models();
        let alpha = HarnessId::new("alpha");
        assert_eq!(model_id(&draft), Some("big"), "the one marked default");
        draft.select_model(&alpha, Some("light"));
        assert_eq!(model_id(&draft), Some("light"));
        draft.select_model(&alpha, Some("gone"));
        assert_eq!(model_id(&draft), Some("big"), "an unknown model");

        draft.select_model(&alpha, Some("light"));
        draft.select_model(&HarnessId::new("missing"), Some("x"));
        assert_eq!(harness_id(&draft), "alpha");
        assert_eq!(
            model_id(&draft),
            Some("light"),
            "an unknown harness changes nothing"
        );

        let mut unmarked = Draft::new(registry(), &[], None, None, Ask);
        unmarked.set_models(&alpha, vec![model("a", &[], None), model("b", &[], None)]);
        assert_eq!(
            model_id(&unmarked),
            Some("a"),
            "with none marked, the first"
        );
    }

    #[test]
    fn selecting_a_model_selects_its_harness() {
        let mut draft = with_models();
        draft.select_model(&HarnessId::new("alpha"), Some("light"));
        draft.select_model(&HarnessId::new("beta"), None);
        assert_eq!(harness_id(&draft), "beta");
        assert_eq!(model_id(&draft), None, "beta lists no models");

        draft.select_harness(&HarnessId::new("alpha"));
        assert_eq!(model_id(&draft), Some("big"), "the old pick is not kept");
        draft.select_model(&HarnessId::new("alpha"), Some("light"));
        draft.select_harness(&HarnessId::new("alpha"));
        assert_eq!(
            model_id(&draft),
            Some("light"),
            "the same harness keeps its model"
        );
    }

    #[test]
    fn the_effort_is_the_models_own_default_until_one_is_selected() {
        let mut draft = with_models();
        let alpha = HarnessId::new("alpha");
        assert_eq!(draft.effort(), Some(Effort::High));
        assert_eq!(
            draft.effort_choices(),
            [Effort::Low, Effort::High, Effort::Max]
        );

        draft.select_effort(Effort::Max);
        assert_eq!(draft.effort(), Some(Effort::Max));
        draft.select_effort(Effort::Medium);
        assert_eq!(draft.effort(), Some(Effort::Max), "big has no medium");

        draft.select_model(&alpha, Some("light"));
        assert_eq!(
            draft.effort(),
            Some(Effort::Low),
            "light has no max, so its default"
        );
        draft.select_model(&alpha, Some("plain"));
        assert_eq!(draft.effort(), None, "plain has no levels at all");
        draft.select_model(&alpha, Some("big"));
        assert_eq!(
            draft.effort(),
            Some(Effort::Max),
            "back where the pick applies"
        );
    }

    #[test]
    fn a_toggle_is_off_until_switched_on_and_only_where_the_model_has_it() {
        let mut draft = with_models();
        let alpha = HarnessId::new("alpha");
        let offered: Vec<&str> = draft.toggles().iter().map(|t| t.id.as_str()).collect();
        assert_eq!(offered, ["fast", "swarm"]);
        assert!(!draft.is_on("fast"));

        draft.set_toggle("fast", true);
        draft.set_toggle("unknown", true);
        assert!(draft.is_on("fast") && !draft.is_on("unknown"));
        assert_eq!(draft.start(Path::new("/work")).unwrap().toggles, ["fast"]);

        draft.select_model(&alpha, Some("light"));
        assert!(!draft.is_on("fast"), "light has no such toggle");
        assert!(draft.start(Path::new("/work")).unwrap().toggles.is_empty());

        draft.select_model(&alpha, Some("big"));
        draft.set_toggle("fast", false);
        assert!(!draft.is_on("fast"));
    }

    #[test]
    fn it_starts_on_the_model_and_effort_of_the_newest_chat_on_its_harness() {
        let mut newest = chat("beta", 300);
        newest.model = Some("other".into());
        let mut last_alpha = chat("alpha", 200);
        last_alpha.model = Some("light".into());
        last_alpha.effort = Some(Effort::Max);
        last_alpha.toggles = vec!["fast".into()];
        let mut older_alpha = chat("alpha", 100);
        older_alpha.model = Some("plain".into());
        let threads = [older_alpha, newest, last_alpha];

        let mut draft = Draft::new(
            registry(),
            &threads,
            None,
            Some(HarnessId::new("alpha")),
            Ask,
        );
        let meta = draft.start(Path::new("/work")).unwrap();
        assert_eq!(meta.model.as_deref(), Some("light"));
        assert_eq!(
            meta.effort,
            Some(Effort::Max),
            "kept before the models are known"
        );
        assert!(meta.toggles.is_empty(), "toggles are never carried over");

        draft.set_models(
            &HarnessId::new("alpha"),
            vec![model("light", &[Effort::Low], Some(Effort::Low))],
        );
        let meta = draft.start(Path::new("/work")).unwrap();
        assert_eq!(meta.model.as_deref(), Some("light"));
        assert_eq!(
            meta.effort,
            Some(Effort::Low),
            "light has no max, so its default"
        );
    }

    #[test]
    fn starting_produces_a_thread_with_the_model_and_effort_in_effect() {
        let mut draft = with_models();
        let meta = draft.start(Path::new("/work")).unwrap();
        assert_eq!(meta.model.as_deref(), Some("big"));
        assert_eq!(meta.effort, Some(Effort::High), "the defaults, spelled out");

        draft.select_model(&HarnessId::new("alpha"), Some("light"));
        draft.select_effort(Effort::High);
        let meta = draft.start(Path::new("/work")).unwrap();
        assert_eq!(meta.model.as_deref(), Some("light"));
        assert_eq!(meta.effort, Some(Effort::High));

        let plain = Draft::new(registry(), &[], None, None, Ask);
        let meta = plain.start(Path::new("/work")).unwrap();
        assert_eq!((meta.model, meta.effort), (None, None));
    }

    #[test]
    fn starting_produces_a_thread_with_the_choices_made() {
        let mut draft = Draft::new(registry(), &[], None, None, Ask);
        draft.select_permission_mode(AcceptEdits);
        let meta = draft.start(Path::new("/work")).unwrap();
        assert_eq!(meta.harness, HarnessId::new("alpha"));
        assert_eq!(meta.permission_mode, AcceptEdits);
        assert_eq!(meta.working_dir, PathBuf::from("/work"));
        assert_eq!(meta.title, DEFAULT_TITLE);
        assert_eq!(meta.session, None);

        let mut draft = Draft::new(registry(), &[], None, None, Plan);
        select(&mut draft, "beta");
        assert_eq!(
            draft.start(Path::new("/work")).unwrap().permission_mode,
            Ask
        );
    }

    #[test]
    fn the_same_chat_starts_elsewhere_in_that_machines_folder() {
        let from = Path::new("/Users/me/git");
        let mut here = with_models();
        here.select_model(&HarnessId::new("alpha"), Some("light"));
        here.select_effort(Effort::High);
        here.select_folder(Some(from.join("polar-code")));
        here.select_permission_mode(Plan);
        assert_eq!(here.repo_in(Some(from)), Some("polar-code"));
        let chosen = here.start(Path::new("/Users/me/polar-code")).unwrap();

        let base = Path::new("/home/me/code");
        let own = Path::new("/home/me/polar-code");
        let there = with_models().start_as(&chosen, Some(from), Some(base), own);
        let there = there.unwrap();
        assert_eq!(there.working_dir, Path::new("/home/me/code/polar-code"));
        assert_eq!(
            ThreadMeta {
                working_dir: chosen.working_dir.clone(),
                ..there
            },
            chosen
        );
    }

    #[test]
    fn a_chat_with_no_repo_gets_a_folder_of_its_own_on_the_other_machine() {
        let chosen = with_models().start(Path::new("/Users/me/polar-code"));
        let chosen = chosen.unwrap();
        let own = Path::new("/home/me/polar-code");
        let there = with_models().start_as(&chosen, None, None, own).unwrap();
        assert_eq!(there.working_dir, own);
        assert!(there.wants_folder);
        assert_eq!(there.repo, None);
    }

    #[test]
    fn a_folder_goes_to_another_machine_only_by_its_name_in_the_base_folder() {
        let from = Path::new("/Users/me/git");
        let base = Path::new("/home/me/code");
        let own = Path::new("/home/me/polar-code");
        let there = |folder: &Path, from: Option<&Path>, base: Option<&Path>| {
            let mut here = with_models();
            here.select_folder(Some(folder.to_owned()));
            let chosen = here.start(Path::new("/Users/me/polar-code")).unwrap();
            let there = with_models().start_as(&chosen, from, base, own);
            there.map(|meta| meta.working_dir)
        };
        let inside = from.join("radio");
        assert_eq!(
            there(&inside, Some(from), Some(base)),
            Ok(base.join("radio"))
        );
        assert_eq!(there(&inside, Some(from), None), Err(Lacks::Repo));
        assert_eq!(there(&inside, None, Some(base)), Err(Lacks::Repo));
        assert_eq!(there(from, Some(from), Some(base)), Err(Lacks::Repo));
        let elsewhere = Path::new("/Users/me/clients/radio");
        assert_eq!(there(elsewhere, Some(from), Some(base)), Err(Lacks::Repo));

        let mut here = with_models();
        for (folder, repo) in [(from, None), (elsewhere, None), (&*inside, Some("radio"))] {
            here.select_folder(Some(folder.to_owned()));
            assert_eq!(here.repo_in(Some(from)), repo);
            assert_eq!(here.repo_in(None), None);
        }
    }

    #[test]
    fn a_chat_does_not_start_where_its_harness_model_or_mode_is_missing() {
        let alpha = HarnessId::new("alpha");
        let mut here = with_models();
        here.select_model(&alpha, Some("light"));
        let own = Path::new("/work");
        let chosen = here.start(own).unwrap();

        let mut other_models = Draft::new(registry(), &[], None, None, Ask);
        let start = |draft: &Draft, chosen: &ThreadMeta| draft.start_as(chosen, None, None, own);
        let lacks = |draft: &Draft, chosen: &ThreadMeta| start(draft, chosen).unwrap_err();
        assert_eq!(
            lacks(&other_models, &chosen),
            Lacks::Model,
            "not listed yet"
        );
        other_models.set_models(&alpha, vec![model("big", &[], None)]);
        assert_eq!(lacks(&other_models, &chosen), Lacks::Model);

        let mut only_beta = HarnessRegistry::default();
        only_beta.register(Arc::new(Stub {
            id: "beta",
            modes: &[Ask],
        }));
        let without = Draft::new(only_beta, &[], None, None, Ask);
        assert_eq!(lacks(&without, &chosen), Lacks::Harness);

        let mut narrow = HarnessRegistry::default();
        narrow.register(Arc::new(Stub {
            id: "alpha",
            modes: &[Ask],
        }));
        let mut narrow = Draft::new(narrow, &[], None, None, Ask);
        narrow.set_models(&alpha, vec![model("light", &[], None)]);
        assert!(start(&narrow, &chosen).is_ok());
        here.select_permission_mode(FullAccess);
        let risky = here.start(own).unwrap();
        assert_eq!(lacks(&narrow, &risky), Lacks::PermissionMode);
    }

    #[test]
    fn a_chat_with_no_model_chosen_takes_the_other_machines_default() {
        let own = Path::new("/work");
        let chosen = Draft::new(registry(), &[], None, None, Ask)
            .start(own)
            .unwrap();
        assert_eq!(chosen.model, None);
        let there = with_models().start_as(&chosen, None, None, own).unwrap();
        assert_eq!(there.model.as_deref(), Some("big"));
        assert_eq!(there.effort, Some(Effort::High));
    }
}
