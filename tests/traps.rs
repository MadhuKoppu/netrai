//! Pages made to fool a quote check, each with the answer an honest one gives.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;

const TRAPS: &str = include_str!("traps.txt");

fn traps() -> Vec<[&'static str; 4]> {
    let lines = TRAPS.lines().filter(|l| !l.is_empty() && !l.starts_with('#'));
    lines.map(|l| l.splitn(4, " | ").collect::<Vec<_>>().try_into().unwrap()).collect()
}

fn serve() -> String {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in server.incoming().flatten() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut first = String::new();
            let mut line = String::new();
            let _ = r.read_line(&mut first);
            while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let path = first.split(' ').nth(1).unwrap_or("/");
            let page = path[1..].parse::<usize>().ok().map(|i| format!("<!doctype html><meta charset=utf-8><title>t</title>{}", traps()[i][3]));
            let (kind, body) = if path == "/hide.css" { ("text/css", ".q{display:none}".into()) } else { ("text/html", page.unwrap_or_default()) };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

#[test]
fn no_trap_fools_the_quote_check() {
    let base = serve();
    let mut wrong = vec![];
    for (i, [name, want, quote, _]) in traps().into_iter().enumerate() {
        let o = Command::new(env!("CARGO_BIN_EXE_netrai")).args(["--allow-private", "prove", &format!("{base}/{i}"), quote]).env("NO_PROXY", "127.0.0.1").output().unwrap();
        let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{name}: {}", String::from_utf8_lossy(&o.stderr)));
        let p = &v["proofs"][0];
        let verdict = p["verdict"].as_str().unwrap();
        let got = if verdict == "visible" && p.get("caution").is_some() { "caution" } else { verdict };
        if !want.split('/').any(|w| w == got) {
            wrong.push(format!("{name}: wanted {want}, got {p}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
