use anyhow::Result;
use gpui::{AppContext as _, Context, Window};
use polar_core::{
    Activity, ChatState, HarnessId, HarnessRegistry, LeftAt, Model, ThreadId, ThreadMeta,
    ThreadStore, TitleChoice,
};
use polar_engine::office::{self, Change};
use polar_engine::{Chat, ModelLists, Office, Work};

use super::Workspace;

pub(super) struct Desk<'a, 'b> {
    workspace: &'a mut Workspace,
    window: &'a mut Window,
    cx: &'a mut Context<'b, Workspace>,
}

impl Office for Desk<'_, '_> {
    fn chats(&self) -> &[ThreadMeta] {
        self.workspace.threads.here()
    }

    fn store(&self) -> &ThreadStore {
        &self.workspace.store
    }

    fn harnesses(&self) -> &HarnessRegistry {
        &self.workspace.harnesses
    }

    fn models(&self) -> &ModelLists {
        &self.workspace.models
    }

    fn learn_models(&mut self, harness: HarnessId, models: Vec<Model>) {
        self.workspace.models_loaded(harness, models, self.cx);
    }

    fn title_choice(&self) -> (Option<&HarnessId>, &TitleChoice) {
        (
            self.workspace.default_harness.as_ref(),
            &self.workspace.title_choice,
        )
    }

    fn state(&self, id: &ThreadId) -> Option<&ChatState> {
        let open = self.workspace.open.get(id)?;
        Some(open.thread.read(self.cx).state())
    }

    fn open(&mut self, id: &ThreadId) -> Result<()> {
        self.workspace
            .ensure_open(id, self.window, self.cx)
            .map(|_| ())
    }

    fn add(&mut self, meta: ThreadMeta) -> Result<()> {
        let open = self
            .workspace
            .open_thread(meta.clone(), self.window, self.cx)?;
        self.workspace.open.insert(meta.id.clone(), open);
        self.workspace.threads.add(meta);
        self.cx.notify();
        Ok(())
    }

    fn withdraw(&mut self, id: &ThreadId) {
        self.workspace.open.remove(id);
        self.workspace.threads.remove(id);
        if let Some(tools) = &mut self.workspace.app_tools {
            tools.forget(id);
        }
        self.cx.notify();
    }

    fn with_chat(&mut self, id: &ThreadId, run: &mut dyn FnMut(&mut Chat)) -> Option<String> {
        self.workspace.with_chat(id, run, self.cx)
    }

    fn change_closed(&mut self, id: &ThreadId, change: &mut dyn FnMut(&mut ThreadMeta) -> bool) {
        self.workspace.change_closed(id, change, self.cx);
    }

    fn in_background(&mut self, work: Work) {
        let done = self.cx.background_spawn(async move { work() });
        self.cx
            .spawn_in(self.window, async move |this, cx| {
                let then = done.await;
                this.update_in(cx, |workspace, window, cx| {
                    then(&mut workspace.desk(window, cx));
                })
                .ok();
            })
            .detach();
    }

    fn report(&mut self, problem: String) {
        self.workspace.problem = Some(problem.into());
        self.cx.notify();
    }
}

impl Workspace {
    pub(super) fn desk<'a, 'b>(
        &'a mut self,
        window: &'a mut Window,
        cx: &'a mut Context<'b, Self>,
    ) -> Desk<'a, 'b> {
        Desk {
            workspace: self,
            window,
            cx,
        }
    }

    fn with_chat(
        &mut self,
        id: &ThreadId,
        run: &mut dyn FnMut(&mut Chat),
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let thread = self.open.get(id)?.thread.clone();
        thread.update(cx, |thread, cx| thread.run(cx, run));
        let thread = thread.read(cx);
        let problem = thread.problem().map(|problem| problem.to_string());
        self.threads.update(thread.state().meta().clone());
        cx.notify();
        problem
    }

    fn change_closed(
        &mut self,
        id: &ThreadId,
        change: &mut dyn FnMut(&mut ThreadMeta) -> bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut meta) = self.threads.get(id).cloned() else {
            return;
        };
        if !change(&mut meta) {
            return;
        }
        if let Err(error) = self.store.save_meta(&meta) {
            self.problem = Some(format!("Could not save \"{}\": {error:#}", meta.title).into());
        }
        self.threads.replace(meta);
        cx.notify();
    }

    pub(super) fn change(&mut self, id: &ThreadId, change: &Change, cx: &mut Context<Self>) {
        if self.machine_of(id).is_some() {
            return self.change_there(id, change, cx);
        }
        match self.open.contains_key(id) {
            true => {
                self.with_chat(id, &mut |chat| change.while_open(chat), cx);
            }
            false => self.change_closed(id, &mut |meta| change.while_closed(meta), cx),
        }
    }

    pub(super) fn keep_left_at(&mut self, id: &ThreadId, left_at: &LeftAt, cx: &mut Context<Self>) {
        match self.open.contains_key(id) {
            true => {
                self.with_chat(id, &mut |chat| chat.set_left_at(left_at.clone()), cx);
            }
            false => self.change_closed(id, &mut |meta| meta.set_left_at(left_at.clone()), cx),
        }
    }

    pub(super) fn is_busy(&self, id: &ThreadId, cx: &gpui::App) -> bool {
        self.glance(id, cx).busy
    }

    pub(super) fn activity(&self, id: &ThreadId, cx: &gpui::App) -> Activity {
        self.glance(id, cx).activity
    }

    pub(super) fn stop_chat(&mut self, id: &ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        match self.machine_of(id).is_some() {
            true => self.stop_there(id, window, cx),
            false => {
                office::stop_chat(&mut self.desk(window, cx), id);
            }
        }
    }
}
