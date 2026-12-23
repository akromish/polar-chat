use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, Role, ScrollHandle, SharedString,
    Subscription, Task, WeakEntity, Window, div, prelude::*, px,
};
use polar_core::files::{Stamp, Tail};
use polar_core::{
    BackgroundOutcome, BackgroundRun, FileLink, ThreadId, duration_label, now_millis,
};

use crate::theme;
use crate::thread::Thread;
use crate::ui::{self, Icon, OpenFile, button, control, disclosure, pane};

const OPEN_AS_A_FILE: &str = "Open as a file";
pub const LOOK_AGAIN: Duration = Duration::from_secs(1);
const ROW_HEIGHT: f32 = 32.;
const OUTPUT_HEIGHT: f32 = 240.;
const COMMAND_HEIGHT: f32 = 96.;
const NEAR_THE_END: f32 = 8.;
const MONO_SIZE: f32 = 12.;
const TAIL_BYTES: u64 = 64 * 1024;
const TAIL_LINES: usize = 200;

struct Output {
    stamp: Option<Stamp>,
    text: SharedString,
    cut: bool,
    scroll: ScrollHandle,
}

struct Reading {
    run: u64,
    stamp: Option<Stamp>,
    tail: Tail,
}

pub struct BackgroundView {
    thread: Entity<Thread>,
    of_another_chat: bool,
    open: HashSet<u64>,
    seen: HashSet<u64>,
    outputs: HashMap<u64, Output>,
    focus_handle: FocusHandle,
    watch: Task<()>,
    _thread: Subscription,
}

impl BackgroundView {
    pub fn new(thread: Entity<Thread>, cx: &mut Context<Self>) -> Self {
        let _thread = cx.observe(&thread, |this, _, cx| this.follow(cx));
        let mut view = Self {
            thread,
            of_another_chat: false,
            open: HashSet::new(),
            seen: HashSet::new(),
            outputs: HashMap::new(),
            focus_handle: cx.focus_handle(),
            watch: Task::ready(()),
            _thread,
        };
        view.follow(cx);
        view.look_now(cx);
        view
    }

    pub fn of_another_chat(thread: Entity<Thread>, cx: &mut Context<Self>) -> Self {
        Self {
            of_another_chat: true,
            ..Self::new(thread, cx)
        }
    }

    pub fn chat(&self, cx: &App) -> ThreadId {
        self.thread.read(cx).state().meta().id.clone()
    }

