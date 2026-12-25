//! Access tokens: how scripts and agents use the API without a person's session.
//!
//! A token is named, shown once when it is made, and can be revoked. Its scope says how far it
//! reaches: `values` updates tiles that exist, `tiles` also creates, changes and deletes tiles,
//! `all` does everything a signed-in person can do except managing access (password, passkeys,
//! tokens): a leaked token must stay revocable. `values` and `tiles` only reach the token's own
//! tiles; a prefix (`work.`) narrows any token to keys that start with it.
//!
//! `upload` stands outside that ladder: it only adds pictures (`POST /api/photos`), for a key
//! that lives on a phone (the iPhone Shortcut, docs/iphone-shortcut.md). It sorts below
//! `values`, so every `scope >= …` check leaves it out; OAuth never issues it.
//!
//! A grant (#54) adds one narrow ability with its target to a token, on top of its scope, and
//! can be taken away on its own: `panel.pages` lets a token arrange the pages of one panel
//! (`target` = its device id), with tiles it may read itself and no photos. A grant this build
//! does not know opens nothing.
//!
//! Tokens made by the OAuth flow (`oauth.rs`) are rows of the same table that expire and can be
//! renewed with a refresh token.

use anyhow::Result;
use rand::Rng;
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;

use crate::db::{now, Db};

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS tokens (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL,
    hash         TEXT UNIQUE NOT NULL,
    scope        TEXT NOT NULL,
    prefix       TEXT NOT NULL DEFAULT '',
    created_at   INTEGER NOT NULL,
    last_used    INTEGER,
    revoked_at   INTEGER,
    expires_at   INTEGER,
    refresh_hash TEXT,
    client_id    TEXT
);
CREATE TABLE IF NOT EXISTS token_grants (
    id         INTEGER PRIMARY KEY,
    token_id   INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    target     TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE(token_id, kind, target)
);
"#;

/// The grants this build knows.
pub const PANEL_PAGES: &str = "panel.pages";
pub const GRANTS: [&str; 1] = [PANEL_PAGES];

/// Calls a token may make per hour, tiles it may own, and how large one delivery may be.
pub const CALLS_PER_HOUR: u32 = 1200;
/// An upload key (a phone's share sheet): pictures a day, and how large one request may be
/// (one picture; a 48-megapixel JPEG is about 15 MB).
pub const UPLOADS_PER_DAY: u32 = 100;
pub const UPLOAD_BODY: usize = 30 * 1024 * 1024;
pub const MAX_TILES: i64 = 200;
pub const MAX_BODY: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Adding pictures and nothing else; first, so it is below every other scope.
    Upload,
    Values,
    Tiles,
    All,
}

