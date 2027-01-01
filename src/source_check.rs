//! Do the pages rahmen reads still look the way it reads them? Off unless somebody switches it
//! on (Settings › Version and updates): then once a week, and daily while something is wrong.
//!
//! Only what is read from web pages is checked, with fixed example pages, so nothing of the
//! household goes out or into a report. Weather, calendars, WebUntis and the like are fetched
//! all day anyway and say on the Info pages when they fail.
//!
//! A page that arrives but cannot be read has changed: that is a bug to report at once. One
//! that does not arrive may be an outage, so it is reported only after some days. rahmen never
//! files anything itself; the web app opens a filled-in issue for a person to send.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

use crate::db::{now, Db};
use crate::i18n::{scope_sync, Lang};
use crate::recipe_import;
use crate::sources::{ski, waste};

const KV_ON: &str = "source_check.on";
const KV_LAST: &str = "source_check.last";
const DAY: i64 = 86_400;
const EVERY: i64 = 7 * DAY;
/// Not arriving for this long is no outage any more.
const PATIENCE: i64 = 3 * DAY;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ok,
    /// The page did not arrive.
    Unreachable,
    /// It arrived and could not be read.
    Changed,
}

/// What looking at one page gave; the text is English, for the report.
pub type Look = Result<(), (State, String)>;

/// Of several pages of one source: fine when one is, so that a page taken down is no alarm.
pub fn any(looks: Vec<Look>) -> Look {
    if looks.iter().any(|l| l.is_ok()) {
        return Ok(());
    }
    let bad: Vec<_> = looks.into_iter().filter_map(|l| l.err()).collect();
    let state = if bad.iter().any(|(s, _)| *s == State::Changed) { State::Changed } else { State::Unreachable };
    Err((state, bad.into_iter().map(|(_, d)| d).collect::<Vec<_>>().join("\n")))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub name: String,
    pub state: State,
    pub detail: String,
    /// Since when it is not fine; 0 when it is.
    pub since: i64,
    /// Worth a report: changed, or gone for days.
    pub report: bool,
}

/// The last look at everything.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Last {
    pub at: i64,
    pub found: Vec<Found>,
}

pub fn is_on(db: &Db) -> bool {
    db.get_kv(KV_ON).as_deref() == Some("1")
}

pub fn switch(db: &Db, on: bool) -> anyhow::Result<()> {
    db.set_kv(KV_ON, if on { "1" } else { "0" })
}

pub fn last(db: &Db) -> Last {
    db.get_kv(KV_LAST).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn keep(db: &Db, l: &Last) -> bool {
    serde_json::to_string(l).is_ok_and(|t| db.set_kv(KV_LAST, &t).is_ok())
}

/// Whether it is time again.
fn due(l: &Last, t: i64) -> bool {
    let every = if l.found.iter().any(|f| f.state != State::Ok) { DAY } else { EVERY };
    t - l.at >= every
}

/// Every source with pages to check: its name and the look at it.
fn looks(db: &Db) -> Vec<(String, Look)> {
    let mut out: Vec<(String, Look)> = recipe_import::SITES.iter().map(|(name, host)| (name.to_string(), recipe_import::look(host))).collect();
    out.push(("bergfex".into(), ski::look()));
    out.extend(waste::look(db));
    out
}

/// Joins a new look with what was known before.
fn judge(before: &[Found], name: String, look: Look, t: i64) -> Found {
    let Err((state, detail)) = look else {
        return Found { name, state: State::Ok, detail: String::new(), since: 0, report: false };
    };
    let old = before.iter().find(|f| f.name == name && f.state != State::Ok);
    let since = old.map_or(t, |f| f.since);
    // once worth a report it stays so, also when the page does not arrive the next day
    let report = state == State::Changed || t - since >= PATIENCE || old.is_some_and(|f| f.report);
    Found { name, state, detail, since, report }
}

static RUNNING: Mutex<()> = Mutex::new(());

/// Looks at everything now; None when somebody else is at it. Takes up to some minutes.
pub fn run(db: &Db) -> Option<Last> {
    let _one = match RUNNING.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    let mut l = last(db);
    let t = now();
    // a failure long ago says nothing about one now when nobody looked in between
    if t - l.at > 2 * DAY {
        l.found.iter_mut().filter(|f| !f.report).for_each(|f| f.since = t);
    }
    // noted first: whatever goes wrong below, the sites are not asked again every minute
    l.at = t;
    if !keep(db, &l) {
        return Some(l);
    }
    let found: Vec<Found> = scope_sync(Lang::En, || looks(db)).into_iter().map(|(name, look)| judge(&l.found, name, look, t)).collect();
    for f in &found {
        let name = &f.name;
        let told = l.found.iter().any(|o| o.name == *name && o.report);
        if f.report && !told {
            db.event("error", &trh!("Source check: {name} can no longer be read. Settings › Version and updates has a report for it.", "Quellenprüfung: {name} lässt sich nicht mehr lesen. Unter Einstellungen › Version und Updates liegt eine Meldung bereit."), None);
        } else if told && f.state == State::Ok {
            db.event("info", &trh!("Source check: {name} can be read again", "Quellenprüfung: {name} lässt sich wieder lesen"), None);
        }
    }
    l.found = found;
    keep(db, &l);
    Some(l)
}

/// Called every minute by the server; works on a thread of its own, so that pictures do not
/// wait for slow sites.
pub fn tick(st: &crate::Shared) {
    if is_on(&st.db) && due(&last(&st.db), now()) {
        let st = st.clone();
        std::thread::spawn(move || run(&st.db));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad(s: State) -> Look {
        Err((s, "why".into()))
    }

    #[test]
    fn one_page_that_reads_is_enough() {
        assert!(any(vec![bad(State::Changed), Ok(())]).is_ok());
        assert_eq!(any(vec![bad(State::Unreachable), bad(State::Changed)]), Err((State::Changed, "why\nwhy".into())));
        assert_eq!(any(vec![bad(State::Unreachable)]), bad(State::Unreachable));
    }

    #[test]
    fn an_outage_is_reported_only_after_days() {
        let t = 1_000_000;
        let f = |before: &[Found], l, t| judge(before, "X".into(), l, t);
        assert!(f(&[], bad(State::Changed), t).report);
        let first = f(&[], bad(State::Unreachable), t);
        assert!(!first.report && first.since == t);
        let next = f(&[first.clone()], bad(State::Unreachable), t + DAY);
        assert!(!next.report && next.since == t);
        assert!(f(&[next.clone()], bad(State::Unreachable), t + PATIENCE).report);
        // in between it was fine: counted anew
        let fine = f(&[next], Ok(()), t + 2 * DAY);
        assert_eq!((fine.state, fine.since), (State::Ok, 0));
        assert!(!f(&[fine], bad(State::Unreachable), t + 4 * DAY).report);
        // reported as changed, then not reachable: stays reported, so it is not logged twice
        let changed = f(&[], bad(State::Changed), t);
        assert!(f(&[changed], bad(State::Unreachable), t + DAY).report);
    }

    #[test]
    fn weekly_and_daily_while_something_is_wrong() {
        let ok = judge(&[], "X".into(), Ok(()), 0);
        let wrong = judge(&[], "X".into(), bad(State::Unreachable), 0);
        assert!(due(&Last::default(), now()));
        assert!(!due(&Last { at: 0, found: vec![ok.clone()] }, 6 * DAY));
        assert!(due(&Last { at: 0, found: vec![ok] }, EVERY));
        assert!(due(&Last { at: 0, found: vec![wrong] }, DAY));
    }
}
