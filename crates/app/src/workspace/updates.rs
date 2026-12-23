use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Context, Window};
use polar_core::{Harness, HarnessId};

use super::{Dialog, Workspace};
use crate::updates_view::{Target, UpdatesEvent};

const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);

impl Workspace {
    pub(super) fn load_models(harness: &Arc<dyn Harness>, cx: &mut Context<Self>) {
        let id = harness.id();
        let harness = harness.clone();
        let listing = cx.background_spawn(async move { harness.models() });
        cx.spawn(async move |this, cx| {
            if let Ok(models) = listing.await {
                this.update(cx, |this, cx| this.models_loaded(id, models, cx))
                    .ok();
            }
        })
        .detach();
    }

    pub(super) fn keep_updates_known(&self, cx: &mut Context<Self>) {
        let updates = self.updates.downgrade();
        cx.spawn(async move |_, cx| {
            while updates.update(cx, |updates, cx| updates.look(cx)).is_ok() {
                cx.background_executor().timer(LOOK_EVERY).await;
            }
        })
        .detach();
    }

    pub fn open_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.updates.update(cx, |updates, cx| {
            updates.forget_finished();
            updates.look(cx);
        });
        let focus = self.updates.read(cx).focus_handle();
        self.open_dialog(Dialog::Updates, &focus, window, cx);
    }

    pub(super) fn handle_updates(
        &mut self,
        event: &UpdatesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            UpdatesEvent::Closed => self.close_dialog(window, cx),
            UpdatesEvent::Updated(Target {
                machine: None,
                harness,
            }) => self.move_to_the_new_version(harness, cx),
            UpdatesEvent::Updated(_) => {}
        }
    }

    fn move_to_the_new_version(&mut self, harness: &HarnessId, cx: &mut Context<Self>) {
        if let Some(harness) = self.harnesses.get(harness) {
            Self::load_models(&harness, cx);
        }
        for open in self.open.values() {
            open.thread.update(cx, |thread, cx| {
                thread.run(cx, &mut |chat| chat.harness_updated(harness));
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn updates(&self) -> gpui::Entity<crate::updates_view::UpdatesView> {
        self.updates.clone()
    }
}
