use polar_core::CodingScores;

use super::*;

const SIZE: (f32, f32) = (1100., 720.);

const LIST: &str = r#"{"data": [
    {"id": "maker/claude-opus-5.5", "benchmarks": {"artificial_analysis": {"coding_agent_index": 58}}},
    {"id": "maker/claude-fable-5.2", "benchmarks": {"artificial_analysis": {"coding_agent_index": 57.6}}},
    {"id": "maker/claude-haiku-5.5", "benchmarks": {"artificial_analysis": {"coding_agent_index": 30}}}
]}"#;

pub(super) fn score_models(options: &mut WorkspaceOptions) {
    options.find_scores = Arc::new(|| CodingScores::read(LIST));
}

fn open_scored(change: impl FnOnce(&mut WorkspaceOptions)) -> Harnessed {
    let mut app = open_workspace_changed(two_harnesses(), SIZE, |_| {}, change);
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    app
}

fn has_scores(app: &mut Harnessed) -> bool {
    let window = app.window;
    app.cx.run_until_parked();
    app.cx.update(|cx| {
        let scores = window.read(cx).known_scores();
        *scores.read(cx).scores() != CodingScores::default()
    })
}

#[test]
fn the_model_menu_shows_scores_where_they_are_known() {
    let mut app = open_scored(score_models);
    let home = app.home();
    app.window
        .update(&mut app.cx, |_, window, cx| {
            home.update(cx, |home, cx| home.open_models(window, cx));
        })
        .unwrap();
    app.save_snapshot("home-models-scores.png", SIZE);
    app.mouse(MouseMoveEvent {
        position: point(px(600.), px(266.)),
        ..Default::default()
    });
    app.cx.advance_clock(Duration::from_secs(1));
    app.save_snapshot("home-models-score-hint.png", SIZE);
    app.window
        .update(&mut app.cx, |_, window, cx| {
            crate::ui::apply_theme(crate::theme::Scheme::Light, cx);
            window.refresh();
        })
        .unwrap();
    app.save_snapshot("home-models-scores-light.png", SIZE);
}

#[test]
fn turning_scores_off_takes_them_out_of_the_menu() {
    let mut app = open_scored(score_models);
    let window = app.window;
    assert!(has_scores(&mut app));
    for (choice, shown) in [(ModelScores::Off, false), (ModelScores::On, true)] {
        app.cx.update(|cx| {
            let settings = window.read(cx).settings();
            settings.update(cx, |settings, cx| settings.choose_model_scores(choice, cx));
        });
        assert_eq!(has_scores(&mut app), shown);
    }
}
