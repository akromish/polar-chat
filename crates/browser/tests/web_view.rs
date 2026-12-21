#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use anyhow::Result;
    use async_channel::Receiver;
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};
    use polar_browser::{Action, BrowserEvent, Color, WebView};

    const PAGE: &str = r#"<!doctype html>
<title>Polar</title>
<body style="background: rgb(10, 20, 30)">
  <h1>Sign in</h1>
  <input placeholder="Your name">
  <button onclick="document.title = 'Hello ' + document.querySelector('input').value; console.log('clicked')">Greet</button>
  <script>console.log("ready")</script>
</body>"#;

    fn data_address(html: &str) -> String {
        let mut address = String::from("data:text/html;charset=utf-8,");
        for byte in html.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    address.push(byte as char)
                }
                _ => address.push_str(&format!("%{byte:02X}")),
            }
        }
        address
    }

    fn spin() {
        unsafe {
            NSRunLoop::currentRunLoop().runMode_beforeDate(
                NSDefaultRunLoopMode,
                &NSDate::dateWithTimeIntervalSinceNow(0.02),
            );
        }
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            spin();
        }
    }

    fn act(web: &WebView, action: Action) -> Result<String> {
        let slot = Rc::new(RefCell::new(None));
        web.act(&action, {
            let slot = slot.clone();
            move |result| *slot.borrow_mut() = Some(result)
        });
        until(&format!("{action:?} answers"), || slot.borrow().is_some());
        slot.take().unwrap()
    }

    fn reference(snapshot: &str, line_start: &str) -> String {
        let line = snapshot
            .lines()
            .find(|line| line.trim_start().starts_with(line_start))
            .unwrap_or_else(|| panic!("no line starting {line_start:?} in\n{snapshot}"));
        let start = line.find("[ref=").expect("the line has a reference") + 5;
        line[start..].trim_end_matches(']').to_owned()
    }

    fn loaded(web: &WebView, events: &Receiver<BrowserEvent>) -> Vec<BrowserEvent> {
        let mut seen = Vec::new();
        until("the page loads", || {
            seen.extend(std::iter::from_fn(|| events.try_recv().ok()));
            let page = web.page();
            page.title.as_deref() == Some("Polar") && !page.loading
        });
        seen
    }

    fn a_page_loads_and_reports_its_title_and_color() -> (WebView, Receiver<BrowserEvent>) {
        let (sender, events) = async_channel::unbounded();
        let web = WebView::new(sender).expect("a web view starts on the main thread");
        web.load(&data_address(PAGE)).expect("a data address loads");
        let mut seen = loaded(&web, &events);
        until("the page reports its color", || {
            seen.extend(std::iter::from_fn(|| events.try_recv().ok()));
            seen.contains(&BrowserEvent::Background(Color {
                r: 10,
                g: 20,
                b: 30,
            }))
        });
        assert!(seen.contains(&BrowserEvent::Started));
        assert!(seen.contains(&BrowserEvent::Changed));
        assert!(!web.page().can_go_back);
        (web, events)
    }

    fn an_agent_reads_and_drives_the_page(web: &WebView) {
        let snapshot = act(web, Action::Snapshot).unwrap();
        assert!(snapshot.starts_with("Page: Polar\n"), "{snapshot}");
        assert!(
            snapshot.contains("- heading \"Sign in\" [level=1]"),
            "{snapshot}"
        );
        let field = reference(&snapshot, "- textbox \"Your name\"");
        let button = reference(&snapshot, "- button \"Greet\"");

        act(
            web,
            Action::Type {
                reference: field,
                text: "Ada".into(),
                submit: false,
            },
        )
        .unwrap();
        act(web, Action::Click { reference: button }).unwrap();
        until("the click changes the title", || {
            web.page().title.as_deref() == Some("Hello Ada")
        });
        assert_eq!(web.console(), vec!["log: ready", "log: clicked"]);

        assert!(
            act(
                web,
                Action::WaitFor {
                    text: "Sign in".into(),
                    timeout_ms: 1000,
                },
            )
            .is_ok()
        );
        let missing = act(
            web,
            Action::WaitFor {
                text: "Signed out".into(),
                timeout_ms: 300,
            },
        )
        .unwrap_err();
        assert!(missing.to_string().contains("did not show"), "{missing}");
        let stale = act(
            web,
            Action::Click {
                reference: "e999".into(),
            },
        )
        .unwrap_err();
        assert!(stale.to_string().contains("Take a new snapshot"), "{stale}");
    }

    fn a_screenshot_is_a_png(web: &WebView) {
        let slot = Rc::new(RefCell::new(None));
        web.screenshot({
            let slot = slot.clone();
            move |result| *slot.borrow_mut() = Some(result)
        });
        until("the screenshot is taken", || slot.borrow().is_some());
        let png = slot.take().unwrap().expect("the page is captured");
        assert!(png.starts_with(b"\x89PNG"), "not a PNG");
    }

    fn a_server_that_is_not_running_reports_a_failure() {
        let (sender, events) = async_channel::unbounded();
        let web = WebView::new(sender).unwrap();
        web.load("http://127.0.0.1:9/").unwrap();
        until("a failure is reported", || {
            std::iter::from_fn(|| events.try_recv().ok())
                .any(|event| matches!(event, BrowserEvent::Failed(_)))
        });
    }

    pub fn run() {
        let (web, _events) = a_page_loads_and_reports_its_title_and_color();
        println!("test a_page_loads_and_reports_its_title_and_color ... ok");
        an_agent_reads_and_drives_the_page(&web);
        println!("test an_agent_reads_and_drives_the_page ... ok");
        a_screenshot_is_a_png(&web);
        println!("test a_screenshot_is_a_png ... ok");
        a_server_that_is_not_running_reports_a_failure();
        println!("test a_server_that_is_not_running_reports_a_failure ... ok");
    }
}

#[cfg(target_os = "macos")]
fn main() {
    mac::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}
