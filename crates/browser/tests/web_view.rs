#[cfg(target_os = "macos")]
fn main() {
    use std::time::{Duration, Instant};

    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};
    use polar_browser::{BrowserEvent, Color, WebView};

    let page = "data:text/html,%3Ctitle%3EPolar%3C%2Ftitle%3E\
                %3Cbody%20style%3D%22background%3Argb(10%2C%2020%2C%2030)%22%3Ehi%3C%2Fbody%3E";
    let (sender, events) = async_channel::unbounded();
    let web = WebView::new(sender).expect("a web view starts on the main thread");
    web.load(page).expect("a data address loads");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    loop {
        unsafe {
            NSRunLoop::currentRunLoop().runMode_beforeDate(
                NSDefaultRunLoopMode,
                &NSDate::dateWithTimeIntervalSinceNow(0.05),
            );
        }
        while let Ok(event) = events.try_recv() {
            seen.push(event);
        }
        let state = web.page();
        let background = seen.contains(&BrowserEvent::Background(Color {
            r: 10,
            g: 20,
            b: 30,
        }));
        if state.title.as_deref() == Some("Polar") && !state.loading && background {
            assert!(seen.contains(&BrowserEvent::Started));
            assert!(seen.contains(&BrowserEvent::Changed));
            assert!(
                state
                    .url
                    .as_deref()
                    .is_some_and(|url| url.starts_with("data:"))
            );
            assert!(!state.can_go_back);
            println!("test a_page_loads_and_reports_its_title_and_color ... ok");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out; the page is {state:?} after {seen:?}"
        );
    }

    let (sender, events) = async_channel::unbounded();
    let web = WebView::new(sender).unwrap();
    web.load("http://127.0.0.1:9/").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        unsafe {
            NSRunLoop::currentRunLoop().runMode_beforeDate(
                NSDefaultRunLoopMode,
                &NSDate::dateWithTimeIntervalSinceNow(0.05),
            );
        }
        if std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event, BrowserEvent::Failed(_)))
        {
            println!("test a_server_that_is_not_running_reports_a_failure ... ok");
            break;
        }
        assert!(Instant::now() < deadline, "no failure was reported");
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