    pub fn label(&self, cx: &App) -> SharedString {
        match self.of_another_chat {
            true => format!(
                "Background of {}",
                self.thread.read(cx).state().meta().title
            )
            .into(),
            false => "Background".into(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    #[cfg(test)]
    pub(crate) fn output(&self, run: u64) -> Option<SharedString> {
        self.outputs.get(&run).map(|output| output.text.clone())
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let work = self.thread.read(cx).state().background();
        let running: Vec<u64> = work.running().map(|run| run.number).collect();
        let known: HashSet<u64> = work
            .running()
            .chain(work.finished())
            .map(|run| run.number)
            .collect();
        for run in running {
            if self.seen.insert(run) {
                self.open.insert(run);
            }
        }
        self.outputs.retain(|run, _| known.contains(run));
        cx.notify();
    }

    fn toggle(&mut self, run: u64, cx: &mut Context<Self>) {
        self.seen.insert(run);
        if !self.open.remove(&run) {
            self.open.insert(run);
            self.look_now(cx);
        }
        cx.notify();
    }

    fn look_now(&mut self, cx: &mut Context<Self>) {
        self.watch = cx.spawn(async move |this, cx| watch(this, cx).await);
    }

    fn to_look_at(&self, cx: &App) -> Vec<(u64, PathBuf, Option<Stamp>)> {
        let work = self.thread.read(cx).state().background();
        work.running()
            .chain(work.finished())
            .filter(|run| self.open.contains(&run.number))
            .filter_map(|run| {
                let known = self.outputs.get(&run.number);
                Some((
                    run.number,
                    run.task.output.clone()?,
                    known.and_then(|output| output.stamp),
                ))
            })
            .collect()
    }

    fn show(&mut self, readings: Vec<Reading>, cx: &mut Context<Self>) {
        let is_running = !self.thread.read(cx).state().background().is_idle();
        if is_running || !readings.is_empty() {
            cx.notify();
        }
        for Reading { run, stamp, tail } in readings {
            let output = self.outputs.entry(run).or_insert_with(|| Output {
                stamp: None,
                text: SharedString::default(),
                cut: false,
                scroll: ScrollHandle::new(),
            });
            let below = output.scroll.max_offset().y + output.scroll.offset().y;
            if below <= px(NEAR_THE_END) {
                output.scroll.scroll_to_bottom();
            }
            output.stamp = stamp;
            output.text = tail.text.into();
            output.cut = tail.cut;
        }
    }

    fn render_run(&self, run: &BackgroundRun, cx: &mut Context<Self>) -> AnyElement {
        let number = run.number;
        let has_details = run.task.command.is_some() || run.task.output.is_some();
        let open = has_details && self.open.contains(&number);
        let label = div()
            .min_w_0()
            .truncate()
            .text_color(theme::text())
            .child(SharedString::from(run.task.label.clone()));
        let heading = match has_details {
            true => disclosure(("background-run", number), run.task.label.clone(), open)
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(number, cx)))
                .into_any_element(),
            false => label.into_any_element(),
        };
        let status = match run.ended.and_then(|end| end.outcome) {
            Some(BackgroundOutcome::Failed) => Some(("failed", theme::danger())),
            Some(BackgroundOutcome::Stopped) => Some(("stopped", theme::muted())),
            Some(BackgroundOutcome::Completed) | None => None,
        };
        let id = run.task.id.clone();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_h(px(ROW_HEIGHT))
                    .child(div().flex_1().min_w_0().child(heading))
                    .children(
                        status.map(|(word, color)| div().flex_none().text_color(color).child(word)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::muted())
                            .child(duration_label(run.millis(now_millis()))),
                    )
                    .when(run.is_running(), |row| {
                        row.child(
                            button(("stop-run", number), "Stop")
                                .flex_none()
                                .px_2()
                                .py_0p5()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.thread
                                        .update(cx, |thread, cx| thread.stop_background(&id, cx));
                                })),
                        )
                    }),
            )
            .when(open, |entry| entry.child(self.render_details(run)))
            .into_any_element()
    }

    fn render_details(&self, run: &BackgroundRun) -> AnyElement {
        let number = run.number;
        let command = run.task.command.clone().map(|command| {
            div()
                .id(("background-command", number))
                .max_h(px(COMMAND_HEIGHT))
                .overflow_y_scroll()
                .px_3()
                .py_2()
                .font_family(theme::MONO_FONT)
                .child(ui::selectable_text(
                    ("background-command-text", number),
                    command,
                    theme::selection(),
                ))
        });
        let output = run
            .task
            .output
            .clone()
            .map(|path| self.render_output(run, path));
        div()
            .mb_2()
            .rounded(px(theme::CARD_RADIUS))
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .overflow_hidden()
            .text_size(px(MONO_SIZE))
            .children(command)
            .children(output)
            .into_any_element()
    }

    fn render_output(&self, run: &BackgroundRun, path: PathBuf) -> AnyElement {
        let number = run.number;
        let shown = self.outputs.get(&number);
        let is_empty = shown.is_none_or(|output| output.text.is_empty());
        let body = match shown.filter(|_| !is_empty) {
            Some(output) => div()
                .id(("background-output", number))
                .max_h(px(OUTPUT_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(&output.scroll)
                .font_family(theme::MONO_FONT)
                .px_3()
                .pb_2()
                .child(ui::selectable_text(
                    ("background-output-text", number),
                    output.text.clone(),
                    theme::selection(),
                ))
                .into_any_element(),
            None => div()
                .px_3()
                .pb_2()
                .child(match run.is_running() {
                    true => "No output yet",
                    false => "No output",
                })
                .into_any_element(),
        };
        let link = FileLink { path, line: None };
        let name = match shown.is_some_and(|output| output.cut) {
            true => "Latest output",
            false => "Output",
        };
        div()
            .border_t_1()
            .border_color(theme::border())
            .text_color(theme::muted())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1p5()
                    .child(name)
                    .when(!is_empty, |heading| {
                        heading.child(
                            control(("open-output", number), Role::Link, OPEN_AS_A_FILE)
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .with_room_for_focus()
                                .rounded(px(theme::SMALL_RADIUS))
                                .hover(|link| link.text_color(theme::text()))
                                .on_click(move |_, window, cx| {
                                    window.dispatch_action(Box::new(OpenFile(link.clone())), cx);
                                })
                                .child(
                                    ui::icon(Icon::File)
                                        .size(px(theme::SMALL_ICON_SIZE))
                                        .text_color(theme::muted()),
                                )
                                .child(OPEN_AS_A_FILE),
                        )
                    }),
            )
            .child(body)
            .into_any_element()
    }
}

async fn watch(this: WeakEntity<BackgroundView>, cx: &mut gpui::AsyncApp) {
    loop {
        let wanted = this.update(cx, |this, cx| {
            (this.to_look_at(cx), this.thread.read(cx).disk())
        });
        let Ok((wanted, disk)) = wanted else {
            return;
        };
        let readings = cx
            .background_spawn(async move {
                let mut readings = Vec::new();
                for (run, path, known) in wanted {
                    let stamp = disk.stamp(path.clone()).await.ok().flatten();
                    if stamp.is_none() || stamp == known {
                        continue;
                    }
                    if let Ok(tail) = disk.tail(path, TAIL_BYTES, TAIL_LINES).await {
                        readings.push(Reading { run, stamp, tail });
                    }
                }
                readings
            })
            .await;
        if this.update(cx, |this, cx| this.show(readings, cx)).is_err() {
            return;
        }
        cx.background_executor().timer(LOOK_AGAIN).await;
    }
}

impl Render for BackgroundView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let work = self.thread.read(cx).state().background();
        let running: Vec<BackgroundRun> = work.running().cloned().collect();
        let finished: Vec<BackgroundRun> = work.finished().cloned().collect();
        let nothing_runs = running.is_empty();
        let has_finished = !finished.is_empty();
        let mut rows = |runs: Vec<BackgroundRun>| -> Vec<AnyElement> {
            runs.iter().map(|run| self.render_run(run, cx)).collect()
        };
        let (running, finished) = (rows(running), rows(finished));
        let heading = |text: &'static str| {
            div()
                .pt_1()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::muted())
                .child(text)
        };
        pane(
            "background-work",
            Role::Region,
            "Background work",
            &self.focus_handle,
        )
        .size_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .text_size(px(theme::LABEL_SIZE))
        .child(heading("Running"))
        .children(running)
        .when(nothing_runs, |list| {
            list.child(
                div()
                    .py_1p5()
                    .text_color(theme::muted())
                    .child("Nothing is running. What the agent leaves running shows up here."),
            )
        })
        .when(has_finished, |list| {
            list.child(heading("Finished").mt_4()).children(finished)
        })
    }
}
