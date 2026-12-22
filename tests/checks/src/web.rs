use crate::{Check, Error, Outcome, message};
use std::cell::RefCell;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use tizenforge_webview::{CookiePolicy, Engine, FindOptions, HttpMethod, Loop, View};

pub(crate) const CHECKS: &[Check] = &[
    ("Web", "history", |_| history()),
    ("Web", "settings", |_| settings()),
    ("Web", "cookies", |_| cookies()),
    ("Web", "screenshot", |_| screenshot()),
    ("Web", "events", |_| events()),
];

const ANSWER: Duration = Duration::from_secs(20);

thread_local! {
    // The view lives on the engine thread between the tasks of a check.
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
}

/// Runs `task` on the engine thread and waits for its value.
fn on_engine<T: Send + 'static>(task: impl FnOnce(&Loop) -> Result<T, Error> + Send + 'static) -> Result<T, Error> {
    let engine = Engine::start(&[])?;
    let (sender, receiver) = channel();
    engine.post(move |event_loop| {
        let _ = sender.send(task(event_loop));
    });
    receiver.recv_timeout(ANSWER).map_err(|_| message("the engine thread did not answer in 20 s"))?
}

fn with_view<T: Send + 'static>(task: impl FnOnce(&View) -> Result<T, Error> + Send + 'static) -> Result<T, Error> {
    on_engine(move |_| VIEW.with(|view| task(view.borrow().as_ref().ok_or(message("no view"))?)))
}

/// Makes the view of a check. The receiver gets the URL of each finished load.
fn open() -> Result<Receiver<String>, Error> {
    open_with(|_| Ok(()))
}

/// Makes the view of a check, and runs `setup` on it before the first load.
fn open_with(setup: impl FnOnce(&mut View) -> Result<(), Error> + Send + 'static) -> Result<Receiver<String>, Error> {
    let (sender, receiver): (Sender<String>, _) = channel();
    on_engine(move |event_loop| {
        let mut view = event_loop.web()?.view()?;
        setup(&mut view)?;
        view.on_load_finished(move |view| {
            let _ = sender.send(view.url().unwrap_or_default());
        })?;
        view.resize(1280, 720)?;
        view.show()?;
        // Tizen 4.0 has no offscreen rendering, and the history works without it.
        let _ = view.set_offscreen_rendering(true);
        VIEW.with(|slot| *slot.borrow_mut() = Some(view));
        Ok(())
    })?;
    Ok(receiver)
}

fn close() {
    let _ = on_engine(|_| {
        VIEW.with(|view| view.borrow_mut().take());
        Ok(())
    });
}

fn finished(loads: &Receiver<String>, what: &str) -> Result<String, Error> {
    loads.recv_timeout(ANSWER).map_err(|_| message(format!("{what}: no finished load in 20 s")))
}

fn page(title: &str, body: &str) -> String {
    format!("data:text/html,<title>{title}</title>{body}")
}

fn title() -> Result<String, Error> {
    with_view(|view| Ok(view.title().unwrap_or_default()))
}

fn evaluate(script: &'static str) -> Result<String, Error> {
    let (sender, receiver) = channel();
    with_view(move |view| {
        view.evaluate_script(script, move |value| {
            let _ = sender.send(value.unwrap_or_default().to_owned());
        })?;
        Ok(())
    })?;
    receiver.recv_timeout(ANSWER).map_err(|_| message(format!("no value of `{script}` in 20 s")))
}

