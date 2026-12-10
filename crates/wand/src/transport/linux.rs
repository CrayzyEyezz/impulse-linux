use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use ureq::Agent;

use super::{Request, Response, offline};

const CHROME_WAIT: Duration = Duration::from_secs(60);

static AGENT: LazyLock<Agent> = LazyLock::new(|| {
    Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(super::BROWSER.to_owned())
        .timeout_global(Some(std::time::Duration::from_secs(120)))
        .max_idle_connections(16)
        .max_idle_connections_per_host(12)
        .max_idle_age(std::time::Duration::from_secs(90))
        .build()
        .into()
});
static CHROME_LOCK: Mutex<()> = Mutex::new(());
static FETCH_ID: AtomicU64 = AtomicU64::new(0);

const MAX_BODY: u64 = 1 << 20;

pub(super) fn fetch(request: Request) -> Result<Response> {
    let mut builder = http::Request::builder().method(request.method.as_str()).uri(request.url.as_str());
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let body = request.body.clone().unwrap_or_default();
    let wire = builder.body(body).context("build Wand request")?;
    let mut response = AGENT.run(wire).map_err(|e| offline(&format!("Wand request failed: {e}")))?;
    let status = response.status().as_u16();
    let body =
        response.body_mut().with_config().limit(MAX_BODY).read_to_string().map_err(|e| offline(&format!("Wand reply unreadable: {e}")))?;
    let mut response = Response { status, body };
    if request.method == "GET" && challenged(response.status, &response.body) {
        log::debug!("Wand request met a browser check");
        match chrome_fetch(&request) {
            Ok(got) => response = got,
            Err(e) => log::warn!("Wand browser check failed: {e:#}"),
        }
    }
    Ok(response)
}

fn challenged(status: u16, body: &str) -> bool {
    status == 403 && (body.contains("Just a moment") || body.contains("cf-challenge") || body.contains("challenges.cloudflare.com"))
}

fn chrome_fetch(request: &Request) -> Result<Response> {
    let _guard = CHROME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cache = env::var_os("HOME").map(PathBuf::from).unwrap_or_else(env::temp_dir).join(".cache").join("impulse");
    let profile = cache.join("wemod-chrome");
    fs::create_dir_all(&profile).context("create browser check profile")?;
    let _ = fs::set_permissions(&profile, fs::Permissions::from_mode(0o700));
    let id = FETCH_ID.fetch_add(1, Ordering::SeqCst) + 1;
    let page = profile.join(format!("fetch-{}-{id}.html", std::process::id()));
    let uri = url::Url::from_file_path(&page).map_err(|_| anyhow!("browser check page is not a file URL"))?;
    let options = json!({ "method": request.method, "headers": request.headers, "body": request.body });
    let html = format!(
        "<!doctype html><html><body><pre id=\"out\">PENDING</pre><script>fetch({},{}).then(async r => {{ document.getElementById('out').textContent = 'OK:' + r.status + ':' + (await r.text()); }}).catch(e => {{ document.getElementById('out').textContent = 'ERR:' + e; }});</script></body></html>",
        js_string(&json!(request.url))?,
        js_string(&options)?
    );
    fs::write(&page, html).context("write browser check page")?;
    let _ = fs::set_permissions(&page, fs::Permissions::from_mode(0o600));
    let result = run_chrome(&profile, &uri);
    let _ = fs::remove_file(&page);
    let dom = result?;
    parse_dom(&dom).context("browser check did not return a response")
}

fn js_string(value: &Value) -> Result<String> {
    Ok(serde_json::to_string(value)?.replace('<', "\\u003c").replace('>', "\\u003e"))
}

