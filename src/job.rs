//! Reading a job posting: structured data first, then the visible page.

use crate::dom::{DOC, Dom, Id};
use crate::extract::{self, Mode};
use crate::js::Exchange;
use crate::page::{Outcome, Tab};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use url::Url;

#[derive(Debug, Default, Serialize)]
pub struct Job {
    /// "ok", "closed", "not_a_job", or a page outcome such as "login_wall".
    pub outcome: String,
    pub title: String,
    pub company: String,
    pub location: String,
    pub remote: Option<bool>,
    pub employment: String,
    pub posted: String,
    pub url: String,
    pub apply_url: String,
    pub description: String,
    pub salary: String,
    pub external_id: String,
    /// The hiring system behind the page, when it is recognised.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<System>,
    /// Where each field came from: "structured data", or the page's own words.
    pub evidence: BTreeMap<&'static str, String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct System {
    pub name: &'static str,
    /// The employer's identifier there, for use with that system's API.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<String>,
}

pub fn read(tab: &Tab) -> Result<Job, String> {
    let h = tab.world()?.host.borrow();
    let mut j = extract_job(&h.dom, &h.url, &h.exchanges, h.net.epoch_ms);
    drop(h);
    let outcome = tab.outcome();
    if outcome == Outcome::NotFound {
        j.outcome = "closed".into();
        j.evidence.insert("outcome", format!("HTTP {}", tab.status()));
    } else if outcome == Outcome::Empty && j.outcome == "ok" && !j.description.is_empty() {
        // The page shows nothing, but its structured data has the posting.
    } else if !matches!(outcome, Outcome::Ok) && j.outcome != "closed" && !(outcome == Outcome::Timeout && j.outcome == "ok") {
        j.outcome = outcome.name().into();
    }
    j.warnings = tab.warnings();
    Ok(j)
}

fn extract_job(d: &Dom, url: &Url, seen: &[Exchange], now_ms: u64) -> Job {
    let mut j = Job { url: url.to_string(), system: system(d, url, seen), ..Default::default() };
    let data = posting(d);
    if let Some(p) = &data {
        structured(&mut j, p);
        for (k, v) in [("title", &j.title), ("company", &j.company), ("location", &j.location), ("employment", &j.employment), ("posted", &j.posted), ("description", &j.description), ("salary", &j.salary), ("external_id", &j.external_id)] {
            if !v.is_empty() {
                j.evidence.insert(k, "structured data".into());
            }
        }
        if j.remote.is_some() {
            j.evidence.insert("remote", "structured data".into());
        }
    }
    let main = extract::main_content(d);
    let text = extract::render(d, main, Mode::Text, None, None);
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if j.title.is_empty() && let Some(h) = visible(d, "h1") {
        j.evidence.insert("title", format!("page heading: {h}"));
        j.title = h;
    }
    if j.company.is_empty() && let Some(s) = meta(d, "og:site_name") {
        j.evidence.insert("company", format!("site name: {s}"));
        j.company = s;
    }
    if j.company.is_empty() && let Some((_, c)) = extract::title(d).rsplit_once(" at ") {
        let c = c.split(['|', '–']).next().unwrap_or("").trim();
        j.evidence.insert("company", format!("page title: {}", extract::title(d)));
        j.company = c.into();
    }
    if j.location.is_empty() && let Some(l) = labelled(d, "location") {
        j.evidence.insert("location", l.clone());
        j.location = l;
    }
    if j.description.is_empty() {
        j.evidence.insert("description", "visible page text".into());
        j.description = posting_text(&text, &j.title);
    }
    if j.salary.is_empty() && let Some(l) = j.description.lines().chain(lines.iter().copied()).find(|l| pay_line(l)) {
        j.salary = l.trim_start_matches(['-', ' ']).chars().take(300).collect();
        j.evidence.insert("salary", j.salary.clone());
    }
    if j.remote.is_none() {
        let near = [j.location.as_str(), j.title.as_str()];
        if let Some(s) = near.iter().find(|s| s.to_lowercase().contains("remote")) {
            j.evidence.insert("remote", s.to_string());
            j.remote = Some(true);
        }
    }
    if j.external_id.is_empty() && let Some(id) = id_in(url) {
        j.evidence.insert("external_id", "page address".into());
        j.external_id = id;
    }
    if let Some(a) = apply_link(d, url) {
        j.apply_url = a;
    }

    const CLOSED: &[&str] = &[
        "no longer accepting applications", "no longer available", "no longer open", "position has been filled", "job has been filled",
        "role has been filled", "job is closed", "posting is closed", "posting has closed", "job has expired", "posting has expired",
        "job you are looking for is no longer", "job is no longer", "not currently accepting applications", "this job has been closed",
    ];
    let expired = data.as_ref().and_then(|p| p["validThrough"].as_str()).filter(|v| day_number(v).is_some_and(|d| d + 1 < (now_ms / 86_400_000) as i64));
    let looks = data.is_some() || (!j.title.is_empty() && looks_like_job(&text));
    // A notice counts when it is prominent; a long posting may mention closed roles in passing.
    let notice = lines.iter().take(12).find(|l| CLOSED.iter().any(|c| l.to_lowercase().contains(c)));
    j.outcome = if let Some(l) = notice {
        j.evidence.insert("outcome", l.to_string());
        "closed"
    } else if let Some(v) = expired {
        j.evidence.insert("outcome", format!("valid through {v}"));
        "closed"
    } else if looks {
        "ok"
    } else {
        "not_a_job"
    }
    .into();
    j
}

