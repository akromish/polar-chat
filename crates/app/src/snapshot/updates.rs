use polar_core::{Channel, Feed, How, Installed, InstalledBy, Offer, SessionRef, Version, Way};

use super::chats::Crew;
use super::machines::{Pc, wait_for_status};
use super::*;
use crate::updates_view::Target;

const SIZE: (f32, f32) = (1100., 720.);
const OLD: Version = Version::new(2, 1, 352);
const NEW: Version = Version::new(2, 1, 357);
const BY_HAND: &str = "brew upgrade --cask claude-code@latest";

pub(super) struct Dated {
    crew: Crew,
    version: Mutex<Version>,
    how: How,
    fails: bool,
}

impl Dated {
    pub(super) fn new(how: How) -> Self {
        Self {
            crew: Crew::default(),
            version: Mutex::new(OLD),
            how,
            fails: false,
        }
    }
}

impl Harness for Dated {
    fn id(&self) -> HarnessId {
        self.crew.id()
    }

    fn name(&self) -> &str {
        self.crew.name()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            ..self.crew.capabilities()
        }
    }

    fn models(&self) -> anyhow::Result<Vec<Model>> {
        let mut models = self.crew.models()?;
        if *self.version.lock().unwrap() == OLD {
            models.retain(|model| model.name != "Fable 5.2");
        }
        Ok(models)
    }

    fn installed(&self) -> anyhow::Result<Option<Installed>> {
        Ok(Some(Installed {
            version: *self.version.lock().unwrap(),
            by: InstalledBy::Itself,
            channel: Channel::Latest,
        }))
    }

    fn way_to_update(&self, _: &Installed) -> Option<Way> {
        Some(Way {
            feed: Feed::text("https://example.com"),
            how: self.how,
        })
    }

    fn update(&self, wanted: Version) -> anyhow::Result<Version> {
        if self.fails {
            anyhow::bail!(
                "The update ran, but the version is still {OLD}.\nFailed to fetch version"
            );
        }
        *self.version.lock().unwrap() = wanted;
        Ok(wanted)
    }

    fn start(&self, options: SessionOptions) -> anyhow::Result<SessionHandle> {
        self.crew.start(options)
    }
}

pub(super) fn offer_new(options: &mut WorkspaceOptions) {
    options.find_offer = Arc::new(|harness| {
        let Some(installed) = harness.installed()? else {
            return Ok(None);
        };
        let way = harness.way_to_update(&installed);
        Ok(way.and_then(|way| Offer::of(&installed, &way, NEW)))
    });
}

fn open_dated(harness: Arc<Dated>) -> Harnessed {
    let mut app = open_workspace_changed(vec![harness], SIZE, |_| {}, offer_new);
    wait_for_offer(&mut app);
    app
}

fn wait_for_offer(app: &mut Harnessed) {
    let window = app.window;
    app.wait_until("the update is offered", |cx| {
        let updates = window.read(cx).updates();
        updates.read(cx).offer_for(None, "claude").is_some()
    });
}

fn open_updates(app: &mut Harnessed) {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_updates(window, cx)
        })
        .unwrap();
    app.cx.run_until_parked();
}

fn reported(session: &str) -> HarnessEvent {
    HarnessEvent::SessionUpdated {
        session: SessionRef {
            native_id: session.into(),
            resume_cursor: None,
        },
    }
}

fn update(app: &mut Harnessed) {
    update_on(app, None);
}

fn update_on(app: &mut Harnessed, machine: Option<&str>) {
    let target = Target {
        machine: machine.map(str::to_owned),
        harness: HarnessId::new("claude"),
    };
    app.window
        .update(&mut app.cx, |workspace, _, cx| {
            let updates = workspace.updates();
            updates.update(cx, |updates, cx| updates.update_harness(&target, cx));
        })
        .unwrap();
}

fn wait_for_the_new_version(app: &mut Harnessed) {
    let window = app.window;
    app.wait_until("the harness is updated", |cx| {
        let updates = window.read(cx).updates();
        updates.read(cx).updated_to(None, "claude") == Some(NEW)
    });
}

#[test]
fn an_update_is_offered_run_and_brings_the_new_models() {
    let mut app = open_dated(Arc::new(Dated::new(How::ByTheApp)));
    let window = app.window;
    let home = app.home();
    app.save_snapshot("updates-button.png", SIZE);
    open_updates(&mut app);
    app.save_snapshot("updates.png", SIZE);

    update(&mut app);
    app.save_frame("updates-running.png", SIZE);
    wait_for_the_new_version(&mut app);
    app.save_snapshot("updates-done.png", SIZE);
    app.wait_until("the new model is listed", |cx| {
        let models = home.read(cx).model_names();
        models.iter().any(|name| name == "Fable 5.2")
    });
    app.cx.update(|cx| {
        let updates = window.read(cx).updates();
        assert!(!updates.read(cx).has_offers(), "the button goes");
    });

    open_updates(&mut app);
    app.cx.update(|cx| {
        let updates = window.read(cx).updates();
        assert_eq!(updates.read(cx).updated_to(None, "claude"), None);
    });
    app.save_snapshot("updates-none.png", SIZE);
}

