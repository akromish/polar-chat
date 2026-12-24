use std::path::{Path, PathBuf};

use gpui::{AppContext as _, Context, Div, SharedString, Task, Window, div, prelude::*, px};
use polar_core::{Cancel, Luggage, Message, ThreadId, ThreadMeta, paths};
use polar_remote::{Bring, bring_back, take_along};

use super::{Question, Workspace};
use crate::home_view::FromHere;
use crate::theme;
use crate::thread::NOT_CONNECTED;
use crate::ui::{self, switch};

const MOST_NAMED: usize = 12;
const NOWHERE_TO_BRING_IT: &str = "There is no folder to bring it back to. Name the folder that holds your repos as working_dir in settings.json.";

pub(super) struct Packing {
    pub(super) meta: ThreadMeta,
    message: Message,
    from: FromHere,
    bring: Bring,
}

pub(super) struct Copying {
    cancel: Cancel,
    _work: Task<()>,
}

impl Packing {
    fn machine(&self) -> &str {
        self.meta.machine.as_deref().unwrap_or_default()
    }

    fn files(&self) -> &[PathBuf] {
        match self.from.is_there {
            true => &[],
            false => &self.bring.luggage.included,
        }
    }

    fn has_something_to_ask(&self) -> bool {
        !self.bring.luggage.changed.is_empty() || !self.files().is_empty()
    }

    pub(super) fn question(&self) -> String {
        format!("Send {} to {}?", self.bring.luggage.name, self.machine())
    }

    pub(super) fn consequence(&self) -> String {
        let machine = self.machine();
        match self.from.is_there {
            true => format!(
                "{machine} gets the commits it lacks, and the chat starts in a new worktree. The \
                 copy there is not touched."
            ),
            false => format!("{machine} gets a copy with its commits."),
        }
    }