fn looks_like_job(text: &str) -> bool {
    let t = text.to_lowercase();
    let signs = ["responsibilities", "requirements", "qualifications", "apply", "experience", "what you'll do", "about the role", "job description", "benefits", "full-time", "we are looking for"];
    signs.iter().filter(|s| t.contains(**s)).count() >= 3
}

/// A schema.org JobPosting from the page's JSON-LD, wherever it is nested.
fn posting(d: &Dom) -> Option<Value> {
    fn find(v: Value) -> Option<Value> {
        match v {
            Value::Array(a) => a.into_iter().find_map(find),
            Value::Object(ref o) => {
                let is = |t: &Value| t.as_str().is_some_and(|s| s.rsplit('/').next() == Some("JobPosting"));
                match o.get("@type") {
                    Some(t) if is(t) || t.as_array().is_some_and(|a| a.iter().any(is)) => Some(v),
                    _ => o.get("@graph").or_else(|| o.get("mainEntity")).cloned().and_then(find),
                }
            }
            _ => None,
        }
    }
    let ld = |&n: &Id| d.tag(n) == "script" && d.attr(n, "type").is_some_and(|t| t.eq_ignore_ascii_case("application/ld+json"));
    d.descendants(DOC).iter().filter(|n| ld(n)).find_map(|&n| {
        let raw = d.text(n);
        // Raw newlines inside strings are common and not legal JSON.
        let v = serde_json::from_str(&raw).or_else(|_| serde_json::from_str(&raw.replace(['\n', '\r', '\t'], " ")));
        v.ok().and_then(find)
    })
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => extract::squash(s),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.iter().map(text_of).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "),
        Value::Object(o) => ["name", "value", "@id"].iter().find_map(|k| o.get(*k).map(text_of)).unwrap_or_default(),
        _ => String::new(),
    }
}

fn structured(j: &mut Job, p: &Value) {
    j.title = html_text(&text_of(&p["title"]));
    j.company = html_text(&text_of(&p["hiringOrganization"]));
    j.employment = text_of(&p["employmentType"]);
    j.posted = text_of(&p["datePosted"]);
    // Some sites put only the company's name here.
    let id = if p["identifier"].is_object() { &p["identifier"]["value"] } else { &p["identifier"] };
    j.external_id = text_of(id);
    j.description = html_text(p["description"].as_str().unwrap_or(""));
    let one = |v: &Value| -> Vec<Value> { v.as_array().cloned().unwrap_or_else(|| vec![v.clone()]) };
    let places: Vec<String> = one(&p["jobLocation"])
        .iter()
        .map(|l| {
            let a = &l["address"];
            if a.is_object() {
                let bits: Vec<String> = ["addressLocality", "addressRegion", "addressCountry"].iter().map(|k| text_of(&a[*k])).filter(|s| !s.is_empty()).collect();
                bits.join(", ")
            } else if a.is_string() { text_of(a) } else { text_of(l) }
        })
        .filter(|s| !s.is_empty())
        .collect();
    j.location = places.join("; ");
    if text_of(&p["jobLocationType"]).to_uppercase().contains("TELECOMMUTE") {
        j.remote = Some(true);
        if j.location.is_empty() {
            let from = text_of(&p["applicantLocationRequirements"]);
            j.location = if from.is_empty() { "Remote".into() } else { format!("Remote, {from}") };
        }
    }
    let pay = &p["baseSalary"];
    let v = &pay["value"];
    let (lo, hi) = (text_of(&v["minValue"]), text_of(&v["maxValue"]));
    let amount = match (lo.is_empty(), hi.is_empty()) {
        (false, false) if lo != hi => format!("{lo}-{hi}"),
        (false, _) => lo,
        (_, false) => hi,
        _ => if v.is_object() { text_of(&v["value"]) } else { text_of(v) },
    };
    if !amount.is_empty() && amount != "0" {
        let currency = [&pay["currency"], &v["currency"]].into_iter().map(text_of).find(|s| !s.is_empty()).unwrap_or_default();
        let unit = text_of(&v["unitText"]).to_lowercase();
        j.salary = format!("{currency} {amount}{}", if unit.is_empty() { String::new() } else { format!(" per {unit}") }).trim().into();
    }
}

