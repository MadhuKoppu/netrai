//! Several actions given at once, in words: `fill Email = ann@example.com`, `click Sign in`.

use crate::extract::Control;
use crate::page::{Outcome, Tab};
use std::time::Duration;

pub const HELP: &str = "a step is one of: open URL, click NAME, confirm NAME, fill NAME = VALUE, press KEY, press KEY in NAME, wait TEXT, back";

#[derive(Debug, PartialEq)]
enum Step<'a> {
    Open(&'a str),
    /// Click, and with `true` answer OK if the page asks for confirmation.
    Click(&'a str, bool),
    Fill(&'a str, &'a str),
    Press(&'a str, Option<&'a str>),
    Wait(&'a str),
    Back,
}

fn parse(line: &str) -> Result<Step<'_>, String> {
    let (verb, rest) = line.trim().split_once(char::is_whitespace).unwrap_or((line.trim(), ""));
    let rest = rest.trim();
    let bad = || format!("cannot read the step \"{verb}\"; {HELP}");
    Ok(match verb.to_ascii_lowercase().as_str() {
        "back" if rest.is_empty() => Step::Back,
        _ if rest.is_empty() => return Err(bad()),
        "open" => Step::Open(rest),
        "click" => Step::Click(rest, false),
        "confirm" => Step::Click(rest, true),
        "fill" => {
            let (name, value) = rest.split_once(" = ").or_else(|| rest.strip_suffix(" =").map(|n| (n, ""))).or_else(|| rest.split_once('=')).ok_or_else(bad)?;
            Step::Fill(name.trim(), value.trim())
        }
        "press" => match rest.split_once(" in ") {
            Some((key, name)) => Step::Press(key.trim(), Some(name.trim())),
            None => Step::Press(rest, None),
        },
        "wait" => Step::Wait(unquote(rest)),
        _ => return Err(bad()),
    })
}

fn unquote(s: &str) -> &str {
    s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).filter(|s| !s.is_empty()).unwrap_or(s)
}

fn plain(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    s.trim_end_matches([':', '*', ' ', '…']).to_string()
}

fn takes_text(kind: &str) -> bool {
    matches!(kind, "textbox" | "password" | "select" | "checkbox" | "radio" | "switch" | "combobox" | "file")
}

/// The number of the control that a step names. Never guesses between two that fit.
fn pick(all: &[Control], name: &str, fill: bool) -> Result<usize, String> {
    if let Ok(n) = name.parse() {
        return Ok(n);
    }
    let want = plain(unquote(name));
    let usable: Vec<&Control> = all.iter().filter(|c| !fill || takes_text(&c.kind)).collect();
    let mut fit: Vec<&Control> = usable.iter().copied().filter(|c| plain(&c.name) == want).collect();
    if fit.is_empty() && !want.is_empty() {
        fit = usable.iter().copied().filter(|c| plain(&c.name).contains(&want)).collect();
    }
    // A picture and its caption often lead to the same place.
    if let [first, rest @ ..] = &fit[..]
        && (rest.is_empty() || (first.href.is_some() && rest.iter().all(|c| c.href == first.href)))
    {
        return Ok(first.number);
    }
    let list = |c: &[&Control]| c.iter().take(8).map(|c| format!("[{} {} \"{}\"]", c.number, c.kind, c.name)).collect::<Vec<_>>().join(" ");
    if fit.is_empty() {
        let there = if usable.is_empty() { String::new() } else { format!("; there are {}{}", list(&usable), if usable.len() > 8 { " and more" } else { "" }) };
        return Err(format!("no {} is called \"{}\"{there}", if fill { "field" } else { "control" }, unquote(name)));
    }
    Err(format!("{} controls fit \"{}\", so give the number of one: {}", fit.len(), unquote(name), list(&fit)))
}

/// What came of a list of steps.
pub struct Done {
    /// A line for each step taken.
    pub report: Vec<String>,
    /// Why it stopped early.
    pub error: Option<String>,
}

