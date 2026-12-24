use std::thread;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use polar_terminal::{
    Command, Gesture, Key, Options, Palette, Pointer, Rgb, Size, Terminal, TerminalEvent,
};

const CELL_WIDTH: u16 = 8;
const CELL_HEIGHT: u16 = 16;

fn palette() -> Palette {
    let mut ansi = [Rgb::default(); 16];
    for (index, color) in ansi.iter_mut().enumerate() {
        *color = Rgb::new(index as u8 * 10, 100, 200);
    }
    Palette {
        foreground: Rgb::new(230, 230, 230),
        background: Rgb::new(10, 15, 20),
        cursor: Rgb::new(230, 230, 230),
        selection: Rgb::new(30, 50, 70),
        ansi,
    }
}

fn size(columns: u16, lines: u16) -> Size {
    Size {
        columns,
        lines,
        cell_width: CELL_WIDTH,
        cell_height: CELL_HEIGHT,
    }
}

fn key(name: &str) -> Key<'_> {
    Key {
        name,
        text: (name.chars().count() == 1).then_some(name),
        ..Key::default()
    }
}

fn pointer(column: u16, line: u16, right_half: bool) -> Pointer {
    let width = f32::from(CELL_WIDTH);
    Pointer {
        column,
        line,
        x: f32::from(column) * width + if right_half { width - 1. } else { 1. },
        y: f32::from(line) * f32::from(CELL_HEIGHT) + 1.,
        cell_width: width,
        height: 5. * f32::from(CELL_HEIGHT),
    }
}

fn wait_until(
    terminal: &Terminal,
    events: &Receiver<TerminalEvent>,
    seen: &mut Vec<TerminalEvent>,
    what: &str,
    mut done: impl FnMut(&Terminal, &[TerminalEvent]) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        while let Ok(event) = events.try_recv() {
            seen.push(event);
        }
        if done(terminal, seen) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting until {what}; the screen shows:\n{}",
            terminal.screen().text()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn text_and_colors_written_to_the_terminal_appear_on_its_screen() {
    let (terminal, events) = Terminal::detached(size(40, 5), &palette()).unwrap();
    terminal.feed(b"plain \x1b[31mred\x1b[0m\r\n\x1b[1;7mloud\x1b[0m!");

    let screen = terminal.screen();
    assert_eq!(screen.text(), "plain red\nloud!");
    let run = |text: &str| {
        screen
            .lines
            .iter()
            .flat_map(|line| &line.runs)
            .find(|run| run.text == text)
            .unwrap_or_else(|| panic!("no run {text:?} in {:?}", screen.lines))
            .clone()
    };
    assert_eq!(run("red").style.foreground, palette().ansi[1]);
    assert_eq!(run("red").column, 6);
    let inverse = run("loud");
    assert!(inverse.style.bold);
    assert_eq!(inverse.style.foreground, palette().background);
    assert_eq!(inverse.style.background, Some(palette().foreground));
    let cursor = screen.cursor.expect("the cursor is shown");
    assert_eq!((cursor.line, cursor.column), (1, 5));
    assert_eq!(events.try_recv(), Ok(TerminalEvent::Changed));
}

#[test]
fn a_program_can_set_the_title() {
    let (terminal, events) = Terminal::detached(size(40, 5), &palette()).unwrap();
    terminal.feed(b"\x1b]0;cargo test\x07");
    let titles: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            TerminalEvent::Title(title) => Some(title),
            _ => None,
        })
        .collect();
    assert_eq!(titles, vec!["cargo test".to_owned()]);
}