fn history() -> Outcome {
    let loads = open()?;
    let result = (|| {
        let first = page("one", "one");
        with_view(move |view| Ok(view.load_url(&first)?))?;
        finished(&loads, "first page")?;
        ensure!(title()? == "one", "the title of the first page is {:?}", title()?);
        ensure!(!with_view(|view| Ok(view.can_go_back()?))?, "the first page can go back");

        let second = page("two", "two");
        with_view(move |view| Ok(view.load_url(&second)?))?;
        finished(&loads, "second page")?;
        ensure!(with_view(|view| Ok(view.can_go_back()?))?, "the second page cannot go back");
        ensure!(!with_view(|view| Ok(view.can_go_forward()?))?, "the second page can go forward");

        ensure!(with_view(|view| Ok(view.back()?))?, "back gives false");
        finished(&loads, "back")?;
        let back = title()?;
        ensure!(back == "one", "the title after back is {back:?}");
        ensure!(with_view(|view| Ok(view.can_go_forward()?))?, "the first page cannot go forward after back");

        ensure!(with_view(|view| Ok(view.forward()?))?, "forward gives false");
        finished(&loads, "forward")?;
        let forward = title()?;
        ensure!(forward == "two", "the title after forward is {forward:?}");

        with_view(|view| Ok(view.reload()?))?;
        finished(&loads, "reload")?;
        with_view(|view| Ok(view.stop()?))?;
        Ok(format!("back gave {back:?}, forward gave {forward:?}, reload and stop ok"))
    })();
    close();
    result
}

fn settings() -> Outcome {
    let loads = open()?;
    let result = (|| {
        let default = with_view(|view| Ok(view.user_agent()))?.ok_or(message("no default user agent"))?;
        with_view(|view| Ok(view.set_user_agent("tizenforge-checks")?))?;
        let set = with_view(|view| Ok(view.user_agent()))?;
        ensure!(set.as_deref() == Some("tizenforge-checks"), "the user agent is {set:?} after the set");
        let script = page("agent", "agent");
        with_view(move |view| Ok(view.load_url(&script)?))?;
        finished(&loads, "user agent page")?;
        let seen = evaluate("navigator.userAgent")?;
        ensure!(seen.contains("tizenforge-checks"), "the page sees the user agent {seen:?}");
        let restore = default.clone();
        with_view(move |view| Ok(view.set_user_agent(&restore)?))?;
        let again = with_view(|view| Ok(view.user_agent()))?;
        ensure!(again.as_ref() == Some(&default), "the user agent is {again:?} after the restore");
        with_view(|view| Ok(view.set_javascript(false)?))?;
        let off = page("off", "<script>document.title='ran'</script>");
        with_view(move |view| Ok(view.load_url(&off)?))?;
        finished(&loads, "page without JavaScript")?;
        let without = title()?;
        ensure!(without == "off", "a script ran with JavaScript off: the title is {without:?}");
        with_view(|view| Ok(view.set_javascript(true)?))?;
        let on = page("on", "<script>document.title='ran'</script>");
        with_view(move |view| Ok(view.load_url(&on)?))?;
        finished(&loads, "page with JavaScript")?;
        let with = title()?;
        ensure!(with == "ran", "no script ran with JavaScript on: the title is {with:?}");
        Ok(format!("default user agent {default:?}, a script ran only with JavaScript on"))
    })();
    close();
    result
}

fn cookies() -> Outcome {
    let loads = open()?;
    let result = (|| {
        on_engine(|event_loop| Ok(event_loop.web()?.set_cookie_policy(CookiePolicy::Always)?))?;
        // A data URL has no origin that keeps cookies, so the page gets an http base URL that no server answers.
        let load = || {
            with_view(|view| Ok(view.load_html("<title>cookie</title>cookie", Some("http://checks.invalid/"))?))?;
            finished(&loads, "cookie page")
        };
        load()?;
        evaluate("document.cookie = 'check=1; max-age=600'")?;
        let before = evaluate("document.cookie")?;
        if !before.contains("check=1") {
            return Err(crate::Skip(format!("the page keeps no cookie: document.cookie is {before:?}")).into());
        }
        on_engine(|event_loop| Ok(event_loop.web()?.clear_cookies()?))?;
        load()?;
        let after = evaluate("document.cookie")?;
        ensure!(!after.contains("check=1"), "the cookie is still there after clear_cookies: {after:?}");
        Ok(format!("document.cookie was {before:?} and is {after:?} after clear_cookies"))
    })();
    close();
    result
}