/// Descriptions arrive as HTML, sometimes escaped a second time.
fn html_text(s: &str) -> String {
    let mut s = s.to_string();
    for _ in 0..2 {
        if !s.contains('<') && !s.contains('&') {
            break;
        }
        let d = Dom::parse(&format!("<body>{s}"));
        s = extract::render(&d, DOC, Mode::Text, None, None).trim().to_string();
        if !s.contains("</") {
            break;
        }
    }
    s
}

fn visible(d: &Dom, tag: &str) -> Option<String> {
    let hit = d.descendants(DOC).into_iter().find(|&n| d.tag(n) == tag && !crate::style::is_hidden(d, n) && !d.text(n).trim().is_empty());
    hit.map(|n| extract::squash(&extract::inner_text(d, n)))
}

/// The posting itself: from below its title down to where the application form begins.
fn posting_text(text: &str, title: &str) -> String {
    const AFTER: &[&str] = &["apply for this job", "apply for this position", "submit your application", "create a job alert", "similar jobs", "voluntary self-identification"];
    let lines: Vec<&str> = text.trim().lines().collect();
    let from = lines.iter().take(40).position(|l| l.trim() == title).map_or(0, |i| i + 1);
    // Skipped near the top, where the same words are only a link to the form.
    let to = (from + 8..lines.len()).find(|&i| AFTER.contains(&lines[i].trim().to_lowercase().as_str())).unwrap_or(lines.len());
    lines[from.min(to)..to].join("\n").trim().to_string()
}

/// Short text of the first element whose class or test id names `what`.
fn labelled(d: &Dom, what: &str) -> Option<String> {
    let named = |n: Id| ["class", "data-automation-id", "data-testid", "itemprop"].iter().any(|k| d.attr(n, k).is_some_and(|v| v.split([' ', '_', '-']).any(|w| w.eq_ignore_ascii_case(what))));
    let order = d.descendants(DOC);
    let from = order.iter().position(|&n| d.tag(n) == "h1").unwrap_or(0);
    let near = order[from..].iter().copied().filter(|&n| named(n) && !crate::style::is_hidden(d, n));
    near.map(|n| extract::squash(&extract::inner_text(d, n))).find(|t| !t.is_empty() && t.len() < 160)
}

fn meta(d: &Dom, name: &str) -> Option<String> {
    let hit = d.descendants(DOC).into_iter().find(|&n| d.tag(n) == "meta" && (d.attr(n, "property") == Some(name) || d.attr(n, "name") == Some(name)));
    hit.and_then(|n| d.attr(n, "content")).map(extract::squash).filter(|s| !s.is_empty())
}

fn pay_line(l: &str) -> bool {
    let t = l.to_lowercase();
    let Some(i) = t.find(['$', '€', '£', '₹']) else { return false };
    let digits = t[i..].chars().skip(1).skip_while(|c| *c == ' ').take_while(|c| c.is_ascii_digit() || *c == ',').filter(char::is_ascii_digit).count();
    let words = ["salary", "compensation", "pay range", "base pay", "per year", "per hour", "annual", "/hr", "/year", "an hour", "a year", "hourly"];
    digits >= 2 && words.iter().any(|w| t.contains(w))
}

fn id_in(url: &Url) -> Option<String> {
    let named = url.query_pairs().find(|(k, v)| matches!(&**k, "gh_jid" | "jobId" | "job_id" | "jobid" | "id" | "job" | "req" | "requisitionId") && v.chars().any(|c| c.is_ascii_digit()));
    if let Some((_, v)) = named {
        return Some(v.into_owned());
    }
    let last = url.path_segments()?.rfind(|s| s.chars().filter(char::is_ascii_digit).count() >= 4)?;
    // Workday style: Title-Words_R12345
    Some(last.rsplit_once('_').map_or(last, |x| x.1).to_string())
}

