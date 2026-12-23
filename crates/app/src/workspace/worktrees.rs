use std::path::PathBuf;
use std::time::Duration;

use gpui::{AppContext, AsyncApp, Context, WeakEntity};
use polar_core::{CompletedWorktrees, LeftAt, SetAside, ThreadId, Worktree, now_millis, worktree};

use super::Workspace;

const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);

impl Workspace {
    pub(super) fn keep_worktrees_tidy(&self, base: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async move { worktree::finish_removals(&base) })
                .await;
            while put_away_what_is_due(&this, cx).await.is_ok() {
                cx.background_executor().timer(LOOK_EVERY).await;
            }
        })
        .detach();
    }

    pub(super) fn choose_completed_worktrees(
        &mut self,
        choice: CompletedWorktrees,
        cx: &mut Context<Self>,
    ) {
        self.completed_worktrees = choice;
        cx.spawn(async move |this, cx| put_away_what_is_due(&this, cx).await.ok())
            .detach();
    }

    fn worktrees_due(&self, cx: &Context<Self>) -> Vec<(ThreadId, Worktree)> {
        if self.completed_worktrees == CompletedWorktrees::Keep {
            return Vec::new();
        }
        worktree::due(&self.threads, now_millis(), |chat| {
            self.open.get(chat).is_some_and(|open| {
                !open.thread.read(cx).runtime().is_at_rest() || open.panel.read(cx).has_terminal()
            })
        })
    }

    fn set_aside(
        &mut self,
        chat: &ThreadId,
        left_at: LeftAt,
        cx: &mut Context<Self>,
    ) -> Option<SetAside> {
        let due = self.worktrees_due(cx);
        let (_, worktree) = due.into_iter().find(|(due, _)| due == chat)?;
        self.change_chat(
            chat,
            |thread, cx| thread.set_left_at(left_at.clone(), cx),
            |meta| meta.set_left_at(left_at.clone()),
            cx,
        );
        let saved = self.store.load_meta(chat)?.worktree?.left_at;
        if saved != Some(left_at) {
            return None;
        }
        for open in self.open.values() {
            open.thread.update(cx, |thread, _| {
                let folder = &thread.runtime().meta().working_dir;
                if folder.starts_with(&worktree.path) {
                    thread.end_session();
                }
            });
        }
        worktree.set_aside().ok()
    }
}

async fn put_away_what_is_due(
    workspace: &WeakEntity<Workspace>,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    for (chat, worktree) in workspace.update(cx, |this, cx| this.worktrees_due(cx))? {
        let looked = cx.background_spawn(async move { worktree.ready_to_go() });
        let Some(left_at) = looked.await else {
            continue;
        };
        let aside = workspace.update(cx, |this, cx| this.set_aside(&chat, left_at, cx))?;
        if let Some(aside) = aside {
            cx.background_spawn(async move { aside.finish() })
                .await
                .ok();
        }
    }
    Ok(())
}