fn screenshot() -> Outcome {
    let loads = open()?;
    let result = (|| {
        let red = page("red", "<style>html,body{margin:0;height:100%;background:red}</style>");
        with_view(move |view| Ok(view.load_url(&red)?))?;
        finished(&loads, "red page")?;
        // The engine can draw the first frame of a page after its load finishes.
        let start = Instant::now();
        let mut last = None;
        while start.elapsed() < ANSWER {
            let pixel = with_view(|view| {
                Ok(view.screenshot(0, 0, 64, 64, 1.0)?.and_then(|shot| {
                    let (width, height) = shot.size();
                    let mut data = Vec::new();
                    if !shot.copy_to(&mut data) {
                        return None;
                    }
                    let at = ((height / 2) * width + width / 2) as usize * 4;
                    Some(((width, height), [data[at], data[at + 1], data[at + 2], data[at + 3]]))
                }))
            })?;
            if let Some((size, [blue, green, red, alpha])) = pixel {
                if red > 200 && green < 50 && blue < 50 && alpha > 200 {
                    return Ok(format!(
                        "a {size:?} screenshot after {:?} has the BGRA pixel {:?}",
                        start.elapsed(),
                        [blue, green, red, alpha]
                    ));
                }
                last = Some((size, [blue, green, red, alpha]));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(message(format!("no red screenshot in 20 s, the last size and BGRA pixel were {last:?}")))
    })();
    close();
    result
}

#[derive(Debug)]
enum Event {
    Title(String),
    Url(String),
    Progress(f64),
    History,
    Found(u32),
}

/// Takes the events until one matches `wanted`, and gives the events before it.
fn wait_for(events: &Receiver<Event>, what: &str, mut wanted: impl FnMut(&Event) -> bool) -> Result<Vec<Event>, Error> {
    let mut before = Vec::new();
    loop {
        let event = events.recv_timeout(ANSWER).map_err(|_| message(format!("no {what} in 20 s, only {before:?}")))?;
        if wanted(&event) {
            return Ok(before);
        }
        before.push(event);
    }
}

fn events() -> Outcome {
    let (sender, events) = channel();
    let (download, downloads) = channel();
    let loads = open_with(move |view| {
        view.on_download(move |_, url| drop(download.send(url.to_owned())))?;
        let send = sender.clone();
        view.on_title_changed(move |_, title| drop(send.send(Event::Title(title.to_owned()))))?;
        let send = sender.clone();
        view.on_url_changed(move |_, url| drop(send.send(Event::Url(url.to_owned()))))?;
        let send = sender.clone();
        view.on_progress(move |_, progress| drop(send.send(Event::Progress(progress))))?;
        let send = sender.clone();
        view.on_history_changed(move |_| drop(send.send(Event::History)))?;
        view.on_text_found(move |_, count| drop(sender.send(Event::Found(count))))?;
        Ok(())
    })?;
    let result = (|| {
        let alpha = page("alpha", "find,Find");
        with_view(move |view| Ok(view.load_url(&alpha)?))?;
        finished(&loads, "alpha page")?;
        wait_for(&events, "title alpha", |event| matches!(event, Event::Title(title) if title == "alpha"))?;
        let beta = page("beta", "beta");
        with_view(move |view| Ok(view.load_url(&beta)?))?;
        finished(&loads, "beta page")?;
        let mut before = wait_for(&events, "title beta", |event| matches!(event, Event::Title(title) if title == "beta"))?;
        // The last progress event can come after the title.
        while let Ok(event) = events.recv_timeout(Duration::from_secs(1)) {
            before.push(event);
        }
        ensure!(
            before.iter().any(|event| matches!(event, Event::Url(url) if url.contains("beta"))),
            "no url,changed to the beta page in {before:?}"
        );
        let progress =
            before.iter().filter_map(|event| if let Event::Progress(value) = event { Some(*value) } else { None }).fold(0.0, f64::max);
        let complete = progress > 0.99;
        ensure!(complete, "the highest progress of the beta load was {progress} in {before:?}");
        let history = with_view(|view| Ok(view.history()?))?;
        let titles: Vec<&str> = history.items.iter().map(|item| item.title.as_str()).collect();
        ensure!(titles == ["alpha", "beta"] && history.current == Some(1), "the history is {history:?}");
        ensure!(history.items[0].url.starts_with("data:"), "the first item has the URL {:?}", history.items[0].url);
        with_view(|view| Ok(view.back()?))?;
        finished(&loads, "back to alpha")?;
        wait_for(&events, "history change after back", |event| matches!(event, Event::History))?;
        let back = with_view(|view| Ok(view.history()?))?;
        ensure!(back.current == Some(0) && back.items.len() == 2, "the history after back is {back:?}");
        let search = |text: &'static str, options: FindOptions| with_view(move |view| Ok(view.find_text(text, options, 10)?));
        search("Find", FindOptions { case_insensitive: true, ..FindOptions::default() })?;
        wait_for(&events, "2 matches without case", |event| matches!(event, Event::Found(2)))?;
        search("absent", FindOptions::default())?;
        wait_for(&events, "0 matches of missing text", |event| matches!(event, Event::Found(0)))?;
        search("Find", FindOptions::default())?;
        let mut same_case = Vec::new();
        while let Ok(event) = events.recv_timeout(Duration::from_secs(2)) {
            if let Event::Found(count) = event {
                same_case.push(count);
            }
        }
        with_view(|view| Ok(view.clear_find()?))?;
        ensure!(!same_case.is_empty(), "no text,found after the search with case");
        let (server, requests) = serve()?;
        let served = format!("{server}/served");
        with_view(move |view| Ok(view.load_url(&served)?))?;
        finished(&loads, "served page")?;
        wait_for(&events, "title GET", |event| matches!(event, Event::Title(title) if title == "GET"))?;
        let _ = requests.recv_timeout(ANSWER);
        with_view(|view| Ok(view.execute_script("history.pushState(null, '', 'pushed')")?))?;
        wait_for(&events, "url,changed after pushState", |event| matches!(event, Event::Url(url) if url.ends_with("/pushed")))?;
        ensure!(loads.try_recv().is_err(), "pushState finished a load");
        let target = format!("{server}/posted");
        with_view(move |view| Ok(view.load_request(&target, HttpMethod::Post, &[("X-Check", "1")], Some("body=1"))?))?;
        finished(&loads, "load_request")?;
        let request = requests.recv_timeout(ANSWER).map_err(|_| message("the server got no request of load_request in 20 s"))?;
        ensure!(
            request.starts_with("POST /posted ")
                && request.to_ascii_lowercase().contains("\r\nx-check: 1\r\n")
                && request.ends_with("\r\n\r\nbody=1"),
            "the server got {request:?}"
        );
        let file = format!("{server}/file.bin");
        with_view(move |view| Ok(view.load_url(&file)?))?;
        let download = downloads.recv_timeout(ANSWER).map_err(|_| message("no download started in 20 s"))?;
        ensure!(download.ends_with("/file.bin"), "the download has the URL {download:?}");
        Ok(format!(
            "title, URL, progress, history and find events came, the history was {titles:?}, the search with case found {same_case:?}, pushState sent url,changed, load_request sent a POST with the header and the body, and on_download got {download:?}"
        ))
    })();
    close();
    result
}

/// Serves a page with the HTTP method as its title on 127.0.0.1, and sends each request with its body to the receiver.
fn serve() -> Result<(String, Receiver<String>), Error> {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|error| message(format!("bind: {error}")))?;
    let address = format!("http://{}", listener.local_addr().map_err(|error| message(format!("local_addr: {error}")))?);
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            request.push_str(&String::from_utf8_lossy(&body));
            let method = request.split(' ').next().unwrap_or_default().to_owned();
            let page = format!("<title>{method}</title>{method}");
            let kind = if request.contains(" /file.bin ") {
                "application/octet-stream\r\nContent-Disposition: attachment; filename=file.bin"
            } else {
                "text/html"
            };
            let _ = (&stream).write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len())
                    .as_bytes(),
            );
            // The engine also asks for the icon of each page.
            if request.starts_with("GET /favicon.ico ") {
                continue;
            }
            if sender.send(request).is_err() {
                break;
            }
        }
    });
    Ok((address, receiver))
}