fn apply_link(d: &Dom, base: &Url) -> Option<String> {
    d.descendants(DOC).into_iter().filter(|&n| d.tag(n) == "a" && !crate::style::is_hidden(d, n)).find_map(|n| {
        let t = extract::squash(&d.text(n)).to_lowercase();
        let hit = t.starts_with("apply") && t.len() < 40;
        hit.then(|| base.join(d.attr(n, "href")?).ok()).flatten().filter(|u| matches!(u.scheme(), "http" | "https")).map(String::from)
    })
}

/// Recognise the hiring system from the page address, the calls it made, and its links.
fn system(d: &Dom, url: &Url, seen: &[Exchange]) -> Option<System> {
    let attrs = d.descendants(DOC).into_iter().filter_map(|n| match d.tag(n) {
        "a" | "link" => d.attr(n, "href"),
        "script" | "iframe" => d.attr(n, "src"),
        "form" => d.attr(n, "action"),
        _ => None,
    });
    let linked = attrs.filter_map(|s| url.join(s).ok());
    let called = seen.iter().filter_map(|e| Url::parse(&e.url).ok());
    let mut best: Option<System> = None;
    for u in std::iter::once(url.clone()).chain(called).chain(linked) {
        match identify(&u) {
            Some(s) if s.board.is_some() && best.as_ref().is_none_or(|b| b.name == s.name) => return Some(s),
            Some(s) if best.is_none() => best = Some(s),
            _ => {}
        }
    }
    best
}