#[test]
fn a_failed_update_says_why_and_can_be_tried_again() {
    let mut app = open_dated(Arc::new(Dated {
        fails: true,
        ..Dated::new(How::ByTheApp)
    }));
    let window = app.window;
    open_updates(&mut app);
    update(&mut app);
    app.wait_until("the update fails", |cx| {
        let updates = window.read(cx).updates();
        updates.read(cx).problem_of(None, "claude").is_some()
    });
    app.cx.update(|cx| {
        let updates = window.read(cx).updates();
        assert!(updates.read(cx).has_offers());
    });
    app.save_snapshot("updates-failed.png", SIZE);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.save_snapshot("updates-failed-light.png", SIZE);
}

#[test]
fn what_another_program_installed_is_only_updated_by_hand() {
    let mut app = open_dated(Arc::new(Dated::new(How::ByHand(BY_HAND))));
    let window = app.window;
    open_updates(&mut app);
    update(&mut app);
    app.cx.run_until_parked();
    app.cx.update(|cx| {
        let updates = window.read(cx).updates();
        let updates = updates.read(cx);
        assert_eq!(updates.updated_to(None, "claude"), None);
        assert_eq!(updates.offer_for(None, "claude").unwrap().installed, OLD);
    });
    app.save_snapshot("updates-by-hand.png", SIZE);
}

#[test]
fn a_chat_moves_to_the_new_version_once_it_is_at_rest() {
    let harness = Arc::new(Dated::new(How::ByTheApp));
    let crew = harness.crew.clone();
    let mut app = open_dated(harness);

    let (_, idle_view) = app.start_chat("Fix the build");
    crew.emit(0, [reported("idle")]);
    crew.reply(0, "It was a typo.");
    app.cx.run_until_parked();
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    let (working, working_view) = app.start_chat("Write the docs");
    crew.emit(1, [reported("working")]);
    app.cx.run_until_parked();

    open_updates(&mut app);
    update(&mut app);
    wait_for_the_new_version(&mut app);
    crew.reply(1, "Done.");
    app.wait_until("the turn that ran has ended", |cx| {
        !working.read(cx).state().is_working()
    });
    app.cx.update(|cx| {
        let items = working.read(cx).state().transcript().items();
        let is_done = |kind: &ItemKind| matches!(kind, ItemKind::AssistantMessage { text } if text == "Done.");
        assert!(items.iter().any(|item| is_done(&item.kind)));
    });
    for (at, view, session) in [(2, idle_view, "idle"), (3, working_view, "working")] {
        app.type_in_chat(&view, "And now the tests");
        let members = crew.0.lock().unwrap();
        assert_eq!(members.len(), at + 1, "a new session is started");
        let resumed = members[at].options.resume.as_ref().unwrap();
        assert_eq!(resumed.native_id, session);
    }
}

#[test]
fn a_harness_on_another_machine_is_updated_from_here() {
    let pc = Pc::with(Arc::new(Dated::new(How::ByTheApp)));
    let mut app = open_workspace_changed(
        vec![Arc::new(Dated::new(How::ByHand(BY_HAND)))],
        SIZE,
        |_| {},
        |options| {
            pc.known()(options);
            offer_new(options);
        },
    );
    let window = app.window;
    let offered = |cx: &App, machine: Option<&str>| {
        let updates = window.read(cx).updates();
        updates.read(cx).offer_for(machine, "claude")
    };
    app.wait_until("both are offered", |cx| {
        offered(cx, None).is_some() && offered(cx, Some("pc")).is_some()
    });
    app.cx.update(|cx| {
        let there = offered(cx, Some("pc")).unwrap();
        assert_eq!(there.how, How::ByTheApp);
        assert_eq!(there.installed, OLD);
    });
    open_updates(&mut app);
    app.save_snapshot("updates-machines.png", SIZE);

    update_on(&mut app, Some("pc"));
    app.wait_until("it is updated there", |cx| {
        let updates = window.read(cx).updates();
        updates.read(cx).updated_to(Some("pc"), "claude") == Some(NEW)
    });
    app.cx.update(|cx| {
        assert!(offered(cx, None).is_some(), "the one here is another");
    });
    app.save_snapshot("updates-machines-done.png", SIZE);

    pc.unplug();
    wait_for_status(&mut app, "timed out");
    open_updates(&mut app);
    app.save_snapshot("updates-machines-offline.png", SIZE);
}

#[test]
fn nothing_is_asked_or_offered_while_the_setting_is_off() {
    let mut app = open_dated(Arc::new(Dated::new(How::ByTheApp)));
    let window = app.window;
    let choose = |app: &mut Harnessed, checks: UpdateChecks| {
        app.cx.update(|cx| {
            let settings = window.read(cx).settings();
            settings.update(cx, |settings, cx| settings.choose_update_checks(checks, cx));
        });
        app.cx.run_until_parked();
    };
    choose(&mut app, UpdateChecks::Off);
    app.cx.advance_clock(Duration::from_secs(2 * 60 * 60));
    app.cx.run_until_parked();
    app.cx.update(|cx| {
        let updates = window.read(cx).updates();
        assert!(!updates.read(cx).has_offers());
    });
    choose(&mut app, UpdateChecks::On);
    wait_for_offer(&mut app);
}
