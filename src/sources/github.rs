//! What went on in GitHub repositories in the last 24 hours: issues, pull requests and comments,
//! counted from each repository's events. Needs a token that may read the repositories (for
//! private ones a fine-grained token with "Metadata: read"); it is only ever sent to GitHub's API.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::registry::{self, Client, Def, Field, Hosts, Kind};
use crate::tiles::{self, Body, Cell, Line, Row, Tile};

pub const DEF: Def = Def {
    id: "github",
    name: ("GitHub", "GitHub"),
    intro: (
        "Counts what went on in your repositories in the last 24 hours: issues, pull requests and comments. Fetched hourly. The result is the tile “GitHub, 24 h” (<code>rahmen.github</code>), which you put on a page of a small panel or in the large frame’s column (Info › Column next to the picture).",
        "Zählt, was in den letzten 24 Stunden in deinen Repositorys los war: Issues, Pull Requests und Kommentare. Abruf stündlich. Das Ergebnis ist die Kachel „GitHub, 24 h“ (<code>rahmen.github</code>), die du auf eine Seite eines kleinen Panels legst oder in die Spalte des großen Rahmens (Infos › Spalte neben dem Bild).",
    ),
    fields: &[
        Field {
            key: "token",
            label: ("Access token", "Zugriffstoken"),
            help: (
                "Create it on GitHub under Settings › Developer settings › Fine-grained tokens: read-only, with “Metadata” for the repositories you want counted. It stays on this server and is only sent to GitHub. Empty the field to switch this off.",
                "Auf GitHub unter Settings › Developer settings › Fine-grained tokens anlegen: nur lesend, mit „Metadata“ für die Repositorys, die gezählt werden sollen. Er bleibt auf diesem Server und geht nur an GitHub. Feld leeren schaltet das ab.",
            ),
            kind: Kind::Secret,
            placeholder: "github_pat_…",
        },
        Field {
            key: "repos",
            label: ("Repositories, one per line", "Repositorys, eines pro Zeile"),
            help: (
                "Leave empty for all repositories of your own (archived ones excepted). Other people’s projects are named here; then only the ones listed count.",
                "Leer lassen für alle eigenen Repositorys (außer archivierten). Fremde Projekte trägst du hier ein; dann zählen nur die genannten.",
            ),
            kind: Kind::Lines,
            placeholder: "owner/name",
        },
    ],
    hosts: Hosts::Fixed(&["api.github.com"]),
    every: 60 * 60,
    configured: |m| !registry::text(m, "token").is_empty(),
    tidy,
    fetch: |c, m, now| Ok(serde_json::to_value(fetch(c, registry::text(m, "token"), &registry::lines(m, "repos"), now)?)?),
    summary: |m, l| {
        let repos = registry::lines(m, "repos");
        if repos.is_empty() { tr_in!(l, "All your repositories", "Alle eigenen Repositorys") } else { repos.join(", ") }
    },
    status: |v, l| {
        let a: Vec<Activity> = serde_json::from_value(v.clone()).unwrap_or_default();
        match (a.len(), a.iter().map(Activity::total).sum::<u32>()) {
            (0, _) => tr_in!(l, "nothing in the last 24 hours", "nichts in den letzten 24 Stunden"),
            (1, n) => tr_in!(l, "{n} events in 1 repository in the last 24 hours", "{n} Ereignisse in 1 Repository in den letzten 24 Stunden"),
            (r, n) => tr_in!(l, "{n} events in {r} repositories in the last 24 hours", "{n} Ereignisse in {r} Repositorys in den letzten 24 Stunden"),
        }
    },
    tiles: |_, v, at| serde_json::from_value::<Vec<Activity>>(v.clone()).map(|a| vec![tile(&a, at)]).unwrap_or_default(),
};

/// Repository names as `owner/name`, each once (GitHub does not tell upper from lower case).
fn tidy(m: &mut Map<String, Value>) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    let repos: Vec<String> = registry::lines(m, "repos").iter().map(|r| tidy_repo(r)).filter(|r| !r.is_empty() && seen.insert(r.to_lowercase())).collect();
    if let Some(r) = repos.iter().find(|r| !valid_repo(r)) {
        return Err(tr!("“{r}”: a repository is written owner/name.", "„{r}“: Ein Repository schreibt sich owner/name."));
    }
    // each costs up to three requests an hour from the token's quota
    if repos.len() > MAX_REPOS {
        return Err(tr!("At most {MAX_REPOS} repositories.", "Höchstens {MAX_REPOS} Repositorys."));
    }
    m.insert("repos".into(), serde_json::json!(repos));
    Ok(())
}