    pub(super) fn more(&self) -> Vec<String> {
        let luggage = &self.bring.luggage;
        let changed = &luggage.changed;
        let count = match changed.len() {
            1 => "1 file has".to_owned(),
            count => format!("{count} files have"),
        };
        let submodules = luggage.has_submodules && !self.from.is_there;
        [
            (!changed.is_empty()).then(|| {
                format!(
                    "{count} changes that are not committed: {}.",
                    named(changed)
                )
            }),
            (!self.files().is_empty()).then(|| {
                format!(
                    "Its .worktreeinclude names files that git ignores: {}. They can hold \
                     passwords and keys.",
                    named(self.files())
                )
            }),
            submodules.then(|| "Its submodules are not copied.".to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

fn named(files: &[PathBuf]) -> String {
    let shown = files.iter().take(MOST_NAMED);
    let mut names: Vec<String> = shown.map(|file| file.display().to_string()).collect();
    if files.len() > MOST_NAMED {
        names.push(format!("and {} more", files.len() - MOST_NAMED));
    }
    names.join(", ")
}

impl Workspace {
    pub(super) fn pack(
        &mut self,
        meta: ThreadMeta,
        message: Message,
        from: FromHere,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let name = paths::file_name(&from.folder);
        self.home.update(cx, |home, cx| {
            home.starting(format!("Looking at {name}\u{2026}").into(), cx)
        });
        let folder = from.folder.clone();
        let looked = cx.background_spawn(async move { Luggage::of(&folder) });
        cx.spawn_in(window, async move |this, cx| {
            let luggage = looked.await;
            this.update_in(cx, |this, window, cx| {
                let luggage = match luggage {
                    Ok(luggage) => luggage,
                    Err(error) => return this.not_started(format!("{error:#}"), cx),
                };
                let packing = Packing {
                    bring: Bring {
                        luggage,
                        with_changes: false,
                        with_files: !from.is_there,
                    },
                    meta,
                    message,
                    from,
                };
                if !packing.has_something_to_ask() {
                    return this.send_along(packing, window, cx);
                }
                if this.asking.is_some() || this.dialog.is_some() {
                    return this.home.update(cx, |home, cx| home.given_up(cx));
                }
                this.ask(Question::Bring(Box::new(packing)), window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn not_started(&self, problem: String, cx: &mut Context<Self>) {
        self.home
            .update(cx, |home, cx| home.failed(problem.into(), cx));
    }

    pub(super) fn send_along(&mut self, packing: Packing, window: &Window, cx: &mut Context<Self>) {
        let machine = packing.machine().to_owned();
        let Some(known) = self.machine(&machine).filter(|known| known.is_online()) else {
            return self.not_started(format!("{machine} is {NOT_CONNECTED} right now."), cx);
        };
        let Packing {
            mut meta,
            message,
            from,
            bring,
        } = packing;
        let link = known.place.link.clone();
        let route = self.set_up.route(&known.place.ssh);
        let cancel = Cancel::default();
        let doing = match from.is_there {
            true => format!("Sending {} to {machine}\u{2026}", bring.luggage.name),
            false => format!("Copying {} to {machine}\u{2026}", bring.luggage.name),
        };
        self.home.update(cx, |home, cx| {
            home.copying(doing.into(), cancel.clone(), cx)
        });
        let copied = cx.background_spawn({
            let (chat, base, cancel) = (meta.id.clone(), from.base.clone(), cancel.clone());
            async move { take_along(&link, &route, &base, &chat, &bring, &cancel).await }
        });
        let work = cx.spawn_in(window, async move |this, cx| {
            let copied = copied.await;
            this.update_in(cx, |this, window, cx| {
                match copied {
                    Ok(arrived) => {
                        arrived.settle(&mut meta, &from.base);
                        this.home
                            .update(cx, |home, cx| home.copied(&machine, &arrived.repo, cx));
                        this.start_there(&machine, meta, message, window, cx);
                    }
                    Err(error) => this.not_started(format!("{error:#}"), cx),
                }
                cx.notify();
            })
            .ok();
        });
        self.copying = Some(Copying {
            cancel,
            _work: work,
        });
    }

    pub(super) fn stop_copying(&mut self, cx: &mut Context<Self>) {
        if let Some(copying) = self.copying.take() {
            copying.cancel.cancel();
        }
        self.home.update(cx, |home, cx| home.given_up(cx));
    }

    pub(super) fn change_packing(
        &mut self,
        change: impl FnOnce(&mut Bring),
        cx: &mut Context<Self>,
    ) {
        if let Some(Question::Bring(packing)) = &mut self.asking {
            change(&mut packing.bring);
            cx.notify();
        }
    }

    pub(super) fn render_packing(&self, packing: &Packing, cx: &mut Context<Self>) -> Div {
        let Bring {
            luggage,
            with_changes,
            with_files,
        } = &packing.bring;
        let (with_changes, with_files) = (*with_changes, *with_files);
        let changes = (!luggage.changed.is_empty()).then(|| {
            switch("send-changes", "Send the uncommitted changes", with_changes).on_click(
                cx.listener(|this, _, _, cx| {
                    this.change_packing(|bring| bring.with_changes = !bring.with_changes, cx)
                }),
            )
        });
        let files = (!packing.files().is_empty()).then(|| {
            switch("send-files", "Send the ignored files", with_files).on_click(cx.listener(
                |this, _, _, cx| {
                    this.change_packing(|bring| bring.with_files = !bring.with_files, cx)
                },
            ))
        });
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .children(changes)
            .children(files)
    }

    pub(super) fn can_bring_back(&self, id: &ThreadId) -> bool {
        let has_repo = self.threads.get(id).is_some_and(|meta| meta.repo.is_some());
        has_repo && self.machine_of(id).is_some_and(|known| known.is_online())
    }

    pub(super) fn bring_back(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        if self.returning.contains_key(id) || !self.can_bring_back(id) {
            return;
        }
        let Some(known) = self.machine_of(id) else {
            return;
        };
        let machine = known.machine.name.clone();
        let link = known.place.link.clone();
        let route = self.set_up.route(&known.place.ssh);
        let Some(base) = self.base.clone() else {
            self.problem = Some(NOWHERE_TO_BRING_IT.into());
            cx.notify();
            return;
        };
        let chat = id.clone();
        self.notice = Some(format!("Bringing the work back from {machine}\u{2026}").into());
        let returned = cx.background_spawn({
            let (machine, chat, base) = (machine.clone(), chat.clone(), base.clone());
            async move { bring_back(&link, &route, &machine, &chat, base).await }
        });
        let work = cx.spawn(async move |this, cx| {
            let returned = returned.await;
            this.update(cx, |this, cx| {
                this.returning.remove(&chat);
                this.notice = None;
                match returned {
                    Ok((brought, outgoing)) => {
                        let place = base.join(&brought.repo);
                        this.notice = Some(told(
                            &brought.branch,
                            brought.was_there,
                            &place,
                            outgoing.changed,
                            &machine,
                        ));
                    }
                    Err(error) => {
                        let problem = format!("Could not bring it back from {machine}: {error:#}");
                        this.problem = Some(problem.into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.returning.insert(id.clone(), work);
        cx.notify();
    }

    pub(super) fn render_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let notice = self.notice.clone()?;
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .border_t_1()
                .border_color(theme::border())
                .bg(theme::background())
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::muted())
                .child(div().flex_1().min_w_0().child(notice))
                .child(
                    ui::icon_button("close-notice", ui::Icon::Close, "Close").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        }),
                    ),
                ),
        )
    }

    #[cfg(test)]
    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn bring_back_now(&mut self, id: &ThreadId, cx: &mut Context<Self>) {
        self.bring_back(id, cx);
    }

    #[cfg(test)]
    pub(crate) fn is_asking_what_to_send(&self) -> bool {
        matches!(self.asking, Some(Question::Bring(_)))
    }

    #[cfg(test)]
    pub(crate) fn send_changes_too(&mut self, cx: &mut Context<Self>) {
        self.change_packing(|bring| bring.with_changes = true, cx);
    }
}

fn told(
    branch: &str,
    was_there: bool,
    place: &Path,
    changed: usize,
    machine: &str,
) -> SharedString {
    let place = paths::abbreviate_home(place);
    let brought = match was_there {
        true => format!("{branch} in {place} already has it all."),
        false => format!("It is now the branch {branch} in {place}."),
    };
    let left = match changed {
        0 => String::new(),
        1 => format!(" 1 file with changes that are not committed is still only on {machine}."),
        count => {
            format!(
                " {count} files with changes that are not committed are still only on {machine}."
            )
        }
    };
    format!("{brought}{left}").into()
}