fn identify(u: &Url) -> Option<System> {
    let host = u.host_str()?.to_ascii_lowercase();
    let segs: Vec<&str> = u.path_segments().map(|s| s.filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    let on = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    let after = |k: &str| segs.iter().position(|s| *s == k).and_then(|i| segs.get(i + 1)).map(|s| s.to_string());
    let sub = |d: &str| host.strip_suffix(&format!(".{d}")).filter(|s| !matches!(*s, "www" | "app" | "jobs" | "careers" | "api" | "help" | "support")).map(String::from);
    let first = || segs.first().map(|s| s.to_string());
    let sys = |name, board| Some(System { name, board });
    if on("greenhouse.io") {
        let asked = u.query_pairs().find(|(k, _)| k == "for").map(|(_, v)| v.into_owned());
        let named = first().filter(|s| host.contains("boards") && !matches!(s.as_str(), "embed" | "v1" | "assets" | "users"));
        return sys("greenhouse", asked.or_else(|| after("boards")).or(named));
    }
    if on("lever.co") {
        return sys("lever", after("postings").or_else(|| first().filter(|_| host.starts_with("jobs."))));
    }
    if on("ashbyhq.com") {
        return sys("ashby", after("job-board").or_else(|| first().filter(|s| host.starts_with("jobs.") && s != "api" && s != "_next")));
    }
    if on("myworkdayjobs.com") || on("myworkdaysite.com") {
        let tenant = after("cxs").or_else(|| host.split('.').next().map(String::from));
        let site = segs.iter().position(|s| *s == "cxs").and_then(|i| segs.get(i + 2)).or_else(|| segs.iter().find(|s| !(s.len() == 5 && s.as_bytes()[2] == b'-') && **s != "wday"));
        return sys("workday", tenant.map(|t| site.map_or(t.clone(), |s| format!("{t}/{s}"))));
    }
    if on("smartrecruiters.com") {
        return sys("smartrecruiters", after("companies").or_else(|| first().filter(|_| host.starts_with("jobs.") || host.starts_with("careers."))));
    }
    if on("workable.com") {
        return sys("workable", after("accounts").or_else(|| first().filter(|s| host.starts_with("apply.") && s != "api")));
    }
    for (domain, name) in [("recruitee.com", "recruitee"), ("icims.com", "icims"), ("bamboohr.com", "bamboohr"), ("taleo.net", "taleo"), ("teamtailor.com", "teamtailor"), ("breezy.hr", "breezy"), ("personio.com", "personio"), ("personio.de", "personio"), ("applytojob.com", "jazzhr")] {
        if on(domain) {
            return sys(name, sub(domain));
        }
    }
    if on("oraclecloud.com") && u.path().contains("hcmUI") || u.path().contains("hcmRestApi") {
        return sys("oracle", after("sites"));
    }
    if on("jobvite.com") {
        return sys("jobvite", first().filter(|_| host.starts_with("jobs.")));
    }
    if on("successfactors.com") || on("successfactors.eu") {
        return sys("successfactors", u.query_pairs().find(|(k, _)| k == "company").map(|(_, v)| v.into_owned()));
    }
    None
}

/// Days since 1970 for the date that starts an ISO 8601 string.
fn day_number(s: &str) -> Option<i64> {
    let mut p = s.get(..10)?.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    let y = if m <= 2 { y - 1 } else { y };
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_798_000_000_000; // December 2026

    fn job(html: &str, url: &str) -> Job {
        extract_job(&Dom::parse(html), &Url::parse(url).unwrap(), &[], NOW)
    }

    #[test]
    fn structured_data() {
        let j = job(
            r#"<script type="application/ld+json">{"@context":"https://schema.org","@graph":[{"@type":"JobPosting","title":"Data Engineer","datePosted":"2026-12-01",
            "hiringOrganization":{"name":"Acme"},"employmentType":["FULL_TIME"],"jobLocationType":"TELECOMMUTE","identifier":{"value":"R-9"},
            "jobLocation":{"address":{"addressLocality":"Austin","addressRegion":"TX","addressCountry":{"name":"US"}}},
            "baseSalary":{"currency":"USD","value":{"minValue":100000,"maxValue":120000,"unitText":"YEAR"}},
            "description":"&lt;p&gt;Build things.&lt;/p&gt;&lt;ul&gt;&lt;li&gt;No visa sponsorship&lt;/li&gt;&lt;li&gt;SQL&lt;/li&gt;&lt;/ul&gt;"}]}</script><h1>Other</h1><a href="/apply">Apply now</a>"#,
            "https://x.test/jobs/1",
        );
        assert_eq!((j.outcome.as_str(), j.title.as_str(), j.company.as_str()), ("ok", "Data Engineer", "Acme"));
        assert_eq!(j.location, "Austin, TX, US");
        assert_eq!(j.salary, "USD 100000-120000 per year");
        assert_eq!(j.description, "Build things.\n\n- No visa sponsorship\n- SQL");
        assert_eq!((j.external_id.as_str(), j.remote, j.apply_url.as_str()), ("R-9", Some(true), "https://x.test/apply"));
    }

    #[test]
    fn visible_page_only() {
        let j = job(
            "<meta property=og:site_name content='Beta Inc'><main><h1>Cook</h1><p>About the role: we need experience.</p><h2>Requirements</h2><p>Benefits included.</p><p>Compensation: $25 - $30 per hour</p></main>",
            "https://b.test/careers/cook-12345",
        );
        assert_eq!((j.outcome.as_str(), j.title.as_str(), j.company.as_str()), ("ok", "Cook", "Beta Inc"));
        assert_eq!((j.salary.as_str(), j.external_id.as_str()), ("Compensation: $25 - $30 per hour", "cook-12345"));
        assert_eq!(job("<h1>About us</h1><p>We make hats.</p>", "https://b.test/").outcome, "not_a_job");
    }

    #[test]
    fn closed_postings() {
        assert_eq!(job("<h1>Cook</h1><p>This job is no longer available.</p>", "https://b.test/").outcome, "closed");
        let old = r#"<script type="application/ld+json">{"@type":"JobPosting","title":"T","validThrough":"2026-01-31T00:00"}</script>"#;
        assert_eq!(job(old, "https://b.test/").outcome, "closed");
        assert_eq!(day_number("1970-01-02"), Some(1));
        assert_eq!(day_number("2026-12-25"), Some(20812));
    }

    #[test]
    fn hiring_systems() {
        for (u, name, board) in [
            ("https://boards-api.greenhouse.io/v1/boards/acme/jobs", "greenhouse", Some("acme")),
            ("https://job-boards.greenhouse.io/acme/jobs/1", "greenhouse", Some("acme")),
            ("https://boards.greenhouse.io/embed/job_board/js?for=acme", "greenhouse", Some("acme")),
            ("https://jobs.lever.co/acme/123", "lever", Some("acme")),
            ("https://jobs.ashbyhq.com/acme", "ashby", Some("acme")),
            ("https://acme.wd5.myworkdayjobs.com/en-US/Careers/job/X/Y_R1", "workday", Some("acme/Careers")),
            ("https://acme.wd5.myworkdayjobs.com/wday/cxs/acme/Careers/jobs", "workday", Some("acme/Careers")),
            ("https://careers-acme.icims.com/jobs/1", "icims", Some("careers-acme")),
        ] {
            let got = identify(&Url::parse(u).unwrap()).unwrap();
            assert_eq!((got.name, got.board.as_deref()), (name, board), "{u}");
        }
        assert!(identify(&Url::parse("https://example.com/greenhouse.io").unwrap()).is_none());
    }
}