const API: &str = "https://api.github.com";
/// The time the counts look back.
pub const HOURS: i64 = 24;
/// GitHub keeps 300 events per repository, 100 a page.
const PAGES: u32 = 3;
/// Without a list: the repositories of the token's user, the most recently pushed first;
/// a list holds no more either.
const MAX_REPOS: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    /// "owner/name"
    pub repo: String,
    /// opened, closed or reopened
    pub issues: u32,
    /// opened, closed (merged) or reopened
    pub pulls: u32,
    /// comments on issues, pull requests and commits, and reviews
    pub comments: u32,
}

impl Activity {
    pub fn total(&self) -> u32 {
        self.issues + self.pulls + self.comments
    }
    /// The name without its owner.
    pub fn name(&self) -> &str {
        self.repo.split('/').nth(1).unwrap_or(&self.repo)
    }
}

/// "owner/name" as GitHub allows it, so nothing typed can lead elsewhere in the API.
pub fn valid_repo(r: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.len() <= 100 && p != "." && p != ".." && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    matches!(r.split('/').collect::<Vec<_>>()[..], [owner, name] if part(owner) && part(name))
}

/// A repository as somebody typed or pasted it: "https://github.com/owner/name/" → "owner/name".
pub fn tidy_repo(r: &str) -> String {
    let r = r.trim();
    let r = r.strip_prefix("https://github.com/").or_else(|| r.strip_prefix("github.com/")).unwrap_or(r);
    r.trim_end_matches('/').trim_end_matches(".git").to_string()
}

fn get(c: &Client, path: &str, token: &str, what: &str) -> Result<Value> {
    let mut resp = c
        .get(&format!("{API}{path}"))?
        .header("Authorization", &format!("Bearer {}", token.trim()))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()?;
    let status = resp.status().as_u16();
    let limited = resp.headers().get("x-ratelimit-remaining").and_then(|v| v.to_str().ok()) == Some("0");
    match status {
        200..=299 => Ok(resp.body_mut().with_config().limit(8 * 1024 * 1024).read_json()?),
        401 => bail!(tr!("GitHub does not accept the token (expired or mistyped?)", "GitHub nimmt den Token nicht an (abgelaufen oder vertippt?)")),
        403 | 429 if limited => bail!(tr!("GitHub's request limit is used up for this hour", "GitHubs Anfragelimit für diese Stunde ist aufgebraucht")),
        // a private repository the token may not read answers like one that does not exist
        301 | 302 | 307 | 308 => bail!(tr!("{what}: renamed or moved, please enter its new name", "{what}: umbenannt oder umgezogen, bitte den neuen Namen eintragen")),
        403 | 404 => bail!(tr!("{what}: not found, or the token may not read it", "{what}: nicht gefunden, oder der Token darf es nicht lesen")),
        _ => bail!(tr!("HTTP {status} from GitHub for {what}", "HTTP {status} von GitHub für {what}")),
    }
}

/// The repositories the token's user owns, without archived ones.
fn own_repos(c: &Client, token: &str) -> Result<Vec<String>> {
    let v = get(c, &format!("/user/repos?affiliation=owner&sort=pushed&per_page={MAX_REPOS}"), token, "GitHub")?;
    let list = v.as_array().ok_or_else(|| anyhow!(tr!("unexpected answer from GitHub", "unerwartete Antwort von GitHub")))?;
    Ok(list.iter().filter(|r| r["archived"] != true).filter_map(|r| r["full_name"].as_str()).filter(|n| valid_repo(n)).map(str::to_string).collect())
}

/// Adds one page of events (newest first) to the counts; false once an event is older than `since`.
fn count(events: &[Value], since: &str, a: &mut Activity) -> bool {
    for e in events {
        if e["created_at"].as_str().unwrap_or_default() < since {
            return false;
        }
        let action = e["payload"]["action"].as_str().unwrap_or_default();
        match e["type"].as_str().unwrap_or_default() {
            "IssuesEvent" if ["opened", "closed", "reopened"].contains(&action) => a.issues += 1,
            "PullRequestEvent" if ["opened", "closed", "reopened", "merged"].contains(&action) => a.pulls += 1,
            "IssueCommentEvent" | "PullRequestReviewCommentEvent" if action == "created" => a.comments += 1,
            "PullRequestReviewEvent" | "CommitCommentEvent" => a.comments += 1,
            _ => {}
        }
    }
    true
}

/// The activity since `now - 24 h` of the repositories set up, the busiest first; quiet ones
/// are left out.
pub fn fetch(c: &Client, token: &str, repos: &[String], now: i64) -> Result<Vec<Activity>> {
    let since = chrono::DateTime::from_timestamp(now - HOURS * 3600, 0).unwrap_or_default().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let repos = if repos.is_empty() { own_repos(c, token)? } else { repos.to_vec() };
    let mut out = vec![];
    for repo in repos {
        if !valid_repo(&repo) {
            bail!(tr!("{repo}: a repository is written owner/name", "{repo}: ein Repository schreibt sich owner/name"));
        }
        let mut a = Activity { repo: repo.clone(), ..Default::default() };
        for page in 1..=PAGES {
            let v = get(c, &format!("/repos/{repo}/events?per_page=100&page={page}"), token, &repo)?;
            let events = v.as_array().map(Vec::as_slice).unwrap_or_default();
            if !count(events, &since, &mut a) || events.len() < 100 {
                break;
            }
        }
        if a.total() > 0 {
            out.push(a);
        }
    }
    out.sort_by(|a, b| b.total().cmp(&a.total()).then_with(|| a.repo.cmp(&b.repo)));
    Ok(out)
}