fn run_chrome(profile: &Path, page: &url::Url) -> Result<String> {
    let profile = profile.canonicalize().unwrap_or_else(|_| profile.to_path_buf());
    let mut commands = Vec::new();
    match super::browser::bundled() {
        Ok(Some(shell)) => commands.push((shell, Vec::new())),
        Ok(None) => {}
        Err(e) => log::warn!("bundled browser: {e:#}"),
    }
    if let Some(flatpak) = find_program("flatpak") {
        commands.push((flatpak, vec!["run".to_owned(), format!("--filesystem={}", profile.display()), "com.google.Chrome".to_owned()]));
    }
    for name in ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser"] {
        if let Some(path) = find_program(name) {
            commands.push((path, Vec::new()));
        }
    }
    let mut failure = None;
    for (program, prefix) in commands {
        let user_data = profile.join("profile");
        let mut command = Command::new(&program);
        // The package's library path would make the shell load Impulse's libraries.
        command
            .env_remove("LD_LIBRARY_PATH")
            .env_remove("LD_PRELOAD")
            .args(prefix)
            .args([
                "--headless=new",
                "--no-sandbox",
                "--disable-gpu",
                "--disable-dev-shm-usage",
                "--disable-web-security",
                "--allow-file-access-from-files",
                "--no-first-run",
                "--disable-background-networking",
                &format!("--user-data-dir={}", user_data.display()),
                "--virtual-time-budget=20000",
                "--dump-dom",
                page.as_str(),
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match run_with_timeout(command) {
            Ok(output) if output.status.success() && !output.stdout.is_empty() => {
                return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
            }
            Ok(output) => {
                let detail = brief(&output.stderr);
                failure = Some(anyhow!("browser check exited {}: {detail}", output.status));
            }
            Err(e) => failure = Some(e),
        }
    }
    Err(failure.unwrap_or_else(|| anyhow!("no browser available for the Wand check")))
}

fn brief(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("").trim().chars().take(240).collect()
}

fn find_program(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?).map(|dir| dir.join(name)).find(|path| path.is_file())
}

fn run_with_timeout(mut command: Command) -> Result<Output> {
    let mut child = command.spawn().context("start browser check")?;
    let started = Instant::now();
    loop {
        match child.try_wait()? {
            Some(_) => return child.wait_with_output().context("read browser check"),
            None if started.elapsed() >= CHROME_WAIT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(anyhow!("browser check timed out"));
            }
            None => thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn parse_dom(dom: &str) -> Option<Response> {
    let start = dom.find("id=\"out\">")? + "id=\"out\">".len();
    let end = dom[start..].find("</pre>")?;
    let value = decode(&dom[start..start + end]);
    let body = value.strip_prefix("OK:")?;
    let (status, body) = body.split_once(':')?;
    Some(Response { status: status.parse().ok()?, body: body.to_owned() })
}

fn decode(value: &str) -> String {
    value.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    #[test]
    fn posts_a_form_and_reads_the_status() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 1024];
            loop {
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0, "request ended before the body");
                bytes.extend_from_slice(&buffer[..read]);
                if String::from_utf8_lossy(&bytes).contains("grant_type=authorization_code") {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&bytes);
            assert!(request.contains("POST /auth/token"), "{request}");
            assert!(request.contains("content-type: application/x-www-form-urlencoded"), "{request}");
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
        });
        let response = fetch(Request {
            method: "POST".into(),
            url: format!("http://{address}/auth/token"),
            headers: vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())],
            body: Some("grant_type=authorization_code".into()),
        })
        .unwrap();
        server.join().unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, "ok");
    }

    #[test]
    fn reads_a_browser_check_response() {
        let dom = r#"<html><body><pre id="out">OK:200:{&quot;trainer&quot;:1}</pre></body></html>"#;
        let response = parse_dom(dom).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, r#"{"trainer":1}"#);
        assert!(parse_dom(r#"<pre id="out">PENDING</pre>"#).is_none());
        assert!(parse_dom(r#"<pre id="out">ERR:denied</pre>"#).is_none());
    }

    #[test]
    fn recognizes_a_browser_challenge() {
        assert!(challenged(403, "<title>Just a moment...</title>"));
        assert!(challenged(403, "cf-challenge-running"));
        assert!(!challenged(403, "{\"error\":\"forbidden\"}"));
        assert!(!challenged(200, "Just a moment"));
    }
}