#[test]
fn dragging_across_cells_selects_their_text() {
    let (terminal, _) = Terminal::detached(size(40, 5), &palette()).unwrap();
    terminal.feed(b"hello world\r\nsecond line");
    assert!(!terminal.has_selection());

    terminal.select(Gesture::Press, pointer(0, 0, false));
    terminal.select(Gesture::Drag, pointer(4, 0, true));
    terminal.select(Gesture::Release, pointer(4, 0, true));
    assert_eq!(terminal.selection_text().as_deref(), Some("hello"));

    let screen = terminal.screen();
    let selected = &screen.lines[0].runs[0];
    assert_eq!(
        (selected.text.as_str(), selected.style.background),
        ("hello", Some(palette().selection))
    );

    terminal.select(Gesture::Press, pointer(2, 1, false));
    terminal.select(Gesture::Drag, pointer(5, 0, true));
    assert_eq!(
        terminal.selection_text().as_deref(),
        Some("world\nse"),
        "a selection dragged upward still reads top to bottom"
    );

    terminal.clear_selection();
    assert_eq!(terminal.selection_text(), None);
}

#[test]
fn a_wheel_scrolls_back_through_history() {
    let (terminal, _) = Terminal::detached(size(20, 3), &palette()).unwrap();
    for line in 0..10 {
        terminal.feed(format!("line {line}\r\n").as_bytes());
    }
    assert_eq!(terminal.screen().text(), "line 8\nline 9");
    terminal.scroll(2);
    assert_eq!(terminal.screen().text(), "line 6\nline 7\nline 8");
}

#[test]
fn a_shell_runs_in_the_terminal_and_answers_input() {
    let dir = std::env::temp_dir();
    let (terminal, events) = Terminal::spawn(Options {
        working_dir: dir,
        command: Some(Command {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "printf 'ready\\n'; read line; printf 'got %s\\n' \"$line\"".into(),
            ],
        }),
        size: size(40, 5),
        palette: palette(),
    })
    .unwrap();

    let mut seen = Vec::new();
    wait_until(
        &terminal,
        &events,
        &mut seen,
        "the shell is ready",
        |terminal, _| terminal.screen().text().contains("ready"),
    );
    for name in ["h", "i", "enter"] {
        assert!(terminal.key(&key(name)), "{name} goes to the shell");
    }
    wait_until(
        &terminal,
        &events,
        &mut seen,
        "the shell answers",
        |terminal, _| terminal.screen().text().contains("got hi"),
    );
    wait_until(
        &terminal,
        &events,
        &mut seen,
        "the shell exits",
        |_, events| events.contains(&TerminalEvent::Exited),
    );
    assert!(
        !terminal.key(&Key {
            name: "c",
            command: true,
            ..Key::default()
        }),
        "command shortcuts belong to the app"
    );
}

#[test]
fn a_command_is_run_and_everything_it_printed_can_be_read() {
    let (terminal, events) = Terminal::spawn(Options {
        working_dir: std::env::temp_dir(),
        command: Some(Command {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "stty -echo; printf '\\033[?2004hready\\n'; read -r line; seq 1 40; sleep 0.3; \
                 printf 'got %s\\n' \"$line\"; sleep 30"
                    .into(),
            ],
        }),
        size: size(40, 5),
        palette: palette(),
    })
    .unwrap();
    let mut seen = Vec::new();
    wait_until(
        &terminal,
        &events,
        &mut seen,
        "it is ready",
        |terminal, _| terminal.awaits_a_command(),
    );
    terminal.run("make all");
    wait_until(&terminal, &events, &mut seen, "it ran", |terminal, _| {
        terminal.text().contains("got")
    });
    let text = terminal.text();
    assert!(text.contains("make all"), "{text}");
    assert!(
        text.contains("\n1\n2\n"),
        "what scrolled away is there too: {text}"
    );
}

#[test]
fn a_shell_that_runs_a_program_is_not_free() {
    let (terminal, events) = Terminal::spawn(Options {
        working_dir: std::env::temp_dir(),
        command: Some(Command {
            program: "/bin/sh".into(),
            args: vec!["-i".into()],
        }),
        size: size(40, 5),
        palette: palette(),
    })
    .unwrap();
    let mut seen = Vec::new();
    assert!(!terminal.is_running_something());
    terminal.run("sleep 0.5");
    wait_until(&terminal, &events, &mut seen, "it sleeps", |terminal, _| {
        terminal.is_running_something()
    });
    wait_until(
        &terminal,
        &events,
        &mut seen,
        "it is done",
        |terminal, _| !terminal.is_running_something(),
    );
}