/// How long the GitHub tile counts as fresh: its source is fetched every hour.
const GITHUB_VALID_MIN: i64 = 180;

/// `rahmen.github`: a line per repository with something going on, its issues, pull requests
/// and comments of the last 24 hours as columns under a line naming them. Empty when all is quiet.
pub fn tile(activity: &[Activity], at: i64) -> Tile {
    let cell = |value: String| Cell { state: None, value };
    let count = |n: u32| cell(if n > 0 { n.to_string() } else { String::new() });
    // the owner only where the repositories have more than one
    let one_owner = activity.windows(2).all(|w| w[0].repo.split('/').next() == w[1].repo.split('/').next());
    let name = |a: &Activity| if one_owner { a.name().to_string() } else { a.repo.clone() };
    let mut lines = vec![];
    if !activity.is_empty() {
        let heads = [trh!("Issues", "Issues"), trh!("PRs", "PRs"), trh!("Comm.", "Komm.")];
        lines.push(Line::Row(Row { text: String::new(), cells: heads.into_iter().map(cell).collect(), indent: 0, head: false }));
    }
    for a in activity.iter().take(tiles::MAX_LINES - 1) {
        let mut cells = vec![count(a.issues), count(a.pulls), count(a.comments)];
        while cells.last().is_some_and(|c| c.value.is_empty()) {
            cells.pop();
        }
        lines.push(Line::Row(Row { text: name(a), cells, indent: 0, head: false }));
    }
    let mut tile = tiles::own("rahmen.github", trh!("GitHub, 24 h", "GitHub, 24 h"), Body::List { lines }, at);
    tile.summary = tiles::short(&activity.iter().take(3).map(|a| format!("{} {}", name(a), a.total())).collect::<Vec<_>>().join(", "), tiles::MAX_SUMMARY);
    tile.valid_minutes = Some(GITHUB_VALID_MIN);
    tile
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repositories_as_typed() {
        for ok in ["octocat/hello-world", "a/b", "some.org/repo_1.rs"] {
            assert!(valid_repo(ok), "{ok}");
        }
        for bad in ["", "octocat", "a/b/c", "a/", "/b", "a/..", "a/b?x=1", "a b/c", "a/b#c", "../user"] {
            assert!(!valid_repo(bad), "{bad}");
        }
        assert_eq!(tidy_repo(" https://github.com/octocat/hello-world/ "), "octocat/hello-world");
        assert_eq!(tidy_repo("github.com/octocat/hello-world.git"), "octocat/hello-world");
        assert_eq!(tidy_repo("octocat/hello-world"), "octocat/hello-world");
    }

    #[test]
    fn events_are_counted_until_they_are_too_old() {
        let e = |kind: &str, action: &str, at: &str| json!({ "type": kind, "created_at": at, "payload": { "action": action } });
        let events = vec![
            e("IssuesEvent", "opened", "2026-03-02T10:00:00Z"),
            e("IssuesEvent", "labeled", "2026-03-02T09:59:00Z"),
            e("PullRequestEvent", "opened", "2026-03-02T09:00:00Z"),
            e("PullRequestEvent", "synchronize", "2026-03-02T08:30:00Z"),
            e("PullRequestEvent", "closed", "2026-03-02T08:00:00Z"),
            e("IssueCommentEvent", "created", "2026-03-02T07:00:00Z"),
            e("IssueCommentEvent", "edited", "2026-03-02T06:30:00Z"),
            e("PullRequestReviewEvent", "created", "2026-03-02T06:00:00Z"),
            json!({ "type": "PushEvent", "created_at": "2026-03-02T05:00:00Z", "payload": {} }),
            e("IssuesEvent", "closed", "2026-03-01T09:00:00Z"),
            e("IssuesEvent", "opened", "2026-03-01T08:00:00Z"),
        ];
        let mut a = Activity::default();
        assert!(!count(&events, "2026-03-01T10:00:00Z", &mut a), "stops at the first older event");
        assert_eq!((a.issues, a.pulls, a.comments, a.total()), (1, 2, 2, 5));
        let mut all = Activity::default();
        assert!(count(&events, "2026-03-01T00:00:00Z", &mut all));
        assert_eq!(all.issues, 3);
        assert_eq!(Activity { repo: "octocat/hello-world".into(), ..Default::default() }.name(), "hello-world");
    }
}