/// Take steps in order until one fails or leads to a page that could not be read.
pub fn run(t: &mut Tab, steps: &[String]) -> Done {
    let mut done = Done { report: vec![], error: None };
    let parsed = match steps.iter().map(|s| parse(s)).collect::<Result<Vec<_>, _>>() {
        // Better to do nothing than half of something mistyped.
        Err(e) => {
            done.error = Some(format!("{e}. No step was taken"));
            return done;
        }
        Ok(p) => p,
    };
    for (i, step) in parsed.iter().enumerate() {
        // The value may be a password, so it is not repeated.
        let label = match step {
            Step::Fill(name, _) => format!("fill {name}"),
            _ => steps[i].trim().to_string(),
        };
        let left = parsed.len() - i - 1;
        let rest = if left > 0 { format!(". Steps not taken: {left}") } else { String::new() };
        match take(t, step) {
            Err(e) => {
                done.error = Some(format!("step {} ({label}) failed: {e}{rest}", i + 1));
                return done;
            }
            Ok(said) => {
                let said: Vec<&str> = said.lines().take_while(|l| l.starts_with('(') || *l == "nothing on the page changed").collect();
                done.report.push(format!("{}. {label}{}{}", i + 1, if said.is_empty() { "" } else { ": " }, said.join(" ")));
            }
        }
        let o = t.outcome();
        if left > 0 && matches!(o, Outcome::BotCheck | Outcome::RateLimited | Outcome::NotFound | Outcome::HttpError) {
            done.error = Some(format!("stopped after step {} ({label}), which led to a page that could not be read: {}{rest}", i + 1, o.name()));
            return done;
        }
    }
    done
}

fn take(t: &mut Tab, step: &Step) -> Result<String, String> {
    let find = |t: &mut Tab, name: &str, fill| pick(&t.controls(), name, fill);
    match *step {
        Step::Open(url) => t.open(url).map(|_| String::new()),
        Step::Click(name, yes) => {
            let n = find(t, name, false)?;
            t.accept_dialogs(yes);
            let r = t.click(n);
            t.accept_dialogs(false);
            r
        }
        Step::Fill(name, value) => {
            let n = find(t, name, true)?;
            t.fill(n, value)
        }
        Step::Press(key, name) => {
            let n = name.map(|name| find(t, name, false)).transpose()?;
            t.press(key, n)
        }
        Step::Wait(text) => match t.wait(None, Some(text), Duration::from_secs(10))? {
            true => Ok(String::new()),
            false => Err("that text did not appear within 10 seconds".into()),
        },
        Step::Back => t.travel(-1).map(|_| String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steps() {
        assert_eq!(parse("fill Email = a=b"), Ok(Step::Fill("Email", "a=b")));
        assert_eq!(parse("fill 3=x"), Ok(Step::Fill("3", "x")));
        assert_eq!(parse("fill Note = "), Ok(Step::Fill("Note", "")));
        assert_eq!(parse(" Click  Sign in "), Ok(Step::Click("Sign in", false)));
        assert_eq!(parse("press Enter in Search"), Ok(Step::Press("Enter", Some("Search"))));
        assert!(parse("click").is_err() && parse("buy milk").is_err() && parse("fill Email").is_err());
    }

    #[test]
    fn never_guesses_between_controls() {
        let c = |number, kind: &str, name: &str, href: Option<&str>| Control { number, kind: kind.into(), name: name.into(), href: href.map(String::from) };
        let all = [c(1, "textbox", "Email *", None), c(2, "button", "Save", None), c(3, "button", "Save and close", None), c(4, "link", "Lamp", Some("/l")), c(5, "link", "Lamp", Some("/l")), c(6, "button", "Delete", None), c(7, "button", "Delete", None), c(8, "link", "Email", Some("/m"))];
        assert_eq!(pick(&all, "email", true), Ok(1));
        assert_eq!(pick(&all, "Save", false), Ok(2));
        assert_eq!(pick(&all, "\"and close\"", false), Ok(3));
        assert_eq!(pick(&all, "lamp", false), Ok(4));
        assert_eq!(pick(&all, "7", false), Ok(7));
        assert!(pick(&all, "Delete", false).unwrap_err().contains("[7 button \"Delete\"]"));
        assert!(pick(&all, "Email", false).is_err() && pick(&all, "Phone", true).is_err());
    }
}