impl Scope {
    pub fn parse(s: &str) -> Option<Scope> {
        match s {
            "upload" => Some(Scope::Upload),
            "values" => Some(Scope::Values),
            "tiles" => Some(Scope::Tiles),
            "all" => Some(Scope::All),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Scope::Upload => "upload",
            Scope::Values => "values",
            Scope::Tiles => "tiles",
            Scope::All => "all",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Token {
    pub id: i64,
    pub name: String,
    pub scope: Scope,
    pub prefix: String,
    pub created_at: i64,
    pub last_used: Option<i64>,
    pub revoked_at: Option<i64>,
    pub expires_at: Option<i64>,
    /// Set for tokens an application got through the OAuth flow.
    pub client_id: Option<String>,
    /// Narrow abilities on top of the scope (#54).
    pub grants: Vec<Grant>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Grant {
    pub id: i64,
    pub kind: String,
    pub target: String,
}

/// The grants of a token, read with the guard the caller holds.
fn grants_of(c: &rusqlite::Connection, token_id: i64) -> Vec<Grant> {
    let Ok(mut st) = c.prepare("SELECT id, kind, target FROM token_grants WHERE token_id=? ORDER BY id") else { return vec![] };
    let rows = st.query_map([token_id], |r| Ok(Grant { id: r.get(0)?, kind: r.get(1)?, target: r.get(2)? })).map(|it| it.flatten().collect()).unwrap_or_default();
    rows
}

impl Token {
    fn from_row(r: &Row) -> rusqlite::Result<Token> {
        let scope: String = r.get("scope")?;
        Ok(Token {
            id: r.get("id")?,
            name: r.get("name")?,
            // a scope this build does not know (written by a newer one): listed as the least,
            // and `check` lets it in nowhere
            scope: Scope::parse(&scope).unwrap_or(Scope::Upload),
            prefix: r.get("prefix")?,
            created_at: r.get("created_at")?,
            last_used: r.get("last_used")?,
            revoked_at: r.get("revoked_at")?,
            expires_at: r.get("expires_at")?,
            client_id: r.get("client_id")?,
            grants: vec![],
        })
    }
}

/// Who a request comes from.
#[derive(Clone, Debug)]
pub enum Actor {
    /// Signed in to the web app (or working on the server itself).
    Person,
    Token(Token),
}

impl Actor {
    pub fn is_person(&self) -> bool {
        matches!(self, Actor::Person)
    }
    pub fn all(&self) -> bool {
        match self {
            Actor::Person => true,
            Actor::Token(t) => t.scope == Scope::All,
        }
    }
    /// The name noted on tiles this actor creates, and in the log.
    pub fn owner(&self) -> Option<&str> {
        match self {
            Actor::Person => None,
            Actor::Token(t) => Some(&t.name),
        }
    }
    fn in_prefix(&self, key: &str) -> bool {
        match self {
            Actor::Person => true,
            Actor::Token(t) => key.starts_with(&t.prefix),
        }
    }
    /// May see this tile: a token for everything all in its prefix; any other only its own,
    /// so not the household's appointments (`rahmen.*`) or somebody else's numbers.
    pub fn may_read(&self, key: &str, owner: Option<&str>) -> bool {
        match self {
            Actor::Person => true,
            Actor::Token(t) => t.scope != Scope::Upload && self.in_prefix(key) && (t.scope == Scope::All || owner == Some(t.name.as_str())),
        }
    }
    /// May fill or change this tile. `owner` is the tile's, `None` for a tile that does not exist.
    pub fn may_write(&self, key: &str, exists: bool, owner: Option<&str>) -> Result<(), String> {
        let Actor::Token(t) = self else { return Ok(()) };
        if !key.starts_with(&t.prefix) {
            return Err(format!("this token only reaches keys starting with '{}'", t.prefix));
        }
        match t.scope {
            Scope::Upload => Err("this key only adds pictures".into()),
            Scope::All => Ok(()),
            _ if exists && owner != Some(t.name.as_str()) => Err("this tile belongs to someone else; a token with scope 'all' can change it".into()),
            Scope::Values if !exists => Err("this token may only update tiles that exist (scope 'values'); creating needs 'tiles'".into()),
            _ => Ok(()),
        }
    }
    /// May arrange the pages of this panel: a person, a token with `all`, or one with a
    /// `panel.pages` grant for exactly this device (#54).
    pub fn may_arrange(&self, device_id: &str) -> bool {
        match self {
            Actor::Person => true,
            Actor::Token(t) => t.scope == Scope::All || (t.scope != Scope::Upload && t.grants.iter().any(|g| g.kind == PANEL_PAGES && g.target == device_id)),
        }
    }
    /// Has a `panel.pages` grant for some panel: may call the panel operations at all.
    pub fn arranges_any(&self) -> bool {
        match self {
            Actor::Person => true,
            Actor::Token(t) => t.scope == Scope::All || (t.scope != Scope::Upload && t.grants.iter().any(|g| g.kind == PANEL_PAGES)),
        }
    }
    /// May create, relabel and delete tiles at all.
    pub fn may_manage(&self) -> bool {
        match self {
            Actor::Person => true,
            Actor::Token(t) => t.scope >= Scope::Tiles,
        }
    }
}

fn hash(secret: &str) -> String {
    Sha256::digest(secret.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random(prefix: &str) -> String {
    let body: String = rand::rng().sample_iter(rand::distr::Alphanumeric).take(40).map(char::from).collect();
    format!("{prefix}{body}")
}

fn clean_name(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control()).take(40).collect()
}

/// A prefix is empty or a start of tile keys.
pub fn valid_prefix(p: &str) -> bool {
    p.len() <= 40 && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// Makes a token and returns it with its secret, which is not stored and cannot be shown again.
pub fn create(db: &Db, name: &str, scope: Scope, prefix: &str) -> Result<(Token, String), String> {
    let name = clean_name(name);
    if name.is_empty() {
        return Err(tr!("A token needs a name.", "Ein Token braucht einen Namen."));
    }
    if !valid_prefix(prefix) {
        return Err(tr!("Prefix: up to 40 of a-z, 0-9, '.', '_', '-'.", "Anfang: bis zu 40 Zeichen aus a-z, 0-9, '.', '_', '-'."));
    }
    let secret = random("rt_");
    let id = {
        // one guard for all three: the id read back is this insert's
        let c = db.conn();
        let taken: bool = c.prepare("SELECT 1 FROM tokens WHERE name=? AND revoked_at IS NULL").and_then(|mut s| s.exists([&name])).unwrap_or(false);
        if taken {
            return Err(tr!("There is a token named “{name}” already.", "Ein Token namens „{name}“ gibt es schon."));
        }
        c.execute("INSERT INTO tokens(name, hash, scope, prefix, created_at) VALUES(?,?,?,?,?)", params![name, hash(&secret), scope.name(), prefix, now()]).map_err(|e| e.to_string())?;
        c.last_insert_rowid()
    };
    Ok((get(db, id).ok_or("token was not stored")?, secret))
}

/// A token for an application that went through the OAuth flow: (access secret, refresh secret).
/// Tiles belong to a token by its name, and an application picks its own: it gets a name no
/// token ever had ("Assistant", "Assistant 2", …), so it cannot step into another one's tiles.
pub fn create_oauth(db: &Db, name: &str, scope: Scope, prefix: &str, client_id: &str, lifetime: i64) -> Result<(String, String), String> {
    let (access, refresh) = (random("ro_"), random("rr_"));
    let base = Some(clean_name(name)).filter(|n| !n.is_empty()).unwrap_or_else(|| "MCP client".into());
    let c = db.conn();
    let used = |n: &str| c.prepare("SELECT 1 FROM tokens WHERE name=?").and_then(|mut s| s.exists([n])).unwrap_or(true);
    let name = std::iter::once(base.clone()).chain((2..10_000).map(|i| format!("{base} {i}"))).find(|n| !used(n)).ok_or("no free name")?;
    c.execute(
        "INSERT INTO tokens(name, hash, scope, prefix, created_at, expires_at, refresh_hash, client_id) VALUES(?,?,?,?,?,?,?,?)",
        params![name, hash(&access), scope.name(), prefix, now(), now() + lifetime, hash(&refresh), client_id],
    )
    .map_err(|e| e.to_string())?;
    Ok((access, refresh))
}

/// Trades a refresh secret for new secrets on the same token (the old ones stop working).
pub fn refresh_oauth(db: &Db, refresh: &str, client_id: &str, lifetime: i64) -> Option<(Token, String, String)> {
    let c = db.conn();
    let t = c
        .query_row("SELECT * FROM tokens WHERE refresh_hash=? AND client_id=? AND revoked_at IS NULL", params![hash(refresh), client_id], Token::from_row)
        .optional()
        .ok()
        .flatten()?;
    let (access, next) = (random("ro_"), random("rr_"));
    c.execute("UPDATE tokens SET hash=?, refresh_hash=?, expires_at=? WHERE id=?", params![hash(&access), hash(&next), now() + lifetime, t.id]).ok()?;
    Some((t, access, next))
}

pub fn get(db: &Db, id: i64) -> Option<Token> {
    let c = db.conn();
    let mut t = c.query_row("SELECT * FROM tokens WHERE id=?", [id], Token::from_row).optional().ok().flatten()?;
    t.grants = grants_of(&c, t.id);
    Some(t)
}

/// Adds a grant to a working token. The caller checks the target (a panel that exists).
pub fn grant(db: &Db, token_id: i64, kind: &str, target: &str) -> Result<Token, String> {
    let t = get(db, token_id).filter(|t| t.revoked_at.is_none()).ok_or_else(|| tr!("There is no such token.", "Dieses Token gibt es nicht."))?;
    if !GRANTS.contains(&kind) {
        return Err(tr!("Unknown grant “{kind}”.", "Unbekannte Berechtigung „{kind}“."));
    }
    if t.scope == Scope::Upload {
        return Err(tr!("A key for adding pictures gets nothing else.", "Ein Schlüssel zum Bilderhinzufügen bekommt nichts weiter."));
    }
    db.conn()
        .execute("INSERT OR IGNORE INTO token_grants(token_id, kind, target, created_at) VALUES(?,?,?,?)", params![token_id, kind, target, now()])
        .map_err(|e| e.to_string())?;
    get(db, token_id).ok_or_else(|| tr!("There is no such token.", "Dieses Token gibt es nicht."))
}

/// Takes one grant away; the token keeps working with what is left.
pub fn ungrant(db: &Db, token_id: i64, grant_id: i64) -> bool {
    db.conn().execute("DELETE FROM token_grants WHERE id=? AND token_id=?", params![grant_id, token_id]).unwrap_or(0) > 0
}

/// Tokens that work, newest first.
pub fn list(db: &Db) -> Vec<Token> {
    let c = db.conn();
    let Ok(mut st) = c.prepare("SELECT * FROM tokens WHERE revoked_at IS NULL ORDER BY created_at DESC, id DESC") else { return vec![] };
    let mut rows: Vec<Token> = st.query_map([], Token::from_row).map(|it| it.flatten().collect()).unwrap_or_default();
    for t in &mut rows {
        t.grants = grants_of(&c, t.id);
    }
    rows
}

pub fn revoke(db: &Db, id: i64) -> bool {
    let c = db.conn();
    let done = c.execute("UPDATE tokens SET revoked_at=?, refresh_hash=NULL WHERE id=? AND revoked_at IS NULL", params![now(), id]).unwrap_or(0) > 0;
    let _ = c.execute("DELETE FROM token_grants WHERE token_id=?", [id]);
    done
}

/// The token a secret belongs to, if it works; notes that it was used.
pub fn check(db: &Db, secret: &str) -> Option<Token> {
    if !(secret.starts_with("rt_") || secret.starts_with("ro_")) {
        return None;
    }
    let c = db.conn();
    let (mut t, scope) = c
        .query_row("SELECT * FROM tokens WHERE hash=? AND revoked_at IS NULL", [hash(secret)], |r| Ok((Token::from_row(r)?, r.get::<_, String>("scope")?)))
        .optional()
        .ok()
        .flatten()?;
    // read on every request: a grant taken away counts from the next one
    t.grants = grants_of(&c, t.id);
    // a scope this build does not know opens nothing
    Scope::parse(&scope)?;
    let at = now();
    if t.expires_at.is_some_and(|e| e < at) {
        return None;
    }
    if t.last_used.is_none_or(|u| at - u > 60) {
        let _ = c.execute("UPDATE tokens SET last_used=? WHERE id=?", params![at, t.id]);
    }
    Some(t)
}

/// Counts a picture sent with an upload key; false when the key has used up its day.
pub fn within_uploads(id: i64) -> bool {
    static SENT: Mutex<Option<HashMap<i64, (i64, u32)>>> = Mutex::new(None);
    let mut m = SENT.lock().unwrap_or_else(|e| e.into_inner());
    let day = now() / 86400;
    let e = m.get_or_insert_with(HashMap::new).entry(id).or_insert((day, 0));
    if e.0 != day {
        *e = (day, 0);
    }
    e.1 += 1;
    e.1 <= UPLOADS_PER_DAY
}

/// Counts a call; false when the token has used up its hour.
pub fn within_rate(id: i64) -> bool {
    static CALLS: Mutex<Option<HashMap<i64, (i64, u32)>>> = Mutex::new(None);
    let mut m = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    let hour = now() / 3600;
    let e = m.get_or_insert_with(HashMap::new).entry(id).or_insert((hour, 0));
    if e.0 != hour {
        *e = (hour, 0);
    }
    e.1 += 1;
    e.1 <= CALLS_PER_HOUR
}

/// `rahmen token …` on the server itself, for setting up a script without the web app.
pub fn cli(db: &Db, cmd: &crate::TokenCmd) -> Result<()> {
    match cmd {
        crate::TokenCmd::Create { name, scope, prefix } => {
            let scope = Scope::parse(scope).ok_or_else(|| anyhow::anyhow!("scope: upload, values, tiles or all"))?;
            let (t, secret) = create(db, name, scope, prefix).map_err(anyhow::Error::msg)?;
            let name = &t.name;
            db.event("info", &trh!("Access token “{name}” created on the server", "Zugangs-Token „{name}“ am Server angelegt"), None);
            println!("{secret}");
            eprintln!("{}", trh!("This is shown once. Keep it like a password.", "Das wird nur einmal angezeigt. Wie ein Passwort aufbewahren."));
        }
        crate::TokenCmd::List => {
            for t in list(db) {
                println!("{}\t{}\t{}\t{}", t.id, t.scope.name(), if t.prefix.is_empty() { "-" } else { &t.prefix }, t.name);
            }
        }
        crate::TokenCmd::Revoke { id } => {
            anyhow::ensure!(revoke(db, *id), "no such token");
            db.event("info", &trh!("Access token {id} revoked on the server", "Zugangs-Token {id} am Server widerrufen"), None);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        let dir = std::env::temp_dir().join(format!("rahmen-tokens-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        Db::open(&dir.join("rahmen.db")).unwrap()
    }

    #[test]
    fn made_checked_and_revoked() {
        let db = db();
        let (t, secret) = create(&db, " laptop ", Scope::Tiles, "work.").unwrap();
        assert_eq!((t.name.as_str(), t.scope, t.prefix.as_str()), ("laptop", Scope::Tiles, "work."));
        assert!(create(&db, "laptop", Scope::All, "").is_err(), "name is taken");
        assert_eq!(check(&db, &secret).unwrap().id, t.id);
        assert!(check(&db, "rt_wrong").is_none() && check(&db, "").is_none());
        assert!(revoke(&db, t.id) && check(&db, &secret).is_none());
        assert!(list(&db).is_empty());
    }

    #[test]
    fn an_upload_key_sits_below_everything() {
        assert!(Scope::Upload < Scope::Values && Scope::parse("upload") == Some(Scope::Upload) && Scope::Upload.name() == "upload");
        let key = Actor::Token(Token {
            id: 1, name: "iPhone".into(), scope: Scope::Upload, prefix: String::new(), created_at: 0, last_used: None, revoked_at: None, expires_at: None, client_id: None, grants: vec![],
        });
        assert!(!key.all() && !key.may_manage() && !key.may_read("x.y", Some("iPhone")));
        assert!(key.may_write("x.y", false, None).is_err() && key.may_write("x.y", true, Some("iPhone")).is_err());
    }

    #[test]
    fn upload_keys_have_a_daily_cap_and_unknown_scopes_open_nothing() {
        let id = 9_000_001;
        assert!((0..UPLOADS_PER_DAY).all(|_| within_uploads(id)));
        assert!(!within_uploads(id), "the 101st picture of the day is refused");
        let dir = std::env::temp_dir().join(format!("rahmen-tok-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        let (t, secret) = create(&db, "future", Scope::Values, "").unwrap();
        assert!(check(&db, &secret).is_some());
        db.conn().execute("UPDATE tokens SET scope='everything' WHERE id=?", [t.id]).unwrap();
        assert!(check(&db, &secret).is_none(), "a scope from a newer build is let in nowhere");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scopes_reach_only_so_far() {
        let token = |scope, prefix: &str| Actor::Token(Token {
            id: 1, name: "laptop".into(), scope, prefix: prefix.into(), created_at: 0, last_used: None, revoked_at: None, expires_at: None, client_id: None, grants: vec![],
        });
        let values = token(Scope::Values, "work.");
        assert!(values.may_write("work.a", true, Some("laptop")).is_ok());
        assert!(values.may_read("work.a", Some("laptop")) && !values.may_read("work.b", Some("other")) && !values.may_read("rahmen.today", None));
        assert!(values.may_write("work.a", false, None).is_err(), "values cannot create");
        assert!(values.may_write("work.a", true, Some("other")).is_err());
        assert!(values.may_write("home.a", true, Some("laptop")).is_err(), "outside its prefix");
        assert!(!values.may_manage() && !values.all());
        let tiles = token(Scope::Tiles, "");
        assert!(tiles.may_write("x", false, None).is_ok() && tiles.may_manage());
        assert!(tiles.may_write("x", true, None).is_err(), "a tile made in the web app is not its own");
        let all = token(Scope::All, "");
        assert!(all.may_write("x", true, Some("other")).is_ok() && all.all() && !all.is_person());
        assert!(all.may_read("rahmen.today", None));
    }

    #[test]
    fn oauth_tokens_expire_and_renew() {
        let db = db();
        // an application cannot take the name, and with it the tiles, of another token
        let (taken, _) = create(&db, "Assistant", Scope::Tiles, "").unwrap();
        revoke(&db, taken.id);
        let (access, refresh) = create_oauth(&db, "Assistant", Scope::All, "", "client-1", 3600).unwrap();
        assert_eq!(check(&db, &access).unwrap().name, "Assistant 2");
        assert!(check(&db, &access).is_some());
        assert!(refresh_oauth(&db, &refresh, "other-client", 3600).is_none());
        let (_, access2, refresh2) = refresh_oauth(&db, &refresh, "client-1", 3600).unwrap();
        assert!(check(&db, &access).is_none() && check(&db, &access2).is_some());
        assert!(refresh_oauth(&db, &refresh, "client-1", 3600).is_none(), "a refresh token works once");
        db.conn().execute("UPDATE tokens SET expires_at=1", []).unwrap();
        assert!(check(&db, &access2).is_none());
        assert!(refresh_oauth(&db, &refresh2, "client-1", 3600).is_some());
    }

    #[test]
    fn calls_are_counted() {
        assert!((0..CALLS_PER_HOUR).all(|_| within_rate(-7)));
        assert!(!within_rate(-7));
    }
}
